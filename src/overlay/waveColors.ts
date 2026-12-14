import { normalizeHex } from "../lib/utils/accent";

export type WaveColors = [string, string, string, string];

// Listening line followed by the three speech gradient stops.
export const DEFAULT_WAVE_COLORS: WaveColors = [
  "#ffffff",
  "#4728ff",
  "#ed3db4",
  "#ff7041",
];

export const FLAT_WAVE_COLORS: WaveColors = [
  "#ffffff",
  "#ffffff",
  "#ffffff",
  "#ffffff",
];

export function waveColors(
  raw?: readonly string[],
  fallback = DEFAULT_WAVE_COLORS,
): WaveColors {
  if (!Array.isArray(raw) || raw.length !== 4) return fallback;
  const colors = raw.map(
    (hex, i) => (typeof hex === "string" && normalizeHex(hex)) || fallback[i],
  );
  return [colors[0], colors[1], colors[2], colors[3]];
}
