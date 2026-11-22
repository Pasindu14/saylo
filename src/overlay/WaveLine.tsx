import { listen } from "@tauri-apps/api/event";
import React, { useEffect, useRef } from "react";

// Saylo "wave line" waveform: one smooth line that swells with your voice, plus
// a faint ghost line out of phase for depth. Drawn straight to the SVG paths on
// each animation frame, and fed straight from `mic-level` into a ref, so neither
// the 60fps draw nor the ~30fps mic stream ever re-renders React.

const W = 108;
const H = 30;
const MID = H / 2;
const STEP = 2; // px between path points; small enough to read as a curve
const MAX_AMP = MID - 1.5; // keep the 2.2px stroke inside the box

// Mic levels arrive as 16 FFT buckets; the wave reads a weighted sample of
// them. Speech energy sits in the low buckets, so they are picked twice.
const FFT_BUCKETS = 16;
const WAVE_BARS = 13;
const WAVE_CENTRE = (WAVE_BARS - 1) / 2;
const WAVE_BUCKETS = Array.from({ length: WAVE_BARS }, (_, i) => {
  const dist = Math.round(Math.abs(i - WAVE_CENTRE));
  return Math.min(FFT_BUCKETS - 1, dist * 2 + (i > WAVE_CENTRE ? 1 : 0));
});

// 0 at the ends, 1 in the middle: the wave pinches to a point at each tip.
const envelope = (x: number) => {
  const d = (x - W / 2) / (W / 2);
  return Math.exp(-d * d * 3.2);
};

const pathFor = (amp: number, phase: number, freq: number) => {
  let d = `M0 ${MID}`;
  for (let x = STEP; x <= W; x += STEP) {
    const y = MID + Math.sin(x * freq - phase) * amp * envelope(x);
    d += ` L${x} ${y.toFixed(2)}`;
  }
  return d;
};

/**
 * How loud you are, 0..1. Led by the loudest bucket: averaging all of them
 * let the near-silent high buckets mute normal speech into a lazy ripple.
 */
const loudness = (levels: number[]) => {
  if (levels.length === 0) return 0;
  const peak = Math.max(...levels);
  const avg = levels.reduce((a, v) => a + v, 0) / levels.length;
  return Math.min(1, Math.pow(0.65 * peak + 0.35 * avg, 0.65) * 1.4);
};

interface WaveLineProps {
  /** Mic samples are flowing. Before that the line lies flat and dim. */
  ready: boolean;
}

export const WaveLine: React.FC<WaveLineProps> = ({ ready }) => {
  const mainRef = useRef<SVGPathElement>(null);
  const ghostRef = useRef<SVGPathElement>(null);
  const smoothedRef = useRef<number[]>(Array(FFT_BUCKETS).fill(0));
  const loudnessRef = useRef(0);
  const readyRef = useRef(ready);
  readyRef.current = ready;

  // A new take starts from silence, not the tail of the last one.
  useEffect(() => {
    if (ready) return;
    smoothedRef.current.fill(0);
    loudnessRef.current = 0;
  }, [ready]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    listen<number[]>("mic-level", (event) => {
      const raw = event.payload;
      const smoothed = smoothedRef.current;
      // Light smoothing across the buckets: just enough to take the edge off
      // FFT jitter. The draw loop eases again per frame, so a heavier blend
      // here made the wave trail the voice.
      for (let i = 0; i < FFT_BUCKETS; i++) {
        smoothed[i] = smoothed[i] * 0.3 + (raw[i] || 0) * 0.7;
      }
      loudnessRef.current = loudness(WAVE_BUCKETS.map((b) => smoothed[b]));
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch((err) => console.error("WaveLine: mic-level listen failed", err));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    const reduced = window.matchMedia(
      "(prefers-reduced-motion: reduce)",
    ).matches;
    let amp = 0;
    let phase = 0;
    let last = performance.now();
    let frame = 0;

    const draw = (now: number) => {
      const dt = Math.min(64, now - last);
      last = now;
      // Ease toward the mic level: jump up on each syllable, settle softly.
      const target = readyRef.current ? loudnessRef.current : 0;
      amp += (target - amp) * (target > amp ? 0.55 : 0.14);
      // A gentle idle ripple while listening, so silence still looks alive.
      const shown = readyRef.current ? Math.max(0.12, amp) : 0;
      // Louder speech runs the wave faster, so it visibly reacts.
      if (!reduced) phase += dt * (0.006 + amp * 0.022);

      mainRef.current?.setAttribute("d", pathFor(shown * MAX_AMP, phase, 0.3));
      ghostRef.current?.setAttribute(
        "d",
        pathFor(shown * MAX_AMP * 0.6, phase * 1.3 + 1.6, 0.22),
      );
      frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  }, []);

  return (
    <svg
      className={`swline ${ready ? "ready" : "arming"}`}
      width={W}
      height={H}
      viewBox={`0 0 ${W} ${H}`}
      aria-hidden="true"
    >
      <path ref={ghostRef} className="swline-ghost" d={`M0 ${MID} H${W}`} />
      <path ref={mainRef} className="swline-main" d={`M0 ${MID} H${W}`} />
    </svg>
  );
};
