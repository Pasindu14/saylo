/**
 * Saylo accent color: one user-picked color drives buttons, highlights, the
 * sidebar and the recording pill. Applied as CSS variables on <html>, which
 * override the defaults in styles/theme.css.
 *
 * Readability is automatic:
 * - text on an accent fill becomes dark ink for light accents (white, yellow)
 *   and white for dark ones;
 * - on the light theme, an accent too pale to see on a near-white background
 *   (white, very light yellow) is drawn as ink instead.
 */

export const DEFAULT_ACCENT = "#ff4d00";

export interface AccentPreset {
  id: string;
  hex: string;
}

export const ACCENT_PRESETS: AccentPreset[] = [
  { id: "orange", hex: "#ff4d00" },
  { id: "white", hex: "#ffffff" },
  { id: "green", hex: "#22c55e" },
  { id: "blue", hex: "#3b82f6" },
  { id: "purple", hex: "#8b5cf6" },
  { id: "pink", hex: "#ec4899" },
  { id: "yellow", hex: "#facc15" },
  { id: "red", hex: "#ef4444" },
];

const STORAGE_KEY = "saylo-accent";
const INK = "#141414";
const HEX = /^#([0-9a-f]{6})$/i;

/** `#rgb` / `#rrggbb` -> lowercase `#rrggbb`, or null. */
export const normalizeHex = (raw: string | null | undefined): string | null => {
  if (!raw) return null;
  let v = raw.trim().toLowerCase();
  if (/^#[0-9a-f]{3}$/.test(v)) {
    v = `#${v[1]}${v[1]}${v[2]}${v[2]}${v[3]}${v[3]}`;
  }
  return HEX.test(v) ? v : null;
};

/** WCAG relative luminance, 0 (black) to 1 (white). */
export const luminance = (hex: string): number => {
  const n = parseInt(hex.slice(1), 16);
  const channel = (c: number) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  const r = channel((n >> 16) & 255);
  const g = channel((n >> 8) & 255);
  const b = channel(n & 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};

/** Ink or white, whichever reads better on `hex`. */
export const readableOn = (hex: string): string =>
  luminance(hex) > 0.4 ? INK : "#ffffff";

export interface AccentVars {
  light: string;
  dark: string;
  onLight: string;
  onDark: string;
}

export const accentVars = (hex: string): AccentVars => {
  const accent = normalizeHex(hex) ?? DEFAULT_ACCENT;
  // Near-white accents vanish on the light theme's #fbfbfb: draw them as ink.
  const light = luminance(accent) > 0.8 ? INK : accent;
  return {
    light,
    dark: accent,
    onLight: readableOn(light),
    onDark: readableOn(accent),
  };
};

export const applyAccent = (
  hex: string | null | undefined,
  root: HTMLElement = document.documentElement,
): void => {
  const accent = normalizeHex(hex) ?? DEFAULT_ACCENT;
  const v = accentVars(accent);
  root.style.setProperty("--light-color-logo-primary", v.light);
  root.style.setProperty("--dark-color-logo-primary", v.dark);
  root.style.setProperty("--light-color-on-accent", v.onLight);
  root.style.setProperty("--dark-color-on-accent", v.onDark);
  try {
    localStorage.setItem(STORAGE_KEY, accent);
  } catch {
    // Storage can be unavailable; the setting still applies for this session.
  }
};

/** Last applied accent, so a window can color itself before settings load. */
export const getStoredAccent = (): string => {
  try {
    return normalizeHex(localStorage.getItem(STORAGE_KEY)) ?? DEFAULT_ACCENT;
  } catch {
    return DEFAULT_ACCENT;
  }
};
