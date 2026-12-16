//! Open windows, the apps they belong to, and starting or switching to apps.
//!
//! Window changes arrive through WinEvent hooks, which only post a message when a window we care about
//! appears or goes away; the dock then rescans once. Nothing polls.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND, LPARAM, PROPERTYKEY, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LWIN, VK_S, VK_TAB};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, GUID, HSTRING, Interface, PWSTR, w};

use super::model::{Pin, Special, Target, Win};
use crate::log;

/// PKEY_AppUserModel_ID. Defined here rather than pulling in a whole crate feature for one key.
const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 5 };

const EVENT_FOREGROUND: u32 = 0x0003;
const EVENT_MINIMIZESTART: u32 = 0x0016;
const EVENT_MINIMIZEEND: u32 = 0x0017;
const EVENT_DESTROY: u32 = 0x8001;
const EVENT_SHOW: u32 = 0x8002;
const EVENT_HIDE: u32 = 0x8003;
const EVENT_LOCATIONCHANGE: u32 = 0x800B;
const EVENT_NAMECHANGE: u32 = 0x800C;
const EVENT_CLOAKED: u32 = 0x8017;
const EVENT_UNCLOAKED: u32 = 0x8018;

/// What a watch message (its wParam) is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// A window appeared, went away or changed in a way that may change the tiles.
    Windows = 0,
    /// Another window came to the front.
    Foreground = 1,
    /// The front window moved, resized, minimised or restored.
    Moved = 2,
    /// Explorer showed its taskbar again.
    Taskbar = 3,
}

impl Change {
    pub fn from_wparam(wp: usize) -> Self {
        match wp {
            1 => Self::Foreground,
            2 => Self::Moved,
            3 => Self::Taskbar,
            _ => Self::Windows,
        }
    }
}

static TARGET: AtomicIsize = AtomicIsize::new(0);
static MSG: AtomicU32 = AtomicU32::new(0);
/// The front window whose moves we follow (smart hide), and whether a move message is already queued.
static FOLLOWED: AtomicIsize = AtomicIsize::new(0);
static MOVE_QUEUED: AtomicBool = AtomicBool::new(false);
/// Report the taskbar reappearing (while the dock hides it).
static WATCH_TASKBAR: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Windows on the dock right now. The hooks run on this (the UI) thread and use it to ignore events
    /// that can't change anything, so a busy app retitling its window doesn't wake us.
    static TRACKED: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

/// Hooks for windows appearing, disappearing, cloaking and getting their first title, for the front
/// window changing, and (only for that one window's thread) for it moving.
pub struct Watch {
    hooks: Vec<HWINEVENTHOOK>,
    moves: Option<HWINEVENTHOOK>,
}

impl Watch {
    pub fn start(hwnd: HWND, msg: u32, taskbar: bool) -> Self {
        TARGET.store(hwnd.0 as isize, Ordering::Relaxed);
        MSG.store(msg, Ordering::Relaxed);
        WATCH_TASKBAR.store(taskbar, Ordering::Relaxed);
        let ranges = [
            (EVENT_FOREGROUND, EVENT_FOREGROUND),
            (EVENT_MINIMIZESTART, EVENT_MINIMIZEEND),
            (EVENT_DESTROY, EVENT_HIDE),
            (EVENT_NAMECHANGE, EVENT_NAMECHANGE),
            (EVENT_CLOAKED, EVENT_UNCLOAKED),
        ];
        let hooks = ranges
            .iter()
            .map(|&(lo, hi)| unsafe { SetWinEventHook(lo, hi, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) })
            .filter(|h| !h.is_invalid())
            .collect();
        Self { hooks, moves: None }
    }

    /// Follows moves of `hwnd` only (None stops). Location events are hooked on that window's thread
    /// alone: system-wide they fire for every caret and cursor move.
    pub fn follow(&mut self, hwnd: Option<isize>) {
        if let Some(h) = self.moves.take() {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        FOLLOWED.store(hwnd.unwrap_or(0), Ordering::Relaxed);
        let Some(hwnd) = hwnd else { return };
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
        if thread == 0 {
            return;
        }
        let h = unsafe { SetWinEventHook(EVENT_LOCATIONCHANGE, EVENT_LOCATIONCHANGE, None, Some(on_event), pid, thread, WINEVENT_OUTOFCONTEXT) };
        self.moves = (!h.is_invalid()).then_some(h);
    }

    /// Call once a Moved message has been handled, so the next move can queue another.
    pub fn moved_handled(&self) {
        MOVE_QUEUED.store(false, Ordering::Relaxed);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.follow(None);
        for h in self.hooks.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        TARGET.store(0, Ordering::Relaxed);
        WATCH_TASKBAR.store(false, Ordering::Relaxed);
    }
}

fn post(change: Change) {
    let target = TARGET.load(Ordering::Relaxed);
    if target != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(target as *mut _)), MSG.load(Ordering::Relaxed), WPARAM(change as usize), LPARAM(0));
        }
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, child: i32, _: u32, _: u32) {
    // Whole windows only (OBJID_WINDOW, CHILDID_SELF), not the controls inside them.
    if object != 0 || child != 0 || hwnd.is_invalid() {
        return;
    }
    let raw = hwnd.0 as isize;
    match event {
        EVENT_FOREGROUND => return post(Change::Foreground),
        EVENT_LOCATIONCHANGE | EVENT_MINIMIZESTART | EVENT_MINIMIZEEND => {
            // One queued message at a time: a window being dragged fires this every few milliseconds.
            if raw == FOLLOWED.load(Ordering::Relaxed) && !MOVE_QUEUED.swap(true, Ordering::Relaxed) {
                post(Change::Moved);
            }
            if event == EVENT_LOCATIONCHANGE {
                return;
            }
        }
        _ => {}
    }
    let tracked = TRACKED.with(|t| t.borrow().contains(&raw));
    let top_level = || unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd;
    let relevant = match event {
        EVENT_DESTROY | EVENT_HIDE | EVENT_CLOAKED => tracked,
        EVENT_SHOW | EVENT_UNCLOAKED | EVENT_NAMECHANGE => !tracked && top_level(),
        EVENT_MINIMIZESTART | EVENT_MINIMIZEEND => false,
        _ => false,
    };
    if event == EVENT_SHOW && WATCH_TASKBAR.load(Ordering::Relaxed) && matches!(class_name(hwnd).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
        post(Change::Taskbar);
    }
    if relevant {
        post(Change::Windows);
    }
}

/// Identity of a window, resolved once per window and cached by handle.
#[derive(Clone)]
struct Ident {
    aumid: Option<String>,
    exe: Option<String>,
}

#[derive(Default)]
pub struct Scanner {
    cache: HashMap<isize, Ident>,
}

impl Scanner {
    /// Every window a taskbar would show, topmost first.
    pub fn scan(&mut self) -> Vec<Win> {
        let mut all: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut _ as isize));
        }
        let own = unsafe { GetCurrentProcessId() };
        let mut out = Vec::new();
        for hwnd in all {
            if !is_app_window(hwnd, own) {
                continue;
            }
            let key = hwnd.0 as isize;
            let ident = match self.cache.get(&key) {
                Some(i) => i.clone(),
                None => match ident(hwnd) {
                    Some(i) => {
                        self.cache.insert(key, i.clone());
                        i
                    }
                    // A Store app's frame whose content isn't attached yet: try again next scan.
                    None => continue,
                },
            };
            out.push(Win { hwnd: key, aumid: ident.aumid, exe: ident.exe });
        }
        self.cache.retain(|k, _| out.iter().any(|w| w.hwnd == *k));
        TRACKED.with(|t| *t.borrow_mut() = out.iter().map(|w| w.hwnd).collect());
        out
    }
}

unsafe extern "system" fn collect(hwnd: HWND, lp: LPARAM) -> BOOL {
    unsafe { (*(lp.0 as *mut Vec<HWND>)).push(hwnd) };
    true.into()
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The same rules the taskbar and Alt+Tab use, near enough.
fn is_app_window(hwnd: HWND, own_pid: u32) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindowTextLengthW(hwnd) == 0 {
            return false;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        let app_window = ex.contains(WS_EX_APPWINDOW);
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !app_window && (owned || ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE)) {
            return false;
        }
        // Cloaked: suspended Store apps, windows on other virtual desktops, shell surfaces.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        if cloaked != 0 {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == own_pid {
            return false;
        }
        !matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
    }
}

fn ident(hwnd: HWND) -> Option<Ident> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let (exe, package_id) = process_info(pid);
    // Apps that set their own ID (and Store apps, through their frame) report it on the window.
    let mut aumid = window_app_id(hwnd).or(package_id);
    if aumid.is_none() && class_name(hwnd) == "ApplicationFrameWindow" {
        aumid = hosted_app_id(hwnd);
        aumid.as_ref()?;
    }
    Some(Ident { aumid, exe: exe.map(|e| e.to_ascii_lowercase()) })
}

/// (image path, package app ID) for a process. Either can be missing (elevated or protected processes).
fn process_info(pid: u32) -> (Option<String>, Option<String>) {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return (None, None) };
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let exe = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()
            .map(|_| String::from_utf16_lossy(&buf[..len as usize]));
        let id = package_app_id(handle);
        let _ = CloseHandle(handle);
        (exe, id)
    }
}

unsafe fn package_app_id(process: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let r = unsafe { GetApplicationUserModelId(process, &mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    (r == ERROR_SUCCESS && len > 1).then(|| String::from_utf16_lossy(&buf[..len as usize - 1]))
}

fn window_app_id(hwnd: HWND) -> Option<String> {
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd) }.ok()?;
    store_app_id(&store)
}

fn store_app_id(store: &IPropertyStore) -> Option<String> {
    unsafe {
        let mut value = store.GetValue(&PKEY_APP_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        });
        let _ = PropVariantClear(&mut value);
        text.filter(|s| !s.is_empty())
    }
}

/// A Store app's frame belongs to ApplicationFrameHost; the app itself is the CoreWindow inside it.
fn hosted_app_id(frame: HWND) -> Option<String> {
    let mut core = HWND::default();
    unsafe extern "system" fn find(child: HWND, lp: LPARAM) -> BOOL {
        if class_name(child) == "Windows.UI.Core.CoreWindow" {
            unsafe { *(lp.0 as *mut HWND) = child };
            return false.into();
        }
        true.into()
    }
    unsafe {
        let _ = EnumChildWindows(Some(frame), Some(find), LPARAM(&mut core as *mut _ as isize));
    }
    if core.is_invalid() {
        return None;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(core, Some(&mut pid)) };
    process_info(pid).1
}

/// Brings a window forward, restoring it if minimised. Works because the click that asked for it came
/// to this process, which lets us hand over the foreground.
pub fn activate(hwnd: isize) {
    let hwnd = HWND(hwnd as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            log::debug(|| format!("dock: SetForegroundWindow refused for {hwnd:?}"));
        }
    }
}

/// Where a window is on screen (its visible frame, without the invisible resize borders), or None if it's
/// minimised, hidden or cloaked: those can't cover the dock.
pub fn window_bounds(hwnd: isize) -> Option<RECT> {
    let h = HWND(hwnd as *mut _);
    unsafe {
        if hwnd == 0 || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return None;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        if cloaked != 0 || matches!(class_name(h).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return None;
        }
        let mut r = RECT::default();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32).is_err() {
            GetWindowRect(h, &mut r).ok()?;
        }
        Some(r)
    }
}

/// Opens Explorer with `path` selected.
pub fn show_in_folder(path: &str) {
    let args = HSTRING::from(format!("/select,\"{path}\""));
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, None, SW_SHOWNORMAL);
    }
}

pub fn minimize(hwnd: isize) {
    unsafe {
        let _ = ShowWindow(HWND(hwnd as *mut _), SW_MINIMIZE);
    }
}

/// The top-level window that has the foreground (its owner chain resolved), as a raw handle.
pub fn foreground() -> isize {
    unsafe {
        let fg = GetForegroundWindow();
        let root = GetAncestor(fg, GA_ROOTOWNER);
        if root.is_invalid() { fg.0 as isize } else { root.0 as isize }
    }
}

/// The top window of an owner chain: a dialog's main window.
pub fn root_owner(hwnd: isize) -> isize {
    let root = unsafe { GetAncestor(HWND(hwnd as *mut _), GA_ROOTOWNER) };
    if root.is_invalid() { hwnd } else { root.0 as isize }
}

pub fn is_minimized(hwnd: isize) -> bool {
    unsafe { IsIconic(HWND(hwnd as *mut _)).as_bool() }
}

pub fn launch(target: &str) {
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
    if r.0 as isize <= 32 {
        log::error(&format!("dock: could not open {target} (code {})", r.0 as isize));
    }
}

/// Turns a `dock.pinned` entry into a pin. Accepts a full .exe path, a bare .exe name (looked up the
/// way the Run box does), or an app ID from shell:AppsFolder.
pub fn resolve_pin(raw: &str) -> Option<Pin> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    if let Some(special) = Special::parse(raw) {
        return Some(Pin { target: Target::Special(special), raw: raw.into() });
    }
    let lower = raw.to_ascii_lowercase();
    if let Some(place) = shell_place(raw) {
        return Some(Pin { target: Target::Shell(place), raw: raw.into() });
    }
    if lower.ends_with(".lnk") {
        let path = expand_env(raw);
        return match resolve_link(&path) {
            Some(target) => Some(Pin { target, raw: raw.into() }),
            None => {
                log::error(&format!("dock: can't read shortcut {raw}, skipping that pin"));
                None
            }
        };
    }
    if let Some(id) = lower.strip_prefix("shell:appsfolder\\").map(|_| &raw["shell:AppsFolder\\".len()..]) {
        return Some(Pin { target: Target::Aumid(id.to_string()), raw: raw.into() });
    }
    if !lower.ends_with(".exe") {
        return Some(Pin { target: Target::Aumid(raw.to_string()), raw: raw.into() });
    }
    let expanded = expand_env(raw);
    let path = if expanded.contains(['\\', '/']) { Some(expanded) } else { find_exe(&expanded) };
    match path.filter(|p| std::path::Path::new(p).is_file()) {
        Some(p) => Some(Pin { target: Target::Exe(p.to_ascii_lowercase()), raw: raw.into() }),
        None => {
            log::error(&format!("dock: can't find {raw}, skipping that pin"));
            None
        }
    }
}

/// Shell places: friendly tags, `shell:` folders (not apps), `::{CLSID}` names and plain folders.
fn shell_place(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let tag = match lower.as_str() {
        "@thispc" | "@computer" | "@mycomputer" => Some("shell:MyComputerFolder"),
        "@recyclebin" | "@trash" => Some("shell:RecycleBinFolder"),
        "@controlpanel" => Some("shell:ControlPanelFolder"),
        "@home" => Some("shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"),
        _ => None,
    };
    if let Some(t) = tag {
        return Some(t.into());
    }
    if (lower.starts_with("shell:") && !lower.starts_with("shell:appsfolder\\")) || lower.starts_with("::{") {
        return Some(raw.into());
    }
    let path = expand_env(raw);
    std::path::Path::new(&path).is_dir().then_some(path)
}

/// A shortcut's target executable and the app ID stored in it (browsers store one for web apps).
fn resolve_link(path: &str) -> Option<Target> {
    if !std::path::Path::new(path).is_file() {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        let exe = link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok().and_then(|_| {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let p = String::from_utf16_lossy(&buf[..len]);
            p.to_ascii_lowercase().ends_with(".exe").then(|| p.to_ascii_lowercase())
        });
        let aumid = link.cast::<IPropertyStore>().ok().and_then(|s| store_app_id(&s));
        Some(Target::Link { path: path.to_string(), aumid, exe })
    }
}

/// The settings entry that pins a running app: its app ID when it has to start through one, else its exe.
pub fn pin_entry(launch: &str) -> String {
    match launch.get(..17) {
        Some(prefix) if prefix.eq_ignore_ascii_case("shell:AppsFolder\\") => launch[17..].to_string(),
        _ => launch.to_string(),
    }
}

/// Start, Search and Task View are keyboard shortcuts; the shell offers no cleaner public way in.
pub fn press(special: Special) {
    let keys: &[VIRTUAL_KEY] = match special {
        Special::Start => &[VK_LWIN],
        Special::Search => &[VK_LWIN, VK_S],
        Special::TaskView => &[VK_LWIN, VK_TAB],
        Special::Downloads => return,
    };
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    };
    let inputs: Vec<INPUT> = keys.iter().map(|&k| key(k, false)).chain(keys.iter().rev().map(|&k| key(k, true))).collect();
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        log::error(&format!("dock: {special:?} key press was blocked"));
    }
}

/// Asks a window to close, as its own close button would.
pub fn close(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn title(hwnd: isize) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(HWND(hwnd as *mut _), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        let Some(len) = rest[start + 1..].find('%') else { break };
        let name = &rest[start + 1..start + 1 + len];
        out.push_str(&rest[..start]);
        match std::env::var(name) {
            Ok(v) => out.push_str(&v),
            Err(_) => out.push_str(&rest[start..start + len + 2]),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

/// App Paths registration first (how msedge.exe or chrome.exe are found), then the search path.
fn find_exe(name: &str) -> Option<String> {
    let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{name}"));
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        let r = unsafe { RegGetValueW(root, &key, None, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut bytes)) };
        if r == ERROR_SUCCESS {
            let len = (bytes as usize / 2).saturating_sub(1);
            let path = String::from_utf16_lossy(&buf[..len]);
            let path = expand_env(path.trim().trim_matches('"'));
            if !path.is_empty() {
                return Some(path);
            }
        }
    }
    let mut buf = vec![0u16; 1024];
    let n = unsafe { SearchPathW(None, &HSTRING::from(name), None, Some(&mut buf), None) } as usize;
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_resolve() {
        let p = resolve_pin("explorer.exe").expect("explorer is on every machine");
        assert!(matches!(p.target, Target::Exe(ref e) if e.ends_with(r"\explorer.exe")));
        let p = resolve_pin("shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App").unwrap();
        assert_eq!(p.target, Target::Aumid("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()));
        assert!(resolve_pin("definitely-not-installed-1234.exe").is_none());
        assert!(resolve_pin("  ").is_none());
        assert_eq!(resolve_pin("@Start").unwrap().target, Target::Special(Special::Start));
        assert_eq!(resolve_pin("@ThisPC").unwrap().target, Target::Shell("shell:MyComputerFolder".into()));
        assert_eq!(resolve_pin("shell:RecycleBinFolder").unwrap().target, Target::Shell("shell:RecycleBinFolder".into()));
        assert!(matches!(resolve_pin("%WINDIR%").unwrap().target, Target::Shell(ref p) if p.to_ascii_lowercase().ends_with("windows")));
        assert_eq!(pin_entry("shell:AppsFolder\\Claude_x!Claude"), "Claude_x!Claude");
        assert_eq!(pin_entry(r"c:\a\b.exe"), r"c:\a\b.exe");
    }

    #[test]
    fn env_vars_expand() {
        let windir = std::env::var("WINDIR").unwrap();
        assert_eq!(expand_env(r"%WINDIR%\x.exe"), format!(r"{windir}\x.exe"));
        assert_eq!(expand_env("%NOPE_NOT_SET%"), "%NOPE_NOT_SET%");
    }
}

#[cfg(test)]
mod probe {
    /// `cargo test dump_windows -- --ignored --nocapture` lists what the dock sees.
    #[test]
    #[ignore]
    fn dump_windows() {
        for w in super::Scanner::default().scan() {
            let (_, pkg) = {
                let mut pid = 0;
                unsafe { super::GetWindowThreadProcessId(super::HWND(w.hwnd as *mut _), Some(&mut pid)) };
                super::process_info(pid)
            };
            println!("{:<40} aumid={:?} pkg={:?} exe={:?}", super::title(w.hwnd), w.aumid, pkg, w.exe);
        }
    }
}
