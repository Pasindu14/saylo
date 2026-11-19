import React from "react";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { useSettings } from "../../hooks/useSettings";
import {
  ACCENT_PRESETS,
  DEFAULT_ACCENT,
  normalizeHex,
  readableOn,
} from "../../lib/utils/accent";

/**
 * Saylo accent color: preset swatches plus a custom picker. Changes apply
 * instantly (main window via the settings store, the pill via the
 * `accent-changed` event).
 */
export const AccentColorPicker: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting } = useSettings();
  const current = normalizeHex(getSetting("accent_color")) ?? DEFAULT_ACCENT;
  const isPreset = ACCENT_PRESETS.some((p) => p.hex === current);

  const pick = (hex: string) => {
    const v = normalizeHex(hex);
    if (v && v !== current) updateSetting("accent_color", v);
  };

  return (
    <div className="flex flex-col gap-3 px-4 py-3.5">
      <div>
        <p className="text-sm font-medium text-text">
          {t("settings.appearance.accent.label")}
        </p>
        <p className="mt-0.5 text-xs text-ink-3">
          {t("settings.appearance.accent.description")}
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-2.5">
        {ACCENT_PRESETS.map((p) => {
          const selected = p.hex === current;
          return (
            <button
              key={p.id}
              type="button"
              onClick={() => pick(p.hex)}
              aria-label={t(`settings.appearance.accent.presets.${p.id}`)}
              aria-pressed={selected}
              title={t(`settings.appearance.accent.presets.${p.id}`)}
              className={`grid size-8 place-items-center rounded-full border transition-transform hover:scale-110 cursor-pointer ${
                selected
                  ? "border-text ring-2 ring-text/25 ring-offset-2 ring-offset-background"
                  : "border-line-strong"
              }`}
              style={{ backgroundColor: p.hex }}
            >
              {selected && (
                <Check
                  width={15}
                  height={15}
                  strokeWidth={3}
                  style={{ color: readableOn(p.hex) }}
                />
              )}
            </button>
          );
        })}
        <label
          title={t("settings.appearance.accent.custom")}
          className={`relative grid size-8 cursor-pointer place-items-center overflow-hidden rounded-full border transition-transform hover:scale-110 ${
            !isPreset
              ? "border-text ring-2 ring-text/25 ring-offset-2 ring-offset-background"
              : "border-line-strong"
          }`}
          style={{
            background: !isPreset
              ? current
              : "conic-gradient(#ef4444, #facc15, #22c55e, #3b82f6, #8b5cf6, #ec4899, #ef4444)",
          }}
        >
          <input
            type="color"
            value={current}
            onChange={(e) => pick(e.target.value)}
            aria-label={t("settings.appearance.accent.custom")}
            className="absolute inset-0 cursor-pointer opacity-0"
          />
          {!isPreset && (
            <Check
              width={15}
              height={15}
              strokeWidth={3}
              style={{ color: readableOn(current) }}
            />
          )}
        </label>
        <span className="ms-1 font-mono text-xs uppercase text-ink-3">
          {current}
        </span>
      </div>
    </div>
  );
};
