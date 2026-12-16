//! User settings in %APPDATA%\NotchIsland\config.toml. Saved edits apply live.

use std::path::PathBuf;

use serde::Deserialize;
use windows::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_NOTIFY_CHANGE_LAST_WRITE, FindFirstChangeNotificationW, FindNextChangeNotification};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::HSTRING;

use crate::log;

const TEMPLATE: &str = r##"# Notch Island settings. Save this file and changes apply instantly.

[look]
# Equaliser colour: "auto" takes it from the album art, or a hex colour like "#ff5a0a".
accent = "auto"
# Soft shadow under the notch.
shadow = true
# Overall size, 0.75 to 1.5.
size = 1.0
# Equaliser bars: "live" moves with the music, "classic" loops, "off" hides them.
eq = "live"

[motion]
# Spring feel. Lower damping = more bounce (0.3 to 1.0). Longer period = slower (30 to 300 ms).
damping = 0.72
period_ms = 85
# Grow slightly when the mouse is over the notch.
hover_grow = true

[behavior]
# Open the notch just by hovering, instead of clicking.
open_on_hover = false
# How long the open notch waits after the mouse leaves before closing.
collapse_delay_ms = 450
# Hide while a fullscreen app, game or presentation is in front.
hide_in_fullscreen = true
# Shrink to a thin line at the top edge when nothing is happening, so it never covers tabs or title bars.
# Hover the line to bring the notch back. Track changes, volume and pop-ins still show in full.
retract = true
# How long the notch stays out after the last activity before shrinking.
retract_after_ms = 4000

[osd]
# Show volume changes in the notch and hide the Windows volume pop-up.
volume = true
# Show screen brightness changes in the notch (laptop screens).
brightness = true
# Scroll over the notch to change the volume.
scroll_volume = true
# Volume step per key press or scroll notch, in percent.
step_percent = 2

[monitor]
# CPU, RAM and GPU page in the open notch. Click the dots at the bottom or swipe sideways to switch pages.
enabled = true
# Show CPU, RAM and GPU load in the closed pill next to the clock.
pill = true
# How often the pill readings refresh, in seconds (each shows the average over that time).
pill_refresh_s = 5

[activities]
# Pop-in when the charger is plugged in or out.
charging = true
# Warn at 20% and 10% battery.
low_battery = true
# Pop-in when Windows switches the sound output (e.g. Bluetooth headphones connect).
audio_device = true
# Pop-in when a download lands in your Downloads folder. Click it to open the file, right-click to show it in its folder.
downloads = true

[dock]
# A floating dock at the bottom of the screen: pinned apps, then running ones, with a dot under open apps.
enabled = true
# Pinned apps, in order. Each one is an .exe name (found like the Run box does), a full .exe path,
# or an app ID from shell:AppsFolder for Store apps (e.g. "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App").
pinned = ["explorer.exe", "msedge.exe", "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"]
# Icon size, 32 to 72.
icon_size = 48
# How big icons grow under the pointer: 1.0 turns it off, up to 2.0.
magnification = 1.6
# When the dock gets out of the way: "smart" slides it away only while the active window overlaps it,
# "always" keeps it hidden until you rest the pointer on the bottom edge of the screen, "never" keeps it up.
auto_hide = "smart"
# Hide the Windows taskbar while the dock runs. It comes back when Notch Island quits, even after a crash.
# Its tray icons move into the open notch (see [tray]); right-click an empty part of the dock for this app's menu.
hide_taskbar = false
# Keep maximised windows above the dock: they stop at its top edge instead of going under it,
# the way they stop at the taskbar.
reserve_space = false

[tray]
# Other apps' tray icons (Discord, Steam, OneDrive...) with Wi-Fi, volume, battery and notifications, in a row
# along the bottom of the open notch. Click an icon as you would on the taskbar; right-click for its menu.
# Explorer's own tray keeps working alongside.
enabled = true

[saylo]
# Show Saylo's dictation in the notch (a live mic meter while you talk, then its progress) instead of
# Saylo's own floating pill. Saylo falls back to its pill whenever the notch is hidden or this is off.
enabled = true
"##;

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Config {
    pub look: Look,
    pub motion: Motion,
    pub behavior: Behavior,
    pub osd: Osd,
    pub activities: Activities,
    pub monitor: MonitorCfg,
    pub dock: DockCfg,
    pub tray: TrayCfg,
    pub saylo: SayloCfg,
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct SayloCfg {
    pub enabled: bool,
}

impl Default for SayloCfg {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct DockCfg {
    pub enabled: bool,
    pub pinned: Vec<String>,
    pub icon_size: f32,
    pub magnification: f32,
    pub auto_hide: HideSetting,
    pub hide_taskbar: bool,
    pub reserve_space: bool,
}

/// `auto_hide` as written: older files have true/false, newer ones a mode name.
#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(untagged)]
pub enum HideSetting {
    Flag(bool),
    Mode(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HideMode {
    Never,
    Always,
    /// Only while the active window overlaps the dock.
    Smart,
}

impl HideSetting {
    pub fn mode(&self) -> HideMode {
        match self {
            Self::Flag(true) => HideMode::Always,
            Self::Flag(false) => HideMode::Never,
            Self::Mode(m) => match m.trim().to_ascii_lowercase().as_str() {
                "always" | "on" | "true" => HideMode::Always,
                "never" | "off" | "false" => HideMode::Never,
                _ => HideMode::Smart,
            },
        }
    }
}

impl Default for DockCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            pinned: ["explorer.exe", "msedge.exe", "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"]
                .map(String::from)
                .to_vec(),
            icon_size: 48.0,
            magnification: 1.6,
            auto_hide: HideSetting::Mode("smart".into()),
            hide_taskbar: false,
            reserve_space: false,
        }
    }
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct TrayCfg {
    pub enabled: bool,
}

impl Default for TrayCfg {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct MonitorCfg {
    pub enabled: bool,
    pub pill: bool,
    pub pill_refresh_s: u32,
}

impl Default for MonitorCfg {
    fn default() -> Self {
        Self { enabled: true, pill: true, pill_refresh_s: 5 }
    }
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Activities {
    pub charging: bool,
    pub low_battery: bool,
    pub audio_device: bool,
    pub downloads: bool,
}

impl Default for Activities {
    fn default() -> Self {
        Self { charging: true, low_battery: true, audio_device: true, downloads: true }
    }
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Look {
    pub accent: String,
    pub shadow: bool,
    pub size: f32,
    pub eq: String,
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Motion {
    pub damping: f32,
    pub period_ms: u32,
    pub hover_grow: bool,
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Behavior {
    pub open_on_hover: bool,
    pub collapse_delay_ms: u32,
    pub hide_in_fullscreen: bool,
    pub retract: bool,
    pub retract_after_ms: u32,
}

#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Osd {
    pub volume: bool,
    pub brightness: bool,
    pub scroll_volume: bool,
    pub step_percent: u32,
}

impl Default for Osd {
    fn default() -> Self {
        Self { volume: true, brightness: true, scroll_volume: true, step_percent: 2 }
    }
}

impl Default for Look {
    fn default() -> Self {
        Self { accent: "auto".into(), shadow: true, size: 1.0, eq: "live".into() }
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self { damping: 0.72, period_ms: 85, hover_grow: true }
    }
}

impl Default for Behavior {
    fn default() -> Self {
        Self { open_on_hover: false, collapse_delay_ms: 450, hide_in_fullscreen: true, retract: true, retract_after_ms: 4000 }
    }
}

impl Config {
    /// Reads the file, creating it from the template on first run. Bad values are clamped;
    /// a file that fails to parse keeps the last good config.
    pub fn load(previous: Option<&Config>) -> Config {
        let path = path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&path, TEMPLATE);
                TEMPLATE.to_string()
            }
        };
        // Older files predate newer sections: append any missing ones so every option stays discoverable.
        let missing: Vec<&str> = template_sections().filter(|(name, _)| !text.contains(name)).map(|(_, body)| body).collect();
        let merged = if missing.is_empty() { text.clone() } else { format!("{}\n\n{}\n", text.trim_end(), missing.join("\n\n")) };
        // ...and keys added to sections that already exist.
        let merged = add_missing_keys(&merged);
        if merged != text {
            let _ = std::fs::write(&path, &merged);
        }
        let text = merged;
        match toml::from_str::<Config>(&text) {
            Ok(c) => c.clamped(),
            Err(e) => {
                log::error(&format!("config.toml: {e}"));
                previous.cloned().unwrap_or_default()
            }
        }
    }

    fn clamped(mut self) -> Self {
        self.look.size = self.look.size.clamp(0.75, 1.5);
        self.motion.damping = self.motion.damping.clamp(0.3, 1.0);
        self.motion.period_ms = self.motion.period_ms.clamp(30, 300);
        self.behavior.collapse_delay_ms = self.behavior.collapse_delay_ms.clamp(0, 5000);
        self.behavior.retract_after_ms = self.behavior.retract_after_ms.clamp(1000, 60_000);
        self.osd.step_percent = self.osd.step_percent.clamp(1, 20);
        self.monitor.pill_refresh_s = self.monitor.pill_refresh_s.clamp(1, 60);
        self.dock.icon_size = self.dock.icon_size.clamp(32.0, 72.0).round();
        self.dock.magnification = self.dock.magnification.clamp(1.0, 2.0);
        self
    }

    pub fn eq_mode(&self) -> EqMode {
        match self.look.eq.trim().to_ascii_lowercase().as_str() {
            "classic" => EqMode::Classic,
            "off" => EqMode::Off,
            _ => EqMode::Live,
        }
    }

    /// The fixed accent, or None for "auto".
    pub fn accent(&self) -> Option<[u8; 3]> {
        let hex = self.look.accent.trim().trim_start_matches('#');
        if hex.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(hex, 16).ok()?;
        Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
    }
}

/// Rewrites `dock.pinned` in the settings file, leaving every other line (and comment) as it was.
/// The file watcher then reloads it like any other edit.
pub fn write_dock_pins(pins: &[String]) -> std::io::Result<()> {
    let path = path();
    let text = std::fs::read_to_string(&path)?;
    std::fs::write(&path, with_dock_pins(&text, pins))
}

fn with_dock_pins(text: &str, pins: &[String]) -> String {
    let crlf = text.contains("\r\n");
    let nl = if crlf { "\r\n" } else { "\n" };
    let mut value = String::from("pinned = [");
    for p in pins {
        value.push_str(nl);
        value.push_str("    ");
        value.push_str(&toml_string(p));
        value.push(',');
    }
    value.push_str(nl);
    value.push(']');

    let lines: Vec<&str> = text.lines().collect();
    let Some(header) = lines.iter().position(|l| l.trim() == "[dock]") else {
        return format!("{}{nl}{nl}[dock]{nl}{value}{nl}", text.trim_end());
    };
    let section_end = lines[header + 1..].iter().position(|l| l.trim_start().starts_with('[') && !l.trim_start().starts_with("[[")).map_or(lines.len(), |i| header + 1 + i);
    let key = (header + 1..section_end).find(|&i| lines[i].split_once('=').is_some_and(|(k, _)| k.trim() == "pinned"));
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match key {
        Some(start) => {
            // The array may span lines: find where its brackets balance, ignoring brackets inside strings.
            let mut depth = 0i32;
            let mut end = start;
            'scan: for (i, line) in lines.iter().enumerate().skip(start) {
                let body = if i == start { line.split_once('=').map_or("", |(_, v)| v) } else { line };
                let mut quote: Option<char> = None;
                let mut escaped = false;
                for ch in body.chars() {
                    match quote {
                        Some(q) => {
                            if q == '"' && ch == '\\' && !escaped {
                                escaped = true;
                                continue;
                            }
                            if ch == q && !escaped {
                                quote = None;
                            }
                            escaped = false;
                        }
                        None => match ch {
                            '"' | '\'' => quote = Some(ch),
                            '#' => break,
                            '[' => depth += 1,
                            ']' => {
                                depth -= 1;
                                if depth <= 0 {
                                    end = i;
                                    break 'scan;
                                }
                            }
                            _ => {}
                        },
                    }
                }
                end = i;
                // Not an array (or a broken one): just this line.
                if depth <= 0 {
                    break;
                }
            }
            out.splice(start..=end, [value]);
        }
        None => out.insert(header + 1, value),
    }
    let mut joined = out.join(nl);
    if text.ends_with('\n') {
        joined.push_str(nl);
    }
    joined
}

/// Sets one `key = value` in `[table]` (the value already a TOML literal), keeping every other line and
/// comment. The file watcher then reloads it like any other edit.
pub fn write_value(table: &str, key: &str, literal: &str) -> std::io::Result<()> {
    let path = path();
    let text = std::fs::read_to_string(&path)?;
    std::fs::write(&path, with_value(&text, table, key, literal))
}

fn with_value(text: &str, table: &str, key: &str, literal: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let header = format!("[{table}]");
    let entry = format!("{key} = {literal}");
    let Some(start) = lines.iter().position(|l| l.trim() == header) else {
        let mut out = text.trim_end().to_string();
        out.push_str(&format!("{nl}{nl}{header}{nl}{entry}{nl}"));
        return out;
    };
    let end = lines.iter().skip(start + 1).position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| start + 1 + i);
    let is_key = |l: &str| l.trim_start().strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='));
    match (start + 1..end).find(|&i| is_key(&lines[i])) {
        Some(i) => lines[i] = entry,
        None => lines.insert(start + 1, entry),
    }
    let mut joined = lines.join(nl);
    if text.ends_with('\n') {
        joined.push_str(nl);
    }
    joined
}

/// A literal string when possible, so Windows paths stay readable without doubled backslashes.
pub fn toml_string(s: &str) -> String {
    if !s.contains('\'') && !s.contains('\n') {
        format!("'{s}'")
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// (header, full section text) for each `[section]` in the template.
fn template_sections() -> impl Iterator<Item = (&'static str, &'static str)> {
    let starts: Vec<usize> = TEMPLATE.match_indices("\n[").map(|(i, _)| i + 1).collect();
    starts.clone().into_iter().enumerate().map(move |(n, start)| {
        let end = starts.get(n + 1).map_or(TEMPLATE.len(), |&e| e);
        let body = TEMPLATE[start..end].trim_end();
        let header = &body[..body.find('\n').unwrap_or(body.len())];
        (header, body)
    })
}

/// Inserts template keys (with their comments) that an existing section lacks, right under its header.
fn add_missing_keys(text: &str) -> String {
    let has_key = |text: &str, key: &str| text.lines().any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key));
    let mut out = text.to_string();
    for (header, body) in template_sections() {
        // Byte index just past the header line, newline included (works for CRLF files too).
        let Some(at) = out
            .split_inclusive('\n')
            .scan(0, |pos, l| {
                *pos += l.len();
                Some((*pos, l))
            })
            .find(|(_, l)| l.trim() == header)
            .map(|(end, _)| end)
        else {
            continue;
        };
        let (mut block, mut comments) = (String::new(), String::new());
        for line in body.lines().skip(1) {
            if line.starts_with('#') {
                comments.push_str(line);
                comments.push('\n');
                continue;
            }
            if let Some((key, _)) = line.split_once('=')
                && !has_key(&out, key.trim())
            {
                block.push_str(&comments);
                block.push_str(line);
                block.push('\n');
            }
            comments.clear();
        }
        if !block.is_empty() {
            if !out[..at].ends_with('\n') {
                out.insert(at, '\n');
                out.insert_str(at + 1, &block);
            } else {
                out.insert_str(at, &block);
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EqMode {
    Live,
    Classic,
    Off,
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("NotchIsland").join("config.toml")
}

/// Posts `msg` to `hwnd` whenever something in the config folder is written.
/// One parked thread on a kernel wait: no polling.
pub fn watch(hwnd: HWND, msg: u32) {
    let Some(dir) = path().parent().map(|d| d.to_path_buf()) else { return };
    let target = hwnd.0 as isize;
    let spawned = std::thread::Builder::new().name("config-watch".into()).spawn(move || unsafe {
        let handle = match FindFirstChangeNotificationW(&HSTRING::from(dir.as_os_str()), false, FILE_NOTIFY_CHANGE_LAST_WRITE) {
            Ok(h) => h,
            Err(e) => return log::error(&format!("config watch: {e:?}")),
        };
        while WaitForSingleObject(handle, INFINITE) == WAIT_OBJECT_0 {
            let _ = PostMessageW(Some(HWND(target as *mut _)), msg, WPARAM(0), LPARAM(0));
            if FindNextChangeNotification(handle).is_err() {
                break;
            }
        }
    });
    if let Err(e) = spawned {
        log::error(&format!("config watch thread: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_new_keys_to_an_old_section() {
        let old = "[behavior]\r\nopen_on_hover = true\r\n\r\n[osd]\r\nvolume = false\r\n";
        let new = add_missing_keys(old);
        assert!(new.contains("retract = true"));
        assert!(new.contains("open_on_hover = true"), "keeps the user's values");
        assert!(new.contains("volume = false"));
        let c: Config = toml::from_str(&new).unwrap();
        assert!(c.behavior.open_on_hover && c.behavior.retract && !c.osd.volume);
        assert_eq!(add_missing_keys(&new), new, "second pass changes nothing");
    }

    #[test]
    fn single_values_are_rewritten_in_place() {
        let text = "# top\n[look]\n# size comment\nsize = 1.0\nshadow = true\n\n[motion]\nsize = 9\n";
        let out = with_value(text, "look", "size", "1.25");
        assert_eq!(out, "# top\n[look]\n# size comment\nsize = 1.25\nshadow = true\n\n[motion]\nsize = 9\n");
        // A key the section lacks goes right under its header; a missing section is appended.
        let out = with_value(text, "motion", "damping", "0.5");
        assert!(out.contains("[motion]\ndamping = 0.5\nsize = 9"));
        let out = with_value(text, "tray", "enabled", "false");
        assert!(out.ends_with("[tray]\nenabled = false\n"));
        // Keys that merely start the same are left alone.
        let out = with_value("[a]\nsize_x = 1\nsize = 2\n", "a", "size", "3");
        assert_eq!(out, "[a]\nsize_x = 1\nsize = 3\n");
        let crlf = with_value("[a]\r\nk = 1\r\n", "a", "k", "2");
        assert_eq!(crlf, "[a]\r\nk = 2\r\n");
        assert_eq!(toml::from_str::<Config>(&with_value(TEMPLATE, "dock", "auto_hide", &toml_string("never"))).unwrap().dock.auto_hide.mode(), HideMode::Never);
    }

    #[test]
    fn dock_pins_are_rewritten_in_place() {
        let text = "[look]\nsize = 1.0\n\n[dock]\n# keep me\npinned = [\"a.exe\",\n  'c:\\x]y.exe', # note\n]\nauto_hide = true\n";
        let pins = vec!["b.exe".to_string(), r"c:\it's\z.exe".to_string()];
        let out = with_dock_pins(text, &pins);
        assert!(out.contains("# keep me") && out.contains("auto_hide = true") && out.contains("size = 1.0"));
        let c: Config = toml::from_str(&out).unwrap();
        assert_eq!(c.dock.pinned, pins);
        assert_eq!(c.dock.auto_hide.mode(), HideMode::Always);
        assert_eq!(with_dock_pins(&out, &pins), out, "idempotent");
        let one_line = with_dock_pins("[dock]\r\npinned = [\"x\"]\r\nenabled = true\r\n", &pins);
        let c: Config = toml::from_str(&one_line).unwrap();
        assert_eq!(c.dock.pinned, pins);
        assert!(one_line.contains("\r\n"));
    }

    #[test]
    fn auto_hide_reads_old_and_new_values() {
        let read = |v: &str| toml::from_str::<Config>(&format!("[dock]\nauto_hide = {v}\n")).unwrap().dock.auto_hide.mode();
        assert_eq!(read("true"), HideMode::Always);
        assert_eq!(read("false"), HideMode::Never);
        assert_eq!(read("\"smart\""), HideMode::Smart);
        assert_eq!(read("\"Always\""), HideMode::Always);
        assert_eq!(Config::default().dock.auto_hide.mode(), HideMode::Smart);
    }

    #[test]
    fn template_is_complete() {
        assert_eq!(add_missing_keys(TEMPLATE), TEMPLATE);
    }
}
