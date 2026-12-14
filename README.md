# Saylo

![Saylo: hold Caps Lock, talk, it types](docs/images/banner.png)

**Hold Caps Lock, talk, and it types into any app.** Voice dictation for Windows that runs on your own PC. No cloud, no subscription.

Saylo is built on [Handy](https://github.com/cjpais/Handy) by CJ Pais, an open-source speech-to-text app. Saylo adds a Windows-first workflow on top of it: Caps Lock dictation, local AI cleanup, snippets and voice commands.

From [Bitlabs](https://bitlabs.it.com), Sri Lanka.

## Features

| | Feature | How |
|---|---|---|
| 🎙️ | **Caps Lock dictation** | Hold Caps Lock, speak, let go. The text is pasted where your cursor is. Double-tap for hands-free. Shift + Caps Lock still toggles real caps. |
| 🔒 | **Runs locally** | Speech recognition runs on your machine (Whisper and the other models Handy supports). No account, no cloud, no subscription. |
| ✨ | **Local AI cleanup** | After you stop talking, a small model in [Ollama](https://ollama.com) (`qwen2.5:3b` by default) fixes capitals and punctuation and removes the ums. You can switch providers in settings. |
| 📋 | **Snippets** | Say a short cue like "my email" and get the full text pasted. |
| ↩️ | **"Send it"** | End with "send it" or "press enter" and Saylo pastes, then hits Enter. Good for chat apps. |
| 🗣️ | **Voice commands** | Ctrl + Caps Lock: "open YouTube", "search for…", volume, media keys. A local model picks the action and Saylo's own code runs it. |
| 🎨 | **Accent colours** | Pick an accent colour and customise the recording wave. |

### Recording styles

Open **General → Appearance → Wave style** to preview and select a recording pill. **Echo** draws a wave with a faint trailing line. **Staccato** uses 19 bouncing bars. Both are 112 × 30 pixels and share a colour palette. **Aurora** keeps its own colours. Previews use simulated speech, so you can try them without opening the microphone.

[![Echo, Staccato and Aurora in the wave style picker](docs/saylo/wave-styles.png)](docs/saylo/wave-styles.mp4)

### Studio

Open **Studio** for selection rewriting, voice editing, developer and Sinhala-English modes, notes, meeting summaries, private dictation, semantic search and workflows. See the [Studio guide](docs/saylo/studio.md) for shortcuts, optional models and data controls.

### Experimental

- **Claude agent.** Multi-step voice tasks can be handed to [Claude Code](https://claude.com/claude-code) working in Chrome. It only uses the browser and stops before any send, post, buy or delete. Needs Claude Code and Claude in Chrome installed.
- **Wake word ("Hey Saylo").** Uses Windows English (US) desktop speech recognition by default. A custom openWakeWord listener can be configured with `SAYLO_WAKEWORD_DIR`.

## Install

Download the installer from [Releases](https://github.com/Pasindu14/saylo/releases).

The installer isn't code-signed yet, so Windows SmartScreen will show "Windows protected your PC". Click **More info → Run anyway**. If you'd rather not, build it yourself (below).

For AI cleanup, install [Ollama](https://ollama.com) and run:

```
ollama pull qwen2.5:3b
```

Saylo is developed and tested on Windows. Handy runs on macOS and Linux, so builds there may work, but they aren't tested.

## Install with Claude Code (one prompt)

Have [Claude Code](https://claude.com/claude-code) on Windows? Paste this prompt and it sets everything up:

```
Install and run Saylo (https://github.com/Pasindu14/saylo) on this Windows PC.

1. Download the latest Saylo_*_x64-setup.exe from https://github.com/Pasindu14/saylo/releases/latest and run it. If there's no release, clone the repo, install what BUILD.md lists (Rust, Bun, Tauri prerequisites), then run `bun install` and `bun run tauri build` and install the setup.exe it produces.
2. If Ollama isn't installed, install it with `winget install Ollama.Ollama`. Then run `ollama pull qwen2.5:3b` for the AI cleanup.
3. Start Saylo. Tell me to hold Caps Lock, say a sentence, and let go to test it.

Ask me before anything that needs admin rights. Don't change any other settings on my PC.
```

## Build from source

Saylo builds the same way as Handy: Rust, Bun and the Tauri toolchain. See [BUILD.md](BUILD.md).

```
bun install
bun run tauri build
```

## Docs

The upstream Handy README (CLI flags, debug mode, Linux notes, known issues) is in [docs/HANDY_README.md](docs/HANDY_README.md). Most of it applies to Saylo too. The internal binary is still called `handy`.

## Credits

- [Handy](https://github.com/cjpais/Handy) by CJ Pais and its contributors: the app Saylo is built on.
- [Whisper](https://github.com/openai/whisper) and the other speech models Handy supports.

## License

MIT, same as Handy. See [LICENSE](LICENSE). The original Handy copyright notice is kept.
