//! Saylo voice commands: say what you want done, not what to type.
//!
//! Speech from the command shortcut goes through two routes:
//!
//! 1. **Local router** (fast, offline). The local Ollama model turns the
//!    words into one small JSON intent (open an app or site, search, play on
//!    YouTube, media keys, volume, open a folder). Saylo's own code then runs
//!    it. The model only picks; it never acts.
//! 2. **Claude agent** (multi-step tasks). Anything that needs reading pages,
//!    logging in or several steps goes to Claude Code, running hidden and
//!    working only in Chrome (see `voice_agent.rs`). The pill shows each step,
//!    and Claude stops before any send / post / buy for the user to click.
//!
//! The parsing and validation layer is pure and unit-tested; the executors at
//! the bottom touch the OS.

use log::{debug, info, warn};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tauri_plugin_opener::OpenerExt;

use crate::settings::get_settings;

/// Local model used when the Ollama provider has no model set.
const DEFAULT_INTENT_MODEL: &str = "qwen2.5:3b";
const INTENT_TIMEOUT: Duration = Duration::from_secs(20);
const YOUTUBE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// Intent: what the model returns, and what Saylo will actually do
// ---------------------------------------------------------------------------

/// Raw model output. Every field is optional: small models sometimes put a
/// value in the wrong field, so validation reads the transcript too.
#[derive(Debug, Default, Deserialize)]
pub struct RawIntent {
    pub action: Option<String>,
    pub app: Option<String>,
    pub url: Option<String>,
    pub query: Option<String>,
    pub site: Option<String>,
    pub key: Option<String>,
    pub direction: Option<String>,
    pub level: Option<i64>,
    pub path: Option<String>,
    /// The model's rewrite of an agent task. Deliberately unused: the agent
    /// gets the user's own words (small models paraphrase or copy examples).
    #[allow(dead_code)]
    pub task: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Edge,
    Firefox,
    Brave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Next,
    Previous,
    Mute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeChange {
    /// Relative change in percent (positive = louder).
    By(i32),
    /// Absolute level 0-100.
    Set(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    OpenApp(String),
    OpenUrl {
        url: String,
        browser: Option<Browser>,
    },
    YoutubePlay {
        query: String,
        browser: Option<Browser>,
    },
    Media(MediaKey),
    Volume(VolumeChange),
    OpenFolder(String),
    Agent(String),
    None,
}

/// Step for a bare "volume up/down": noticeable but not jarring.
const DEFAULT_VOLUME_STEP: i32 = 10;

static SMALL_TALK: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^\s*(hey|hi|hello|yo|thanks|thank you|good (morning|night|evening)|how are you|how's it going|what's up|what is up|who are you|what time)\b",
    )
    .expect("small-talk regex")
});

/// The spoken transcript, tidied for display and for the agent: trimmed,
/// trailing sentence punctuation dropped.
pub fn clean_transcript(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '!', ','])
        .trim()
        .to_string()
}

/// A browser the user named out loud, read from the words themselves rather
/// than from whichever field the model happened to use.
pub fn browser_named_in(transcript: &str) -> Option<Browser> {
    let t = transcript.to_lowercase();
    if t.contains("chrome") {
        Some(Browser::Chrome)
    } else if t.contains("edge") {
        Some(Browser::Edge)
    } else if t.contains("firefox") {
        Some(Browser::Firefox)
    } else if t.contains("brave") {
        Some(Browser::Brave)
    } else {
        None
    }
}

/// Accept only web URLs. Adds `https://` to bare domains ("github.com") and
/// refuses anything else (`file:`, `javascript:`, local paths).
pub fn normalize_web_url(raw: &str) -> Option<String> {
    // Small models sometimes glue the next JSON field onto the URL
    // ("https://www.youtube.com\",\"app\":\"chrome"); a real URL never
    // contains a quote or backslash, so cut there.
    let raw = raw.split(['"', '\\']).next().unwrap_or("");
    let s = raw.trim().trim_matches(['"', '\'', '<', '>', ',']);
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    let lower = s.to_lowercase();
    let with_scheme = if lower.starts_with("https://") || lower.starts_with("http://") {
        s.to_string()
    } else if lower.contains("://") || lower.contains(':') && !lower.contains('.') {
        return None;
    } else if s.contains('.') {
        format!("https://{s}")
    } else {
        return None;
    };
    let url = reqwest::Url::parse(&with_scheme).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

// ---------------------------------------------------------------------------
// Live status for the recording pill
// ---------------------------------------------------------------------------

#[derive(Clone, serde::Serialize)]
struct CommandStatus<'a> {
    /// thinking | running | done | failed | none
    phase: &'a str,
    label: &'a str,
}

/// Tell the recording pill what the command is doing right now.
fn show_status(app: &AppHandle, phase: &str, label: &str) {
    let _ = app.emit_to(
        "recording_overlay",
        "command-status",
        CommandStatus { phase, label },
    );
}

fn browser_label(browser: Browser) -> &'static str {
    match browser {
        Browser::Chrome => "Chrome",
        Browser::Edge => "Edge",
        Browser::Firefox => "Firefox",
        Browser::Brave => "Brave",
    }
}

/// "https://www.youtube.com/" -> "YouTube"; other sites -> their host.
pub fn site_label(url: &str) -> String {
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string());
    let host = host.trim_start_matches("www.").to_string();
    const NAMES: &[(&str, &str)] = &[
        ("youtube.com", "YouTube"),
        ("mail.google.com", "Gmail"),
        ("maps.google.com", "Google Maps"),
        ("drive.google.com", "Google Drive"),
        ("google.com", "Google"),
        ("github.com", "GitHub"),
        ("facebook.com", "Facebook"),
        ("instagram.com", "Instagram"),
        ("linkedin.com", "LinkedIn"),
        ("x.com", "X"),
        ("netflix.com", "Netflix"),
        ("chatgpt.com", "ChatGPT"),
        ("claude.ai", "Claude"),
        ("web.whatsapp.com", "WhatsApp"),
    ];
    NAMES
        .iter()
        .find(|(h, _)| host == *h)
        .map(|(_, n)| n.to_string())
        .unwrap_or(host)
}

fn title_case(s: &str) -> String {
    let mut c = s.trim().chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn in_browser(browser: &Option<Browser>) -> String {
    browser
        .map(|b| format!(" in {}", browser_label(b)))
        .unwrap_or_default()
}

fn volume_label(change: VolumeChange) -> String {
    match change {
        VolumeChange::Set(level) => format!("Volume {level}%"),
        VolumeChange::By(n) if n >= 0 => "Volume up".into(),
        VolumeChange::By(_) => "Volume down".into(),
    }
}

fn media_label(key: MediaKey) -> &'static str {
    match key {
        MediaKey::PlayPause => "Play / pause",
        MediaKey::Next => "Next track",
        MediaKey::Previous => "Previous track",
        MediaKey::Mute => "Mute",
    }
}

/// What the pill says while the action runs.
pub fn describe_running(action: &Action) -> String {
    match action {
        Action::OpenApp(name) => format!("Opening {}\u{2026}", title_case(name)),
        Action::OpenUrl { url, browser } => {
            format!("Opening {}{}\u{2026}", site_label(url), in_browser(browser))
        }
        Action::YoutubePlay { query, .. } => {
            format!("Finding \u{201c}{query}\u{201d} on YouTube\u{2026}")
        }
        Action::Media(key) => media_label(*key).to_string(),
        Action::Volume(change) => volume_label(*change),
        Action::OpenFolder(name) => format!("Opening {}\u{2026}", title_case(name)),
        Action::Agent(_) => "Handing it to Claude\u{2026}".into(),
        Action::None => String::new(),
    }
}

/// What the pill says when the action succeeded.
pub fn describe_done(action: &Action) -> String {
    match action {
        Action::OpenApp(name) => format!("Opened {}", title_case(name)),
        Action::OpenUrl { url, browser } => {
            format!("Opened {}{}", site_label(url), in_browser(browser))
        }
        Action::YoutubePlay { query, .. } => format!("Playing \u{201c}{query}\u{201d}"),
        Action::Media(key) => media_label(*key).to_string(),
        Action::Volume(change) => volume_label(*change),
        Action::OpenFolder(name) => format!("Opened {}", title_case(name)),
        Action::Agent(_) => "Claude is on it in Chrome".into(),
        Action::None => String::new(),
    }
}

/// Well-known sites people name out loud ("open YouTube", "go to Gmail").
const KNOWN_SITES: &[(&str, &str)] = &[
    ("youtube", "https://www.youtube.com"),
    ("gmail", "https://mail.google.com"),
    ("google maps", "https://maps.google.com"),
    ("google drive", "https://drive.google.com"),
    ("google", "https://www.google.com"),
    ("github", "https://github.com"),
    ("facebook", "https://www.facebook.com"),
    ("instagram", "https://www.instagram.com"),
    ("linkedin", "https://www.linkedin.com"),
    ("twitter", "https://x.com"),
    ("netflix", "https://www.netflix.com"),
    ("chatgpt", "https://chatgpt.com"),
    ("claude", "https://claude.ai"),
    ("whatsapp", "https://web.whatsapp.com"),
    ("reddit", "https://www.reddit.com"),
    ("amazon", "https://www.amazon.com"),
    ("wikipedia", "https://www.wikipedia.org"),
];

/// A well-known site named in the transcript, as a normalized URL.
pub fn known_site_in(transcript: &str) -> Option<String> {
    let words: String = transcript
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let padded = format!(
        " {} ",
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    KNOWN_SITES
        .iter()
        .find(|(name, _)| padded.contains(&format!(" {name} ")))
        .and_then(|(_, url)| normalize_web_url(url))
}

/// Words that carry no search meaning in "go to youtube and open up X video".
static VIDEO_FILLER: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(go to|go on|open up|open|on|in|at|play|watch|find|search for|search|show me|show|put on|youtube|chrome|edge|firefox|brave|browser|and|then|a|an|the|me|my|please|video|videos|clip|clips|channel)\b",
    )
    .expect("video filler regex")
});

/// What to search YouTube for, from the user's words: "go to YouTube and open
/// up MrBeast video" -> "MrBeast".
pub fn video_query_from(transcript: &str) -> Option<String> {
    let stripped = VIDEO_FILLER.replace_all(transcript, " ");
    let q = stripped
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?'))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let q = q.trim_matches(['\'', '"']).to_string();
    (!q.is_empty()).then_some(q)
}

/// A YouTube link deeper than the home page. Small models invent these
/// (`/watch?v=mrbeast`, `/user/MrBeast600`), so they are never opened as-is.
pub fn is_youtube_deep_link(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    let host = u
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .trim_start_matches("m.");
    (host == "youtube.com" || host == "youtu.be") && (u.path() != "/" || u.query().is_some())
}

fn is_browser_name(app: &str) -> bool {
    browser_named_in(app).is_some() || app.to_lowercase().contains("browser")
}

pub fn google_search_url(query: &str) -> String {
    reqwest::Url::parse_with_params("https://www.google.com/search", &[("q", query)])
        .map(|u| u.to_string())
        .unwrap_or_default()
}

pub fn youtube_search_url(query: &str) -> String {
    reqwest::Url::parse_with_params(
        "https://www.youtube.com/results",
        &[("search_query", query)],
    )
    .map(|u| u.to_string())
    .unwrap_or_default()
}

pub fn youtube_watch_url(video_id: &str) -> String {
    format!("https://www.youtube.com/watch?v={video_id}")
}

static VIDEO_ID: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#""videoId":"([A-Za-z0-9_-]{11})""#).expect("videoId regex"));

/// The first video id on a YouTube search results page.
pub fn first_video_id(html: &str) -> Option<String> {
    VIDEO_ID.captures(html).map(|c| c[1].to_string())
}

fn media_key_from(word: &str, transcript: &str) -> Option<MediaKey> {
    let t = transcript.to_lowercase();
    // The spoken words win over the model for the easily-confused pair.
    if ["skip", "next"].iter().any(|w| t.contains(w)) {
        return Some(MediaKey::Next);
    }
    if ["previous", "last song", "go back", "back to the"]
        .iter()
        .any(|w| t.contains(w))
    {
        return Some(MediaKey::Previous);
    }
    match word.to_lowercase().replace([' ', '-'], "_").as_str() {
        "play_pause" | "play" | "pause" | "resume" | "stop" => Some(MediaKey::PlayPause),
        "next" | "skip" => Some(MediaKey::Next),
        "previous" | "prev" | "back" => Some(MediaKey::Previous),
        "mute" | "unmute" => Some(MediaKey::Mute),
        _ => None,
    }
}

fn volume_from(raw: &RawIntent, transcript: &str) -> Option<VolumeChange> {
    let direction = raw.direction.as_deref().unwrap_or("").to_lowercase();
    let level = raw.level.map(|l| l.clamp(0, 100) as i32);
    let t = transcript.to_lowercase();
    if t.contains("mute") && !t.contains("unmute") {
        return None; // handled as a media key
    }
    match direction.as_str() {
        "set" => level.map(|l| VolumeChange::Set(l as u8)),
        "up" => Some(VolumeChange::By(level.unwrap_or(DEFAULT_VOLUME_STEP))),
        "down" => Some(VolumeChange::By(-level.unwrap_or(DEFAULT_VOLUME_STEP))),
        _ => {
            if t.contains("down") || t.contains("lower") || t.contains("quieter") {
                Some(VolumeChange::By(-DEFAULT_VOLUME_STEP))
            } else if t.contains("up") || t.contains("louder") || t.contains("raise") {
                Some(VolumeChange::By(DEFAULT_VOLUME_STEP))
            } else {
                level.map(|l| VolumeChange::Set(l as u8))
            }
        }
    }
}

fn non_empty(v: &Option<String>) -> Option<String> {
    v.as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Turn the model's raw intent into a safe, concrete action. Pure: no I/O.
pub fn to_action(raw: &RawIntent, transcript: &str, agent_enabled: bool) -> Action {
    let transcript = clean_transcript(transcript);
    let browser = browser_named_in(&transcript);
    let action = raw.action.as_deref().unwrap_or("none").to_lowercase();

    match action.as_str() {
        "open_app" => match non_empty(&raw.app) {
            Some(app) => {
                // "open youtube" is a site, not a program.
                if let Some(url) = known_site_in(&app) {
                    return Action::OpenUrl { url, browser };
                }
                // "open chrome and go to youtube" sometimes comes back as
                // just open_app chrome: honour the site the user named.
                if is_browser_name(&app) {
                    let browser = browser.or_else(|| browser_named_in(&app));
                    let site = non_empty(&raw.url)
                        .and_then(|u| normalize_web_url(&u))
                        .or_else(|| known_site_in(&transcript));
                    if let Some(url) = site {
                        return Action::OpenUrl { url, browser };
                    }
                }
                Action::OpenApp(app)
            }
            None => known_site_in(&transcript)
                .map(|url| Action::OpenUrl { url, browser })
                .unwrap_or(Action::None),
        },
        "open_url" => {
            let candidate = non_empty(&raw.url)
                .or_else(|| non_empty(&raw.path))
                .unwrap_or_default();
            match normalize_web_url(&candidate).or_else(|| known_site_in(&transcript)) {
                // A made-up YouTube link: play the top result for what the
                // user actually said instead.
                Some(url) if is_youtube_deep_link(&url) => {
                    match non_empty(&raw.query).or_else(|| video_query_from(&transcript)) {
                        Some(query) => Action::YoutubePlay { query, browser },
                        None => Action::OpenUrl {
                            url: "https://www.youtube.com/".into(),
                            browser,
                        },
                    }
                }
                Some(url) => Action::OpenUrl { url, browser },
                None => Action::None,
            }
        }
        "web_search" => match non_empty(&raw.query) {
            Some(query) => {
                let site = raw.site.as_deref().unwrap_or("").to_lowercase();
                let on_youtube =
                    site.contains("youtube") || transcript.to_lowercase().contains("youtube");
                let url = if on_youtube {
                    youtube_search_url(&query)
                } else {
                    google_search_url(&query)
                };
                Action::OpenUrl { url, browser }
            }
            None => Action::None,
        },
        "youtube_play" => match non_empty(&raw.query) {
            Some(query) => Action::YoutubePlay { query, browser },
            None => Action::None,
        },
        "media" => media_key_from(raw.key.as_deref().unwrap_or(""), &transcript)
            .map(Action::Media)
            .unwrap_or(Action::None),
        "volume" => {
            let t = transcript.to_lowercase();
            if t.contains("mute") && !t.contains("unmute") {
                Action::Media(MediaKey::Mute)
            } else {
                volume_from(raw, &transcript)
                    .map(Action::Volume)
                    .unwrap_or(Action::None)
            }
        }
        "open_folder" => match non_empty(&raw.path) {
            Some(path) => Action::OpenFolder(path),
            None => Action::None,
        },
        "agent" => {
            // Small models send chit-chat here too; never open a terminal
            // for "hey, how are you". And use the user's own words: the
            // model may paraphrase or borrow from its examples.
            let words = transcript.split_whitespace().count();
            // Only short phrases count as small talk: "hey, find me flights
            // to Dubai next week" is still a task.
            let small_talk = words <= 7 && SMALL_TALK.is_match(&transcript);
            if !agent_enabled || words < 3 || small_talk {
                Action::None
            } else {
                Action::Agent(transcript)
            }
        }
        _ => Action::None,
    }
}

// ---------------------------------------------------------------------------
// Prompt and schema for the local model
// ---------------------------------------------------------------------------

const INTENT_SYSTEM_PROMPT: &str = r#"You turn a spoken voice command into ONE JSON action for a Windows PC. Output only JSON.

Actions:
- open_app: open a program. Fill "app" with its plain name (chrome, notepad, spotify, word, settings...).
- open_url: open a website's home page. Never invent links with paths or IDs. Fill "url" (full https URL; turn "youtube" into https://www.youtube.com). Fill "app" only if the user named a browser.
- web_search: search the web. Fill "query". Fill "site" with "google" or "youtube".
- youtube_play: play a video or song on YouTube. Fill "query" with what to play. Fill "app" if a browser was named.
- media: control what is playing. Fill "key": play_pause, next, previous or mute.
- volume: change the volume. Fill "direction": up, down or set. For set, fill "level" 0-100. For "a bit" use level 10, "a lot" 30.
- open_folder: open a folder. Fill "path": downloads, documents, desktop, pictures, music, videos, or a full path.
- agent: anything that needs several steps, reading a page, logging in, typing a message, comparing, booking or buying. Fill "task" with the full request, cleaned up.
- none: small talk, questions, or anything that is not a request to do something on the PC.

Examples:
"open chrome" -> {"action":"open_app","app":"chrome"}
"open chrome and go to youtube" -> {"action":"open_url","url":"https://www.youtube.com","app":"chrome"}
"go to github" -> {"action":"open_url","url":"https://github.com"}
"google the weather in colombo" -> {"action":"web_search","query":"weather in colombo","site":"google"}
"search youtube for flutter tutorials" -> {"action":"web_search","query":"flutter tutorials","site":"youtube"}
"play shape of you on youtube" -> {"action":"youtube_play","query":"shape of you"}
"go to youtube and open a mrbeast video" -> {"action":"youtube_play","query":"MrBeast"}
"open mkbhd's latest video" -> {"action":"youtube_play","query":"MKBHD latest video"}
"watch the new marvel trailer" -> {"action":"youtube_play","query":"new Marvel trailer"}
"open chrome and play lofi girl" -> {"action":"youtube_play","query":"lofi girl","app":"chrome"}
"pause the music" -> {"action":"media","key":"play_pause"}
"next song" -> {"action":"media","key":"next"}
"skip this song" -> {"action":"media","key":"next"}
"go back to the last song" -> {"action":"media","key":"previous"}
"turn the volume up a bit" -> {"action":"volume","direction":"up","level":10}
"set volume to 40" -> {"action":"volume","direction":"set","level":40}
"open my downloads" -> {"action":"open_folder","path":"downloads"}
"find the cheapest flight to dubai next week" -> {"action":"agent","task":"Find the cheapest flight to Dubai next week"}
"book a table for two at a sushi place tonight" -> {"action":"agent","task":"book a table for two at a sushi place tonight"}
"hey how are you" -> {"action":"none"}
"what time is it" -> {"action":"none"}
"the quick brown fox" -> {"action":"none"}"#;

fn intent_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": [
                "open_app", "open_url", "web_search", "youtube_play",
                "media", "volume", "open_folder", "agent", "none"
            ]},
            "app": {"type": "string"},
            "url": {"type": "string"},
            "query": {"type": "string"},
            "site": {"type": "string"},
            "key": {"type": "string"},
            "direction": {"type": "string"},
            "level": {"type": "integer"},
            "path": {"type": "string"},
            "task": {"type": "string"}
        },
        "required": ["action"]
    })
}

/// Ollama's native API root from the provider's OpenAI-style base URL.
pub fn ollama_root(base_url: &str) -> String {
    base_url
        .trim_end_matches('/')
        .trim_end_matches("/v1")
        .to_string()
}

async fn classify(app: &AppHandle, transcript: &str) -> Result<RawIntent, String> {
    let settings = get_settings(app);
    let base = settings
        .post_process_provider("ollama")
        .map(|p| p.base_url.clone())
        .unwrap_or_else(|| "http://localhost:11434/v1".to_string());
    let model = settings
        .post_process_models
        .get("ollama")
        .filter(|m| !m.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| DEFAULT_INTENT_MODEL.to_string());
    classify_with(&base, &model, transcript).await
}

/// Ask the local model at `base` (OpenAI-style URL) for the intent of
/// `transcript`. Split from [`classify`] so a live test can call it.
async fn classify_with(base: &str, model: &str, transcript: &str) -> Result<RawIntent, String> {
    let body = serde_json::json!({
        "model": model,
        "messages": [
            {"role": "system", "content": INTENT_SYSTEM_PROMPT},
            {"role": "user", "content": transcript}
        ],
        "format": intent_schema(),
        "stream": false,
        "options": {"temperature": 0},
        "keep_alive": "60m"
    });

    let client = crate::llm_client::shared_client()?;
    let resp = client
        .post(format!("{}/api/chat", ollama_root(base)))
        .json(&body)
        .timeout(INTENT_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Ollama request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Ollama returned {}", resp.status()));
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Ollama reply was not JSON: {e}"))?;
    let content = value["message"]["content"]
        .as_str()
        .ok_or("Ollama reply had no message content")?;
    debug!("Voice command intent: {content}");
    serde_json::from_str(content).map_err(|e| format!("Intent JSON invalid: {e}"))
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Run a spoken command end to end. Returns a short description of what was
/// done, for logs.
pub async fn run(app: &AppHandle, transcript: &str) -> Result<String, String> {
    let transcript = clean_transcript(transcript);
    if transcript.is_empty() {
        show_status(app, "none", "Didn't hear anything");
        return Ok("nothing said".to_string());
    }
    let started = Instant::now();
    show_status(app, "thinking", "Understanding\u{2026}");
    let raw = match classify(app, &transcript).await {
        Ok(raw) => raw,
        Err(e) => {
            show_status(app, "failed", "Local AI isn't responding");
            return Err(e);
        }
    };
    let agent_enabled = get_settings(app).voice_command_agent_enabled;
    let action = to_action(&raw, &transcript, agent_enabled);
    match &action {
        Action::None => show_status(app, "none", "Didn't catch a command"),
        a => show_status(app, "running", &describe_running(a)),
    }
    let done_label = describe_done(&action);
    info!(
        "Voice command '{}' -> {:?} (understood in {:.2}s)",
        crate::utils::redact_text(&transcript),
        action,
        started.elapsed().as_secs_f32()
    );
    let is_none = matches!(action, Action::None);
    let outcome = execute(app, action).await;
    if !is_none {
        match &outcome {
            Ok(_) => show_status(app, "done", &done_label),
            Err(_) => show_status(app, "failed", "Couldn't do that"),
        }
    }
    info!(
        "Voice command finished in {:.2}s: {:?}",
        started.elapsed().as_secs_f32(),
        outcome
    );
    outcome
}

async fn execute(app: &AppHandle, action: Action) -> Result<String, String> {
    match action {
        Action::OpenApp(name) => open_app(app, &name).await,
        Action::OpenUrl { url, browser } => {
            open_url(app, &url, browser)?;
            Ok(format!("opened {url}"))
        }
        Action::YoutubePlay { query, browser } => {
            let url = match find_youtube_video(&query).await {
                Some(id) => youtube_watch_url(&id),
                None => {
                    warn!("No YouTube video found for '{query}'; opening search results");
                    youtube_search_url(&query)
                }
            };
            open_url(app, &url, browser.or(Some(Browser::Chrome)))?;
            Ok(format!("playing {url}"))
        }
        Action::Media(key) => press_media(app, key).map(|_| format!("media {key:?}")),
        Action::Volume(change) => change_volume(app, change).map(|_| format!("volume {change:?}")),
        Action::OpenFolder(name) => open_folder(app, &name),
        Action::Agent(task) => crate::voice_agent::start(app, &task),
        Action::None => Ok("not a command".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Executors
// ---------------------------------------------------------------------------

fn browser_exe(browser: Browser) -> Option<PathBuf> {
    let program_files = std::env::var("ProgramFiles").unwrap_or(r"C:\Program Files".into());
    let program_files_x86 =
        std::env::var("ProgramFiles(x86)").unwrap_or(r"C:\Program Files (x86)".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let candidates: Vec<String> = match browser {
        Browser::Chrome => vec![
            format!(r"{program_files}\Google\Chrome\Application\chrome.exe"),
            format!(r"{program_files_x86}\Google\Chrome\Application\chrome.exe"),
            format!(r"{local}\Google\Chrome\Application\chrome.exe"),
        ],
        Browser::Edge => vec![
            format!(r"{program_files_x86}\Microsoft\Edge\Application\msedge.exe"),
            format!(r"{program_files}\Microsoft\Edge\Application\msedge.exe"),
        ],
        Browser::Firefox => vec![
            format!(r"{program_files}\Mozilla Firefox\firefox.exe"),
            format!(r"{program_files_x86}\Mozilla Firefox\firefox.exe"),
        ],
        Browser::Brave => vec![
            format!(r"{program_files}\BraveSoftware\Brave-Browser\Application\brave.exe"),
            format!(r"{local}\BraveSoftware\Brave-Browser\Application\brave.exe"),
        ],
    };
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
}

fn open_url(app: &AppHandle, url: &str, browser: Option<Browser>) -> Result<(), String> {
    let with = browser
        .and_then(browser_exe)
        .map(|p| p.to_string_lossy().into_owned());
    app.opener()
        .open_url(url, with)
        .map_err(|e| format!("Could not open {url}: {e}"))
}

async fn find_youtube_video(query: &str) -> Option<String> {
    // 1. The results page: fast, no extra process.
    if let Ok(client) = crate::llm_client::shared_client() {
        let resp = client
            .get(youtube_search_url(query))
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .timeout(YOUTUBE_LOOKUP_TIMEOUT)
            .send()
            .await;
        if let Ok(resp) = resp {
            if let Ok(html) = resp.text().await {
                if let Some(id) = first_video_id(&html) {
                    return Some(id);
                }
            }
        }
    }
    // 2. yt-dlp, if installed.
    let output = tokio::time::timeout(
        YOUTUBE_LOOKUP_TIMEOUT * 2,
        hidden_command("yt-dlp")
            .args(["--get-id", "--no-warnings", &format!("ytsearch1:{query}")])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (id.len() == 11).then_some(id)
}

/// A `tokio::process::Command` that never flashes a console window.
pub(crate) fn hidden_command(program: &str) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut cmd = tokio::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Common app names → something Windows can launch directly.
fn known_app_target(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    let n = n.trim_start_matches("the ").trim();
    Some(match n {
        "chrome" | "google chrome" => "chrome",
        "edge" | "microsoft edge" => "msedge",
        "firefox" => "firefox",
        "notepad" => "notepad",
        "calculator" | "calc" => "calc",
        "paint" | "ms paint" => "mspaint",
        "file explorer" | "explorer" | "files" | "my computer" | "this pc" => "explorer",
        "settings" | "windows settings" => "ms-settings:",
        "terminal" | "windows terminal" => "wt",
        "command prompt" | "cmd" => "cmd",
        "powershell" => "powershell",
        "task manager" => "taskmgr",
        "control panel" => "control",
        "vs code" | "vscode" | "visual studio code" | "code" => "code",
        "word" | "microsoft word" => "winword",
        "excel" | "microsoft excel" => "excel",
        "powerpoint" | "microsoft powerpoint" => "powerpnt",
        "outlook" => "outlook",
        "snipping tool" => "snippingtool",
        _ => return None,
    })
}

/// How well a shortcut name matches what the user asked for (0 = no match).
pub fn match_score(candidate: &str, wanted: &str) -> u32 {
    let c = candidate.to_lowercase();
    let w = wanted.to_lowercase();
    let w = w.trim();
    if w.is_empty() {
        return 0;
    }
    if c == w {
        100
    } else if c.starts_with(w) {
        80
    } else if c
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| word == w)
    {
        70
    } else if c.contains(w) {
        60
    } else if w.split_whitespace().all(|word| c.contains(word)) {
        50
    } else {
        0
    }
}

fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    dirs
}

fn collect_shortcuts(dir: &Path, out: &mut Vec<PathBuf>, depth: u8) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && depth < 4 {
            collect_shortcuts(&path, out, depth + 1);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}

fn find_start_menu_shortcut(name: &str) -> Option<PathBuf> {
    let mut shortcuts = Vec::new();
    for dir in start_menu_dirs() {
        collect_shortcuts(&dir, &mut shortcuts, 0);
    }
    shortcuts
        .into_iter()
        .filter_map(|p| {
            let stem = p.file_stem()?.to_string_lossy().into_owned();
            // Skip uninstallers and docs that share the app's name.
            let lower = stem.to_lowercase();
            if lower.contains("uninstall") || lower.contains("readme") || lower.contains("help") {
                return None;
            }
            let score = match_score(&stem, name);
            (score >= 50).then_some((score, std::cmp::Reverse(stem.len()), p))
        })
        .max_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)))
        .map(|(_, _, p)| p)
}

/// Store apps (Spotify, WhatsApp…) have no .lnk; ask Windows for their
/// AppID and launch through the shell's AppsFolder.
async fn find_store_app_id(name: &str) -> Option<String> {
    let output = tokio::time::timeout(
        Duration::from_secs(8),
        hidden_command("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Get-StartApps | ForEach-Object { $_.Name + \"`t\" + $_.AppID }",
            ])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (app_name, app_id) = line.split_once('\t')?;
            let lower = app_name.to_lowercase();
            if lower.contains("uninstall") {
                return None;
            }
            let score = match_score(app_name.trim(), name);
            (score >= 50).then(|| (score, app_id.trim().to_string()))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, id)| id)
}

pub(crate) async fn open_app(app: &AppHandle, name: &str) -> Result<String, String> {
    if let Some(target) = known_app_target(name) {
        if target.ends_with(':') {
            app.opener()
                .open_url(target, None::<String>)
                .map_err(|e| format!("Could not open {target}: {e}"))?;
        } else {
            hidden_command("cmd")
                .args(["/c", "start", "", target])
                .spawn()
                .map_err(|e| format!("Could not start {target}: {e}"))?;
        }
        return Ok(format!("opened {target}"));
    }
    if let Some(lnk) = find_start_menu_shortcut(name) {
        app.opener()
            .open_path(lnk.to_string_lossy(), None::<String>)
            .map_err(|e| format!("Could not open {}: {e}", lnk.display()))?;
        return Ok(format!("opened {}", lnk.display()));
    }
    if let Some(app_id) = find_store_app_id(name).await {
        hidden_command("explorer")
            .arg(format!(r"shell:AppsFolder\{app_id}"))
            .spawn()
            .map_err(|e| format!("Could not start {app_id}: {e}"))?;
        return Ok(format!("opened {app_id}"));
    }
    Err(format!("No installed app matches '{name}'"))
}

/// Known folder names → paths under the user profile; full paths pass through
/// only if they exist.
pub fn resolve_folder(name: &str, home: &Path) -> Option<PathBuf> {
    let n = name.trim().to_lowercase();
    let n = n
        .trim_start_matches("my ")
        .trim_end_matches(" folder")
        .trim();
    let known = match n {
        "downloads" | "download" => Some("Downloads"),
        "documents" | "docs" | "document" => Some("Documents"),
        "desktop" => Some("Desktop"),
        "pictures" | "photos" | "images" => Some("Pictures"),
        "music" => Some("Music"),
        "videos" | "video" | "movies" => Some("Videos"),
        "home" | "user" | "profile" => Some(""),
        _ => None,
    };
    match known {
        Some(sub) => Some(home.join(sub)),
        None => {
            let p = PathBuf::from(name.trim());
            (p.is_absolute() && p.exists()).then_some(p)
        }
    }
}

fn open_folder(app: &AppHandle, name: &str) -> Result<String, String> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .map_err(|_| "No home folder".to_string())?;
    let path = resolve_folder(name, &home).ok_or(format!("Unknown folder '{name}'"))?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<String>)
        .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    Ok(format!("opened {}", path.display()))
}

fn press_media(app: &AppHandle, key: MediaKey) -> Result<(), String> {
    let k = match key {
        MediaKey::PlayPause => enigo::Key::MediaPlayPause,
        MediaKey::Next => enigo::Key::MediaNextTrack,
        MediaKey::Previous => enigo::Key::MediaPrevTrack,
        MediaKey::Mute => enigo::Key::VolumeMute,
    };
    crate::clipboard::with_enigo(app, move |enigo| {
        use enigo::Keyboard;
        enigo
            .key(k, enigo::Direction::Click)
            .map_err(|e| format!("Media key failed: {e}"))
    })
}

/// Number of Windows volume-key presses for a change (each press is 2%), and
/// whether the volume first drops to zero (for an absolute level).
pub fn volume_presses(change: VolumeChange) -> (bool, i32) {
    match change {
        VolumeChange::By(pct) => (false, pct / 2),
        VolumeChange::Set(level) => (true, i32::from(level) / 2),
    }
}

fn change_volume(app: &AppHandle, change: VolumeChange) -> Result<(), String> {
    let (reset, presses) = volume_presses(change);
    crate::clipboard::with_enigo(app, move |enigo| {
        use enigo::Keyboard;
        let click = |enigo: &mut enigo::Enigo, k: enigo::Key| {
            enigo
                .key(k, enigo::Direction::Click)
                .map_err(|e| format!("Volume key failed: {e}"))
        };
        if reset {
            for _ in 0..50 {
                click(enigo, enigo::Key::VolumeDown)?;
            }
        }
        let key = if presses >= 0 {
            enigo::Key::VolumeUp
        } else {
            enigo::Key::VolumeDown
        };
        for _ in 0..presses.unsigned_abs() {
            click(enigo, key)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(json: &str) -> RawIntent {
        serde_json::from_str(json).expect("valid intent json")
    }

    #[test]
    fn youtube_play_reads_the_browser_from_the_words_not_the_fields() {
        // qwen2.5:3b really did put the browser in "path" here.
        let r = raw(
            r#"{"action":"youtube_play","query":"lofi girl","key":"open_app","path":"chrome"}"#,
        );
        assert_eq!(
            to_action(&r, "Open Chrome and play lofi girl on YouTube.", true),
            Action::YoutubePlay {
                query: "lofi girl".into(),
                browser: Some(Browser::Chrome)
            }
        );
    }

    #[test]
    fn simple_commands_map_to_local_actions() {
        assert_eq!(
            to_action(
                &raw(r#"{"action":"open_app","app":"notepad"}"#),
                "Open Notepad.",
                true
            ),
            Action::OpenApp("notepad".into())
        );
        assert_eq!(
            to_action(
                &raw(r#"{"action":"open_folder","path":"downloads"}"#),
                "Open downloads.",
                true
            ),
            Action::OpenFolder("downloads".into())
        );
        assert_eq!(
            to_action(
                &raw(r#"{"action":"volume","direction":"down"}"#),
                "Volume down.",
                true
            ),
            Action::Volume(VolumeChange::By(-DEFAULT_VOLUME_STEP))
        );
        assert_eq!(
            to_action(
                &raw(r#"{"action":"volume","direction":"set","level":250}"#),
                "set volume to 250",
                true
            ),
            Action::Volume(VolumeChange::Set(100)),
            "levels clamp to 100"
        );
    }

    #[test]
    fn spoken_words_fix_the_skip_previous_mixup() {
        // The model once answered "previous" for "skip this song".
        assert_eq!(
            to_action(
                &raw(r#"{"action":"media","key":"previous"}"#),
                "Skip this song.",
                true
            ),
            Action::Media(MediaKey::Next)
        );
        assert_eq!(
            to_action(
                &raw(r#"{"action":"volume","direction":"down"}"#),
                "Mute.",
                true
            ),
            Action::Media(MediaKey::Mute)
        );
    }

    #[test]
    fn agent_uses_the_users_own_words_and_ignores_small_talk() {
        // The model paraphrased this from its examples once.
        let r = raw(
            r#"{"action":"agent","task":"Send a WhatsApp message to Amma saying I'll be late"}"#,
        );
        assert_eq!(
            to_action(
                &r,
                "Send a WhatsApp message to Amma saying I'm coming home.",
                true
            ),
            Action::Agent("Send a WhatsApp message to Amma saying I'm coming home".into())
        );
        let chat = raw(r#"{"action":"agent","task":"hey how are you doing today"}"#);
        assert_eq!(
            to_action(&chat, "Hey, how are you doing today?", true),
            Action::None
        );
        assert_eq!(
            to_action(&r, "Send a WhatsApp message", false),
            Action::None,
            "agent off"
        );
        let long = raw(r#"{"action":"agent","task":"x"}"#);
        assert_eq!(
            to_action(
                &long,
                "Hey, find me the cheapest flight to Dubai next week",
                true
            ),
            Action::Agent("Hey, find me the cheapest flight to Dubai next week".into()),
            "a real task that starts with 'hey' still goes to the agent"
        );
    }

    #[test]
    fn urls_are_web_only_and_get_a_scheme() {
        assert_eq!(
            normalize_web_url("github.com").as_deref(),
            Some("https://github.com/")
        );
        assert_eq!(
            normalize_web_url("https://www.youtube.com").as_deref(),
            Some("https://www.youtube.com/")
        );
        assert_eq!(normalize_web_url("file:///C:/Windows/System32"), None);
        assert_eq!(normalize_web_url("javascript:alert(1)"), None);
        assert_eq!(normalize_web_url("C:\\Windows"), None);
        assert_eq!(normalize_web_url("not a url"), None);
        let r = raw(r#"{"action":"open_url","url":"https://www.facebook.com","path":"Facebook"}"#);
        assert_eq!(
            to_action(&r, "Go to Facebook.", true),
            Action::OpenUrl {
                url: "https://www.facebook.com/".into(),
                browser: None
            }
        );
    }

    #[test]
    fn live_failure_url_with_glued_json_field_still_opens_youtube_in_chrome() {
        // Seen live 2026-11-18 from qwen2.5:3b.
        let r = raw(r#"{"action":"open_url","url":"https://www.youtube.com\",\"app\":\"chrome"}"#);
        assert_eq!(
            to_action(&r, "open Chrome and go to YouTube.", true),
            Action::OpenUrl {
                url: "https://www.youtube.com/".into(),
                browser: Some(Browser::Chrome)
            }
        );
    }

    #[test]
    fn live_failure_open_app_browser_with_named_site_opens_the_site() {
        // Seen live: the model picked open_app chrome and dropped YouTube.
        let r = raw(r#"{"action":"open_app","app":"chrome","url":"https://www.youtube.com"}"#);
        assert_eq!(
            to_action(&r, "Go to Chrome and open up YouTube.", true),
            Action::OpenUrl {
                url: "https://www.youtube.com/".into(),
                browser: Some(Browser::Chrome)
            }
        );
        // Even with no url field, the site is taken from the user's words.
        let r = raw(r#"{"action":"open_app","app":"chrome"}"#);
        assert_eq!(
            to_action(&r, "open chrome and go to gmail", true),
            Action::OpenUrl {
                url: "https://mail.google.com/".into(),
                browser: Some(Browser::Chrome)
            }
        );
        // A browser alone still just opens the browser.
        let r = raw(r#"{"action":"open_app","app":"chrome"}"#);
        assert_eq!(
            to_action(&r, "open chrome", true),
            Action::OpenApp("chrome".into())
        );
    }

    #[test]
    fn invented_youtube_links_become_play_the_top_video() {
        // Real qwen2.5:3b outputs, 2026-11-18.
        let r = raw(
            r#"{"action":"open_url","url":"https://www.youtube.com/user/MrBeast600/videos","key":"open"}"#,
        );
        assert_eq!(
            to_action(&r, "go to YouTube and open up MrBeast video", true),
            Action::YoutubePlay {
                query: "MrBeast".into(),
                browser: None
            }
        );
        let r = raw(
            r#"{"action":"open_url","url":"https://www.youtube.com/watch?v=mrbeast","key":"youtube"}"#,
        );
        assert_eq!(
            to_action(&r, "go to youtube and open mr beast video in chrome", true),
            Action::YoutubePlay {
                query: "mr beast".into(),
                browser: Some(Browser::Chrome)
            }
        );
        // The YouTube home page is still just opened.
        let r = raw(r#"{"action":"open_url","url":"https://www.youtube.com"}"#);
        assert_eq!(
            to_action(&r, "go to youtube", true),
            Action::OpenUrl {
                url: "https://www.youtube.com/".into(),
                browser: None
            }
        );
    }

    #[test]
    fn video_queries_drop_filler_words() {
        assert_eq!(
            video_query_from("Go to YouTube and open up MrBeast video.").as_deref(),
            Some("MrBeast")
        );
        assert_eq!(
            video_query_from("watch the new Marvel trailer").as_deref(),
            Some("new Marvel trailer")
        );
        assert_eq!(video_query_from("open youtube"), None);
        assert!(is_youtube_deep_link("https://www.youtube.com/watch?v=abc"));
        assert!(!is_youtube_deep_link("https://www.youtube.com/"));
        assert!(!is_youtube_deep_link("https://github.com/x"));
    }

    #[test]
    fn pill_labels_read_naturally() {
        let open_yt = Action::OpenUrl {
            url: "https://www.youtube.com/".into(),
            browser: Some(Browser::Chrome),
        };
        assert_eq!(
            describe_running(&open_yt),
            "Opening YouTube in Chrome\u{2026}"
        );
        assert_eq!(describe_done(&open_yt), "Opened YouTube in Chrome");
        let play = Action::YoutubePlay {
            query: "lofi girl".into(),
            browser: None,
        };
        assert_eq!(
            describe_running(&play),
            "Finding \u{201c}lofi girl\u{201d} on YouTube\u{2026}"
        );
        assert_eq!(
            describe_done(&Action::OpenApp("notepad".into())),
            "Opened Notepad"
        );
        assert_eq!(
            describe_done(&Action::Volume(VolumeChange::By(-10))),
            "Volume down"
        );
        assert_eq!(site_label("https://example.org/x"), "example.org");
    }

    #[test]
    fn a_site_named_as_an_app_opens_the_site() {
        let r = raw(r#"{"action":"open_app","app":"YouTube"}"#);
        assert_eq!(
            to_action(&r, "open youtube", true),
            Action::OpenUrl {
                url: "https://www.youtube.com/".into(),
                browser: None
            }
        );
        // Whole words only: "googled" or "youtuber" are not sites.
        assert_eq!(known_site_in("i googled it"), None);
        assert_eq!(known_site_in("a famous youtuber"), None);
        assert_eq!(
            known_site_in("Open Google Maps").as_deref(),
            Some("https://maps.google.com/")
        );
    }

    #[test]
    fn searches_build_encoded_urls() {
        assert_eq!(
            google_search_url("best laptops & tablets"),
            "https://www.google.com/search?q=best+laptops+%26+tablets"
        );
        assert_eq!(
            youtube_search_url("lofi girl"),
            "https://www.youtube.com/results?search_query=lofi+girl"
        );
        let r = raw(r#"{"action":"web_search","query":"flutter","site":"youtube"}"#);
        assert_eq!(
            to_action(&r, "search youtube for flutter", true),
            Action::OpenUrl {
                url: youtube_search_url("flutter"),
                browser: None
            }
        );
    }

    #[test]
    fn first_video_id_comes_from_the_results_page() {
        let html = r#"..."videoRenderer":{"videoId":"jfKfPfyJRdk","thumbnail"...,"videoId":"aaaaaaaaaaa"..."#;
        assert_eq!(first_video_id(html).as_deref(), Some("jfKfPfyJRdk"));
        assert_eq!(first_video_id("no videos here"), None);
        assert_eq!(
            youtube_watch_url("jfKfPfyJRdk"),
            "https://www.youtube.com/watch?v=jfKfPfyJRdk"
        );
    }

    #[test]
    fn start_menu_matching_prefers_exact_then_prefix() {
        assert_eq!(match_score("Spotify", "spotify"), 100);
        assert_eq!(match_score("Spotify Premium", "spotify"), 80);
        assert_eq!(match_score("Adobe Photoshop 2026", "photoshop"), 70);
        assert_eq!(match_score("Visual Studio Code", "studio code"), 60);
        assert_eq!(match_score("OBS Studio", "obs"), 80);
        assert_eq!(match_score("Notepad", "spotify"), 0);
        assert_eq!(known_app_target("Chrome"), Some("chrome"));
        assert_eq!(known_app_target("the calculator"), Some("calc"));
        assert_eq!(
            known_app_target("Spotify"),
            None,
            "store apps go through the start menu"
        );
    }

    #[test]
    fn folders_resolve_under_home_and_unknown_ones_are_refused() {
        let home = Path::new(r"C:\Users\pasi");
        assert_eq!(
            resolve_folder("downloads", home),
            Some(home.join("Downloads"))
        );
        assert_eq!(
            resolve_folder("my documents", home),
            Some(home.join("Documents"))
        );
        assert_eq!(
            resolve_folder("pictures folder", home),
            Some(home.join("Pictures"))
        );
        assert_eq!(resolve_folder("secret stuff", home), None);
    }

    #[test]
    fn volume_turns_into_key_presses() {
        assert_eq!(volume_presses(VolumeChange::By(-10)), (false, -5));
        assert_eq!(volume_presses(VolumeChange::Set(40)), (true, 20));
    }

    #[test]
    fn ollama_root_strips_the_openai_suffix() {
        assert_eq!(
            ollama_root("http://localhost:11434/v1"),
            "http://localhost:11434"
        );
        assert_eq!(
            ollama_root("http://localhost:11434/v1/"),
            "http://localhost:11434"
        );
    }

    /// Live check against the real local model and YouTube. Needs Ollama with
    /// qwen2.5:3b running and internet, so it is opt-in:
    /// `cargo test --lib voice_commands::tests::live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_router_understands_the_target_phrases() {
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let cases: [(&str, fn(&Action) -> bool); 6] = [
            (
                "Open Chrome and play lofi girl on YouTube.",
                |a| matches!(a, Action::YoutubePlay { browser: Some(Browser::Chrome), query } if query.to_lowercase().contains("lofi")),
            ),
            (
                "Volume down.",
                |a| matches!(a, Action::Volume(VolumeChange::By(n)) if *n < 0),
            ),
            (
                "Open downloads.",
                |a| matches!(a, Action::OpenFolder(p) if p.to_lowercase().contains("download")),
            ),
            (
                "Open Notepad.",
                |a| matches!(a, Action::OpenApp(n) if n.to_lowercase() == "notepad"),
            ),
            (
                "Find the cheapest flight from Colombo to Singapore next Friday.",
                |a| matches!(a, Action::Agent(t) if t.contains("Colombo to Singapore")),
            ),
            ("Hey, how are you doing today?", |a| *a == Action::None),
        ];
        let mut failures = Vec::new();
        for (phrase, ok) in cases {
            let started = Instant::now();
            let raw = rt
                .block_on(classify_with(
                    "http://localhost:11434/v1",
                    DEFAULT_INTENT_MODEL,
                    phrase,
                ))
                .expect("Ollama answered");
            let action = to_action(&raw, phrase, true);
            println!(
                "[{:.2}s] {phrase:<64} -> {action:?}",
                started.elapsed().as_secs_f32()
            );
            if !ok(&action) {
                failures.push(phrase);
            }
        }
        let started = Instant::now();
        let id = rt.block_on(find_youtube_video("lofi girl"));
        println!(
            "[{:.2}s] YouTube top result for 'lofi girl' -> {id:?}",
            started.elapsed().as_secs_f32()
        );
        assert!(id.is_some(), "found a lofi girl video");
        assert!(failures.is_empty(), "misread: {failures:?}");
    }

    #[test]
    fn unknown_or_empty_intents_do_nothing() {
        assert_eq!(
            to_action(&raw(r#"{"action":"none"}"#), "the quick brown fox", true),
            Action::None
        );
        assert_eq!(
            to_action(&raw(r#"{"action":"open_app"}"#), "open", true),
            Action::None
        );
        assert_eq!(
            to_action(&raw(r#"{"action":"format_disk"}"#), "format my disk", true),
            Action::None
        );
    }
}
