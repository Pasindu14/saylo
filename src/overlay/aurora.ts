import { createWaveSurface } from "./waveSurface";
import { DEFAULT_WAVE_COLORS, type WaveColors } from "./waveColors";

// Coordinates in CSS pixels for a 204 × 46 recording pill. Both states
// share one centerline so the silhouette stays continuous through pauses.
const WIDTH = 190;
const HEIGHT = 42;
const MID = HEIGHT / 2;
const TAU = Math.PI * 2;
const POINTS = 128;
const envelope = Float32Array.from({ length: POINTS + 1 }, (_, i) =>
  Math.pow(Math.sin((Math.PI * i) / POINTS), 1.28),
);

const clamp = (n: number) => Math.max(0, Math.min(n, 1));
const smooth = (n: number) => n * n * (3 - 2 * n);

// The recorder sends normalized FFT bands, not PCM. Keep consonants audible
// to the animation without letting a single narrow spike dominate it.
export function voiceLevel(bands: readonly number[]) {
  let peak = 0,
    energy = 0;
  for (const band of bands) {
    const v = Number.isFinite(band) ? clamp(band) : 0;
    peak = Math.max(peak, v);
    energy += v * v;
  }
  const rms = Math.sqrt(energy / Math.max(1, bands.length));
  const signal = peak * 0.62 + rms * 0.38;
  return Math.pow(clamp((signal - 0.075) / 0.67), 0.72);
}

export class VoiceMotion {
  level = 0;
  drift = 0;
  phase = 0;
  bounce = 0;
  private velocity = 0;
  private input = 0;
  private received = -Infinity;

  sample(bands: readonly number[], now: number) {
    this.input = voiceLevel(bands);
    this.received = now;
  }

  advance(now: number, elapsed: number, reduced: boolean) {
    // A device that stops sending data should settle just like silence.
    const target = now - this.received < 140 ? this.input : 0;
    const dt = Math.min(64, Math.max(0, elapsed));
    const tau = target > this.level ? 35 : 142;
    this.level += (target - this.level) * -Math.expm1(-dt / tau);
    if (this.level < 0.001) this.level = 0;
    if (reduced) {
      this.bounce = this.level;
      this.velocity = 0;
      return;
    }

    // An underdamped spring gives syllables a small overshoot. Solve it in
    // elapsed time so a 144 Hz display and a 60 Hz display move alike.
    const seconds = dt / 1000;
    const offset = this.bounce - target;
    const decay = Math.exp(-23 * seconds);
    const cos = Math.cos(32 * seconds);
    const sin = Math.sin(32 * seconds);
    const slope = (this.velocity + 23 * offset) / 32;
    const next = decay * (offset * cos + slope * sin);
    this.velocity = decay * 32 * (slope * cos - offset * sin) - 23 * next;
    this.bounce = target + next;
    this.drift += dt * 0.0037;
    this.phase += dt * this.level * (0.008 + 0.006 * this.level);
  }
}

function palette(ctx: CanvasRenderingContext2D, stops: [number, string][]) {
  const gradient = ctx.createLinearGradient(0, 0, WIDTH, 0);
  for (const [at, color] of stops) gradient.addColorStop(at, color);
  return gradient;
}

// Allocate geometry and gradients once per mounted canvas, outside the frame loop.
export function createAurora(canvas: HTMLCanvasElement) {
  const surface = createWaveSurface(canvas, WIDTH, HEIGHT);
  if (!surface) return;
  const { ctx, scale, present } = surface;
  const lineGradient = (ink: string) =>
    palette(ctx, [
      [0, ink + "00"],
      [0.09, ink + "40"],
      [0.24, ink],
      [0.76, ink],
      [0.91, ink + "40"],
      [1, ink + "00"],
    ]);
  const core = lineGradient("#ffffff");
  let current: WaveColors | undefined;
  let listening: CanvasGradient;
  let color: CanvasGradient;
  const center = new Float32Array(POINTS + 1);
  const upper = new Float32Array(POINTS + 1);
  const lower = new Float32Array(POINTS + 1);
  const fold = new Float32Array(POINTS + 1);
  const edges = [upper, lower, fold];
  const step = WIDTH / POINTS;
  function trace(line: Float32Array) {
    ctx.beginPath();
    ctx.moveTo(0, MID);
    for (let i = 1; i <= POINTS; i++) ctx.lineTo(i * step, line[i]);
  }
  function ribbon(a: Float32Array, b: Float32Array, opacity: number) {
    trace(a);
    for (let i = POINTS; i >= 0; i--) ctx.lineTo(i * step, b[i]);
    ctx.globalAlpha = opacity;
    ctx.fill();
  }
  return (
    { level, phase, drift, bounce }: VoiceMotion,
    colors = DEFAULT_WAVE_COLORS,
  ) => {
    if (colors !== current) {
      current = colors;
      const [idle, left, middle, right] = colors;
      listening = idle === "#ffffff" ? core : lineGradient(idle);
      color = palette(ctx, [
        [0, left + "00"],
        [0.12, left],
        [0.24, left],
        [0.5, middle],
        [0.76, right],
        [0.89, right],
        [1, right + "00"],
      ]);
    }
    const blend = smooth(clamp(level / 0.59));
    const light = smooth(clamp((level - 0.03) / 0.66));
    ctx.clearRect(0, 0, WIDTH, HEIGHT);
    const breath = 3.95 + 1.08 * Math.sin(drift * 2.1);
    const height = 5.6 + 5.2 * Math.max(0, bounce);
    const upperShift = 0.87 + 0.32 * Math.sin(phase * 0.39);
    const lowerShift = -0.86 + 0.22 * Math.cos(phase * 0.51);
    const foldShift = -0.18 + 0.24 * Math.sin(phase * 0.72);
    for (let i = 0; i <= POINTS; i++) {
      const x = i / POINTS;
      const env = envelope[i];
      const idle = breath * Math.sin((x - 0.5) * TAU * 1.7 - drift);
      // Slightly tighter waves near the right tip.
      const angle =
        (x - 0.51) * TAU * 2.78 -
        phase +
        10 * Math.max(0, x - 0.57) ** 2 +
        0.12 * Math.sin(x * TAU * 1.8 + phase * 0.39);
      // Adjacent crests rise in turn, even on a sustained vowel.
      const amplitude = Math.min(
        12.3,
        height + 1.55 * level * Math.sin(phase * 1.67 - x * TAU),
      );
      const voice = -Math.sin(angle) * amplitude - 0.75;
      const y = MID + env * (idle * (1 - blend) + voice * blend);
      center[i] = y;
      if (!light) continue;
      const spread = env * blend;
      const wave = amplitude * spread;
      const midline = y + wave * Math.sin(angle);
      // Offset crests let the translucent strands cross and separate.
      upper[i] = midline - wave * (0.85 * Math.sin(angle + upperShift) + 0.23);
      lower[i] = midline - wave * (0.88 * Math.sin(angle + lowerShift) - 0.28);
      fold[i] = midline - wave * (1.28 * Math.sin(angle + foldShift) + 0.08);
    }
    if (light > 0) {
      ctx.globalCompositeOperation = "lighter";
      ctx.fillStyle = color;
      ctx.strokeStyle = color;
      trace(center);
      // Feather the glow in the tiny canvas without blur filters on the webview.
      for (let k = 14; k >= 1; k--) {
        ctx.lineWidth = k * 1.45;
        ctx.globalAlpha = light * 0.13 * Math.exp(-k * 0.21);
        ctx.stroke();
      }
      ribbon(upper, lower, 0.19 * light);
      ribbon(center, fold, 0.25 * light);
      ribbon(center, upper, 0.18 * light);
      ribbon(fold, lower, 0.13 * light);
      for (const edge of edges) {
        trace(edge);
        ctx.lineWidth = 0.21;
        ctx.globalAlpha = 0.35 * light;
        ctx.stroke();
      }
      ctx.globalCompositeOperation = "source-over";
    }
    trace(center);
    ctx.lineWidth = Math.max(0.48, 0.92 / scale) + 0.32 * light;
    ctx.strokeStyle = listening;
    ctx.globalAlpha = 0.92 + 0.08 * light;
    if (light > 0 && listening !== core) {
      ctx.stroke();
      ctx.strokeStyle = core;
      ctx.globalAlpha = light;
    }
    ctx.stroke();
    present();
  };
}
