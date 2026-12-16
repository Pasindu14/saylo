//! Reserves a strip along the bottom of the screen for the dock, the way the taskbar reserves its own:
//! Windows shrinks the work area, so maximised windows stop at the dock's top edge instead of sliding
//! under it. Registered on the dock's window; removed when the dock goes.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage};

pub struct Reservation {
    hwnd: HWND,
    height: i32,
    rect: RECT,
}

impl Reservation {
    /// `msg` comes back to `hwnd` when the shell moves appbars around (ABN_POSCHANGED and friends).
    pub fn new(hwnd: HWND, msg: u32, height: i32) -> Option<Self> {
        let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: msg, ..Default::default() };
        if unsafe { SHAppBarMessage(ABM_NEW, &mut data) } == 0 {
            crate::log::error("dock: could not reserve screen space (appbar registration failed)");
            return None;
        }
        let mut r = Self { hwnd, height, rect: RECT::default() };
        r.place();
        Some(r)
    }

    /// Claims `height` pixels along the bottom of the primary monitor, above anything already docked
    /// there (a visible taskbar).
    pub fn place(&mut self) {
        let mon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = unsafe { GetMonitorInfoW(mon, &mut mi) };
        let m = mi.rcMonitor;
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uEdge: ABE_BOTTOM,
            rc: RECT { left: m.left, top: m.bottom - self.height, right: m.right, bottom: m.bottom },
            ..Default::default()
        };
        unsafe {
            // The shell moves the proposed rect clear of other appbars; keep our height from its bottom.
            SHAppBarMessage(ABM_QUERYPOS, &mut data);
            data.rc.top = data.rc.bottom - self.height;
            SHAppBarMessage(ABM_SETPOS, &mut data);
        }
        self.rect = data.rc;
    }

    /// The bottom of the reserved strip: where the dock sits.
    pub fn bottom(&self) -> i32 {
        self.rect.bottom
    }

    pub fn set_height(&mut self, height: i32) {
        if height != self.height {
            self.height = height;
            self.place();
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: self.hwnd, ..Default::default() };
        unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut data);
        }
    }
}
