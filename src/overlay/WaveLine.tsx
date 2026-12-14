import { listen } from "@tauri-apps/api/event";
import { useEffect, useLayoutEffect, useRef } from "react";
import type { WaveStyle } from "@/bindings";
import { createFlatWave } from "./flatWaves";
import { createAurora, VoiceMotion } from "./aurora";
import type { WaveColors } from "./waveColors";

interface WaveLineProps {
  ready: boolean;
  colors: WaveColors;
  style: WaveStyle;
  preview?: boolean;
}

export function WaveLine({
  ready,
  colors,
  style,
  preview = false,
}: WaveLineProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const palette = useRef(colors);
  const refresh = useRef<() => void>();
  const painter = useRef<(voice: VoiceMotion, colors: WaveColors) => void>();

  // Keep the same animation clock and microphone listener across style changes.
  useLayoutEffect(() => {
    if (!canvas.current) return;
    painter.current =
      style === "aurora"
        ? createAurora(canvas.current)
        : createFlatWave(canvas.current, style);
  }, [style]);

  useLayoutEffect(() => {
    palette.current = colors;
    refresh.current?.();
  }, [colors, style]);

  useEffect(() => {
    if (!canvas.current) return;
    const voice = new VoiceMotion();
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
    let previous = performance.now();
    let elapsed = 0;
    let visible = !preview;
    let frame = 0;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const render = () => painter.current?.(voice, palette.current);
    refresh.current = render;
    render();

    const draw = (now: number) => {
      frame = 0;
      if (disposed || document.hidden || !visible) return;
      const dt = Math.max(0, now - previous);
      previous = now;
      if (preview) {
        // Demonstrate speech and a pause without opening the microphone.
        elapsed += Math.min(dt, 64);
        const t = elapsed / 1000;
        const sample = reduced.matches
          ? 0.75
          : t % 4 < 2.9
            ? 0.48 + 0.22 * Math.sin(13 * t) + 0.13 * Math.cos(21 * t)
            : 0;
        voice.sample([sample], now);
      }
      voice.advance(now, dt, reduced.matches);
      render();
      if (!reduced.matches || (preview ? voice.level < 0.999 : voice.level > 0))
        frame = requestAnimationFrame(draw);
    };
    const resume = () => {
      if (ready && !frame && !disposed && visible && !document.hidden) {
        previous = performance.now() - 8;
        frame = requestAnimationFrame(draw);
      }
    };
    let observer: IntersectionObserver | undefined;
    if (preview) {
      observer = new IntersectionObserver(([entry]) => {
        visible = entry.isIntersecting;
        resume();
      });
      observer.observe(canvas.current);
    } else if (ready) {
      listen<number[]>("mic-level", ({ payload }) => {
        if (disposed) return;
        voice.sample(payload, performance.now());
        resume();
      })
        .then((off) => {
          if (disposed) off();
          else unlisten = off;
        })
        .catch((error) =>
          console.error("WaveLine: mic-level listen failed", error),
        );
    }
    document.addEventListener("visibilitychange", resume);
    reduced.addEventListener("change", resume);
    resume();
    return () => {
      disposed = true;
      refresh.current = undefined;
      observer?.disconnect();
      unlisten?.();
      cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", resume);
      reduced.removeEventListener("change", resume);
    };
  }, [ready, preview]);

  return (
    <canvas
      ref={canvas}
      data-wave-style={style}
      className={
        preview
          ? style === "aurora"
            ? "block w-[93%] h-auto aspect-[190/42]"
            : "block w-[88px] max-w-full h-[24px]"
          : ready
            ? "swline ready"
            : "swline arming"
      }
      aria-hidden="true"
    />
  );
}
