//! Every setting the window offers: where it lives in config.toml, how it reads, and how it's edited.
//! The ranges match `Config::clamped`, so anything the window writes loads back unchanged.

use crate::config::{Config, HideMode, toml_string};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PageId {
    General,
    Appearance,
    Notch,
    Activities,
    Monitor,
    Dock,
    Tray,
    About,
}

pub const PAGES: [(PageId, &str); 8] = [
    (PageId::General, "General"),
    (PageId::Appearance, "Appearance"),
    (PageId::Notch, "Notch"),
    (PageId::Activities, "Live activities"),
    (PageId::Monitor, "System monitor"),
    (PageId::Dock, "Dock"),
    (PageId::Tray, "Tray"),
    (PageId::About, "About"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    /// 1.25×
    Times,
    /// Two decimals, no unit.
    Plain,
    Ms,
    /// Stored in milliseconds, shown in seconds.
    MsAsSeconds,
    Seconds,
    Percent,
    Px,
}

pub enum Kind {
    Toggle(fn(&Config) -> bool),
    Slider { get: fn(&Config) -> f64, min: f64, max: f64, step: f64, unit: Unit },
    /// (value written to the file, label on the button)
    Choice { get: fn(&Config) -> String, options: &'static [(&'static str, &'static str)] },
    /// "auto" or a hex colour, picked from swatches.
    Accent,
}

pub struct Item {
    pub page: PageId,
    pub group: &'static str,
    pub table: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

/// The accent swatches after "Auto": (hex, colour).
pub const ACCENTS: [(&str, [u8; 3]); 7] = [
    ("#ff5a0a", [255, 90, 10]),
    ("#ff375f", [255, 55, 95]),
    ("#bf5af2", [191, 90, 242]),
    ("#0a84ff", [10, 132, 255]),
    ("#30d158", [48, 209, 88]),
    ("#ffd60a", [255, 214, 10]),
    ("#ffffff", [255, 255, 255]),
];

const fn toggle(page: PageId, group: &'static str, table: &'static str, key: &'static str, label: &'static str, help: &'static str, get: fn(&Config) -> bool) -> Item {
    Item { page, group, table, key, label, help, kind: Kind::Toggle(get) }
}

#[allow(clippy::too_many_arguments)]
const fn slider(
    page: PageId,
    group: &'static str,
    table: &'static str,
    key: &'static str,
    label: &'static str,
    help: &'static str,
    get: fn(&Config) -> f64,
    (min, max, step): (f64, f64, f64),
    unit: Unit,
) -> Item {
    Item { page, group, table, key, label, help, kind: Kind::Slider { get, min, max, step, unit } }
}

use PageId::*;

pub static ITEMS: &[Item] = &[
    // Appearance
    Item { page: Appearance, group: "Look", table: "look", key: "accent", label: "Accent colour", help: "Equaliser colour. Auto matches the album art.", kind: Kind::Accent },
    slider(Appearance, "Look", "look", "size", "Size", "Overall size of the notch.", |c| c.look.size as f64, (0.75, 1.5, 0.05), Unit::Times),
    toggle(Appearance, "Look", "look", "shadow", "Soft shadow", "A shadow under the notch.", |c| c.look.shadow),
    Item {
        page: Appearance,
        group: "Look",
        table: "look",
        key: "eq",
        label: "Equaliser",
        help: "Live follows the music, Classic loops, Off hides the bars.",
        kind: Kind::Choice { get: |c| c.look.eq.trim().to_ascii_lowercase(), options: &[("live", "Live"), ("classic", "Classic"), ("off", "Off")] },
    },
    slider(Appearance, "Motion", "motion", "damping", "Spring damping", "Lower is bouncier.", |c| c.motion.damping as f64, (0.3, 1.0, 0.01), Unit::Plain),
    slider(Appearance, "Motion", "motion", "period_ms", "Spring speed", "One swing of the spring. Longer is slower.", |c| c.motion.period_ms as f64, (30.0, 300.0, 5.0), Unit::Ms),
    toggle(Appearance, "Motion", "motion", "hover_grow", "Grow on hover", "The notch grows slightly under the pointer.", |c| c.motion.hover_grow),
    // Notch
    toggle(Notch, "Opening", "behavior", "open_on_hover", "Open on hover", "Open the notch by resting the pointer on it, without clicking.", |c| c.behavior.open_on_hover),
    slider(Notch, "Opening", "behavior", "collapse_delay_ms", "Close delay", "How long the open notch waits after the pointer leaves.", |c| c.behavior.collapse_delay_ms as f64, (0.0, 3000.0, 50.0), Unit::Ms),
    toggle(Notch, "Opening", "behavior", "hide_in_fullscreen", "Hide in fullscreen", "Out of the way while a game, video or presentation is fullscreen.", |c| c.behavior.hide_in_fullscreen),
    toggle(Notch, "Retract", "behavior", "retract", "Retract to a line", "Shrink to a thin line when nothing is happening, so it never covers tabs.", |c| c.behavior.retract),
    slider(Notch, "Retract", "behavior", "retract_after_ms", "Retract after", "Quiet time before it shrinks.", |c| c.behavior.retract_after_ms as f64, (1000.0, 30000.0, 500.0), Unit::MsAsSeconds),
    toggle(Notch, "Volume and brightness", "osd", "volume", "Volume slider", "Show volume changes in the notch instead of the Windows pop-up.", |c| c.osd.volume),
    toggle(Notch, "Volume and brightness", "osd", "brightness", "Brightness slider", "Show screen brightness changes (laptop screens).", |c| c.osd.brightness),
    toggle(Notch, "Volume and brightness", "osd", "scroll_volume", "Scroll for volume", "Scroll over the notch to change the volume.", |c| c.osd.scroll_volume),
    slider(Notch, "Volume and brightness", "osd", "step_percent", "Volume step", "Change per key press or scroll notch.", |c| c.osd.step_percent as f64, (1.0, 20.0, 1.0), Unit::Percent),
    // Live activities
    toggle(Activities, "Pop-ins", "activities", "charging", "Charger", "When the charger is plugged in or out.", |c| c.activities.charging),
    toggle(Activities, "Pop-ins", "activities", "low_battery", "Low battery", "A warning at 20% and 10%.", |c| c.activities.low_battery),
    toggle(Activities, "Pop-ins", "activities", "audio_device", "Sound output", "When Windows switches to other speakers or headphones.", |c| c.activities.audio_device),
    toggle(Activities, "Pop-ins", "activities", "downloads", "Downloads", "When a file lands in Downloads. Click to open it.", |c| c.activities.downloads),
    toggle(Activities, "Saylo", "saylo", "enabled", "Dictation in the notch", "A live mic meter while Saylo listens, then its progress, in place of Saylo's floating pill.", |c| c.saylo.enabled),
    // System monitor
    toggle(Monitor, "Monitor", "monitor", "enabled", "Monitor page", "CPU, RAM and GPU page in the open notch.", |c| c.monitor.enabled),
    toggle(Monitor, "Monitor", "monitor", "pill", "Readings in the pill", "Show CPU, RAM and GPU load next to the clock.", |c| c.monitor.pill),
    slider(Monitor, "Monitor", "monitor", "pill_refresh_s", "Pill refresh", "Each reading is the average over this time.", |c| c.monitor.pill_refresh_s as f64, (1.0, 60.0, 1.0), Unit::Seconds),
    // Dock
    toggle(Dock, "Dock", "dock", "enabled", "Show the dock", "A floating dock at the bottom of the screen.", |c| c.dock.enabled),
    slider(Dock, "Dock", "dock", "icon_size", "Icon size", "Size of the icons at rest.", |c| c.dock.icon_size as f64, (32.0, 72.0, 2.0), Unit::Px),
    slider(Dock, "Dock", "dock", "magnification", "Magnification", "Growth under the pointer. 1.0× turns it off.", |c| c.dock.magnification as f64, (1.0, 2.0, 0.05), Unit::Times),
    Item {
        page: Dock,
        group: "Dock",
        table: "dock",
        key: "auto_hide",
        label: "Auto-hide",
        help: "Smart hides it only while a window overlaps it.",
        kind: Kind::Choice {
            get: |c| {
                match c.dock.auto_hide.mode() {
                    HideMode::Smart => "smart",
                    HideMode::Always => "always",
                    HideMode::Never => "never",
                }
                .into()
            },
            options: &[("smart", "Smart"), ("always", "Always"), ("never", "Never")],
        },
    },
    toggle(Dock, "Dock", "dock", "reserve_space", "Keep windows above the dock", "Maximised windows stop at the dock's top edge instead of going under it.", |c| c.dock.reserve_space),
    toggle(Dock, "Dock", "dock", "hide_taskbar", "Hide the Windows taskbar", "The dock replaces it. It comes back when Notch Island quits, even after a crash.", |c| c.dock.hide_taskbar),
    // Tray
    toggle(Tray, "Tray", "tray", "enabled", "Tray page", "Other apps' tray icons, network, volume and battery on a page in the open notch.", |c| c.tray.enabled),
];

pub fn items(page: PageId) -> impl Iterator<Item = (usize, &'static Item)> {
    ITEMS.iter().enumerate().filter(move |(_, i)| i.page == page)
}

impl Unit {
    pub fn format(self, v: f64) -> String {
        match self {
            Self::Times => format!("{v:.2}\u{00D7}"),
            Self::Plain => format!("{v:.2}"),
            Self::Ms => format!("{} ms", v.round()),
            Self::MsAsSeconds => format!("{:.1} s", v / 1000.0),
            Self::Seconds => format!("{} s", v.round()),
            Self::Percent => format!("{}%", v.round()),
            Self::Px => format!("{} px", v.round()),
        }
    }
}

/// Snaps to the step grid inside the range.
pub fn snap(v: f64, min: f64, max: f64, step: f64) -> f64 {
    let n = ((v.clamp(min, max) - min) / step).round();
    ((min + n * step) * 1000.0).round() / 1000.0
}

/// The TOML literal for a slider value: whole numbers for integer settings and steps.
pub fn number_literal(v: f64, step: f64) -> String {
    if step.fract() == 0.0 { format!("{}", v.round() as i64) } else { format!("{v:.2}") }
}

pub fn string_literal(s: &str) -> String {
    toml_string(s)
}

/// A friendly name for a pinned entry: "@start" -> "Start", an app ID -> its app name, a path -> its file name.
pub fn pin_label(raw: &str) -> String {
    let tags = [
        ("@start", "Start"),
        ("@search", "Search"),
        ("@taskview", "Task View"),
        ("@downloads", "Downloads"),
        ("@thispc", "This PC"),
        ("@computer", "This PC"),
        ("@recyclebin", "Recycle Bin"),
        ("@controlpanel", "Control Panel"),
        ("@home", "Home"),
    ];
    if let Some((_, name)) = tags.iter().find(|(t, _)| raw.eq_ignore_ascii_case(t)) {
        return name.to_string();
    }
    let raw = raw.trim_start_matches("shell:AppsFolder\\");
    if raw.contains('!') && !raw.contains('\\') {
        // "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App" -> "WindowsTerminal"
        let family = raw.split('!').next().unwrap_or(raw);
        let name = family.split('_').next().unwrap_or(family);
        return name.rsplit('.').next().unwrap_or(name).to_string();
    }
    let name = raw.rsplit(['\\', '/']).next().unwrap_or(raw);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if stem.is_empty() { raw.to_string() } else { stem.to_string() }
}

/// Built-in pins offered as one-click additions.
pub const SPECIALS: [(&str, &str); 6] =
    [("@start", "Start"), ("@search", "Search"), ("@taskview", "Task View"), ("@downloads", "Downloads"), ("@thispc", "This PC"), ("@recyclebin", "Recycle Bin")];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_reads_the_defaults() {
        let c = Config::default();
        for item in ITEMS {
            match &item.kind {
                Kind::Slider { get, min, max, .. } => {
                    let v = get(&c);
                    assert!((*min..=*max).contains(&v), "{} default {v} outside {min}..{max}", item.key);
                }
                Kind::Choice { get, options } => assert!(options.iter().any(|(o, _)| *o == get(&c)), "{}", item.key),
                Kind::Toggle(get) => {
                    get(&c);
                }
                Kind::Accent => {}
            }
        }
        assert!(PAGES.iter().all(|(p, _)| matches!(p, PageId::General | PageId::About) || items(*p).next().is_some()));
    }

    #[test]
    fn values_snap_and_print() {
        assert_eq!(snap(1.234, 0.75, 1.5, 0.05), 1.25);
        assert_eq!(snap(9.0, 0.75, 1.5, 0.05), 1.5);
        assert_eq!(number_literal(450.0, 50.0), "450");
        assert_eq!(number_literal(0.7, 0.01), "0.70");
        assert_eq!(Unit::MsAsSeconds.format(4000.0), "4.0 s");
        assert_eq!(Unit::Times.format(1.6), "1.60\u{00D7}");
    }

    #[test]
    fn pins_get_friendly_names() {
        assert_eq!(pin_label("@taskview"), "Task View");
        assert_eq!(pin_label("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), "WindowsTerminal");
        assert_eq!(pin_label(r"%LOCALAPPDATA%\Programs\orca\Orca.exe"), "Orca");
        assert_eq!(pin_label("chrome.exe"), "chrome");
        assert_eq!(pin_label(r"E:\Github"), "Github");
    }
}
