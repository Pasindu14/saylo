import React, { useEffect, useRef } from "react";

// Saylo "wave line" waveform: one smooth line that swells with your voice, plus
// a faint ghost line out of phase for depth. Drawn straight to the SVG paths on
// each animation frame, so a 60fps wave never re-renders React.

const W = 108;
const H = 30;
const MID = H / 2;
const STEP = 2; // px between path points; small enough to read as a curve
const MAX_AMP = MID - 1.5; // keep the 2.2px stroke inside the box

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
  levels: number[];
  /** Mic samples are flowing. Before that the line lies flat and dim. */
  ready: boolean;
}

export const WaveLine: React.FC<WaveLineProps> = ({ levels, ready }) => {
  const mainRef = useRef<SVGPathElement>(null);
  const ghostRef = useRef<SVGPathElement>(null);
  const targetRef = useRef(0);
  const readyRef = useRef(ready);

  targetRef.current = ready ? loudness(levels) : 0;
  readyRef.current = ready;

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
      const target = targetRef.current;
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
