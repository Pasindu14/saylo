//! Hiding the Windows taskbar while the dock runs.
//!
//! Hiding the window alone isn't enough: the taskbar would still reserve its strip of the screen. So it's
//! also switched to auto-hide, which gives the space back, and its window is kept hidden so it can't slide
//! in. Both are undone on exit. If this process dies first, a small watchdog (this same exe, started with
//! `--taskbar-guard <pid>`) notices and puts the taskbar back. The original auto-hide setting is kept in a
//! file until it has been restored, so even a power cut can't lose it.

use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::BOOL;

use crate::log;

pub const GUARD_ARG: &str = "--taskbar-guard";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct TaskbarHider;

impl TaskbarHider {
    pub fn start() -> Self {
        // A file left over means a previous run never got to restore: its value is the user's real setting.
        let original = std::fs::read_to_string(state_file()).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or_else(state);
        if let Some(dir) = state_file().parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(state_file(), original.to_string()) {
            log::error(&format!("taskbar state file: {e}"));
        }
        spawn_guard();
        set_state(original | ABS_AUTOHIDE);
        hide();
        Self
    }

    /// Explorer shows its taskbar again after some shell events, and recreates it when it restarts.
    pub fn rehide(&self) {
        hide();
    }
}

impl Drop for TaskbarHider {
    fn drop(&mut self) {
        restore();
    }
}

fn state_file() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("NotchIsland").join("taskbar-state.txt")
}

/// Explorer's taskbar, not the stand-in that hosts tray icons for the notch.
fn tray() -> HWND {
    crate::tray::explorer_tray().unwrap_or_default()
}

fn state() -> u32 {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: tray(), ..Default::default() };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 }
}

fn set_state(value: u32) {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: tray(), lParam: LPARAM(value as isize), ..Default::default() };
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    }
}

/// Every taskbar: the main one and one per extra monitor.
fn for_each_taskbar(f: impl Fn(HWND)) {
    unsafe extern "system" fn collect(hwnd: HWND, lp: LPARAM) -> BOOL {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if (class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd") && pid != std::process::id() {
            unsafe { (*(lp.0 as *mut Vec<HWND>)).push(hwnd) };
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut _ as isize));
    }
    found.into_iter().for_each(f);
}

fn hide() {
    for_each_taskbar(|h| unsafe {
        let _ = ShowWindow(h, SW_HIDE);
    });
}

/// Puts the taskbar back as it was, if this (or a crashed earlier run) changed it.
pub fn restore() {
    let Ok(saved) = std::fs::read_to_string(state_file()) else { return };
    let original = saved.trim().parse::<u32>().unwrap_or(0);
    set_state(original);
    for_each_taskbar(|h| unsafe {
        let _ = ShowWindow(h, SW_SHOWNA);
    });
    let _ = std::fs::remove_file(state_file());
}

/// One watchdog per process: the dock is rebuilt on config and display changes, and each rebuild used to
/// start another guard that then sat waiting for this process to exit.
fn spawn_guard() {
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    static SPAWNED: AtomicBool = AtomicBool::new(false);
    if SPAWNED.swap(true, Ordering::Relaxed) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let spawned = std::process::Command::new(exe)
        .args([GUARD_ARG, &std::process::id().to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    if let Err(e) = spawned {
        SPAWNED.store(false, Ordering::Relaxed);
        log::error(&format!("taskbar guard: {e}"));
    }
}

/// The watchdog: waits for the dock's process to end, however it ends, then restores the taskbar.
/// Nothing to do if the dock already restored it (the state file is gone).
pub fn guard(pid: u32) {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return restore();
        };
        let ended = WaitForSingleObject(process, INFINITE) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        if ended {
            restore();
        }
    }
}
