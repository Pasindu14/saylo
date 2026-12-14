import { Check, RotateCcw } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "@/hooks/useSettings";
import type { WaveStyle } from "@/bindings";
import { WaveLine } from "@/overlay/WaveLine";
import {
  DEFAULT_WAVE_COLORS,
  FLAT_WAVE_COLORS,
  waveColors,
  type WaveColors,
} from "@/overlay/waveColors";
import rim from "@/overlay/glass-rim.svg";

const styles: WaveStyle[] = ["echo", "staccato", "aurora"];
const palettes: { name: string; colors: WaveColors }[] = [
  { name: "aurora", colors: DEFAULT_WAVE_COLORS },
  { name: "ocean", colors: ["#c4f7ff", "#305aff", "#17caff", "#32edbe"] },
  { name: "sunset", colors: ["#ffe1bf", "#e61d72", "#ff5724", "#ffba29"] },
  { name: "orchid", colors: ["#f1dcff", "#693aff", "#bf45ff", "#ff58bb"] },
  { name: "lime", colors: ["#e3ffbd", "#00b995", "#69e63d", "#d5f526"] },
  { name: "silver", colors: ["#ffffff", "#71819a", "#f2f6ff", "#889ab3"] },
];
const stops = ["listening", "left", "middle", "right"];

export function WaveColorPicker() {
  const { t } = useTranslation();
  const { getSetting, updateSetting } = useSettings();
  const style = getSetting("wave_style") ?? "aurora";
  const raw = getSetting("wave_colors");
  const flatRaw = getSetting("flat_wave_colors");
  const auroraColors = useMemo(() => waveColors(raw), [raw]);
  const flatColors = useMemo(
    () => waveColors(flatRaw, FLAT_WAVE_COLORS),
    [flatRaw],
  );
  const flat = style !== "aurora";
  const colors = flat ? flatColors : auroraColors;
  const defaults = flat ? FLAT_WAVE_COLORS : DEFAULT_WAVE_COLORS;
  const selected = (preset: WaveColors) =>
    preset.every((hex, i) => hex === colors[i]);
  const choose = (next: WaveColors) => {
    if (!selected(next))
      void updateSetting(flat ? "flat_wave_colors" : "wave_colors", next);
  };
  const label = t("settings.appearance.wave.label");

  return (
    <>
      <fieldset className="min-w-0 px-4 py-4">
        <legend className="float-start w-full mb-3 text-sm font-medium text-text">
          {t("settings.appearance.wave.style")}
        </legend>
        <div className="clear-both grid grid-cols-[repeat(auto-fit,minmax(136px,1fr))] gap-2.5">
          {styles.map((option) => {
            const active = option === style;
            const glass = option === "aurora";
            return (
              <label
                key={option}
                className={`relative flex min-w-0 flex-col gap-3 rounded-xl border px-2.5 py-3 cursor-pointer transition-colors focus-within:ring-2 focus-within:ring-text/40 ${active ? "border-text/60 bg-wash" : "border-line hover:border-line-strong"}`}
              >
                <input
                  type="radio"
                  name="wave-style"
                  value={option}
                  checked={active}
                  onChange={() => void updateSetting("wave_style", option)}
                  className="sr-only"
                />
                <span
                  className="flex h-[46px] items-center justify-center"
                  aria-hidden="true"
                >
                  <span
                    className={
                      glass
                        ? "grid w-[174px] max-w-full aspect-[204/46] place-items-center rounded-full border border-transparent"
                        : "grid w-[112px] h-[30px] place-items-center rounded-full bg-[#0a0a0a]"
                    }
                    style={
                      glass
                        ? {
                            background: `url("${rim}") center / 100% 100% no-repeat padding-box, #040405 border-box`,
                          }
                        : undefined
                    }
                  >
                    <WaveLine
                      colors={glass ? auroraColors : flatColors}
                      style={option}
                      ready
                      preview
                    />
                  </span>
                </span>
                <span className="flex items-center justify-between gap-1.5 px-1 text-[13px] font-medium text-text">
                  {t(`settings.appearance.wave.${option}`)}
                  <span
                    aria-hidden
                    className={`grid size-4 shrink-0 place-items-center rounded-full ${active ? "bg-text text-background" : "border border-line-strong"}`}
                  >
                    {active && <Check size={11} strokeWidth={3} />}
                  </span>
                </span>
              </label>
            );
          })}
        </div>
      </fieldset>
      <section aria-label={label} className="space-y-3.5 px-4 py-4">
        <div className="flex items-start justify-between gap-3">
          <div>
            <h3 className="text-sm font-medium text-text">{label}</h3>
            <p className="mt-0.5 text-xs text-ink-3">
              {t("settings.appearance.wave.description")}
            </p>
          </div>
          <button
            type="button"
            className="flex shrink-0 items-center gap-1.5 rounded-lg px-2 py-1 text-xs text-ink-2 transition-colors enabled:cursor-pointer enabled:hover:bg-wash enabled:hover:text-text disabled:opacity-40"
            disabled={selected(defaults)}
            onClick={() => choose(defaults)}
          >
            <RotateCcw size={13} aria-hidden />
            {t("settings.appearance.wave.reset")}
          </button>
        </div>
        <div className="flex flex-wrap gap-2.5" dir="ltr">
          {palettes.map(({ name, colors: preset }) => {
            const active = selected(preset);
            const title = t(`settings.appearance.wave.${name}`);
            return (
              <button
                type="button"
                key={name}
                aria-label={title}
                aria-pressed={active}
                title={title}
                onClick={() => choose(preset)}
                className={`grid size-8 cursor-pointer place-items-center rounded-full border border-black/10 transition-transform motion-safe:hover:scale-110 motion-safe:active:scale-95 ${active ? "ring-2 ring-text/45 ring-offset-2 ring-offset-background" : ""}`}
                style={{
                  backgroundImage: `linear-gradient(125deg,${preset.slice(1).join(",")})`,
                }}
              >
                {active && (
                  <Check
                    size={16}
                    strokeWidth={3}
                    className="text-white drop-shadow-sm"
                    aria-hidden
                  />
                )}
              </button>
            );
          })}
        </div>
        <div
          className="grid grid-cols-[repeat(auto-fit,minmax(112px,1fr))] gap-2"
          dir="ltr"
        >
          {stops.map((stop, index) => (
            <label
              key={stop}
              className="relative flex cursor-pointer items-center gap-2 rounded-xl border border-line px-2.5 py-2 transition-colors hover:border-line-strong focus-within:ring-2 focus-within:ring-text/45"
            >
              <span
                className="size-6 shrink-0 rounded-full border border-black/15"
                style={{ backgroundColor: colors[index] }}
              />
              <span className="min-w-0">
                <span
                  dir="auto"
                  className="block text-xs font-medium text-text"
                >
                  {t(`settings.appearance.wave.${stop}`)}
                </span>
                <span className="block font-mono text-[11px] uppercase text-ink-3">
                  {colors[index]}
                </span>
              </span>
              <input
                type="color"
                value={colors[index]}
                aria-label={t(`settings.appearance.wave.${stop}`)}
                className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
                onChange={(event) => {
                  const next: WaveColors = [...colors];
                  next[index] = event.currentTarget.value;
                  choose(next);
                }}
              />
            </label>
          ))}
        </div>
      </section>
    </>
  );
}
