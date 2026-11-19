import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowRight, Plus, Trash2 } from "lucide-react";
import type { Snippet } from "@/bindings";
import { useSettings } from "../../../hooks/useSettings";

const SAVE_DELAY_MS = 500;

const newSnippet = (): Snippet => ({
  id: crypto.randomUUID(),
  trigger: "",
  expansion: "",
});

/** Snippets that differ from what's saved, ignoring rows with no cue yet. */
const savable = (list: Snippet[]) =>
  list.filter((s) => s.trigger.trim().length > 0);

/**
 * Saylo snippets: say a short cue, get longer text typed. Edits save on their
 * own shortly after you stop typing; rows without a cue stay as local drafts.
 */
export const SnippetsSettings: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting } = useSettings();
  const saved = getSetting("snippets") ?? [];
  const [draft, setDraft] = useState<Snippet[]>(saved);
  const saveTimer = useRef<ReturnType<typeof setTimeout>>();
  const lastFocusId = useRef<string | null>(null);

  // Pick up the saved list on first load (settings arrive async).
  const loadedOnce = useRef(false);
  useEffect(() => {
    if (!loadedOnce.current && saved.length > 0) {
      loadedOnce.current = true;
      setDraft(saved);
    }
  }, [saved]);

  useEffect(() => () => clearTimeout(saveTimer.current), []);

  const commit = (list: Snippet[]) => {
    clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(
      () => updateSetting("snippets", savable(list)),
      SAVE_DELAY_MS,
    );
  };

  const change = (id: string, patch: Partial<Snippet>) => {
    setDraft((prev) => {
      const next = prev.map((s) => (s.id === id ? { ...s, ...patch } : s));
      commit(next);
      return next;
    });
  };

  const add = () => {
    const s = newSnippet();
    lastFocusId.current = s.id;
    setDraft((prev) => [s, ...prev]);
  };

  const remove = (id: string) => {
    setDraft((prev) => {
      const next = prev.filter((s) => s.id !== id);
      commit(next);
      return next;
    });
  };

  return (
    <div className="w-full max-w-3xl mx-auto space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-4 px-1">
        <div className="max-w-[520px]">
          <h1 className="text-[26px] font-medium leading-tight tracking-[-0.01em] text-text">
            {t("snippets.title")}
          </h1>
          <p className="mt-1.5 text-[15px] leading-[1.5] text-ink-2">
            {t("snippets.description")}
          </p>
        </div>
        <button
          type="button"
          onClick={add}
          className="inline-flex items-center gap-1.5 rounded-full bg-logo-primary px-4 py-2 text-[14px] font-medium text-on-accent transition-transform hover:scale-[1.03] active:scale-[0.98] cursor-pointer"
        >
          <Plus width={16} height={16} strokeWidth={2.25} />
          {t("snippets.add")}
        </button>
      </div>

      {draft.length === 0 ? (
        <div className="rounded-[18px] border border-dashed border-line-strong px-6 py-12 text-center">
          <p className="text-[16px] text-text">{t("snippets.empty.title")}</p>
          <p className="mx-auto mt-1 max-w-[420px] text-[14px] leading-[1.55] text-ink-3">
            {t("snippets.empty.body")}
          </p>
        </div>
      ) : (
        <ul className="space-y-3">
          {draft.map((s) => (
            <li
              key={s.id}
              className="group rounded-[18px] border border-line bg-background px-5 py-4"
            >
              <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-[minmax(0,220px)_auto_minmax(0,1fr)_auto]">
                <label className="flex flex-col gap-1.5">
                  <span className="text-[12px] font-medium uppercase tracking-[0.08em] text-ink-3">
                    {t("snippets.trigger")}
                  </span>
                  <input
                    autoFocus={lastFocusId.current === s.id}
                    value={s.trigger}
                    onChange={(e) => change(s.id, { trigger: e.target.value })}
                    placeholder={t("snippets.triggerPlaceholder")}
                    className="w-full rounded-[10px] border border-line-strong bg-wash px-3 py-2 text-[15px] text-text outline-none transition-colors focus:border-logo-primary"
                  />
                </label>
                <ArrowRight
                  aria-hidden="true"
                  width={18}
                  height={18}
                  className="mt-[34px] hidden text-ink-3 sm:block"
                />
                <label className="flex flex-col gap-1.5">
                  <span className="text-[12px] font-medium uppercase tracking-[0.08em] text-ink-3">
                    {t("snippets.expansion")}
                  </span>
                  <textarea
                    value={s.expansion}
                    onChange={(e) =>
                      change(s.id, { expansion: e.target.value })
                    }
                    placeholder={t("snippets.expansionPlaceholder")}
                    rows={Math.min(
                      6,
                      Math.max(1, s.expansion.split("\n").length),
                    )}
                    className="w-full resize-y rounded-[10px] border border-line-strong bg-wash px-3 py-2 text-[15px] leading-[1.45] text-text outline-none transition-colors focus:border-logo-primary"
                  />
                </label>
                <button
                  type="button"
                  onClick={() => remove(s.id)}
                  aria-label={t("snippets.delete")}
                  title={t("snippets.delete")}
                  className="mt-[28px] justify-self-end rounded-lg p-2 text-ink-3 transition-colors hover:bg-error/10 hover:text-error cursor-pointer"
                >
                  <Trash2 width={17} height={17} />
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
};
