import type { WaveStyle } from "@/bindings";
import type { VoiceMotion } from "./aurora";
import type { WaveColors } from "./waveColors";
import { createWaveSurface } from "./waveSurface";

const WIDTH = 88;
const HEIGHT = 24;
const MID = HEIGHT / 2;
const TAU = Math.PI * 2;
const samples = 112;
const envelope = Float32Array.from(
  { length: samples + 1 },
  (_, i) => Math.sin((Math.PI * i) / samples) ** 2.6,
);

function echo(ctx: CanvasRenderingContext2D, voice: VoiceMotion) {
  const phase = voice.phase + voice.drift;
  const amplitude = 1.05 + 6.9 * Math.max(0, voice.bounce);
  function trace(offset: number, frequency: number, height: number) {
    ctx.beginPath();
    for (let i = 0; i <= samples; i++) {
      const x = i / samples;
      const y =
        MID +
        height * envelope[i] * Math.sin((x - 0.5) * TAU * frequency - offset);
      ctx.lineTo(3 + x * (WIDTH - 6), y);
    }
    ctx.stroke();
  }
  ctx.globalAlpha = 0.32;
  ctx.lineWidth = 1.25;
  trace(phase * 1.23 + 1.6, 4.1, amplitude * 0.6);
  ctx.globalAlpha = 1;
  ctx.lineWidth = 1.72;
  trace(phase, 5.15, amplitude);
}

function staccato(ctx: CanvasRenderingContext2D, voice: VoiceMotion) {
  const { phase, drift, bounce } = voice;
  // Two moving peaks. Their heights alternate with each syllable.
  const left = 4.6 + 0.85 * Math.sin(phase * 0.69);
  const right = 13.4 + 0.95 * Math.cos(phase * 0.56);
  const accent = 0.17 * Math.cos(phase * 1.15);
  const lift = Math.max(0, bounce) * 8.4;
  ctx.lineWidth = 1.55;
  ctx.beginPath();
  for (let i = 0; i < 19; i++) {
    const x = 4 + i * ((WIDTH - 8) / 18);
    const idle =
      0.65 +
      1.4 * Math.exp(-((i - 9) ** 2) / 6) * (0.72 + 0.28 * Math.sin(drift * 2));
    const peaks =
      (0.82 - accent) * Math.exp(-((i - left) ** 2) / 5.3) +
      (0.82 + accent) * Math.exp(-((i - right) ** 2) / 5.7);
    const height = Math.min(10.5, idle + lift * peaks);
    ctx.moveTo(x, MID - height);
    ctx.lineTo(x, MID + height);
  }
  ctx.stroke();
}

export function createFlatWave(
  canvas: HTMLCanvasElement,
  style: Exclude<WaveStyle, "aurora">,
) {
  const surface = createWaveSurface(canvas, WIDTH, HEIGHT);
  if (!surface) return;
  const { ctx, present } = surface;
  ctx.lineCap = "round";
  const draw = style === "echo" ? echo : staccato;
  let previous: WaveColors | undefined;
  let gradient: CanvasGradient;
  return (voice: VoiceMotion, colors: WaveColors) => {
    if (previous !== colors) {
      previous = colors;
      gradient = ctx.createLinearGradient(4, 0, WIDTH - 4, 0);
      gradient.addColorStop(0, colors[1]);
      gradient.addColorStop(0.5, colors[2]);
      gradient.addColorStop(1, colors[3]);
    }
    ctx.clearRect(0, 0, WIDTH, HEIGHT);
    ctx.strokeStyle = colors[0];
    draw(ctx, voice);
    // Recolor the existing strokes without changing their opacity or edges.
    if (voice.level > 0 && !colors.every((c) => c === colors[0])) {
      ctx.globalCompositeOperation = "source-atop";
      ctx.globalAlpha = Math.min(1, voice.level * 2.6);
      ctx.fillStyle = gradient;
      ctx.fillRect(0, 0, WIDTH, HEIGHT);
      ctx.globalAlpha = 1;
      ctx.globalCompositeOperation = "source-over";
    }
    present();
  };
}
