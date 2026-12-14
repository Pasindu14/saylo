# Saylo Studio on Windows

Open **Studio** in the sidebar. **Standard** keeps the usual Caps Lock workflow. Click the waveform while recording to switch the output mode for the current take or choose a speech model and language for the next take.

## Local models

Use a multilingual speech model for Sinhala and English. Choose automatic language detection and disable speech translation when you want to preserve both languages. The AI modes operate on the transcript. They cannot reliably reconstruct words the speech model missed.

Studio uses the Ollama server at `127.0.0.1:11434`. It uses the text model configured for Ollama in Saylo, defaulting to `qwen2.5:3b`. To set up a new PC, run these commands after installing Ollama.

```powershell
ollama pull qwen2.5:3b
ollama pull all-minilm
```

**Studio → Tools → Screen assistant** downloads the optional vision model. The default is `gemma3:4b`. Allow several GB for this download. For a different installed model, enter its local name and save.

## Editing and commands

| Action | How to use it |
| --- | --- |
| Rewrite | Select text and hold **Alt + Caps Lock**. Say “make this shorter”. Review the editable preview and choose **Replace selection**. Saylo checks the source window and copies the selection again to verify the original text. |
| Re-paste | **Ctrl + Alt + V** pastes the latest completed dictation from History without sending it. |
| Voice editing | Hold **Ctrl + Caps Lock**. Say “undo that”, “delete last sentence” at the end of a paragraph or “replace Monday with Friday” with text selected. Undo runs immediately. Other edits use a preview. |
| Read aloud | Select some text and say “read aloud” with the command shortcut. |
| Clipboard | Copy text and say “clipboard summarize this” or “clipboard translate to English”. |
| Screen | Say “screen explain this error”. This captures pixels within the foreground window bounds, including any overlapping content. Keep the target in front until the capture finishes. |
| AI prompt | Say “prompt write a test plan for my checkout page” or choose **AI prompt** mode to paste directly. |
| Voice notes | Say “take note order new cables” or choose **Voice note** mode. The original is saved before the AI summary runs. |
| Meetings | Say “meeting mode” and review the workflow. This uses the default recording input and attempts to enable Do not disturb through English Windows Settings. Keep Settings open so Saylo can restore the toggle. Stop with Caps Lock. Check the toggle after the meeting. |

Selection operations use standard Windows copy and paste shortcuts. Some editors copy the whole line when nothing is selected. Review the original text before replacing it. Clipboard history and rich formats are controlled in part by Windows and the target app.

**Hey Saylo** uses Windows English (US) desktop speech recognition by default. Enable it under **Studio → Device & data**. Pause after the wake phrase before speaking. The microphone stays active. A custom openWakeWord Python listener still takes precedence when configured through the wake word settings or `SAYLO_WAKEWORD_DIR`.

## Writing modes and corrections

- **Smart format** handles self-corrections, lists, addresses, phone numbers and LKR amounts. Check numbers and names before sending.
- **Developer** recognizes spoken Pascal, camel, snake and kebab case, curly braces, console logging, simple method calls and Git commit messages. Select a project in Tools to review symbols before adding them to Custom Words.
- **Singlish**, **සිංහල + English** and **English** change the written output. Mixed-language quality depends on both models.
- **Teach a correction** stores an approved phrase as a snippet. Short replacement previews can prefill this form. Manage saved corrections under Snippets.
- **Templates** can include `{{date}}`, `{{time}}`, `{{clipboard}}` and `{{spoken}}`. For example, create a cue “invoice message” with expansion `Hi {{spoken}}, your invoice is dated {{date}}.` Then say “invoice message Pasi”.

## Workflows

In **Studio → Workflows**, save a cue and one step per line. Use the command shortcut to say the cue. Review the steps before running them. Adjust the folder and port to match your project.

```text
project E:\Github\saylo
dev
wait 3
url http://localhost:1420
```

The project step opens VS Code if detected, otherwise Explorer. The dev step starts `bun run dev` in the most recent project folder and can keep running after Saylo closes. Only use trusted projects. Other supported steps are `app notepad`, HTTPS URLs prefixed with `url`, and a final `meeting` step. Waits are in seconds, up to 30 per step.

## Data controls

- **Private dictation** lasts until you turn it off or restart. It skips new dictation WAVs, history, recovery checkpoints, normal post-processing providers, hooks, notes and agent workflows. Explicit Studio AI modes still use local Ollama. Existing data remains. Your destination app and system clipboard can still retain text.
- **Notes** stores local transcripts and summaries separately from History. Delete them in Notes. Semantic search compares the first 1,200 characters of each note and the latest 100 history items using all-minilm.
- **Recording recovery** is opt-in. It keeps temporary 16 kHz mono PCM during microphone dictation and removes it at normal stop. After a crash, restore available audio to History and retry transcription. Audio still in buffers or lost after recording stops cannot be recovered by this feature.
- **Device & data** shows a signal estimate for the last recording. Refresh after testing the microphone. The noise estimate uses the quietest frame.
- **Portable settings** exports shortcuts, custom words, snippets and prompts to JSON. It excludes credentials, recordings, notes and workflows. Check the preview before merging. Imports preserve existing snippet cues and replace matching shortcuts.

## Test Studio

- Run `cargo test --lib` inside `src-tauri` for the backend.
- Run `bunx playwright test tests/studio.spec.ts` from the repository root with Playwright Chromium installed. The test supplies a simulated Tauri bridge.
- Run `python tests/studio_windows.py` on Windows with English (US) desktop speech installed. The fixture synthesizes speech into temporary WAV files. It tests the open parent pipe and uses test doubles for clipboard writes and keystrokes.
- For a live check, select a sentence in a disposable text document. Try a rewrite, change the selection before applying and check that Saylo refuses to replace different text. Then repeat without changing the selection.
- To test privacy, turn on Private dictation, speak a unique phrase and verify that History and the recordings folder have no new entry.

## Release checks

Use `bun run tauri build --bundles nsis` for an unsigned local installer. To sign, use a trusted code-signing certificate with its private key in the current user's Windows certificate store and run `.\scripts\build-signed.ps1`. If multiple certificates are available, pass `-Thumbprint`. The script verifies the executable and installer signatures.
