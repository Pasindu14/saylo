//! Saylo wake word: say "Hey Saylo" to start dictating, hands-free.
//!
//! Detection runs in Windows Speech or a configured openWakeWord process that
//! keeps the mic open and prints one event per line:
//!
//! ```text
//! READY            listening
//! WAKE <score>     wake word heard        -> start a hands-free recording
//! END <reason>     the speech after it ended (silence/timeout/max) -> stop it
//! ERROR <message>  fatal, the process exits
//! ```
//!
//! Recordings go through the transcription coordinator as external toggle
//! presses, so they take exactly the dictation path the Caps Lock key does.
//! The companion lives in a folder shared with other projects (default
//! `E:\LLM\wakeword`, overridable by the `wake_word_dir` setting or the
//! `SAYLO_WAKEWORD_DIR` environment variable). It exits on its own when this
//! process dies, because its stdin closes.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use log::{debug, info, warn};
use tauri::{AppHandle, Manager};

use crate::managers::audio::AudioRecordingManager;
use crate::settings::{get_settings, AppSettings};
use crate::TranscriptionCoordinator;

const DEFAULT_DIR: &str = r"E:\LLM\wakeword";
const BINDING: &str = "transcribe";
const SOURCE: &str = "wake_word";

/// Where the companion's venv, script and model live.
pub struct WakeWordPaths {
    pub python: PathBuf,
    pub script: PathBuf,
    pub model: PathBuf,
}

pub fn resolve_paths(
    setting_dir: &str,
    env_dir: Option<String>,
    setting_model: &str,
) -> WakeWordPaths {
    let dir = if !setting_dir.trim().is_empty() {
        PathBuf::from(setting_dir.trim())
    } else if let Some(d) = env_dir.filter(|d| !d.trim().is_empty()) {
        PathBuf::from(d.trim())
    } else {
        PathBuf::from(DEFAULT_DIR)
    };
    let model = if setting_model.trim().is_empty() {
        dir.join("hey_saylo").join("models").join("hey_saylo.onnx")
    } else {
        PathBuf::from(setting_model.trim())
    };
    WakeWordPaths {
        python: dir.join(".venv").join("Scripts").join("python.exe"),
        script: dir.join("wake_listener.py"),
        model,
    }
}

/// One line from the companion, parsed.
#[derive(Debug, PartialEq)]
pub enum Event {
    Ready,
    Wake(f32),
    End(String),
    Error(String),
    Other,
}

pub fn parse_line(line: &str) -> Event {
    let line = line.trim();
    let (head, rest) = line.split_once(' ').unwrap_or((line, ""));
    match head {
        "READY" => Event::Ready,
        "WAKE" => Event::Wake(rest.trim().parse().unwrap_or(1.0)),
        "END" => Event::End(rest.trim().to_string()),
        "ERROR" => Event::Error(rest.trim().to_string()),
        _ => Event::Other,
    }
}

struct Running {
    child: Child,
    stdin: ChildStdin,
}

pub struct WakeWordManager {
    running: Mutex<Option<Running>>,
    /// A recording this listener started is in progress, so its END should stop it.
    session: Arc<AtomicBool>,
}

impl WakeWordManager {
    pub fn new() -> Self {
        Self {
            running: Mutex::new(None),
            session: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Start or stop the listener to match the current settings.
    pub fn apply(&self, app: &AppHandle) {
        let settings = get_settings(app);
        if settings.wake_word_enabled {
            if let Err(e) = self.start(app, &settings) {
                warn!("Wake word not started: {e}");
                crate::studio::failure(app, e);
            }
        } else {
            self.stop();
        }
    }

    fn start(&self, app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
        let mut running = self.running.lock().unwrap();
        if let Some(r) = running.as_mut() {
            if matches!(r.child.try_wait(), Ok(None)) {
                return Ok(()); // already listening
            }
        }
        let paths = resolve_paths(
            &settings.wake_word_dir,
            std::env::var("SAYLO_WAKEWORD_DIR").ok(),
            &settings.wake_word_model,
        );
        let builtin = cfg!(windows)
            && settings.wake_word_dir.trim().is_empty()
            && settings.wake_word_model.trim().is_empty()
            && std::env::var("SAYLO_WAKEWORD_DIR")
                .unwrap_or_default()
                .trim()
                .is_empty();
        let mut cmd = if builtin {
            let mut shell = Command::new("powershell.exe");
            shell
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    include_str!("studio/wake.ps1"),
                ])
                .env_remove("SAYLO_WAKE_TEST_WAVE")
                .env(
                    "SAYLO_WAKE_CONFIDENCE",
                    format!("{:.3}", settings.wake_word_threshold),
                );
            shell
        } else {
            for (what, path) in [
                ("Python environment", &paths.python),
                ("listener script", &paths.script),
                ("wake word model", &paths.model),
            ] {
                if !path.exists() {
                    return Err(format!("{what} not found at {}", path.display()));
                }
            }

            let mut cmd = Command::new(&paths.python);
            cmd.arg("-I")
                .arg(&paths.script)
                .arg("--model")
                .arg(&paths.model)
                .arg("--threshold")
                .arg(format!("{:.3}", settings.wake_word_threshold))
                .current_dir(paths.script.parent().unwrap_or(&paths.script));
            cmd
        };
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not launch listener: {e}"))?;
        let stdout = child.stdout.take().ok_or("listener has no stdout")?;
        let stdin = child.stdin.take().ok_or("listener has no stdin")?;

        let app = app.clone();
        let session = Arc::clone(&self.session);
        std::thread::Builder::new()
            .name("wake-word".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    handle_event(&app, &session, parse_line(&line));
                }
                debug!("Wake word listener exited");
            })
            .map_err(|e| format!("could not start reader thread: {e}"))?;

        info!(
            "Wake word listener started (threshold {:.2})",
            settings.wake_word_threshold
        );
        *running = Some(Running { child, stdin });
        Ok(())
    }

    pub fn stop(&self) {
        let Some(mut r) = self.running.lock().unwrap().take() else {
            return;
        };
        let _ = writeln!(r.stdin, "QUIT");
        drop(r.stdin); // EOF also makes it quit
        for _ in 0..20 {
            if !matches!(r.child.try_wait(), Ok(None)) {
                info!("Wake word listener stopped");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = r.child.kill();
        info!("Wake word listener killed");
    }
}

fn handle_event(app: &AppHandle, session: &AtomicBool, event: Event) {
    let recording = app
        .try_state::<Arc<AudioRecordingManager>>()
        .is_some_and(|rm| rm.is_recording());
    match event {
        Event::Ready => info!("Wake word: listening"),
        Event::Wake(score) => {
            if recording {
                debug!("Wake word ({score:.2}) ignored: already recording");
                return;
            }
            info!("Wake word heard ({score:.2}): starting hands-free dictation");
            session.store(true, Ordering::SeqCst);
            if let Some(c) = app.try_state::<TranscriptionCoordinator>() {
                c.send_external_input(BINDING, SOURCE);
            }
        }
        Event::End(reason) => {
            // Only stop a recording this listener started and that is still
            // running (a key press may have ended it already).
            if session.swap(false, Ordering::SeqCst) && recording {
                if reason == "timeout" {
                    // Nobody spoke after the wake word (or it was a false
                    // trigger). Discard: Whisper invents text like "Thank you."
                    // from silence, and that must never be pasted.
                    info!("Wake word: no speech followed, discarding the recording");
                    crate::utils::cancel_current_operation(app);
                    return;
                }
                info!("Wake word dictation finished ({reason})");
                if let Some(c) = app.try_state::<TranscriptionCoordinator>() {
                    c.send_external_input(BINDING, SOURCE);
                }
            }
        }
        Event::Error(msg) => {
            warn!("Wake word listener error: {msg}");
            crate::studio::failure(app, msg)
        }
        Event::Other => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listener_events() {
        assert_eq!(parse_line("READY"), Event::Ready);
        assert_eq!(parse_line("WAKE 0.912\r\n"), Event::Wake(0.912));
        assert_eq!(parse_line("END silence"), Event::End("silence".into()));
        assert_eq!(
            parse_line("ERROR microphone: busy"),
            Event::Error("microphone: busy".into())
        );
        assert_eq!(parse_line("something else"), Event::Other);
        assert_eq!(parse_line(""), Event::Other);
    }

    #[test]
    fn paths_prefer_setting_then_env_then_default() {
        let p = resolve_paths(r"D:\models\wake", Some(r"X:\env".into()), "");
        assert!(p.script.starts_with(r"D:\models\wake"));
        let p = resolve_paths("  ", Some(r"X:\env".into()), "");
        assert!(p.python.starts_with(r"X:\env"));
        let p = resolve_paths("", None, "");
        assert!(p.model.starts_with(DEFAULT_DIR));
        assert!(p.model.ends_with(r"hey_saylo\models\hey_saylo.onnx"));
        // An explicit model file wins (e.g. a stock "hey jarvis" model).
        let p = resolve_paths("", None, r" C:\m\hey_jarvis.onnx ");
        assert_eq!(p.model, PathBuf::from(r"C:\m\hey_jarvis.onnx"));
        assert!(p.python.starts_with(DEFAULT_DIR));
    }
}
