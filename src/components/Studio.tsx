import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen as onEvent } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Copy,
  Lock,
  LockOpen,
  Mic,
  Trash2,
  Volume2,
  AudioLines,
  Sparkles,
  CodeXml,
  MessageSquareText,
  Languages,
  Captions,
  Globe2,
  NotebookPen,
  Users,
} from "lucide-react";
import { SelectionMarker } from "./ui/SelectionMarker";
import { useSettings } from "@/hooks/useSettings";
import { useModelStore } from "@/stores/modelStore";
import { notify } from "@/stores/noticeStore";
import { LanguageSelector } from "./settings/LanguageSelector";
import { ShortcutInput } from "./settings/ShortcutInput";
import { WakeWordToggle } from "./settings/WakeWordToggle";
import {
  studio,
  download,
  restore,
  parseBackup,
  type Note,
  type Config,
  type StudioState,
} from "./studioClient";
import "./Studio.css";

const modes = {
  normal: AudioLines,
  smart: Sparkles,
  developer: CodeXml,
  prompt: MessageSquareText,
  singlish: Captions,
  mixed: Languages,
  english: Globe2,
  note: NotebookPen,
  meeting: Users,
};

function CopyButton({ text }: { text: string }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1400);
    return () => clearTimeout(timer);
  }, [copied]);
  return (
    <button
      type="button"
      data-copied={copied}
      aria-live="polite"
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setCopied(true);
        } catch (error) {
          notify({
            title: t("errors.studioFailedTitle"),
            detail: String(error),
          });
        }
      }}
    >
      {copied ? <Check className="copy-check" size={15} /> : <Copy size={15} />}
      {t(copied ? "settings.debug.liveLogs.copied" : "studio.copy")}
    </button>
  );
}

const tabs = ["modes", "tools", "notes", "workflows", "device"];
export function Studio({ initial = "modes" }: { initial?: string }) {
  const { t } = useTranslation();
  const s = (key: string) => t("studio." + key);
  const { settings, updateSetting, refreshSettings } = useSettings();
  const { models, currentModel, selectModel } = useModelStore();
  const [state, set] = useState<StudioState>();
  const [tab, select] = useState(initial);
  const [output, setOutput] = useState("");
  const [notes, setNotes] = useState<Note[]>([]);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [symbols, setSymbols] = useState("");
  const [cue, setCue] = useState("");
  const [correct, setCorrect] = useState("");
  const [name, setName] = useState("");
  const [steps, setSteps] = useState("");
  const [installed, setInstalled] = useState("");
  const [vision, setVision] = useState("");
  const [backup, setBackup] = useState<ReturnType<typeof parseBackup>>();
  const fail = useCallback(
    (e: unknown) =>
      notify({ title: t("errors.studioFailedTitle"), detail: String(e) }),
    [t],
  );
  const reload = useCallback(async () => {
    const next = await studio<StudioState>("state");
    set(next);
    setOutput(next.preview?.text ?? "");
    setVision(next.config.vision);
  }, []);
  useEffect(() => {
    void reload().catch(fail);
    const off = onEvent("studio-refresh", () => void reload().catch(fail));
    return () => {
      void off.then((stop) => stop());
    };
  }, [reload, fail]);
  useEffect(() => {
    if (tab === "notes")
      void studio<Note[]>("notes").then(setNotes).catch(fail);
  }, [tab, fail]);
  const run = async (task: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    try {
      await task();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  if (!state || !settings) return <p>{s("loading")}</p>;
  const { config, preview, levels } = state;
  const currentTab = tab === "preview" && !preview ? "modes" : tab;
  const save = (patch: Partial<Config>) =>
    run(async () => {
      const next = { ...config, ...patch };
      await studio("save", next);
      set({ ...state, config: next });
    });
  const listen = (text: string) => (
    <button disabled={busy} onClick={() => run(() => studio("speak", text))}>
      <Volume2 size={15} />
      {s("listen")}
    </button>
  );
  const removeFlow = (index: number) =>
    save({ workflows: config.workflows.filter((_, i) => i !== index) });
  const model = models.find((m) => m.id === currentModel);
  const words = symbols
    .split(/[,\n]/)
    .map((w) => w.trim())
    .filter(Boolean);
  const diagnosis =
    levels[0] === 0
      ? "noAudio"
      : levels[2] > 0.001
        ? "clipping"
        : levels[0] < 0.08
          ? "quiet"
          : levels[1] > 0.035
            ? "noise"
            : "healthy";
  return (
    <section
      aria-busy={busy}
      className="studio w-full max-w-3xl flex flex-col gap-4"
    >
      <header className="flex justify-between items-center gap-3">
        <h1 className="text-2xl font-semibold">{s("title")}</h1>
        <button
          disabled={busy}
          aria-pressed={state.private}
          onClick={() =>
            run(async () => {
              await studio("private", !state.private);
              await reload();
            })
          }
        >
          {state.private ? (
            <Lock className="copy-check" size={15} />
          ) : (
            <LockOpen size={15} />
          )}
          {s(state.private ? "privateOn" : "private")}
        </button>
      </header>
      {state.private && <p className="text-logo-primary">{s("privacy")}</p>}
      <nav className="studio-tabs relative isolate flex gap-1 flex-wrap">
        <SelectionMarker active={currentTab} />
        {(preview ? ["preview", ...tabs] : tabs).map((id) => (
          <button
            key={id}
            aria-pressed={currentTab === id}
            onClick={() => select(id)}
          >
            {s(id)}
          </button>
        ))}
      </nav>
      {busy && (
        <span
          className="studio-loading"
          role="progressbar"
          aria-label={s("loading")}
        />
      )}
      {tab === "preview" && preview && (
        <article>
          <h2>{s(preview.kind)}</h2>
          {preview.original && (
            <p className="whitespace-pre-wrap max-h-44 overflow-auto">
              {preview.original}
            </p>
          )}
          <textarea
            rows={7}
            value={output}
            readOnly={preview.kind === "workflow"}
            onChange={(e) => setOutput(e.target.value)}
          />
          {preview.kind === "workflow" && <p>{s("trust")}</p>}
          <footer>
            {preview.kind !== "answer" && (
              <button
                className="primary"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await studio("apply", { id: preview.id, text: output });
                    await reload();
                    select("modes");
                  })
                }
              >
                {s(preview.kind === "workflow" ? "run" : "apply")}
              </button>
            )}
            {preview.kind === "replace" &&
              !state.private &&
              output.trim() &&
              preview.original.length < 100 &&
              output.length < 100 && (
                <button
                  onClick={() => {
                    setCue(preview.original);
                    setCorrect(output);
                    select("tools");
                  }}
                >
                  {s("learn")}
                </button>
              )}
            <CopyButton text={output} />
            {listen(output)}
            <button
              onClick={() =>
                run(async () => {
                  await studio("dismiss", { id: preview.id });
                  await reload();
                  select("modes");
                })
              }
            >
              {s("dismiss")}
            </button>
          </footer>
        </article>
      )}
      {currentTab === "modes" && (
        <>
          <article>
            <h2>{s("style")}</h2>
            <div className="mode-picker grid gap-2">
              {Object.entries(modes).map(([mode, Icon]) => (
                <button
                  key={mode}
                  disabled={state.private && ["note", "meeting"].includes(mode)}
                  aria-pressed={config.mode === mode}
                  onClick={() => {
                    if (mode !== config.mode) void save({ mode });
                  }}
                >
                  <Icon size={18} aria-hidden="true" strokeWidth={1.8} />
                  <span>{s(mode)}</span>
                  {config.mode === mode && (
                    <Check
                      className="copy-check"
                      size={14}
                      aria-hidden="true"
                      strokeWidth={3}
                    />
                  )}
                </button>
              ))}
            </div>
            <p
              key={config.mode}
              aria-live="polite"
              className="mode-description"
            >
              {s(config.mode + "Help")}
            </p>
            <p>{s("local")}</p>
          </article>
          <article>
            <h2>{s("speech")}</h2>
            <select
              aria-label={s("speech")}
              value={currentModel}
              onChange={(e) => run(() => selectModel(e.target.value))}
            >
              {models
                .filter((m) => m.is_downloaded)
                .map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name}
                  </option>
                ))}
            </select>
            {model && (
              <LanguageSelector
                modelId={currentModel}
                supportedLanguages={model.supported_languages}
              />
            )}
          </article>
          <article>
            <h2>{s("keys")}</h2>
            {["rewrite", "repaste"].map(
              (id) =>
                settings.bindings?.[id] && (
                  <ShortcutInput key={id} shortcutId={id} />
                ),
            )}
            <p>{s("commands")}</p>
          </article>
        </>
      )}
      {tab === "tools" && (
        <>
          <article>
            <h2>{s("learn")}</h2>
            <p>{s("learnHint")}</p>
            <div className="flex gap-2">
              <input
                placeholder={s("heard")}
                value={cue}
                onChange={(e) => setCue(e.target.value)}
              />
              <input
                placeholder={s("correct")}
                value={correct}
                onChange={(e) => setCorrect(e.target.value)}
              />
            </div>
            <footer>
              <button
                disabled={busy || !cue.trim() || !correct.trim()}
                onClick={() =>
                  run(async () => {
                    const existing = settings.snippets ?? [];
                    if (
                      existing.some(
                        (item) =>
                          item.trigger.toLowerCase() ===
                          cue.trim().toLowerCase(),
                      )
                    )
                      throw Error(s("duplicate"));
                    await updateSetting("snippets", [
                      ...existing,
                      {
                        id: crypto.randomUUID(),
                        trigger: cue.trim(),
                        expansion: correct.trim(),
                      },
                    ]);
                    setCue("");
                    setCorrect("");
                  })
                }
              >
                {s("remember")}
              </button>
            </footer>
            <p>
              {t("studio.template", {
                fields: "{{date}}, {{time}}, {{clipboard}}, {{spoken}}",
              })}
            </p>
          </article>
          <article>
            <h2>{s("project")}</h2>
            <p>{s("scanHint")}</p>
            <footer>
              <button
                onClick={() =>
                  run(async () => {
                    const folder = await open({
                      directory: true,
                      multiple: false,
                    });
                    if (folder)
                      setSymbols(
                        (await studio<string[]>("symbols", folder)).join(", "),
                      );
                  })
                }
              >
                {s("scan")}
              </button>
            </footer>
            <textarea
              placeholder={s("review")}
              rows={4}
              value={symbols}
              onChange={(e) => setSymbols(e.target.value)}
            />
            <footer>
              <button
                disabled={!words.length || busy}
                onClick={() =>
                  run(async () => {
                    await updateSetting("custom_words", [
                      ...new Set([...(settings.custom_words ?? []), ...words]),
                    ]);
                    setSymbols("");
                  })
                }
              >
                {s("add")} ({words.length})
              </button>
            </footer>
          </article>
          <article>
            <h2>{s("vision")}</h2>
            <p>{s("visionHint")}</p>
            <input value={vision} onChange={(e) => setVision(e.target.value)} />
            <footer>
              <button
                disabled={busy || !vision.trim() || vision === config.vision}
                onClick={() => save({ vision: vision.trim() })}
              >
                {s("save")}
              </button>
              <button
                disabled={
                  state.private ||
                  busy ||
                  vision !== config.vision ||
                  installed === vision
                }
                onClick={() =>
                  run(async () => {
                    await studio("installVision");
                    setInstalled(config.vision);
                  })
                }
              >
                {s(installed === vision ? "installed" : "installVision")}
              </button>
            </footer>
          </article>
        </>
      )}
      {tab === "notes" && (
        <>
          <article>
            <h2>{s("search")}</h2>
            <p>{s("searchHint")}</p>
            <form
              className="flex gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                void run(async () =>
                  setResults(await studio<string[]>("search", query)),
                );
              }}
            >
              <input
                value={query}
                placeholder={s("topic")}
                onChange={(e) => setQuery(e.target.value)}
              />
              <button disabled={!query.trim() || busy}>{s("find")}</button>
            </form>
            {results.map((item, i) => (
              <details key={i}>
                <summary>{item.slice(0, 90)}</summary>
                <p>{item}</p>
                <CopyButton text={item} />
              </details>
            ))}
          </article>
          {!notes.length && <p>{s("empty")}</p>}
          {notes.map((n) => (
            <article key={n.id}>
              <h2>
                {s(n.kind)} · {new Date(n.id / 1000).toLocaleString()}
              </h2>
              <p className="whitespace-pre-wrap">
                {n.summary || s("noSummary")}
              </p>
              <details>
                <summary>{s("original")}</summary>
                <p className="whitespace-pre-wrap">{n.text}</p>
                <CopyButton text={n.text} />
              </details>
              <footer>
                <CopyButton text={n.summary || n.text} />
                {listen(n.summary || n.text)}
                <button
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      if (window.confirm(s("confirm"))) {
                        await studio("delete", { id: n.id });
                        setNotes(notes.filter((a) => a.id !== n.id));
                      }
                    })
                  }
                >
                  <Trash2 size={14} />
                  {s("delete")}
                </button>
              </footer>
            </article>
          ))}
        </>
      )}
      {tab === "workflows" && (
        <>
          <article>
            <h2>{s("flow")}</h2>
            <p>{s("flowHint")}</p>
            <input
              value={name}
              placeholder={s("phrase")}
              onChange={(e) => setName(e.target.value)}
            />
            <textarea
              rows={6}
              value={steps}
              placeholder={s("example")}
              onChange={(e) => setSteps(e.target.value)}
            />
            <footer>
              <button
                className="primary"
                disabled={busy || !name.trim() || !steps.trim()}
                onClick={async () => {
                  await save({
                    workflows: [
                      ...config.workflows.filter(
                        (w) =>
                          w.name.toLowerCase() !== name.trim().toLowerCase(),
                      ),
                      { name: name.trim(), steps: steps.trim() },
                    ],
                  });
                  setName("");
                  setSteps("");
                }}
              >
                {s("save")}
              </button>
              <button
                onClick={() => {
                  setName(s("phrase"));
                  setSteps(s("example"));
                }}
              >
                {s("sample")}
              </button>
            </footer>
          </article>
          {config.workflows.map((w, i) => (
            <article key={w.name}>
              <h2>{w.name}</h2>
              <pre className="whitespace-pre-wrap">{w.steps}</pre>
              <footer>
                <button
                  onClick={() => {
                    setName(w.name);
                    setSteps(w.steps);
                  }}
                >
                  {s("edit")}
                </button>
                <button onClick={() => removeFlow(i)}>{s("delete")}</button>
              </footer>
            </article>
          ))}
        </>
      )}
      {tab === "device" && (
        <>
          <article>
            <h2>{s("diagnostics")}</h2>
            <p>{s(diagnosis)}</p>
            <meter className="w-full" max={1} value={levels[0]} />
            <p>
              {t("studio.signal", {
                peak: Math.round(levels[0] * 100),
                floor: Math.round(levels[1] * 100),
                clip: (levels[2] * 100).toFixed(2),
              })}
            </p>
            <footer>
              <button onClick={() => run(reload)}>
                <Mic size={14} />
                {s("refresh")}
              </button>
            </footer>
            <WakeWordToggle descriptionMode="inline" />
          </article>
          <article>
            <h2>{s("recovery")}</h2>
            <p>{s("recoveryHint")}</p>
            <footer>
              <button
                aria-pressed={config.recovery}
                disabled={busy || state.private}
                onClick={() => save({ recovery: !config.recovery })}
              >
                {s(config.recovery ? "enabled" : "disabled")}
              </button>
            </footer>
            {state.files.map((file) => (
              <div key={file}>
                <p>{file}</p>
                <footer>
                  {["recover", "discard"].map((op) => (
                    <button
                      key={op}
                      onClick={() =>
                        run(async () => {
                          if (op === "discard" && !window.confirm(s("confirm")))
                            return;
                          await studio(op, file);
                          await reload();
                        })
                      }
                    >
                      {s(op)}
                    </button>
                  ))}
                </footer>
              </div>
            ))}
          </article>
          <article>
            <h2>{s("portable")}</h2>
            <p>{s("portableHint")}</p>
            <footer>
              <button onClick={() => download(settings)}>{s("export")}</button>
              <label className="cursor-pointer">
                {s("import")}
                <input
                  type="file"
                  accept=".json"
                  hidden
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    if (file)
                      void run(async () => {
                        if (file.size > 2000000) throw Error(s("invalid"));
                        setBackup(parseBackup(await file.text()));
                      });
                  }}
                />
              </label>
            </footer>
            {backup && (
              <>
                <pre className="max-h-48 overflow-auto whitespace-pre-wrap">
                  {JSON.stringify(backup, null, 2)}
                </pre>
                <button
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      try {
                        await restore(settings, backup);
                        setBackup(undefined);
                      } finally {
                        await refreshSettings();
                      }
                    })
                  }
                >
                  {s("merge")}
                </button>
              </>
            )}
          </article>
        </>
      )}
    </section>
  );
}
