# Saylo

**Hold Caps Lock, talk, and it types into any app.** Voice dictation for Windows that runs on your own PC. No cloud, no subscription.

Saylo is built on [Handy](https://github.com/cjpais/Handy) by CJ Pais, an open-source speech-to-text app. Saylo adds a Windows-first workflow on top of it: Caps Lock dictation, local AI cleanup, snippets and voice commands.

From [Bitlabs](https://bitlabs.it.com), Sri Lanka.

## What it does

- **Caps Lock to talk.** Hold Caps Lock, speak, let go, and the text is pasted where your cursor is. Double-tap for hands-free. Shift + Caps Lock still toggles real caps.
- **Runs locally.** Speech recognition runs on your machine (Whisper and the other models Handy supports).
- **AI cleanup, also local.** After you stop talking, a small model running in [Ollama](https://ollama.com) (`qwen2.5:3b` by default) fixes capitals and punctuation and removes the ums. Nothing leaves your PC. You can point it at another provider in settings.
- **Snippets.** Say a short cue like "my email" and get the full text pasted.
- **"Send it."** End a dictation with "send it" or "press enter" and Saylo pastes, then hits Enter for you.
- **Voice commands (Ctrl + Caps Lock).** "Open YouTube", "search for…", volume and media keys. A local model picks the action, and Saylo's own code runs it.
- **Accent colours** and a compact recording pill with a live wave line.

### Experimental

- **Claude agent.** Multi-step voice tasks can be handed to [Claude Code](https://claude.com/claude-code) working in Chrome. It only uses the browser and stops before any send, post, buy or delete. Needs Claude Code and Claude in Chrome installed.
- **Wake word ("Hey Saylo").** Needs a separate openWakeWord listener that isn't in this repo yet. Set its folder in settings or with `SAYLO_WAKEWORD_DIR`.

## Install

Download the installer from [Releases](https://github.com/Pasindu14/saylo/releases).

The installer isn't code-signed yet, so Windows SmartScreen will show "Windows protected your PC". Click **More info → Run anyway**. If you'd rather not, build it yourself (below).

For AI cleanup, install [Ollama](https://ollama.com) and run:

```
ollama pull qwen2.5:3b
```

Saylo is developed and tested on Windows. Handy runs on macOS and Linux, so builds there may work, but they aren't tested.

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
