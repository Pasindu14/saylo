import { listen } from "@tauri-apps/api/event";
import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import "./RecordingOverlay.css";
import { commands, events } from "@/bindings";
import type {
  Notice,
  StreamPhase,
  StreamPhaseEvent,
  StreamTextEvent,
  StreamWorkKind,
  WaveStyle,
} from "@/bindings";
import { NoticeBadgeIcon } from "@/components/icons/NoticeBadgeIcon";
import i18n, { syncLanguageFromSettings } from "@/i18n";
import { noticeDisplay } from "@/lib/notices";
import type { ModelStateEvent } from "@/lib/types/events";
import { getLanguageDirection } from "@/lib/utils/rtl";
import { quickSwitch } from "./quickSwitch";
import { WaveLine } from "./WaveLine";
import {
  DEFAULT_WAVE_COLORS,
  FLAT_WAVE_COLORS,
  waveColors,
} from "./waveColors";

type OverlayState =
  | "recording"
  | "streaming"
  | "transcribing"
  | "processing"
  | "notice"
  | "live_notice";

const isNoticeState = (state: OverlayState) =>
  state === "notice" || state === "live_notice";

// Only call out a model load in the Live preview once it has run this long.
// Warm loads finish in well under this (~0.2s on Apple Silicon, ~1.5s on a
// Windows CPU backend), so the common case never flashes a loading notice while
// the user is speaking; cold loads can take 40s+.
const SLOW_MODEL_LOAD_MS = 2000;

// Matches the delay in `hide_recording_overlay`, so a notice can fade out.
const OVERLAY_FADE_MS = 300;

// 13px padding on each side, the 16px badge and its 7px gap.
const NOTICE_PILL_CHROME = 49;

// Command status pill, around its label (the probe includes the label's own
// 8px side padding): 14 + 6 row padding, 4 main inset, 8 gap, 6 column gap,
// then the leading glyph and, while busy, the 24px stop button. +2 slack for
// subpixel rounding so a fitting label never wraps.
const STATUS_CHROME_BUSY = 14 + 6 + 4 + 13 + 8 + 6 + 24 + 2; // spinner + stop
const STATUS_CHROME_DONE = 14 + 6 + 4 + 18 + 8 + 6 + 2; // check / cross icon
// Matches the min/max the status pill had as an auto-width card; 336px stays
// inside the 340px overlay window (overlay.rs).
const STATUS_MIN_W = 200;
const STATUS_MAX_W = 336;

/** Live status of a Saylo voice command, sent by voice_commands.rs. */
interface CommandStatus {
  phase: "thinking" | "running" | "done" | "failed" | "none";
  label: string;
  /** The Claude agent (voice_agent.rs) is working: stop means stop it. */
  agent?: boolean;
}

const RecordingOverlay: React.FC = () => {
  const { t } = useTranslation();
  const [isVisible, setIsVisible] = useState(false);
  // True for the fade after `hide-overlay`, so the pill can animate out
  // instead of vanishing the moment it is hidden.
  const [leaving, setLeaving] = useState(false);
  const [state, setState] = useState<OverlayState>("recording");
  // `Stream::play()` returning does not mean hardware callbacks are flowing.
  // Stay visually in an arming state until the backend processes the first
  // actual microphone sample chunk.
  const [captureReady, setCaptureReady] = useState(false);
  const [colors, setColors] = useState(DEFAULT_WAVE_COLORS);
  const [flatColors, setFlatColors] = useState(FLAT_WAVE_COLORS);
  const [waveStyle, setWaveStyle] = useState<WaveStyle>("aurora");
  // Recording starts while the model loads in the background. Say so, otherwise
  // a cold start looks like an empty Live preview that ignores speech, then a
  // hung "Transcribing..." spinner. Once recording stops, any in-flight load is
  // the wait, so the working label reflects it immediately; the Live notice
  // waits for the load to be slow so fast loads don't flash it mid-speech.
  const [modelLoading, setModelLoading] = useState(false);
  const [modelLoadSlow, setModelLoadSlow] = useState(false);
  const modelLoadTimerRef = useRef<ReturnType<typeof setTimeout>>();
  // Latched per Live session: once the loading notice has opened the panel, keep
  // it open after the load so it doesn't collapse and reopen when text arrives.
  const [loadNoticeShown, setLoadNoticeShown] = useState(false);
  const [streamText, setStreamText] = useState<StreamTextEvent>({
    committed: "",
    tentative: "",
  });
  const [phase, setPhase] = useState<StreamPhase>("listening");
  const [workKind, setWorkKind] = useState<StreamWorkKind>("transcribing");
  const [elapsed, setElapsed] = useState(0);
  // Bumped on each new streaming session so the Live card remounts fresh (replays
  // the pop-in, and never animates in from the previous panel's open size).
  const [session, setSession] = useState(0);
  // Overlay placement (top vs bottom of the screen). The Live panel grows downward
  // from a top overlay (oldest line under the pill) and upward from a bottom one.
  const [position, setPosition] = useState<"top" | "bottom">("bottom");
  // True once live text overflows the cap. A top overlay fades its top edge only
  // while overflowing, so the resting first line stays crisp flush under the pill.
  const [overflowing, setOverflowing] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [noticeWidth, setNoticeWidth] = useState<number>();
  // Saylo voice commands: this take is a command (Ctrl + Caps Lock), and what
  // the command is doing right now.
  const [commandMode, setCommandMode] = useState(false);
  const [commandStatus, setCommandStatus] = useState<CommandStatus | null>(
    null,
  );
  const [statusWidth, setStatusWidth] = useState<number>();
  const noticeProbeRef = useRef<HTMLSpanElement>(null);
  const statusProbeRef = useRef<HTMLSpanElement>(null);
  const fadeTimerRef = useRef<ReturnType<typeof setTimeout>>();

  // Live-text scroll-back: the text region "sticks" to the newest line while the
  // user is at the bottom; if they scroll up to read history, auto-follow pauses
  // until they scroll back down.
  const capRef = useRef<HTMLDivElement>(null);
  const pinnedRef = useRef(true);
  const direction = getLanguageDirection(i18n.language);

  useEffect(() => {
    const setupEventListeners = async () => {
      const unlistenNotice = await listen<Notice>("overlay-notice", (event) => {
        clearTimeout(fadeTimerRef.current);
        setNotice(event.payload);
      });

      let paletteRevision = 0;
      const unlistenStyle = await listen<WaveStyle>(
        "wave-style-changed",
        ({ payload }) => {
          paletteRevision++;
          setWaveStyle(payload);
        },
      );
      const unlistenFlat = await listen<string[]>(
        "flat-wave-colors-changed",
        ({ payload }) => {
          paletteRevision++;
          setFlatColors(waveColors(payload, FLAT_WAVE_COLORS));
        },
      );
      const unlistenColors = await listen<string[]>(
        "wave-colors-changed",
        (event) => {
          paletteRevision++;
          setColors(waveColors(event.payload));
        },
      );

      // Prime the hidden overlay before the first shortcut so it opens at
      // the saved size. Ignore an older read if a live change overtakes it.
      const syncAppearance = async () => {
        const revision = ++paletteRevision;
        const result = await commands.getAppSettings();
        if (result.status !== "ok" || revision !== paletteRevision) return;
        const settings = result.data;
        setWaveStyle(settings.wave_style ?? "aurora");
        setColors(waveColors(settings.wave_colors));
        setFlatColors(waveColors(settings.flat_wave_colors, FLAT_WAVE_COLORS));
        setPosition(settings.overlay_position === "top" ? "top" : "bottom");
      };
      void syncAppearance().catch(console.error);

      const unlistenShow = await listen("show-overlay", async (event) => {
        const overlayState = event.payload as OverlayState;
        clearTimeout(fadeTimerRef.current);
        if (!isNoticeState(overlayState)) setNotice(null);
        // Reset synchronously before settings I/O. A fast microphone can emit
        // recording-ready while the awaits below are in flight; resetting after
        // them would overwrite that event and leave the overlay stuck arming.
        if (overlayState === "recording" || overlayState === "streaming") {
          setCommandStatus(null);
          // WaveLine resets its own levels when capture is no longer ready.
          setCaptureReady(false);
          setStreamText({ committed: "", tentative: "" });
        }

        // Render first, sync after. Both reads are sync commands that queue on
        // the main thread, which is busy starting the recording right now:
        // awaiting them here kept the window shown but empty before the pill
        // drew. Language and placement rarely change, so last session's
        // values are right almost always and get corrected a moment later.
        void syncLanguageFromSettings();
        void syncAppearance().catch(console.error);
        setState(overlayState);
        if (overlayState === "streaming") {
          setPhase("listening");
          setWorkKind("transcribing");
          setElapsed(0);
          setLoadNoticeShown(false);
          setSession((s) => s + 1); // remount the card fresh for this session
        }
        setLeaving(false);
        setIsVisible(true);
      });

      const unlistenHide = await listen("hide-overlay", () => {
        setIsVisible(false);
        setLeaving(true);
        setCaptureReady(false);
        // A notice keeps rendering while it fades. Dropping the transcript here
        // stops a later notice from showing an old session's text.
        clearTimeout(fadeTimerRef.current);
        fadeTimerRef.current = setTimeout(() => {
          setNotice(null);
          setStreamText({ committed: "", tentative: "" });
          setCommandStatus(null);
          setLeaving(false);
        }, OVERLAY_FADE_MS);
      });

      const unlistenCommandMode = await listen<boolean>(
        "command-mode",
        (event) => {
          setCommandMode(event.payload);
          setCommandStatus(null);
        },
      );

      const unlistenCommandStatus = await listen<CommandStatus>(
        "command-status",
        (event) => setCommandStatus(event.payload),
      );

      const unlistenReady = await listen("recording-ready", () => {
        setElapsed(0);
        setCaptureReady(true);
      });

      const unlistenStream = await events.streamTextEvent.listen((event) => {
        setStreamText(event.payload);
      });

      const unlistenPhase = await events.streamPhaseEvent.listen((event) => {
        const payload: StreamPhaseEvent = event.payload;
        setPhase(payload.phase);
        if (payload.kind) setWorkKind(payload.kind);
      });

      // The backend ends every `loading_started` with exactly one of completed
      // or failed, so only those end a load. Other events (e.g. `unloaded` from
      // the idle watcher) aren't ordered against an in-flight load and must not
      // clear it.
      const unlistenModel = await listen<ModelStateEvent>(
        "model-state-changed",
        (event) => {
          const type = event.payload.event_type;
          if (type === "loading_started") {
            clearTimeout(modelLoadTimerRef.current);
            setModelLoading(true);
            setModelLoadSlow(false);
            modelLoadTimerRef.current = setTimeout(
              () => setModelLoadSlow(true),
              SLOW_MODEL_LOAD_MS,
            );
          } else if (
            type === "loading_completed" ||
            type === "loading_failed"
          ) {
            clearTimeout(modelLoadTimerRef.current);
            setModelLoading(false);
            setModelLoadSlow(false);
          }
        },
      );

      return () => {
        unlistenNotice();
        unlistenColors();
        unlistenShow();
        unlistenHide();
        unlistenCommandMode();
        unlistenCommandStatus();
        unlistenReady();
        unlistenStream();
        unlistenPhase();
        unlistenModel();
        clearTimeout(modelLoadTimerRef.current);
        clearTimeout(fadeTimerRef.current);
      };
    };

    const listeners = setupEventListeners();
    return () => {
      void listeners.then((dispose) => dispose());
    };
  }, []);

  // Elapsed capture timer starts only once microphone samples are flowing.
  useEffect(() => {
    if (state !== "streaming" || !isVisible || !captureReady) return;
    const id = setInterval(() => setElapsed((e) => e + 1), 1000);
    return () => clearInterval(id);
  }, [state, isVisible, captureReady]);

  // Stick to the bottom as text streams in — but only while pinned, so a user who
  // has scrolled up to read history isn't yanked back down by the next chunk.
  useLayoutEffect(() => {
    const el = capRef.current;
    if (!el) return;
    // Fade the top edge only once text actually overflows the cap.
    setOverflowing(el.scrollHeight > el.clientHeight + 1);
    if (pinnedRef.current) el.scrollTop = el.scrollHeight;
  }, [streamText]);

  // `session` re-runs this when a new Live session starts mid-load (e.g. a
  // retry during a cold load), since the reset doesn't change the other deps.
  useEffect(() => {
    if (modelLoadSlow && state === "streaming") setLoadNoticeShown(true);
  }, [modelLoadSlow, state, session]);

  // Each fresh streaming session starts pinned to the bottom, fade cleared.
  useEffect(() => {
    pinnedRef.current = true;
    setOverflowing(false);
  }, [session]);

  const shownNotice = notice && isNoticeState(state) ? notice : null;
  const noticeTitle = shownNotice
    ? t(noticeDisplay(shownNotice.code).title)
    : "";

  // CSS can't animate to an intrinsic width, so a notice pill gets a measured one.
  useLayoutEffect(() => {
    const probe = noticeProbeRef.current;
    if (!probe) return;
    setNoticeWidth(
      Math.ceil(probe.getBoundingClientRect().width) + NOTICE_PILL_CHROME,
    );
  }, [noticeTitle, isVisible]);

  // Same for the command status pill: `width: auto` can't transition, so it
  // snapped while every other state glided. Measure the label on one line and
  // clamp; past the max the label wraps to two lines inside the fixed width.
  const statusLabel = commandStatus?.label ?? "";
  const statusBusy =
    commandStatus?.phase === "thinking" || commandStatus?.phase === "running";
  useLayoutEffect(() => {
    const probe = statusProbeRef.current;
    if (!probe) return;
    const chrome = statusBusy ? STATUS_CHROME_BUSY : STATUS_CHROME_DONE;
    const fit = Math.ceil(probe.getBoundingClientRect().width) + chrome;
    setStatusWidth(Math.min(STATUS_MAX_W, Math.max(STATUS_MIN_W, fit)));
  }, [statusLabel, statusBusy, isVisible]);

  if (!isVisible && !shownNotice && !leaving) return null;

  // Re-pin when the user is within ~a line of the bottom; unpin otherwise.
  const handleStreamScroll = () => {
    const el = capRef.current;
    if (!el) return;
    pinnedRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 16;
  };

  const fmtTime = (s: number) =>
    `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;

  const transcribingLabel = modelLoading
    ? t("overlay.loadingModel")
    : t("overlay.transcribing");

  // ---- Shared building blocks (one visual language for every overlay form) ----
  const waveform = (
    <WaveLine
      ready={captureReady}
      style={waveStyle}
      colors={waveStyle === "aurora" ? colors : flatColors}
    />
  );

  const cancelBtn = (
    <button
      className="sx"
      aria-label="cancel"
      onClick={() => commands.cancelOperation()}
    >
      {/* Rounded square "stop" glyph in a quiet round button. */}
      <span className="sx-glyph" aria-hidden="true" />
    </button>
  );

  // waveform (centred in the free space) | timer + stop (right). No leading
  // slot: the wave starts the pill. Same structure for pill & panel, so the
  // Live morph is a pure width change.
  const listeningRow = (showTimer: boolean, showCancel: boolean) => (
    <div className="sbase">
      <div className="sbase-main">
        {commandMode && (
          <span className="scmd-tag" title={t("overlay.commandTitle")}>
            {t("overlay.commandTag")}
          </span>
        )}
        <button
          type="button"
          className="wave-switch"
          title={t("studio.switch")}
          aria-label={t("studio.switch")}
          onClick={() => void quickSwitch().catch(console.error)}
        >
          {waveform}
        </button>
      </div>
      <div className="sbase-r">
        {showTimer && <span className="stimer">{fmtTime(elapsed)}</span>}
        {showCancel && cancelBtn}
      </div>
    </div>
  );

  // spinner + label (centred in the free space) | stop (right) — same 2-zone
  // grid as the listening row.
  const workingRow = (label: string, showCancel: boolean) => (
    <div className="sbase">
      <div className="sbase-main">
        <span className="sspinner" />
        <span className="swork-label sshimmer">{label}</span>
      </div>
      <div className="sbase-r">{showCancel && cancelBtn}</div>
    </div>
  );

  const noticeRow = (
    <div className="sbase snotice">
      <NoticeBadgeIcon className="nglyph" />
      <span className="nlabel">{noticeTitle}</span>
    </div>
  );
  const noticeProbe = shownNotice && (
    <span ref={noticeProbeRef} className="nlabel nprobe" aria-hidden="true">
      {noticeTitle}
    </span>
  );
  const noticeClass = shownNotice ? `cnotice level-${shownNotice.level}` : "";
  const dismissNotice = shownNotice
    ? () => commands.dismissOverlayNotice()
    : undefined;

  // ---- Live overlay: a pill that sculpts open into a panel ----
  const liveNotice = state === "live_notice" ? shownNotice : null;
  if (state === "streaming" || liveNotice) {
    const hasText =
      streamText.committed.length > 0 || streamText.tentative.length > 0;
    const committedWords = streamText.committed.split(/\s+/).filter(Boolean);
    const working = !liveNotice && phase === "working";
    // A notice keeps the transcript; with none, the panel explains the notice.
    const noticeText =
      liveNotice && !hasText
        ? (noticeDisplay(liveNotice.code).explanation?.(t) ?? liveNotice.detail)
        : null;
    // While listening, a slow model load opens the panel with a notice where the
    // text would be, so speech that isn't transcribing yet doesn't look ignored.
    const loadingNotice = !liveNotice && modelLoadSlow && !working && !hasText;
    // Keep the panel open whenever there's text — even while finalizing — so the
    // transcript stays put under a working spinner instead of collapsing and
    // squishing the text mid-stream. Only fall back to the small working pill
    // when there was no text to preserve.
    const open = liveNotice
      ? hasText || !!noticeText
      : hasText || loadingNotice || (loadNoticeShown && !working);
    const collapsed = working && !hasText;

    return (
      <div dir={direction} className={`ov-stage ${position}`}>
        {noticeProbe}
        <div
          key={session}
          data-wave-style={waveStyle}
          className={`scard ${open ? "open" : ""} ${collapsed ? "working" : ""} ${
            isVisible ? "" : "leaving"
          } ${noticeClass}`}
          style={liveNotice && !open ? { width: noticeWidth } : undefined}
          onClick={dismissNotice}
        >
          <div className="stext">
            <div className="stext-clip">
              <div
                className={`stext-cap ${overflowing ? "overflowing" : ""}`}
                ref={capRef}
                onScroll={handleStreamScroll}
              >
                <p>
                  {loadingNotice && (
                    <span className="sloading">
                      {t("overlay.loadingModel")}
                    </span>
                  )}
                  {noticeText && <span className="ndetail">{noticeText}</span>}
                  {/* One span per word, keyed by position: words already on
                      screen keep their node, so only new words play the
                      fade-in as speech is committed. */}
                  <span className="committed">
                    {committedWords.map((word, i) => (
                      <React.Fragment key={i}>
                        <span className="sword">{word}</span>{" "}
                      </React.Fragment>
                    ))}
                  </span>
                  <span className="tentative">{streamText.tentative}</span>
                  {/* Drop the blinking caret once finalizing — it's no longer
                      capturing, and a static spinner conveys the work. */}
                  {!working && !loadingNotice && !liveNotice && (
                    <span className="scaret" />
                  )}
                </p>
              </div>
            </div>
          </div>
          {liveNotice
            ? noticeRow
            : working
              ? workingRow(
                  workKind === "polishing"
                    ? t("overlay.processing")
                    : transcribingLabel,
                  true,
                )
              : listeningRow(open, true)}
        </div>
      </div>
    );
  }

  // Saylo voice command progress: spinner while it thinks/acts, then a check
  // or cross with what happened. Replaces the generic "Processing..." row.
  const commandRow = (status: CommandStatus) => {
    const busy = status.phase === "thinking" || status.phase === "running";
    return (
      <div className={`sbase scmd scmd-${status.phase}`}>
        <div className="sbase-main">
          {busy ? (
            <span className="sspinner" />
          ) : (
            <span className="scmd-icon" aria-hidden="true">
              {status.phase === "done" ? "\u2713" : "\u2715"}
            </span>
          )}
          <span
            className={`swork-label ${busy ? "sshimmer" : ""}`}
            title={status.label}
          >
            {status.label}
          </span>
        </div>
        <div className="sbase-r">
          {busy &&
            (status.agent ? (
              <button
                className="sx"
                aria-label="stop Claude"
                onClick={() => commands.cancelVoiceAgent()}
              >
                <span className="sx-glyph" aria-hidden="true" />
              </button>
            ) : (
              cancelBtn
            ))}
        </div>
      </div>
    );
  };

  // ---- Minimal overlay: exactly one row at a time — waveform (recording), or a
  // spinner + label (transcribing / processing). Never both. The pill animates its
  // width between them; the cancel button is in both rows so it stays put.
  const working = state === "transcribing" || state === "processing";
  const workLabel =
    state === "processing" ? t("overlay.processing") : transcribingLabel;
  // Just listening: the tiny pill, whose stop button appears on hover.
  const listening = !shownNotice && !commandStatus && !working;

  return (
    <div
      dir={direction}
      className={`ov-stage ${position} ov-fade ${isVisible ? "show" : ""}`}
    >
      {noticeProbe}
      {commandStatus && !shownNotice && (
        <span
          ref={statusProbeRef}
          className="swork-label cprobe"
          aria-hidden="true"
        >
          {statusLabel}
        </span>
      )}
      <div
        data-wave-style={waveStyle}
        className={`scard compact ${working && isVisible ? "cworking" : ""} ${
          commandStatus ? "cstatus" : commandMode && !working ? "ccommand" : ""
        } ${listening ? "clisten" : ""} ${noticeClass}`}
        style={
          shownNotice
            ? { width: noticeWidth }
            : commandStatus
              ? { width: statusWidth }
              : undefined
        }
        onClick={dismissNotice}
      >
        {shownNotice
          ? noticeRow
          : commandStatus
            ? commandRow(commandStatus)
            : working
              ? workingRow(workLabel, true)
              : listeningRow(false, true)}
      </div>
    </div>
  );
};

export default RecordingOverlay;
