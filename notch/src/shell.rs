//! Shell integration: tray icon, context menu, start-with-Windows, opening the settings file.

use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, ShellExecuteW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, Result, h, w};

use crate::config;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "NotchIsland";
/// Must match the StartupTask TaskId in package/AppxManifest.xml.
const STARTUP_TASK: &windows_core::HSTRING = h!("NotchIslandStartup");

pub const MENU_SETTINGS: usize = 1;
pub const MENU_AUTOSTART: usize = 2;
pub const MENU_QUIT: usize = 3;

pub struct Tray {
    data: NOTIFYICONDATAW,
}

impl Tray {
    pub fn add(hwnd: HWND, msg: u32) -> Result<Self> {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: msg,
            hIcon: unsafe { make_icon()? },
            ..Default::default()
        };
        for (dst, src) in data.szTip.iter_mut().zip("Notch Island".encode_utf16()) {
            *dst = src;
        }
        let tray = Self { data };
        tray.show();
        Ok(tray)
    }

    /// Also called when Explorer restarts, which wipes every tray icon.
    pub fn show(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &self.data);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = DestroyIcon(self.data.hIcon);
        }
    }
}

/// Shows the app menu at the cursor and returns the chosen id. Runs a nested message loop,
/// so never call it while holding the app state.
pub fn menu(owner: HWND) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(m, MF_STRING, MENU_SETTINGS, w!("Settings\u{2026}"));
        let check = if autostart_enabled() { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(m, MF_STRING | check, MENU_AUTOSTART, w!("Start with Windows"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, MENU_QUIT, w!("Quit Notch Island"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, owner, None);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        cmd.0 as usize
    }
}

pub fn open_task_manager() {
    unsafe {
        ShellExecuteW(None, w!("open"), w!("taskmgr.exe"), None, None, SW_SHOWNORMAL);
    }
}

/// Programs and scripts run as soon as they are opened, so a click on the pop-in only shows those in
/// their folder: a click meant for the notch must never launch an installer.
const RUN_ON_OPEN: [&str; 24] = [
    "exe", "msi", "msix", "msixbundle", "appx", "appxbundle", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse",
    "wsf", "wsh", "hta", "lnk", "url", "reg", "cpl", "jar",
];

/// Opens a file with its default app, or shows it in Explorer when opening it would run it.
pub fn open_download(path: &std::path::Path) {
    let runs = path.extension().is_some_and(|e| RUN_ON_OPEN.iter().any(|r| e.eq_ignore_ascii_case(r)));
    if runs || !path.is_file() {
        return show_in_folder(path);
    }
    unsafe {
        let r = ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
        if r.0 as isize <= 32 {
            // No app for this type: Explorer is the next best thing.
            show_in_folder(path);
        }
    }
}

/// Opens Explorer with the file selected; if it has since moved, just its folder.
pub fn show_in_folder(path: &std::path::Path) {
    unsafe {
        if path.exists() {
            let args = HSTRING::from(format!("/select,\"{}\"", path.display()));
            ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, None, SW_SHOWNORMAL);
        } else if let Some(dir) = path.parent() {
            ShellExecuteW(None, w!("open"), &HSTRING::from(dir.as_os_str()), None, None, SW_SHOWNORMAL);
        }
    }
}

pub fn open_settings() {
    let path = HSTRING::from(config::path().as_os_str());
    unsafe {
        // No app registered for .toml on a fresh Windows, so fall back to Notepad.
        let r = ShellExecuteW(None, w!("open"), &path, None, None, SW_SHOWNORMAL);
        if r.0 as isize <= 32 {
            let _ = ShellExecuteW(None, w!("open"), w!("notepad.exe"), &path, None, SW_SHOWNORMAL);
        }
    }
}

/// True when running from the MSIX package (it has a package identity).
pub fn packaged() -> bool {
    use std::sync::OnceLock;
    static PACKAGED: OnceLock<bool> = OnceLock::new();
    *PACKAGED.get_or_init(|| {
        let mut len = 0u32;
        unsafe { GetCurrentPackageFullName(&mut len, None) == ERROR_INSUFFICIENT_BUFFER }
    })
}

/// Runs a WinRT call on a helper thread: these async calls must not block the UI thread's message loop.
fn off_thread<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    std::thread::spawn(f).join().unwrap_or_else(|_| Err(windows_core::Error::empty()))
}

fn startup_task_state() -> Result<StartupTaskState> {
    off_thread(|| StartupTask::GetAsync(STARTUP_TASK)?.join()?.State())
}

/// Packaged builds start through the package's startup task, so drop any registry entry left by
/// an earlier unpackaged run, or Windows would start it twice.
pub fn migrate_autostart() {
    if packaged() && registry_autostart() {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), &HSTRING::from(RUN_VALUE));
        }
        // The user had asked to start with Windows; carry that over to the startup task.
        set_autostart(true);
    }
}

pub fn autostart_enabled() -> bool {
    if packaged() {
        return matches!(startup_task_state(), Ok(StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy));
    }
    registry_autostart()
}

fn registry_autostart() -> bool {
    let listed = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), &HSTRING::from(RUN_VALUE), RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS
    };
    listed && !disabled_in_task_manager()
}

/// Task Manager's Startup apps switch: a flag next to the Run entry, odd first byte = disabled.
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

fn disabled_in_task_manager() -> bool {
    use windows::Win32::System::Registry::RRF_RT_REG_BINARY;
    let mut data = [0u8; 12];
    let mut len = data.len() as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(APPROVED_KEY),
            &HSTRING::from(RUN_VALUE),
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr() as *mut _),
            Some(&mut len),
        ) == ERROR_SUCCESS
    };
    found && len > 0 && data[0] & 1 == 1
}

pub fn set_autostart(on: bool) {
    if packaged() {
        let r = off_thread(move || {
            let task = StartupTask::GetAsync(STARTUP_TASK)?.join()?;
            if on {
                task.RequestEnableAsync()?.join()?;
            } else {
                task.Disable()?;
            }
            Ok(())
        });
        crate::log::check("startup task", r);
        return;
    }
    unsafe {
        if !on {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), &HSTRING::from(RUN_VALUE));
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let value: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(RUN_VALUE),
            REG_SZ.0,
            Some(value.as_ptr() as *const _),
            (value.len() * 2) as u32,
        );
        // Turning it on here also flips Task Manager's switch back on, or Windows would still skip it.
        if disabled_in_task_manager() {
            let enabled = [2u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(APPROVED_KEY),
                &HSTRING::from(RUN_VALUE),
                windows::Win32::System::Registry::REG_BINARY.0,
                Some(enabled.as_ptr() as *const _),
                enabled.len() as u32,
            );
        }
    }
}

/// Draws the tray icon in code: a dark notch silhouette with a light rim, so it reads on
/// light and dark taskbars. 4Ã—4 supersampling per pixel keeps the edge smooth.
pub(crate) unsafe fn make_icon() -> Result<HICON> {
    const N: i32 = 32;
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                biHeight: -N,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (N * N * 4) as usize);

        // Stadium (pill) centred in the icon: half-length 7, radius 7.5, rim 1.6.
        let (half, radius, rim) = (7.0f32, 7.5f32, 1.6f32);
        const SS: i32 = 4;
        for y in 0..N {
            for x in 0..N {
                let (mut a, mut lum) = (0f32, 0f32);
                for sy in 0..SS {
                    for sx in 0..SS {
                        let fx = x as f32 + (sx as f32 + 0.5) / SS as f32 - N as f32 / 2.0;
                        let fy = y as f32 + (sy as f32 + 0.5) / SS as f32 - N as f32 / 2.0;
                        let qx = (fx.abs() - half).max(0.0);
                        let d = (qx * qx + fy * fy).sqrt() - radius;
                        if d < 0.0 {
                            a += 1.0;
                            lum += if d > -rim { 0.92 } else { 0.06 };
                        }
                    }
                }
                let n = (SS * SS) as f32;
                let (alpha, l) = (a / n, lum / n);
                let o = ((y * N + x) * 4) as usize;
                let v = (l * 255.0) as u8;
                px[o] = v;
                px[o + 1] = v;
                px[o + 2] = v;
                px[o + 3] = (alpha * 255.0) as u8;
            }
        }

        let mask = CreateBitmap(N, N, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
