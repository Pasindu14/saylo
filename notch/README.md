# Notch Island

A native notch-style island for Windows 11. Rust + windows-rs, no web runtime.

## Run

```
cargo run --release
```

Right-click the notch or the tray icon for Settings, Start with Windows and Quit. Left-click the tray icon to open the notch. Only one copy runs at a time.

## Settings

Right-click the notch, the dock or the tray icon and choose **Settings…** (or run `notch-island.exe --settings`) for the settings window: General (start with Windows, which also honours and resets Task Manager's Startup apps switch), Appearance, Notch, Live activities, System monitor, Dock (with the pinned apps list: reorder, remove, add an app or a built-in), Tray and About (the settings file, the log). It's drawn with the same Direct2D/Composition stack as the notch, and every change is written straight into `%APPDATA%\NotchIsland\config.toml` (comments kept) and applies at once.

The file is still the source of truth and is created on first run with every option explained. Edit it by hand and the window follows.

## What it does

- **Idle**: clock and date, in your own locale format.
- **Now playing**: album art, title and equaliser bars tinted from the art that move with the actual audio (peak meter, sampled only while playing and visible; `eq = "classic"` or `eq = "off"` in settings), for any app that reports to Windows media controls (Spotify, browsers, Apple Music, etc.).
- **Click** to open: big art, title, artist, previous / play-pause / next. Moving the mouse away closes it.
- **Hover** grows it slightly.
- **System monitor**: the open notch has a second page with CPU, RAM and GPU tiles (load, 60 s graph, CPU clock, temperatures, VRAM). Click the dots or swipe sideways to switch; click a tile for Task Manager. Opens on this page when nothing is playing. Sampling costs ~1.5 ms of CPU a second and loads no vendor libraries (PDH + D3DKMT, the same sources as Task Manager).
- **Retract**: after 4 s with nothing new it shrinks to a thin lip on the top edge, so it never covers tabs or title bars. Hover the lip to bring it back. New tracks, volume, brightness and pop-ins still show in full (`behavior.retract`, `retract_after_ms`).
- **Tuck by gesture**: drag the notch upward or scroll up over its top edge. The notch follows the gesture, then either settles into the lip or springs back when released.
- **Volume and brightness**: changes show as a slider in the notch instead of the Windows pop-up. Volume keys, scrolling over the notch and dragging the slider all work; mute turns it grey.
- **Live activities**: a short pop-in when the charger is plugged in or out, at 20% and 10% battery, and when Windows switches the sound output (e.g. AirPods connect). Click one to open the notch.
- **Downloads**: when a file lands in your Downloads folder, its name and size pop in. Click to open it, right-click to show it in Explorer. Programs and scripts (`.exe`, `.msi`, `.ps1`…) are only shown in their folder, so a stray click never runs an installer. Browser downloads are caught when the `.crdownload` / `.part` file is renamed to its final name; anything written in place is announced once it stops growing. One parked thread on a kernel wait, no polling (`activities.downloads`).
- **Activities alongside playback**: live activities slide out on the player's right when there is room, leaving the song and media controls accessible. Downloads take the full notch instead, so they can be clicked.
- **Tray page**: a third page in the open notch (third dot, or swipe). Pills along the top show the network, a volume bar (click to set, click the speaker to mute), battery, and a bell for the notification centre; the others open Quick Settings, and right-click opens their Settings page. Below, every other app's tray icon (Discord, OneDrive, Steam...) gets an icon tile: click or right-click it as you would on the taskbar. Blank icons are skipped and dark ones get a light plate. The page grows taller to fit up to 24 tiles, 8 to a row. It works by registering a hidden `Shell_TrayWnd` ahead of Explorer's, so `Shell_NotifyIcon` reaches it first, and passing every message on to Explorer, whose tray and appbar API keep working unchanged. A `TaskbarCreated` broadcast on start makes running apps add their icons again (`tray.enabled`).
- **Fullscreen apps, games, presentations and F11 browser fullscreen** hide it (shell appbar notification plus a check on every focus change).
- **Dock**: a floating, macOS-style dock at the bottom of the screen. It shows pinned apps (`dock.pinned`: an .exe name or path, a `.lnk` shortcut, a Store app ID, `@start`, `@search` and `@taskview`, or a shell place: `@thispc`, `@recyclebin`, `@controlpanel`, `@home`, any `shell:` folder or a folder path), then a divider, then everything else that's running, with a dot under open apps and the app's name above the icon you're on. Icons grow under the pointer (`magnification`). Click to launch, to switch to the app's window, to cycle through its windows, or to minimise it if it's already in front. Middle-click opens a new window. Rest on a running app to see live previews of its windows (DWM thumbnails, drawn and updated by DWM itself): click one to switch to it, middle-click to close it. Right-click lists the app's windows and offers New window, Keep in Dock / Remove from Dock, and Close. Drag to reorder: dropping a running app on the pinned side pins it, and dragging a pin up and off the dock removes it. Changes are written back to `dock.pinned`. The dot under the app in front is brighter and wider. When an app flashes for attention (a new message, a finished build), its icon bounces and its dot turns orange until you switch to it, and a hidden dock peeks out for a moment. `@downloads` adds a Downloads stack: click it for a grid of the newest files with previews (click to open, right-click to show in folder), and it bounces when a download finishes. `auto_hide = "smart"` (the default) slides the dock away only while the active window overlaps it; `"always"` hides it until the pointer rests on the bottom edge, and `"never"` keeps it up. `reserve_space = true` reserves the dock's strip the way the taskbar reserves its own (an appbar), so maximised windows stop at the dock's top edge instead of going under it. `hide_taskbar = true` hides the Windows taskbar while the dock runs: it's switched to auto-hide so the space comes back, and a watchdog process (the same exe with `--taskbar-guard`) restores it if Notch Island crashes. Window changes come from WinEvent hooks and icons load on a worker thread, so nothing polls.

## How it stays light

- All motion (springs, fades, eq bars) runs inside DWM through `Windows.UI.Composition`. The process sleeps between events.
- Content is redrawn with Direct2D only when it changes (once a minute for the clock, on track change for media), using the software renderer so no GPU driver is loaded.
- Media is event-driven on a worker thread (GSMTC); no polling.
- Measured on release build: about 17 MB private memory, ~0% CPU idle.

## Why a keyboard hook

Windows 11 draws its volume pop-up inside the shell, not in a window that can be hidden. The only clean way to replace it is to catch the volume keys first. The hook just posts a message and returns, and it switches off while a fullscreen app or game is in front so those get the normal Windows behaviour. Brightness keys are handled by laptop firmware, so the Windows brightness pop-up can still appear next to ours.

## Smooth edges

Every edge is anti-aliased geometry, never a window region:

- The body is a `CompositionRoundedRectangleGeometry` pushed up by its corner radius, so only the bottom corners show.
- The concave ears are thick stroked rings clipped to a square; the ring's inner edge is the curve. They overlap the body by 1 px so no seam shows.
- Content is clipped by a twin of the body geometry, so nothing spills during a morph.

## Layout

| File | Role |
|---|---|
| `src/app.rs` | Windows, input, state machine, timers, fullscreen detection |
| `src/island.rs` | Visual tree, springs, layer transitions, eq bars |
| `src/gfx.rs` | Direct2D / DirectWrite drawing into Composition surfaces |
| `src/media.rs` | GSMTC worker, album-art decode, accent colour |
| `src/layout.rs` | All sizes (DIPs) and hit-testing |
| `src/settings/` | The settings window: schema (`model.rs`), layout and hit-testing (`view.rs`), window and drawing (`mod.rs`) |
| `src/tray.rs` | Hosts other apps' tray icons, forwards everything to Explorer, sends clicks back |
| `src/status.rs` | Network and battery status for the tray page |
| `src/clock.rs` | Locale-aware time and date |
| `src/config.rs` | Settings file, defaults, clamping, live reload watcher |
| `src/shell.rs` | Tray icon (drawn in code), menu, start with Windows |
| `src/audio.rs` | Core Audio volume, change and device-switch events |
| `src/activity.rs` | Live activities and battery state (unit tested) |
| `src/downloads.rs` | Downloads folder watcher, finished-download detection (unit tested) |
| `src/eq.rs` | Peak levels to four lively bar heights (unit tested) |
| `src/keys.rs` | Volume-key hook, hover-only wheel hook |
| `src/dock/` | Dock: windows and input (`mod.rs`), visual tree and magnification (`visual.rs`), layout maths (`geom.rs`), pins and running apps (`model.rs`), window tracking and launching (`apps.rs`), icon loading (`icons.rs`), window previews (`preview.rs`), Downloads stack (`stack.rs`), taskbar hiding and its watchdog (`taskbar.rs`) |

Tune the feel from the settings file. Base sizes live in `src/layout.rs`.

## Debug switches

- `NOTCH_NO_MEDIA=1` forces the idle look.
- `NOTCH_GPU=1` draws with a hardware device instead of the software renderer.
- `NOTCH_DEMO=1` plays every live activity once, to preview them.
- `NOTCH_DEBUG=1` traces input and volume events to the log.
- Errors go to `%LOCALAPPDATA%\NotchIsland\notch.log`.
