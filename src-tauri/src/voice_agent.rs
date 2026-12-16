//! Saylo's background Claude agent: multi-step voice tasks go to Claude Code,
//! which works in the user's Chrome through Claude in Chrome. No terminal: it
//! runs hidden (`claude -p`), and the recording pill shows each step live
//! ("Opening facebook.com…", "Typing…") and how it ended.
//!
//! Safety: the agent may only use Chrome and web search, nothing on the PC
//! itself, and it stops before any send / post / buy / delete so the user
//! makes that last click. The pill's stop button kills it.

use log::{info, warn};
use once_cell::sync::Lazy;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

use crate::managers::audio::AudioRecordingManager;
use crate::voice_commands::site_label;

/// A stuck task is stopped after this long.
const AGENT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long the final "done" / "failed" line stays on the pill.
const RESULT_HOLD: Duration = Duration::from_secs(6);

const AGENT_CONTEXT: &str = "The user dictated this request by voice through Saylo on Windows. \
They cannot see this session or answer questions while you work, so never ask; make sensible choices. \
Do the task in their Chrome with Claude in Chrome. \
Prefer reading pages as text (get_page_text, read_page, find) over screenshots; \
if a screenshot times out, don't retry it, read the page as text instead. \
Never send a message, post, buy, book, delete or submit anything: do everything up to that final step, \
leave the page ready in Chrome, and stop. \
End with one short sentence (under 12 words) saying what you did and what the user should click, \
for example: Message typed in WhatsApp, press Send.";

/// Tools the agent may use. Everything else is refused (`dontAsk`): no shell,
/// no file edits, nothing outside the browser.
const ALLOWED_TOOLS: &[&str] = &["mcp__claude-in-chrome", "WebSearch", "WebFetch"];

/// The running agent, so the pill's stop button can end it.
static RUNNING: Lazy<Mutex<Option<Child>>> = Lazy::new(|| Mutex::new(None));
/// Bumped per task, so a finished task never touches a newer one's pill.
static RUN_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, serde::Serialize)]
struct AgentStatus<'a> {
    phase: &'a str,
    label: &'a str,
    /// Tells the pill its stop button should stop the agent.
    agent: bool,
}

fn claude_exe() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(profile).join(r".local\bin\claude.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("claude")
}

/// `%USERPROFILE%\.saylo\agent`: an empty folder for Claude to work in, so
/// it never runs with the home folder (or this repo) as its project.
fn agent_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()));
    let dir = home.join(".saylo").join("agent");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        warn!("Could not create agent folder {}: {e}", dir.display());
    }
    dir
}

/// Arguments for a hidden, non-interactive Claude Code run. Pure for testing.
pub fn agent_args(task: &str) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-p".into(),
        task.into(),
        "--chrome".into(),
        // Skip the user's other MCP servers (Gmail, Notion, Drive...): Chrome
        // only, and a much faster start (~12s for a simple task).
        "--strict-mcp-config".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--permission-mode".into(),
        "dontAsk".into(),
        "--append-system-prompt".into(),
        AGENT_CONTEXT.into(),
        "--allowedTools".into(),
    ];
    args.extend(ALLOWED_TOOLS.iter().map(|t| t.to_string()));
    args
}

fn recording(app: &AppHandle) -> bool {
    app.try_state::<Arc<AudioRecordingManager>>()
        .map(|m| m.is_recording())
        .unwrap_or(false)
}

/// The step the pill shows while the agent runs, so it can be shown again
/// after anything else used the pill.
static LAST_STATUS: Lazy<Mutex<(String, String)>> =
    Lazy::new(|| Mutex::new(("running".into(), "Handing it to Claude\u{2026}".into())));
/// How often the pill is re-asserted while Claude works (a long step, like a
/// slow page or screenshot, can send nothing for 30s).
const HEARTBEAT: Duration = Duration::from_secs(2);

fn is_active() -> bool {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Called instead of hiding the pill: while Claude works, the pill stays up
/// showing its current step. True when it kept the pill (so don't hide).
/// The user's own dictation still takes the pill while they speak.
pub fn keep_pill(app: &AppHandle) -> bool {
    if !is_active() || recording(app) {
        return false;
    }
    let (phase, label) = LAST_STATUS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    show(app, &phase, &label);
    true
}

/// Shows a step on the pill, unless the user is dictating right now (their
/// recording owns the pill; the step comes back once they're done).
fn show(app: &AppHandle, phase: &str, label: &str) {
    *LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = (phase.into(), label.into());
    if recording(app) {
        return;
    }
    crate::overlay::show_processing_overlay(app);
    crate::notch::label(label);
    let _ = app.emit_to(
        "recording_overlay",
        "command-status",
        AgentStatus {
            phase,
            label,
            agent: true,
        },
    );
}

/// What the pill says for one tool call, e.g. "Opening facebook.com…".
pub fn step_label(tool: &str, input: &Value) -> String {
    let name = tool.rsplit("__").next().unwrap_or(tool);
    let label = match name {
        "navigate" => match input.get("url").and_then(Value::as_str) {
            Some("back") => "Going back".to_string(),
            Some("forward") => "Going forward".to_string(),
            Some(url) => format!("Opening {}", site_label(url)),
            None => "Opening a page".to_string(),
        },
        "computer" => match input.get("action").and_then(Value::as_str).unwrap_or("") {
            "left_click" | "double_click" | "triple_click" | "right_click" => "Clicking",
            "type" => "Typing",
            "key" => "Pressing keys",
            "scroll" | "scroll_to" => "Scrolling",
            "screenshot" | "zoom" => "Looking at the page",
            "wait" => "Waiting for the page",
            _ => "Working in Chrome",
        }
        .to_string(),
        "read_page" | "get_page_text" | "find" => "Reading the page".to_string(),
        "form_input" => "Filling in the form".to_string(),
        "WebSearch" => "Searching the web".to_string(),
        "WebFetch" => "Reading a page".to_string(),
        _ if tool.starts_with("mcp__claude-in-chrome") => "Working in Chrome".to_string(),
        _ => "Thinking".to_string(),
    };
    format!("{label}\u{2026}")
}

/// The pill's last line from Claude's final message: its first line, kept
/// short. `None` when the run failed.
pub fn result_label(event: &Value) -> Option<String> {
    let ok = event.get("subtype").and_then(Value::as_str) == Some("success")
        && !event
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if !ok {
        return None;
    }
    let text = event.get("result").and_then(Value::as_str).unwrap_or("");
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Done");
    // The pill shows plain text: drop markdown bold, code ticks and headings.
    let line = line.replace("**", "").replace('`', "");
    let line = line.trim_start_matches(['#', '-', ' ']);
    const MAX: usize = 90; // two lines on the status pill
    Some(if line.chars().count() > MAX {
        format!(
            "{}\u{2026}",
            line.chars().take(MAX).collect::<String>().trim_end()
        )
    } else {
        line.to_string()
    })
}

/// Starts Claude on `task` in the background. Returns once it is running;
/// progress and the result go to the pill.
pub fn start(app: &AppHandle, task: &str) -> Result<String, String> {
    stop_running();
    let run = RUN_ID.fetch_add(1, Ordering::SeqCst) + 1;
    let dir = agent_dir();
    let mut log = File::create(dir.join("last-run.log")).ok();
    if let Some(f) = log.as_mut() {
        let _ = writeln!(f, "task: {task}");
    }
    let stderr = File::create(dir.join("last-run.err.log"))
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());

    let mut cmd = Command::new(claude_exe());
    cmd.args(agent_args(task))
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start Claude Code: {e}"))?;
    let stdout = child.stdout.take().ok_or("Claude Code has no output")?;
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    info!("Voice agent {run} started: {task}");
    show(app, "running", "Handing it to Claude\u{2026}");

    // Heartbeat: keep the pill up through long silent steps, and bring it
    // back after the user's own dictation used it.
    let beat_app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(HEARTBEAT);
        if RUN_ID.load(Ordering::SeqCst) != run || !keep_pill(&beat_app) && !is_active() {
            break;
        }
    });

    // Watchdog: stop a task that runs too long.
    std::thread::spawn(move || {
        std::thread::sleep(AGENT_TIMEOUT);
        if RUN_ID.load(Ordering::SeqCst) == run && stop_running() {
            warn!("Voice agent {run} timed out");
        }
    });

    let app = app.clone();
    std::thread::Builder::new()
        .name("voice-agent".into())
        .spawn(move || follow(app, run, stdout, log))
        .map_err(|e| format!("Could not watch Claude Code: {e}"))?;
    Ok(format!("agent started: {task}"))
}

/// Reads Claude's event stream, mirroring each step onto the pill.
fn follow(app: AppHandle, run: u64, stdout: std::process::ChildStdout, mut log: Option<File>) {
    let mut outcome: Option<(&str, String)> = None;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(f) = log.as_mut() {
            let _ = writeln!(f, "{line}");
        }
        if RUN_ID.load(Ordering::SeqCst) != run {
            return; // a newer task took over
        }
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                let content = event
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for block in content {
                    if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                        let tool = block.get("name").and_then(Value::as_str).unwrap_or("");
                        let input = block.get("input").cloned().unwrap_or(Value::Null);
                        show(&app, "running", &step_label(tool, &input));
                    }
                }
            }
            Some("result") => {
                outcome = Some(match result_label(&event) {
                    Some(label) => ("done", label),
                    None => ("failed", "Claude couldn't finish that".to_string()),
                });
            }
            _ => {}
        }
    }

    // The stream ended: the task finished, failed, or was stopped.
    let was_current = RUN_ID.load(Ordering::SeqCst) == run;
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if was_current {
        if let Some(mut child) = running.take() {
            let _ = child.wait();
        }
    }
    drop(running);
    if !was_current {
        return;
    }
    let (phase, label) = outcome.unwrap_or(("failed", "Claude stopped".to_string()));
    info!("Voice agent {run} {phase}: {label}");
    show(&app, phase, &label);
    std::thread::sleep(RESULT_HOLD);
    if RUN_ID.load(Ordering::SeqCst) == run && !recording(&app) {
        crate::utils::hide_recording_overlay(&app);
    }
}

/// Kills the running agent, if any. True when one was running.
fn stop_running() -> bool {
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    match running.take() {
        Some(mut child) => {
            let _ = child.kill();
            let _ = child.wait();
            true
        }
        None => false,
    }
}

/// The pill's stop button while Claude is working.
#[tauri::command]
#[specta::specta]
pub fn cancel_voice_agent(app: AppHandle) {
    // Retire this run first so its reader doesn't report "Claude stopped".
    RUN_ID.fetch_add(1, Ordering::SeqCst);
    if stop_running() {
        info!("Voice agent stopped by the user");
    }
    show(&app, "failed", "Stopped");
    let app2 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        if !recording(&app2) {
            crate::utils::hide_recording_overlay(&app2);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn runs_hidden_with_chrome_only_and_no_permission_skipping() {
        let args = agent_args("change my facebook profile photo");
        assert_eq!(args[0..2], ["-p", "change my facebook profile photo"]);
        assert!(args.contains(&"--chrome".to_string()));
        assert!(args.contains(&"--strict-mcp-config".to_string()));
        assert!(args.contains(&"stream-json".to_string()));
        assert!(args.contains(&"dontAsk".to_string()));
        assert!(args.contains(&"mcp__claude-in-chrome".to_string()));
        assert!(!args
            .iter()
            .any(|a| a == "Bash" || a.contains("dangerously")));
        assert!(!args.iter().any(|a| a == "bypassPermissions"));
    }

    #[test]
    fn steps_read_naturally() {
        assert_eq!(
            step_label(
                "mcp__claude-in-chrome__navigate",
                &json!({"url": "https://www.youtube.com/"})
            ),
            "Opening YouTube\u{2026}"
        );
        assert_eq!(
            step_label(
                "mcp__claude-in-chrome__computer",
                &json!({"action": "type", "text": "hi"})
            ),
            "Typing\u{2026}"
        );
        assert_eq!(
            step_label("mcp__claude-in-chrome__get_page_text", &json!({})),
            "Reading the page\u{2026}"
        );
        assert_eq!(
            step_label("mcp__claude-in-chrome__tabs_context_mcp", &json!({})),
            "Working in Chrome\u{2026}"
        );
        assert_eq!(
            step_label("WebSearch", &json!({})),
            "Searching the web\u{2026}"
        );
    }

    #[test]
    fn the_result_becomes_one_short_line() {
        let ok = json!({"type": "result", "subtype": "success", "is_error": false,
            "result": "**Message typed in WhatsApp, press Send.**\n\nDetails..."});
        assert_eq!(
            result_label(&ok).as_deref(),
            Some("Message typed in WhatsApp, press Send.")
        );
        let failed = json!({"type": "result", "subtype": "error_max_turns", "is_error": true});
        assert_eq!(result_label(&failed), None);
        let long = json!({"subtype": "success", "result": "a".repeat(200)});
        assert_eq!(result_label(&long).unwrap().chars().count(), 91);
    }
}
