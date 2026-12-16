//! Bridge to Saylo, the dictation app this ships with.
//!
//! Saylo starts this exe with `--parent <pid>` and sends its recording overlay's state here with
//! WM_COPYDATA: one short UTF-8 line per message. The notch answers 1 when it shows the state, 0 when it
//! can't (hidden in fullscreen, or turned off), so Saylo falls back to its own pill.
//!
//! Lines: `show recording` | `show streaming` | `show transcribing` | `show processing` | `label <text>` |
//! `levels <f32> <f32> ...` | `hide`.

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

/// `dwData` of every Saylo message ("SYLO"), so stray WM_COPYDATA from anything else is ignored.
pub const COPYDATA_ID: usize = 0x5359_4C4F;
/// Bars in the notch's mic meter. Saylo sends 16 levels; any other count is resampled.
pub const BARS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The mic is open.
    Listening,
    /// Speech to text.
    Transcribing,
    /// Clean-up, a command or an agent step after the text is in.
    Processing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Show(Phase),
    /// What the processing step is doing ("Opening Chrome"), from Saylo's voice agent.
    Label(String),
    Levels([f32; BARS]),
    Hide,
}

pub fn parse(text: &str) -> Option<Msg> {
    let text = text.trim_end_matches('\0').trim();
    let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
    Some(match word {
        "show" => Msg::Show(match rest.trim() {
            "recording" | "streaming" => Phase::Listening,
            "transcribing" => Phase::Transcribing,
            "processing" => Phase::Processing,
            _ => return None,
        }),
        "label" => Msg::Label(rest.trim().chars().take(80).collect()),
        "levels" => {
            let raw: Vec<f32> = rest.split_whitespace().filter_map(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).collect();
            if raw.is_empty() {
                return None;
            }
            let mut out = [0.0; BARS];
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = raw[i * raw.len() / BARS].clamp(0.0, 1.0);
            }
            Msg::Levels(out)
        }
        "hide" => Msg::Hide,
        _ => return None,
    })
}

/// The text of a Saylo WM_COPYDATA, or None if it's someone else's.
///
/// # Safety
/// `lp` must be the LPARAM of a WM_COPYDATA message being handled right now.
pub unsafe fn read(lp: LPARAM) -> Option<String> {
    let data = unsafe { (lp.0 as *const COPYDATASTRUCT).as_ref() }?;
    if data.dwData != COPYDATA_ID || data.lpData.is_null() || data.cbData == 0 || data.cbData > 4096 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize) };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// Closes the notch (the normal way, so the taskbar and dock are put back) when Saylo exits.
pub fn follow_parent(pid: u32, hwnd: HWND) {
    let target = hwnd.0 as isize;
    std::thread::spawn(move || unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            crate::log::error(&format!("saylo: parent {pid} not found"));
            let _ = PostMessageW(Some(HWND(target as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            return;
        };
        let ended = WaitForSingleObject(process, INFINITE) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        if ended {
            let _ = PostMessageW(Some(HWND(target as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_states() {
        assert_eq!(parse("show recording"), Some(Msg::Show(Phase::Listening)));
        assert_eq!(parse("show streaming\0"), Some(Msg::Show(Phase::Listening)));
        assert_eq!(parse("show transcribing"), Some(Msg::Show(Phase::Transcribing)));
        assert_eq!(parse("show processing"), Some(Msg::Show(Phase::Processing)));
        assert_eq!(parse("hide"), Some(Msg::Hide));
        assert_eq!(parse("label  Opening Chrome "), Some(Msg::Label("Opening Chrome".into())));
        assert_eq!(parse("show nonsense"), None);
        assert_eq!(parse("dance"), None);
    }

    #[test]
    fn levels_are_clamped_and_resampled() {
        let Some(Msg::Levels(l)) = parse("levels 0.5 2 -1 0.25") else { panic!() };
        assert_eq!(l[0], 0.5);
        assert_eq!(l[4], 1.0);
        assert_eq!(l[8], 0.0);
        assert_eq!(l[15], 0.25);
        let sixteen = (0..16).map(|i| format!("{}", i as f32 / 16.0)).collect::<Vec<_>>().join(" ");
        let Some(Msg::Levels(l)) = parse(&format!("levels {sixteen}")) else { panic!() };
        assert_eq!(l[3], 3.0 / 16.0);
        assert_eq!(parse("levels"), None);
        assert_eq!(parse("levels NaN x"), None);
    }
}
