import React, { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowRight, Copy, Check } from "lucide-react";
import { commands, events, type HistoryEntry } from "@/bindings";
import { useSettings } from "../../hooks/useSettings";
import { useOsType } from "../../hooks/useOsType";
import { keycapLabel } from "../../lib/utils/keyboard";
import type { SidebarSection } from "../Sidebar";

// Enough recent history for "today" and a streak, without paging the whole DB.
const HISTORY_WINDOW = 300;
const DAY_MS = 24 * 60 * 60 * 1000;

const entryText = (entry: HistoryEntry) =>
  (entry.post_processed_text ?? entry.transcription_text).trim();

const wordCount = (text: string) =>
  text.length === 0 ? 0 : text.split(/\s+/).filter(Boolean).length;

const startOfDay = (ms: number) => {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
};

/** Consecutive days, ending today (or yesterday), with at least one dictation. */
const dayStreak = (entries: HistoryEntry[]) => {
  const days = new Set(entries.map((e) => startOfDay(e.timestamp * 1000)));
  let cursor = startOfDay(Date.now());
  if (!days.has(cursor)) cursor -= DAY_MS;
  let streak = 0;
  while (days.has(cursor)) {
    streak += 1;
    cursor -= DAY_MS;
  }
  return streak;
};

const StatLine: React.FC<{ value: number; label: string }> = ({
  value,
  label,
}) => (
  <div className="flex items-baseline gap-2">
    <span
      key={value}
      className="stat-value text-[34px] font-light leading-none tracking-[-0.02em] tabular-nums"
    >
      {value.toLocaleString()}
    </span>
    <span className="text-[16px] text-text/80">{label}</span>
  </div>
);

interface DictationRowProps {
  entry: HistoryEntry;
  time: string;
}

const DictationRow: React.FC<DictationRowProps> = ({ entry, time }) => {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const text = entryText(entry);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1350);
    return () => clearTimeout(timer);
  }, [copied]);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch (error) {
      console.error("Copy failed:", error);
    }
  };

  return (
    <li className="dictation-row group flex items-start gap-6 px-5 py-[18px] transition-colors hover:bg-text/[0.025]">
      <span className="w-[72px] shrink-0 pt-[2px] text-[13px] tabular-nums text-ink-3">
        {time}
      </span>
      <p
        className={`min-w-0 flex-1 select-text text-[15px] leading-[1.5] ${
          text ? "text-text" : "italic text-ink-3"
        }`}
      >
        {text || t("home.dictations.empty_entry")}
      </p>
      {text && (
        <button
          type="button"
          onClick={copy}
          data-copied={copied}
          aria-label={t(
            copied ? "settings.debug.liveLogs.copied" : "home.dictations.copy",
          )}
          title={t("home.dictations.copy")}
          className="shrink-0 rounded-md p-1.5 text-ink-3 opacity-0 transition-opacity hover:bg-text/[0.06] hover:text-text group-hover:opacity-100 focus-visible:opacity-100 cursor-pointer"
        >
          {copied ? (
            <Check width={16} height={16} className="copy-check text-moss" />
          ) : (
            <Copy width={16} height={16} />
          )}
        </button>
      )}
    </li>
  );
};

interface HomePageProps {
  onNavigate: (section: SidebarSection) => void;
}

/** Landing page: greeting, hero banner, today's dictations and usage stats. */
const HomePage: React.FC<HomePageProps> = ({ onNavigate }) => {
  const { t, i18n } = useTranslation();
  const { getSetting } = useSettings();
  const osType = useOsType();
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [recording, setRecording] = useState(false);
  useEffect(() => {
    const stop = events.recordingStateEvent.listen(({ payload }) => {
      setRecording(payload.phase === "started" || payload.phase === "locked");
    });
    return () => {
      void stop.then((off) => off());
    };
  }, []);

  const load = useCallback(async () => {
    try {
      const result = await commands.getHistoryEntries(null, HISTORY_WINDOW);
      if (result.status === "ok") setEntries(result.data.entries);
    } catch (error) {
      console.error("Failed to load history for Home:", error);
    } finally {
      setLoaded(true);
    }
  }, []);

  useEffect(() => {
    load();
    // Any add/edit/delete in history refreshes the page.
    const unlisten = events.historyUpdatePayload.listen(() => load());
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [load]);

  const shortcut = getSetting("bindings")?.transcribe?.current_binding ?? "";
  const shortcutLabel = shortcut ? keycapLabel(shortcut, osType) : "";

  const today = useMemo(() => {
    const start = startOfDay(Date.now());
    return entries.filter((e) => e.timestamp * 1000 >= start);
  }, [entries]);

  const stats = useMemo(
    () => ({
      wordsToday: today.reduce((sum, e) => sum + wordCount(entryText(e)), 0),
      dictationsToday: today.length,
      streak: dayStreak(entries),
    }),
    [today, entries],
  );

  const timeFormat = useMemo(
    () =>
      new Intl.DateTimeFormat(i18n.language, {
        hour: "numeric",
        minute: "2-digit",
      }),
    [i18n.language],
  );

  return (
    <div
      className="saylo-home w-full max-w-[1120px]"
      data-recording={recording}
    >
      <h1 className="mb-8 flex flex-wrap items-center gap-x-3 gap-y-2 text-[30px] font-medium leading-tight tracking-[-0.01em] text-text">
        <span>{t("home.greeting")}</span>
        {shortcutLabel && (
          <kbd className="rounded-[9px] border-[1.5px] border-text/85 bg-logo-primary px-2.5 py-[1px] font-ui text-[28px] font-medium text-on-accent shadow-[0_1px_0_rgb(26_26_26/0.85)]">
            {shortcutLabel}
          </kbd>
        )}
      </h1>

      <div className="grid grid-cols-1 gap-7 min-[1000px]:grid-cols-[minmax(0,1fr)_300px]">
        <div className="min-w-0">
          {/* Hero banner */}
          <section className="home-banner relative mb-10 overflow-hidden rounded-[22px] bg-[#0b0b0b] px-8 py-7 text-white">
            <div
              aria-hidden="true"
              className="pointer-events-none absolute -end-24 -top-24 h-[340px] w-[440px] rounded-full bg-[radial-gradient(closest-side,color-mix(in_srgb,var(--dark-color-logo-primary)_55%,transparent),color-mix(in_srgb,var(--dark-color-logo-primary)_18%,transparent)_55%,transparent)] blur-2xl"
            />
            <div
              aria-hidden="true"
              className="pointer-events-none absolute -bottom-32 end-40 h-[220px] w-[320px] rounded-full bg-[radial-gradient(closest-side,rgb(240_215_255/0.18),transparent)] blur-2xl"
            />
            <div className="relative flex flex-wrap items-center justify-between gap-5">
              <div className="max-w-[460px]">
                <h2 className="text-[30px] font-normal leading-[1.1] tracking-[-0.015em]">
                  {t("home.banner.title_start")}{" "}
                  <em className="font-light">{t("home.banner.title_em")}</em>
                </h2>
                <p className="mt-2 text-[15px] text-white/80">
                  {t("home.banner.body")}
                </p>
              </div>
              <button
                type="button"
                onClick={() => onNavigate("models")}
                className="inline-flex items-center gap-2 rounded-full bg-white px-4 py-2 text-[14px] font-medium text-[#141414] transition-transform hover:scale-[1.03] active:scale-[0.98] cursor-pointer"
              >
                {t("home.banner.cta")}
                <ArrowRight width={15} height={15} />
              </button>
            </div>
          </section>

          {/* Today's dictations */}
          <div className="mb-3 flex items-center justify-between px-1">
            <h2 className="text-[13px] font-medium uppercase tracking-[0.08em] text-ink-3">
              {t("home.dictations.title")}
            </h2>
            <button
              type="button"
              onClick={() => onNavigate("history")}
              className="text-[13px] text-ink-3 transition-colors hover:text-text cursor-pointer"
            >
              {t("home.dictations.view_all")}
            </button>
          </div>
          <div className="overflow-hidden rounded-[18px] border border-line bg-background">
            {loaded && today.length === 0 ? (
              <div className="px-6 py-12 text-center">
                <p className="text-[16px] text-text">
                  {t("home.dictations.none_title")}
                </p>
                <p className="mt-1 text-[14px] text-ink-3">
                  {shortcutLabel
                    ? t("home.dictations.none_body", {
                        shortcut: shortcutLabel,
                      })
                    : t("home.dictations.none_body_no_shortcut")}
                </p>
              </div>
            ) : (
              <ul className="divide-y divide-line">
                {today.map((entry) => (
                  <DictationRow
                    key={entry.id}
                    entry={entry}
                    time={timeFormat
                      .format(new Date(entry.timestamp * 1000))
                      .toLowerCase()
                      .replace(/\s/g, "")}
                  />
                ))}
              </ul>
            )}
          </div>
        </div>

        {/* Right column */}
        <aside className="flex flex-col gap-5">
          <section className="flex flex-col gap-5 rounded-[18px] border border-line bg-text/[0.025] px-7 py-7">
            <StatLine
              value={stats.wordsToday}
              label={t("home.stats.words_today", {
                count: stats.wordsToday,
              })}
            />
            <StatLine
              value={stats.dictationsToday}
              label={t("home.stats.dictations_today", {
                count: stats.dictationsToday,
              })}
            />
            <StatLine
              value={stats.streak}
              label={t("home.stats.streak", { count: stats.streak })}
            />
          </section>
          <section className="rounded-[18px] border border-line bg-text/[0.025] px-7 py-6">
            <h3 className="text-[17px] font-medium text-text">
              {t("home.tip.title")}
            </h3>
            <p className="mt-1.5 text-[14px] leading-[1.55] text-ink-2">
              {shortcutLabel
                ? t("home.tip.body", { shortcut: shortcutLabel })
                : t("home.tip.body_no_shortcut")}
            </p>
            <button
              type="button"
              onClick={() => onNavigate("general")}
              className="mt-4 inline-flex items-center gap-1.5 text-[14px] font-medium text-logo-primary hover:underline cursor-pointer"
            >
              {t("home.tip.cta")}
              <ArrowRight width={14} height={14} />
            </button>
          </section>
        </aside>
      </div>
    </div>
  );
};

export default HomePage;
