//! Saylo's recording overlay in the screen's notch, via Notch Island (`/notch` in this repo).
//!
//! Windows only. Saylo starts the bundled `notch-island.exe` next to itself with `--parent <pid>` (the
//! notch closes when Saylo does) and sends it the overlay's state as WM_COPYDATA, one short line per
//! message. The notch replies 1 when it shows the state; then the webview pill stays hidden. It replies
//! 0, or isn't running, when it can't (hidden over a fullscreen app, or turned off in its settings), and
//! the pill shows as before. See `notch/src/saylo.rs` for the other end.

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_NORMAL, WM_COPYDATA,
    };

    /// `dwData` the notch looks for ("SYLO").
    const COPYDATA_ID: usize = 0x5359_4C4F;
    /// The notch answers in microseconds; this only bounds a hung notch.
    const TIMEOUT_MS: u32 = 150;
    /// Levels arrive ~24 Hz from the audio callback; the notch's springs smooth anything above ~30.
    const LEVELS_EVERY_MS: u64 = 33;

    static NOTCH: AtomicIsize = AtomicIsize::new(0);
    /// Set while the notch, not the pill, shows the current session, so levels go to it.
    static SHOWING: AtomicBool = AtomicBool::new(false);
    static LAST_LEVELS: AtomicU64 = AtomicU64::new(0);
    /// Levels go through a worker so the audio callback never waits on another process.
    static WORKER: OnceLock<Mutex<Sender<String>>> = OnceLock::new();

    fn window() -> Option<HWND> {
        let cached = HWND(NOTCH.load(Ordering::Relaxed) as *mut _);
        if !cached.is_invalid() && unsafe { IsWindow(Some(cached)) }.as_bool() {
            return Some(cached);
        }
        let found = unsafe { FindWindowW(w!("NotchIsland.Visual"), None) }.ok()?;
        NOTCH.store(found.0 as isize, Ordering::Relaxed);
        Some(found)
    }

    /// Sends one line; true when the notch shows it.
    fn send(line: &str) -> bool {
        let Some(hwnd) = window() else {
            return false;
        };
        let data = COPYDATASTRUCT {
            dwData: COPYDATA_ID,
            cbData: line.len() as u32,
            lpData: line.as_ptr() as *mut _,
        };
        let mut result = 0usize;
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_COPYDATA,
                WPARAM(0),
                LPARAM(&data as *const _ as isize),
                SMTO_NORMAL | SMTO_ABORTIFHUNG,
                TIMEOUT_MS,
                Some(&mut result),
            )
        };
        sent.0 != 0 && result != 0
    }

    fn worker() -> Option<Sender<String>> {
        let tx = WORKER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<String>();
            std::thread::Builder::new()
                .name("notch-bridge".into())
                .spawn(move || {
                    while let Ok(line) = rx.recv() {
                        send(&line);
                    }
                })
                .ok();
            Mutex::new(tx)
        });
        tx.lock().ok().map(|tx| tx.clone())
    }

    /// Starts the bundled notch with Saylo, unless it's missing (dev builds without it) or already
    /// running on its own.
    pub fn start() {
        if window().is_some() {
            log::info!("Notch Island already running; using it for the overlay");
            return;
        }
        let Some(exe) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("notch-island.exe")))
            .filter(|p| p.exists())
        else {
            log::debug!("notch-island.exe not bundled; overlay stays in its pill");
            return;
        };
        match std::process::Command::new(&exe)
            .args(["--parent", &std::process::id().to_string()])
            .spawn()
        {
            Ok(_) => log::info!("Started Notch Island from {}", exe.display()),
            Err(e) => log::warn!("Failed to start Notch Island ({}): {e}", exe.display()),
        }
    }

    /// Shows an overlay state (`recording`, `streaming`, `transcribing`, `processing`) in the notch.
    /// False means the notch didn't take it and the pill should show instead.
    pub fn show(state: &str) -> bool {
        let shown = send(&format!("show {state}"));
        SHOWING.store(shown, Ordering::Relaxed);
        shown
    }

    /// The voice agent's current step, shown in place of the meter.
    pub fn label(text: &str) {
        if SHOWING.load(Ordering::Relaxed) {
            let line: String = text.chars().filter(|c| !c.is_control()).take(80).collect();
            send(&format!("label {line}"));
        }
    }

    pub fn hide() {
        if SHOWING.swap(false, Ordering::Relaxed) {
            send("hide");
        }
    }

    pub fn is_showing() -> bool {
        SHOWING.load(Ordering::Relaxed)
    }

    /// Mic meter levels (0..1), throttled and sent off the audio thread.
    pub fn levels(levels: &[f32]) {
        if !SHOWING.load(Ordering::Relaxed) {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if now.saturating_sub(LAST_LEVELS.load(Ordering::Relaxed)) < LEVELS_EVERY_MS {
            return;
        }
        LAST_LEVELS.store(now, Ordering::Relaxed);
        let mut line = String::with_capacity(8 + levels.len() * 5);
        line.push_str("levels");
        for v in levels {
            line.push_str(&format!(" {:.3}", v.clamp(0.0, 1.0)));
        }
        if let Some(tx) = worker() {
            let _ = tx.send(line);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn start() {}
    pub fn show(_state: &str) -> bool {
        false
    }
    pub fn label(_text: &str) {}
    pub fn hide() {}
    pub fn is_showing() -> bool {
        false
    }
    pub fn levels(_levels: &[f32]) {}
}

pub use imp::*;
