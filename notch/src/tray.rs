//! Hosts other apps' notification-area ("system tray") icons so the notch can show them.
//!
//! `Shell_NotifyIcon` finds the taskbar with `FindWindow("Shell_TrayWnd")` and sends it a WM_COPYDATA.
//! We register a hidden window of that class above Explorer's in the z-order, so apps reach us first,
//! and pass every message on to Explorer so its own tray (and appbar API) keeps working unchanged.
//! A broadcast of "TaskbarCreated" on start makes running apps add their icons again, the same way
//! they do after Explorer restarts. This is the approach alternative shells (RetroBar, Cairo) use.

use std::cell::RefCell;
use std::sync::Arc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime,     INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_A, VK_LWIN, VK_N,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, PCWSTR, Result, w};

use crate::log;

const TRAY_CLASS: PCWSTR = w!("Shell_TrayWnd");
const NOTIFY_CLASS: PCWSTR = w!("TrayNotifyWnd");
/// How often we check that apps still find our window first (Explorer re-orders its own on restart).
const TOP_CHECK_MS: u32 = 3000;
const TIMER_TOP: usize = 1;

// Shell_NotifyIcon messages and flags (shellapi.h).
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
const NIN_SELECT: u32 = WM_USER;

/// WM_COPYDATA kinds the taskbar receives.
const COPYDATA_NOTIFY_ICON: usize = 1;

/// The data inside a notify-icon WM_COPYDATA: a signature, the NIM_* message, then a NOTIFYICONDATAW
/// with 32-bit handles so 32- and 64-bit apps share one layout. Offsets are into that buffer.
mod off {
    pub const MSG: usize = 4;
    pub const NID: usize = 8;
    pub const HWND: usize = NID + 4;
    pub const UID: usize = NID + 8;
    pub const FLAGS: usize = NID + 12;
    pub const CALLBACK: usize = NID + 16;
    pub const ICON: usize = NID + 20;
    pub const TIP: usize = NID + 24;
    pub const TIP_LEN: usize = 128;
    pub const STATE: usize = NID + 280;
    pub const STATE_MASK: usize = NID + 284;
    pub const VERSION: usize = NID + 800;
    pub const GUID: usize = NID + 936;
}

/// Same layout as COPYDATASTRUCT, without pulling in a whole windows feature for it.
#[repr(C)]
struct CopyData {
    kind: usize,
    len: u32,
    data: *const u8,
}

/// Premultiplied BGRA, top row first.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
    /// Drawn for a light taskbar: nearly invisible on black, so it gets a light plate behind it.
    pub dark: bool,
    /// Nothing (or almost nothing) to see: a placeholder some apps keep while they have nothing to say.
    pub blank: bool,
}

impl Pixels {
    fn new(w: u32, h: u32, data: Vec<u8>) -> Self {
        let (px, _) = data.as_chunks::<4>();
        let opaque: Vec<&[u8; 4]> = px.iter().filter(|p| p[3] > 96).collect();
        let blank = opaque.len() * 50 < px.len();
        // Mean brightness of the visible pixels, un-premultiplied (BGRA).
        let luma = |p: &[u8; 4]| (0.0722 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.2126 * p[2] as f32) / p[3] as f32;
        let dark = !blank && opaque.iter().map(|p| luma(p)).sum::<f32>() / (opaque.len() as f32) < 0.22;
        Self { w, h, data, dark, blank }
    }
}

/// How an app names its icon: a GUID if it gave one, else its window plus its own ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Guid([u8; 16]),
    Win(isize, u32),
}

struct Item {
    key: Key,
    hwnd: isize,
    uid: u32,
    callback: u32,
    version: u32,
    icon: Option<Arc<Pixels>>,
    tip: String,
    hidden: bool,
    /// The program's own name ("Discord"), for icons whose tooltip is a status line.
    app_name: Option<String>,
}

/// One visible icon, for drawing.
pub struct Entry {
    pub key: Key,
    /// Short label for the tile.
    pub name: String,
    pub icon: Arc<Pixels>,
}

#[derive(Debug, PartialEq)]
struct Notify {
    msg: u32,
    hwnd: isize,
    uid: u32,
    flags: u32,
    callback: u32,
    icon: isize,
    tip: String,
    state: u32,
    state_mask: u32,
    version: u32,
    guid: Option<[u8; 16]>,
}

struct State {
    notify: HWND,
    msg: u32,
    items: Vec<Item>,
    /// A change message is already on its way to the app.
    pending: bool,
    pid: u32,
    last_click: Option<(Key, u32)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub struct TrayHost {
    hwnd: HWND,
}

impl TrayHost {
    pub fn register(instance: HINSTANCE) -> Result<()> {
        unsafe {
            crate::app::register(instance, TRAY_CLASS, Some(tray_proc))?;
            crate::app::register(instance, NOTIFY_CLASS, Some(plain_proc))
        }
    }

    /// Starts receiving tray icons. `msg` is posted to `notify` whenever the set of icons changes.
    pub fn start(instance: HINSTANCE, notify: HWND, msg: u32) -> Result<Self> {
        let pid = std::process::id();
        STATE.with(|s| *s.borrow_mut() = Some(State { notify, msg, items: Vec::new(), pending: false, pid, last_click: None }));
        unsafe {
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, TRAY_CLASS, None, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
            // Some apps look for the notification area inside the taskbar to place their pop-ups.
            let _ = CreateWindowExW(WINDOW_EX_STYLE(0), NOTIFY_CLASS, None, WS_CHILD, 0, 0, 0, 0, Some(hwnd), None, Some(instance), None);
            place(hwnd);
            SetTimer(Some(hwnd), TIMER_TOP, TOP_CHECK_MS, None);
            announce();
            Ok(Self { hwnd })
        }
    }

    /// Visible icons in the order they were added. Drops icons whose window has gone (an app that crashed
    /// never says goodbye).
    pub fn icons(&self) -> Vec<Entry> {
        with_state(|s| {
            s.items.retain(|i| unsafe { IsWindow(Some(hwnd(i.hwnd))) }.as_bool());
            s.pending = false;
            s.items
                .iter()
                .filter(|i| !i.hidden && i.icon.as_ref().is_some_and(|p| !p.blank))
                .filter_map(|i| {
                    let name = match i.app_name.as_deref() {
                        Some("Windows Explorer" | "Explorer") => shell_label(&i.tip)?,
                        app => label(&i.tip, app),
                    };
                    Some(Entry { key: i.key.clone(), name, icon: i.icon.clone()? })
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Sends the app the same messages the taskbar would for a click on its icon.
    pub fn click(&self, key: &Key, right: bool) {
        let Some((target, callback, uid, version, double)) = with_state(|s| {
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } as u32;
            let double = !right
                && s.last_click.as_ref().is_some_and(|(k, at)| k == key && now.wrapping_sub(*at) <= unsafe { GetDoubleClickTime() });
            s.last_click = (!right && !double).then(|| (key.clone(), now));
            let i = s.items.iter().find(|i| &i.key == key)?;
            Some((i.hwnd, i.callback, i.uid, i.version, double))
        })
        .flatten() else {
            return;
        };
        if callback == 0 {
            return;
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            // The app usually brings a window or menu to the front; we just had the click, so we may hand that on.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        let msgs: &[u32] = match (right, double) {
            (true, _) => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
            (false, false) => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
            (false, true) => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        };
        for &m in msgs {
            // Version 0 apps predate WM_CONTEXTMENU and NIN_SELECT.
            if version == 0 && (m == WM_CONTEXTMENU || m == NIN_SELECT) {
                continue;
            }
            let (wp, lp) = callback_args(version, uid, m, pt);
            unsafe {
                let _ = PostMessageW(Some(hwnd(target)), callback, wp, lp);
            }
        }
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TOP);
            let _ = DestroyWindow(self.hwnd);
        }
        STATE.with(|s| s.borrow_mut().take());
    }
}

/// The callback message arguments: version 4 packs the pointer position and the icon ID; older versions
/// send the icon ID and the mouse message.
fn callback_args(version: u32, uid: u32, msg: u32, pt: POINT) -> (WPARAM, LPARAM) {
    if version >= 4 {
        let wp = (pt.x as u16 as usize) | ((pt.y as u16 as usize) << 16);
        let lp = (msg & 0xffff) as isize | (((uid & 0xffff) as isize) << 16);
        (WPARAM(wp), LPARAM(lp))
    } else {
        (WPARAM(uid as usize), LPARAM(msg as isize))
    }
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut _)
}

/// Asks running apps to add their icons again; they get the same message when Explorer restarts.
fn announce() {
    unsafe {
        let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = PostMessageW(Some(HWND_BROADCAST), msg, WPARAM(0), LPARAM(0));
    }
}

fn own_process(h: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid == std::process::id()
}

/// Explorer's taskbar: the first `Shell_TrayWnd` that isn't ours.
pub fn explorer_tray() -> Option<HWND> {
    let mut after: Option<HWND> = None;
    loop {
        let h = unsafe { FindWindowExW(None, after, TRAY_CLASS, None) }.ok()?;
        if h.is_invalid() {
            return None;
        }
        if !own_process(h) {
            return Some(h);
        }
        after = Some(h);
    }
}

/// Puts our window first in line for `FindWindow`, and gives it Explorer's taskbar rectangle so apps that
/// measure "the taskbar" to place a pop-up get the same answer as before. It is never shown.
fn place(own: HWND) {
    let mut r = RECT::default();
    unsafe {
        if let Some(e) = explorer_tray() {
            let _ = GetWindowRect(e, &mut r);
        }
        let _ = SetWindowPos(own, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
    }
}

fn keep_on_top(own: HWND) {
    if unsafe { FindWindowW(TRAY_CLASS, None) }.unwrap_or_default() != own {
        place(own);
        // Explorer restarted (or got ahead of us): apps added their icons to it meanwhile.
        announce();
    }
}

unsafe extern "system" fn plain_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

unsafe extern "system" fn tray_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA if lp.0 != 0 => unsafe { on_copydata(wp, &*(lp.0 as *const CopyData), lp) },
        WM_TIMER if wp.0 == TIMER_TOP => {
            keep_on_top(h);
            LRESULT(0)
        }
        // Shell commands apps post to the taskbar (show desktop and the like) belong to Explorer.
        m if m == WM_COMMAND || (WM_USER..0x8000).contains(&m) => {
            if let Some(e) = explorer_tray() {
                unsafe {
                    let _ = PostMessageW(Some(e), m, wp, lp);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

unsafe fn on_copydata(wp: WPARAM, cds: &CopyData, lp: LPARAM) -> LRESULT {
    // Explorer first, outside any borrow: the call pumps sent messages, which may land here again.
    let forwarded = explorer_tray().and_then(|e| {
        let mut result = 0usize;
        let ok = unsafe { SendMessageTimeoutW(e, WM_COPYDATA, wp, lp, SMTO_ABORTIFHUNG, 3000, Some(&mut result)) };
        (ok.0 != 0).then_some(result)
    });
    if cds.kind != COPYDATA_NOTIFY_ICON {
        // Appbar messages and icon-rectangle queries: Explorer's answer is the answer.
        return LRESULT(forwarded.unwrap_or(0) as isize);
    }
    if !cds.data.is_null() {
        let bytes = unsafe { std::slice::from_raw_parts(cds.data, cds.len as usize) };
        if let Some(n) = parse(bytes) {
            apply(n);
        }
    }
    LRESULT(1)
}

fn parse(b: &[u8]) -> Option<Notify> {
    let u32_at = |o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    let flags = u32_at(off::FLAGS)?;
    let tip = b.get(off::TIP..off::TIP + off::TIP_LEN * 2).map(wide).unwrap_or_default();
    Some(Notify {
        msg: u32_at(off::MSG)?,
        // Handles travel as 32 bits and are sign-extended back.
        hwnd: u32_at(off::HWND)? as i32 as isize,
        uid: u32_at(off::UID)?,
        flags,
        callback: u32_at(off::CALLBACK)?,
        icon: u32_at(off::ICON)? as i32 as isize,
        tip,
        state: u32_at(off::STATE).unwrap_or(0),
        state_mask: u32_at(off::STATE_MASK).unwrap_or(0),
        version: u32_at(off::VERSION).unwrap_or(0),
        guid: if flags & NIF_GUID != 0 { b.get(off::GUID..off::GUID + 16).map(|g| g.try_into().expect("16 bytes")) } else { None },
    })
}

fn wide(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&units)
}

fn apply(n: Notify) {
    let key = match n.guid {
        Some(g) => Key::Guid(g),
        None => Key::Win(n.hwnd, n.uid),
    };
    let changed = with_state(|s| {
        match n.msg {
            NIM_ADD | NIM_MODIFY => {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(hwnd(n.hwnd), Some(&mut pid)) };
                // Our own icon would only open the notch from inside the notch.
                if pid == s.pid {
                    return false;
                }
                let at = match s.items.iter().position(|i| i.key == key) {
                    Some(at) => at,
                    // A modify for an icon we never saw (it was added before we started): take it as an add.
                    None if n.msg == NIM_ADD || n.flags & NIF_ICON != 0 => {
                        let app_name = process_name(pid);
                        s.items.push(Item { key: key.clone(), hwnd: n.hwnd, uid: n.uid, callback: 0, version: 0, icon: None, tip: String::new(), hidden: false, app_name });
                        s.items.len() - 1
                    }
                    None => return false,
                };
                let item = &mut s.items[at];
                if n.hwnd != 0 {
                    item.hwnd = n.hwnd;
                    item.uid = n.uid;
                }
                if n.flags & NIF_MESSAGE != 0 {
                    item.callback = n.callback;
                }
                if n.flags & NIF_ICON != 0 {
                    item.icon = icon_pixels(n.icon).map(Arc::new);
                }
                if n.flags & NIF_TIP != 0 {
                    item.tip = n.tip;
                }
                if n.flags & NIF_STATE != 0 && n.state_mask & NIS_HIDDEN != 0 {
                    item.hidden = n.state & NIS_HIDDEN != 0;
                }
                true
            }
            NIM_DELETE => {
                let before = s.items.len();
                s.items.retain(|i| i.key != key);
                s.items.len() != before
            }
            NIM_SETVERSION => {
                if let Some(i) = s.items.iter_mut().find(|i| i.key == key) {
                    i.version = n.version;
                }
                false
            }
            _ => false,
        }
    })
    .unwrap_or(false);
    if changed {
        with_state(|s| {
            if !s.pending {
                s.pending = true;
                unsafe {
                    let _ = PostMessageW(Some(s.notify), s.msg, WPARAM(0), LPARAM(0));
                }
            }
        });
    }
}

/// A tile label: the tooltip when it reads like a name ("Claude", "Ollama"), else the program's name.
/// Tooltips often carry a status after a separator ("Windows Security - No actions needed.").
fn label(tip: &str, app: Option<&str>) -> String {
    tidy(&raw_label(tip, app))
}

/// Windows' own icons (Explorer hosts them) are named by what they're about. The battery is skipped:
/// the page has a battery pill.
fn shell_label(tip: &str) -> Option<String> {
    let t = tip.trim().to_lowercase();
    // A nameless system icon (the power one draws without a tooltip until hovered) says nothing new.
    if t.is_empty() {
        return None;
    }
    let named = [("microphone", "Microphone"), ("camera", "Camera"), ("location", "Location"), ("bluetooth", "Bluetooth"), ("update", "Update")];
    if let Some((_, name)) = named.iter().find(|(k, _)| t.contains(k)) {
        return Some(name.to_string());
    }
    if t.contains('%') && ["battery", "available", "remaining", "plugged", "charg"].iter().any(|k| t.contains(k)) {
        return None;
    }
    Some(label(tip, Some("Windows")))
}

/// Tiles are narrow: drop vendor prefixes ("Windows Security" -> "Security") and version numbers.
fn tidy(name: &str) -> String {
    let name = ["Microsoft ", "Windows ", "Google "].iter().fold(name, |n, p| n.strip_prefix(p).unwrap_or(n));
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| !(w.starts_with(|c: char| c.is_ascii_digit()) || (w.len() > 1 && w.starts_with(['v', 'V']) && w[1..].starts_with(|c: char| c.is_ascii_digit()))))
        .collect();
    if words.is_empty() { name.trim().to_string() } else { words.join(" ") }
}

fn raw_label(tip: &str, app: Option<&str>) -> String {
    let first = tip.lines().next().unwrap_or("").trim();
    let head = [" - ", ": ", " \u{00B7} ", " | ", " ("].iter().fold(first, |s, sep| s.split(sep).next().unwrap_or(s)).trim();
    match app {
        // Readings and counts ("CPU 19%", "2 apps are using...") describe a state, not the app.
        Some(app) if head.is_empty() || head.chars().count() > 16 || head.contains('%') || head.starts_with(|c: char| c.is_ascii_digit()) => app.to_string(),
        _ if head.is_empty() => first.to_string(),
        _ => head.to_string(),
    }
}

/// The program's description from its version info ("Microsoft Teams"), or its file name.
fn process_name(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows_core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let described = crate::dock::icons::file_description(&path).filter(|d| d.chars().count() <= 20);
        let stem = path.rsplit(['\\', '/']).next().unwrap_or(&path).trim_end_matches(".exe").trim_end_matches(".EXE").to_string();
        described.or(Some(stem))
    }
}

/// Reads an icon handle (it may belong to another process; icons are shared system objects) into pixels.
fn icon_pixels(icon: isize) -> Option<Pixels> {
    if icon == 0 {
        return None;
    }
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(HICON(icon as *mut _), &mut info).ok()?;
        let result = (|| {
            if info.hbmColor.is_invalid() {
                return None;
            }
            let (w, h, mut px) = dib(info.hbmColor)?;
            let (pixels, _) = px.as_chunks_mut::<4>();
            if pixels.iter().all(|p| p[3] == 0) {
                // An old icon without alpha: the mask says which pixels show.
                let (mw, _, mask) = dib(info.hbmMask)?;
                if mw != w {
                    return None;
                }
                let (mask, _) = mask.as_chunks::<4>();
                for (p, m) in pixels.iter_mut().zip(mask) {
                    if m[0] == 0 {
                        p[3] = 255;
                    } else {
                        *p = [0; 4];
                    }
                }
            } else {
                // Icon alpha is straight; drawing wants premultiplied.
                for p in pixels.iter_mut() {
                    let a = p[3] as u32;
                    for c in &mut p[..3] {
                        *c = ((*c as u32 * a + 127) / 255) as u8;
                    }
                }
            }
            Some(Pixels::new(w, h, px))
        })();
        let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        result
    }
}

/// A bitmap's pixels as 32-bit top-down BGRA.
unsafe fn dib(bmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(HGDIOBJ(bmp.0), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth.max(1) as u32, info.bmHeight.unsigned_abs().max(1));
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bmp, 0, h, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (lines != 0).then_some((w, h, px))
    }
}

/// Quick Settings (Wi-Fi, sound, battery): the flyout the taskbar's status icons open.
pub fn open_quick_settings() {
    press(&[VK_LWIN, VK_A]);
}

/// Notification centre with the calendar.
pub fn open_notifications() {
    press(&[VK_LWIN, VK_N]);
}

pub fn open_settings_page(uri: &str) {
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL) };
    if r.0 as isize <= 32 {
        log::error(&format!("tray: could not open {uri}"));
    }
}

fn press(keys: &[VIRTUAL_KEY]) {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    };
    let inputs: Vec<INPUT> = keys.iter().map(|&k| key(k, false)).chain(keys.iter().rev().map(|&k| key(k, true))).collect();
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        log::error("tray: shortcut key press was blocked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(msg: u32, hwnd: u32, uid: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut b = vec![0u8; off::NID + 956];
        let mut put = |o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        put(0, 0x3475_3423);
        put(off::MSG, msg);
        put(off::NID, 956);
        put(off::HWND, hwnd);
        put(off::UID, uid);
        put(off::FLAGS, flags);
        put(off::CALLBACK, 0x8001);
        put(off::ICON, 0xFFFF_FFF0);
        put(off::STATE, NIS_HIDDEN);
        put(off::STATE_MASK, NIS_HIDDEN);
        put(off::VERSION, 4);
        for (i, c) in tip.encode_utf16().enumerate() {
            b[off::TIP + i * 2..off::TIP + i * 2 + 2].copy_from_slice(&c.to_le_bytes());
        }
        b[off::GUID] = 7;
        b
    }

    #[test]
    fn notify_data_is_read_from_the_shared_layout() {
        let n = parse(&buffer(NIM_ADD, 0x0001_2345, 9, NIF_MESSAGE | NIF_ICON | NIF_TIP, "Discord")).unwrap();
        assert_eq!((n.msg, n.hwnd, n.uid, n.callback), (NIM_ADD, 0x12345, 9, 0x8001));
        // Handles are sign-extended, as on a 64-bit system.
        assert_eq!(n.icon, -16);
        assert_eq!((n.tip.as_str(), n.state, n.version, n.guid), ("Discord", NIS_HIDDEN, 4, None));
        let g = parse(&buffer(NIM_MODIFY, 1, 1, NIF_GUID, "")).unwrap();
        assert_eq!(g.guid.unwrap()[0], 7);
        assert!(parse(&[0u8; 12]).is_none());
    }

    #[test]
    fn labels_prefer_short_names() {
        assert_eq!(label("Claude", Some("Claude Desktop")), "Claude");
        assert_eq!(label("Windows Security - No actions needed.", Some("x")), "Security");
        assert_eq!(label("Saylo v0.11.0", None), "Saylo");
        assert_eq!(label("", Some("Google Chrome")), "Chrome");
        assert_eq!(label("Windows", None), "Windows");
        assert_eq!(label("Headphones: 21%", None), "Headphones");
        assert_eq!(label("2 apps are using your microphone", Some("Explorer")), "Explorer");
        assert_eq!(label("CPU 19%\r\nMemory 76%", Some("Task Manager")), "Task Manager");
        assert_eq!(label("", Some("Saylo")), "Saylo");
        assert_eq!(label("", None), "");
    }

    #[test]
    fn windows_own_icons_get_plain_names() {
        assert_eq!(shell_label("2 apps are using your microphone").as_deref(), Some("Microphone"));
        assert_eq!(shell_label("97% available (plugged in)"), None);
        assert_eq!(shell_label(""), None);
    }

    #[test]
    fn dark_and_blank_icons_are_spotted() {
        let dark = Pixels::new(2, 2, [30, 30, 30, 255].repeat(4));
        let light = Pixels::new(2, 2, [230, 230, 230, 255].repeat(4));
        let clear = Pixels::new(2, 2, vec![0; 16]);
        assert_eq!((dark.dark, light.dark, clear.blank, light.blank), (true, false, true, false));
    }

    #[test]
    fn click_arguments_follow_the_icon_version() {
        let pt = POINT { x: 1200, y: 30 };
        let (wp, lp) = callback_args(4, 3, WM_CONTEXTMENU, pt);
        assert_eq!((wp.0 & 0xffff, wp.0 >> 16), (1200, 30));
        assert_eq!((lp.0 & 0xffff, lp.0 >> 16), (WM_CONTEXTMENU as isize, 3));
        let (wp, lp) = callback_args(0, 3, WM_LBUTTONUP, pt);
        assert_eq!((wp.0, lp.0), (3, WM_LBUTTONUP as isize));
    }
}
