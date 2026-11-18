# Saylo recording bar — design spec

Target look for Saylo's recording overlay (`src/overlay/`, `src-tauri/src/overlay.rs`).
Values were measured from Wispr Flow 1.6.1537's shipped renderer
(`.webpack/renderer/status`, window title "Flow Status Indicator") by static analysis.
Rebuild the look from these numbers; do not copy Wispr's bundled images, icons,
animations or branding.

## Window

- Transparent, frameless, no shadow, no rounded OS corners.
- Always on top, skip taskbar, not resizable/movable/minimizable/closable.
- Click-through while idle; focusable only when the bar is interactive.
- Background throttling off, so the waveform keeps animating.
- Placed on the display nearest the cursor.

## Fonts (all open licence, bundle them)

| Role                 | Family                                                                           |
| -------------------- | -------------------------------------------------------------------------------- |
| UI                   | Figtree (Light / Light Italic), fallback `-apple-system, "Segoe UI", sans-serif` |
| Serif accents        | EB Garamond (Regular / Italic)                                                   |
| Mono                 | Google Sans Code, fallback `menlo, consolas, monospace`                          |
| Display (onboarding) | Manrope ExtraLight                                                               |

## Colour tokens

Neutrals ("vast" scale, dark):

| Token    | Value                        |
| -------- | ---------------------------- |
| vast-300 | `#b3b2ad`                    |
| vast-500 | `#878683`                    |
| vast-600 | `#71716e` (tertiary text)    |
| vast-875 | `#343432`                    |
| vast-900 | `#30302f`                    |
| vast-910 | `#2a2a29`                    |
| vast-925 | `#202020`                    |
| vast-950 | `#1a1a1a` (ink / foreground) |

Light surfaces ("sand"):

| Token    | Value                                    |
| -------- | ---------------------------------------- |
| sand-50  | `#fcfcfb` (background)                   |
| sand-500 | `#f5f4f0` (tertiary background)          |
| sand-600 | `#eeebe3` (secondary background, border) |

Accents:

| Token                 | Value     |
| --------------------- | --------- |
| dawn-500              | `#f0d7ff` |
| dawn-600              | `#d2ace9` |
| pink                  | `#ffbcf2` |
| coral                 | `#ff6c4c` |
| orange (command mode) | `#ffa946` |
| purple                | `#7232a6` |
| lumen                 | `#ffffeb` |
| success               | `#10b981` |
| error                 | `#f87171` |

Shadows are ink-tinted:

```
--shadow-xs: 0 1px 2px 0 rgb(26 26 26 / .05)
--shadow-sm: 0 1px 3px 0 rgb(26 26 26 / .1), 0 1px 2px -1px rgb(26 26 26 / .1)
--shadow-md: 0 4px 6px -1px rgb(26 26 26 / .1), 0 2px 4px -2px rgb(26 26 26 / .1)
--shadow-lg: 0 10px 15px -3px rgb(26 26 26 / .1), 0 4px 6px -4px rgb(26 26 26 / .1)
--shadow-xl: 0 20px 25px -5px rgb(26 26 26 / .1), 0 8px 10px -6px rgb(26 26 26 / .1)
```

## Pill

- Background pure black, no border, `border-radius: 22.5px`,
  `overflow: hidden; isolation: isolate; contain: layout paint`.
- Rainbow rim (the "wide pill" variant): a `::before` layer 400×400px, centred,
  `conic-gradient(from 0deg, #f0d7ff, #ffbcf2, #ff6c4c, #ffa946, #7232a6, #f0d7ff)`,
  rotating 360° every 6s, linear, infinite.
- `::after` layer at `inset: 1px`, black, same radius, sits above the gradient,
  so only a 1px animated rim shows.
- Content row: flex, centred, `gap: 6px`.
- Small pill buttons: height 30px, padding `0 10px`, gap 4px.

## Waveform

- 10 bars (`barCount`). Index offsets mirror around the centre so the wave
  ripples outward: delays are `0.1s × offset`.
- Bar: width `var(--waveform-bar-width, 2px)`, min-height same, `border-radius: .5px`,
  `transform-origin: center`, `will-change: transform`.
- Height = `scaleY(--audio-scale × --bar-height-scale × k)`.
  `--audio-scale` is driven from live mic level (≈ `5 × level`);
  `--bar-height-scale` is the per-bar bulge.
- Wave keyframes, 1s ease-in-out infinite, `k` at
  0% 1 · 20% 1.2 · 40% 1.5 · 80% 1.1 · 90% 1.3 · 100% 1.

| Bar state        | Colour                    |
| ---------------- | ------------------------- |
| At rest          | `hsla(0,0%,100%,.4)`      |
| Mic active       | `#ffffff`                 |
| Command mode     | `#ffa946`                 |
| Instruct mode    | signal-500 (green accent) |
| Light scheme     | `rgba(0,0,0,.3)`          |
| Resting / hidden | `opacity: 0`              |

Side-docked variant (`data-bar-position="left|right"`): bars become 2px tall
horizontal lines and use `scaleX` instead of `scaleY`.

## Indicator states

`idle`, `listening` / `recording`, `processing` / `transcribing`, `error`.
Processing shows bouncing dots (`translateY` 0 → -4px → 0, staggered).

## Still unknown (need a live screenshot of Wispr Flow)

- Exact pill width/height per state (idle vs listening vs processing).
- Exact mapping from mic RMS to `--audio-scale` (smoothing, clamp).
- Enter/exit transition timings of the bar.
