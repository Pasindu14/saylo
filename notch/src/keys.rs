//! Low-level keyboard hook for the volume keys. Swallowing them is the only reliable way to stop the
//! Windows 11 volume pop-up, which is drawn inside the shell rather than in a window we could hide.
//! The hook only posts a message, so it adds no measurable latency to typing.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_SYSKEYDOWN, WindowFromPoint,
};
use windows_core::Result;

static TARGET: AtomicIsize = AtomicIsize::new(0);
static MSG: AtomicU32 = AtomicU32::new(0);
/// Off while hidden for fullscreen: games get the normal Windows behaviour.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub struct KeyHook(HHOOK);

impl KeyHook {
    /// Posts `msg` with wParam = virtual-key code on each volume key press (auto-repeat included).
    pub fn install(hwnd: HWND, msg: u32) -> Result<Self> {
        TARGET.store(hwnd.0 as isize, Ordering::Relaxed);
        MSG.store(msg, Ordering::Relaxed);
        unsafe {
            let module = GetModuleHandleW(None)?;
            Ok(Self(SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), Some(module.into()), 0)?))
        }
    }
}

impl Drop for KeyHook {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Relaxed);
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && ACTIVE.load(Ordering::Relaxed) {
        let key = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let vk = key.vkCode as u16;
        if vk == VK_VOLUME_UP.0 || vk == VK_VOLUME_DOWN.0 || vk == VK_VOLUME_MUTE.0 {
            let msg = wp.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let target = HWND(TARGET.load(Ordering::Relaxed) as *mut _);
                unsafe {
                    let _ = PostMessageW(Some(target), MSG.load(Ordering::Relaxed), WPARAM(vk as usize), LPARAM(0));
                }
            }
            // Swallow down and up alike so the shell never sees the key.
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

static WHEEL_TARGET: AtomicIsize = AtomicIsize::new(0);
static WHEEL_MSG: AtomicU32 = AtomicU32::new(0);
static WHEEL_OVER: AtomicIsize = AtomicIsize::new(0);

/// Wheel capture while the pointer is over the notch. Windows does not route the wheel to our
/// no-activate overlay, so this short-lived hook takes it instead (and keeps the page below from scrolling).
/// Installed on mouse enter, removed on leave: no cost the rest of the time.
pub struct WheelHook(HHOOK);

impl WheelHook {
    /// Posts `msg` to `hwnd` with wParam = wheel delta (as i16 bits), only while the pointer is over `over`.
    pub fn install(hwnd: HWND, over: HWND, msg: u32) -> Result<Self> {
        WHEEL_TARGET.store(hwnd.0 as isize, Ordering::Relaxed);
        WHEEL_OVER.store(over.0 as isize, Ordering::Relaxed);
        WHEEL_MSG.store(msg, Ordering::Relaxed);
        unsafe {
            let module = GetModuleHandleW(None)?;
            Ok(Self(SetWindowsHookExW(WH_MOUSE_LL, Some(wheel_hook), Some(module.into()), 0)?))
        }
    }
}

impl Drop for WheelHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

unsafe extern "system" fn wheel_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let kind = wp.0 as u32;
    if code == HC_ACTION as i32 && (kind == WM_MOUSEWHEEL || kind == WM_MOUSEHWHEEL) {
        let info = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        // Belt and braces: if a mouse-leave was ever missed, never eat scrolls meant for other windows.
        let under = unsafe { WindowFromPoint(info.pt) };
        crate::log::debug(|| format!("hook wheel at {},{} under={:?} over={:#x}", info.pt.x, info.pt.y, under.0, WHEEL_OVER.load(Ordering::Relaxed)));
        if under.0 as isize != WHEEL_OVER.load(Ordering::Relaxed) {
            return unsafe { CallNextHookEx(None, code, wp, lp) };
        }
        let delta = (info.mouseData >> 16) as u16;
        let target = HWND(WHEEL_TARGET.load(Ordering::Relaxed) as *mut _);
        unsafe {
            // Keep the event's screen Y with the direction so the app can hit-test the top grip.
            let position = LPARAM(((info.pt.y as isize) << 1) | (kind == WM_MOUSEHWHEEL) as isize);
            let _ = PostMessageW(Some(target), WHEEL_MSG.load(Ordering::Relaxed), WPARAM(delta as usize), position);
        }
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
