//! The settings window: a sidebar of pages and a card per group, drawn with the same Direct2D and
//! Composition stack as the notch. Every change is written straight to config.toml (comments kept),
//! and the file watcher applies it, so the window and hand edits always agree.

mod model;
mod view;

use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, Compositor, SpriteVisual};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use std::collections::HashMap;

use crate::config::{self, Config};
use crate::gfx::{Gfx, Pen};
use crate::log;
use model::{ACCENTS, ITEMS, Kind, SPECIALS, number_literal, snap, string_literal};
use view::{El, Font, Frame, Glyph, Hot, Rgba};

const CLASS: PCWSTR = w!("NotchIsland.Settings");
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Scroll per wheel notch, in DIPs.
const WHEEL_STEP: f32 = 64.0;

/// The index of the Dock page, for opening the window straight on it.
pub fn dock_page() -> usize {
    model::PAGES.iter().position(|(p, _)| *p == model::PageId::Dock).unwrap_or(0)
}

/// What a click asks for that has to happen outside the app borrow (it runs a nested message loop).
pub enum After {
    Nothing,
    PickApp,
}

pub struct Settings {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    sprite: SpriteVisual,
    surface: CompositionDrawingSurface,
    icon: HICON,
    scale: f32,
    cfg: Config,
    page: usize,
    scroll: f32,
    hover: Option<Hot>,
    pressed: Option<Hot>,
    drag: Option<(usize, f64)>,
    autostart: bool,
    tracking: bool,
    frame: Frame,
    /// Shell names for pinned entries, looked up once each.
    names: HashMap<String, String>,
}

impl Settings {
    pub fn register(instance: HINSTANCE) -> Result<()> {
        unsafe { crate::app::register(instance, CLASS, Some(proc)) }
    }

    /// Opens the window centred on the monitor under the pointer.
    pub fn open(instance: HINSTANCE, compositor: &Compositor, gfx: &Gfx, cfg: &Config) -> Result<Self> {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
            let (mut dpi, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);

            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW;
            let (w, h) = outer_size(dpi, style, ex);
            let work = mi.rcWork;
            let x = work.left + ((work.right - work.left) - w) / 2;
            let y = work.top + ((work.bottom - work.top) - h) / 2;
            let hwnd = CreateWindowExW(ex, CLASS, w!("Notch Island Settings"), style, x, y, w, h, None, None, Some(instance), None)?;

            // Dark title bar in the window's own colour.
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
            let bg = view::BG;
            let caption = (bg[0] * 255.0) as u32 | ((bg[1] * 255.0) as u32) << 8 | ((bg[2] * 255.0) as u32) << 16;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const _, 4);
            let icon = crate::shell::make_icon().unwrap_or_default();
            if !icon.is_invalid() {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
            }

            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, false)?;
            let sprite = compositor.CreateSpriteVisual()?;
            let (surface, size) = surface_for(gfx, scale)?;
            let brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
            brush.SetStretch(CompositionStretch::None)?;
            brush.SetHorizontalAlignmentRatio(0.0)?;
            brush.SetVerticalAlignmentRatio(0.0)?;
            sprite.SetBrush(&brush)?;
            sprite.SetSize(size)?;
            target.SetRoot(&sprite)?;

            let mut s = Self {
                hwnd,
                _target: target,
                sprite,
                surface,
                icon,
                scale,
                cfg: cfg.clone(),
                page: 0,
                scroll: 0.0,
                hover: None,
                pressed: None,
                drag: None,
                autostart: crate::shell::autostart_enabled(),
                tracking: false,
                frame: Frame { els: Vec::new(), hots: Vec::new(), content_h: 0.0 },
                names: HashMap::new(),
            };
            s.redraw(gfx);
            s.focus();
            Ok(s)
        }
    }

    pub fn focus(&self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            // The first normal window a process shows takes the launcher's show command instead of ours
            // (hidden, when started by a script or the Run key): ask again if that happened.
            for _ in 0..2 {
                if !IsWindowVisible(self.hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
                }
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn show_page(&mut self, gfx: &Gfx, page: usize) {
        if page < model::PAGES.len() && page != self.page {
            self.page = page;
            self.scroll = 0.0;
            self.redraw(gfx);
        }
    }

    /// The settings file changed (here, by hand, or from the dock): show what it says now.
    pub fn set_config(&mut self, gfx: &Gfx, cfg: &Config) {
        if self.cfg != *cfg {
            self.cfg = cfg.clone();
            self.redraw(gfx);
        }
    }

    fn redraw(&mut self, gfx: &Gfx) {
        for raw in &self.cfg.dock.pinned {
            if !self.names.contains_key(raw) {
                let name = friendly_name(raw).unwrap_or_else(|| model::pin_label(raw));
                self.names.insert(raw.clone(), name);
            }
        }
        let path = config::path().display().to_string();
        let ctx = view::Ctx {
            cfg: &self.cfg,
            page: self.page,
            scroll: self.scroll,
            hover: self.hover,
            drag: self.drag,
            autostart: self.autostart,
            settings_path: &path,
            names: &self.names,
        };
        self.frame = view::build(&ctx);
        let max = view::max_scroll(self.frame.content_h);
        if self.scroll > max {
            self.scroll = max;
            return self.redraw(gfx);
        }
        let frame = &self.frame;
        log::check("draw settings", gfx.draw(&self.surface, self.scale, |p| render(p, frame)));
    }

    fn dip(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xffff) as i16 as f32;
        let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    fn on_move(&mut self, gfx: &Gfx, lp: LPARAM) {
        let (x, y) = self.dip(lp);
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            self.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        if let Some((i, _)) = self.drag
            && let Some(v) = self.slider_value(i, x)
        {
            self.drag = Some((i, v));
            return self.redraw(gfx);
        }
        let hover = view::hit(&self.frame, x, y);
        if hover != self.hover {
            self.hover = hover;
            self.redraw(gfx);
        }
    }

    fn on_leave(&mut self, gfx: &Gfx) {
        self.tracking = false;
        if self.hover.take().is_some() {
            self.redraw(gfx);
        }
    }

    fn on_down(&mut self, gfx: &Gfx, lp: LPARAM) {
        let (x, y) = self.dip(lp);
        let hot = view::hit(&self.frame, x, y);
        self.pressed = hot;
        unsafe { SetCapture(self.hwnd) };
        if let Some(Hot::Slider(i)) = hot {
            let v = self.slider_value(i, x);
            self.drag = v.map(|v| (i, v));
            self.redraw(gfx);
        }
    }

    fn on_up(&mut self, gfx: &Gfx, lp: LPARAM) -> After {
        let (x, y) = self.dip(lp);
        let pressed = self.pressed.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        if let Some((i, v)) = self.drag.take() {
            if let Kind::Slider { step, .. } = ITEMS[i].kind {
                self.write(i, &number_literal(v, step));
            }
            self.redraw(gfx);
            return After::Nothing;
        }
        match (pressed, view::hit(&self.frame, x, y)) {
            (Some(a), Some(b)) if a == b => self.activate(gfx, a),
            _ => After::Nothing,
        }
    }

    fn on_capture_lost(&mut self, gfx: &Gfx) {
        self.pressed = None;
        if self.drag.take().is_some() {
            self.redraw(gfx);
        }
    }

    fn on_wheel(&mut self, gfx: &Gfx, delta: i16) {
        let max = view::max_scroll(self.frame.content_h);
        let next = (self.scroll - delta as f32 / 120.0 * WHEEL_STEP).clamp(0.0, max);
        if next != self.scroll {
            self.scroll = next;
            self.hover = None;
            self.redraw(gfx);
        }
    }

    fn on_dpi(&mut self, gfx: &Gfx, dpi: u32, suggested: &RECT) {
        self.scale = dpi.max(96) as f32 / 96.0;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        if let Some((surface, size)) = log::check("settings surface", surface_for(gfx, self.scale))
            && let Some(brush) = log::check("settings brush", self.sprite.Compositor().and_then(|c| c.CreateSurfaceBrushWithSurface(&surface)))
        {
            let _ = brush.SetStretch(CompositionStretch::None);
            let _ = brush.SetHorizontalAlignmentRatio(0.0);
            let _ = brush.SetVerticalAlignmentRatio(0.0);
            let _ = self.sprite.SetBrush(&brush);
            let _ = self.sprite.SetSize(size);
            self.surface = surface;
        }
        self.redraw(gfx);
    }

    fn slider_value(&self, i: usize, x: f32) -> Option<f64> {
        let Kind::Slider { min, max, step, .. } = ITEMS[i].kind else { return None };
        let (r, ..) = self.frame.hots.iter().find(|(_, h, _)| *h == Hot::Slider(i))?;
        Some(snap(min + view::slider_t(r, x) * (max - min), min, max, step))
    }

    fn activate(&mut self, gfx: &Gfx, hot: Hot) -> After {
        match hot {
            Hot::Nav(i) => {
                if self.page != i {
                    self.page = i;
                    self.scroll = 0.0;
                    self.hover = None;
                }
            }
            Hot::Toggle(i) => {
                if let Kind::Toggle(get) = ITEMS[i].kind {
                    self.write(i, if get(&self.cfg) { "false" } else { "true" });
                }
            }
            Hot::Choice(i, n) => {
                if let Kind::Choice { options, .. } = ITEMS[i].kind {
                    self.write(i, &string_literal(options[n].0));
                }
            }
            Hot::Accent(n) => {
                let value = if n == 0 { "auto" } else { ACCENTS[n - 1].0 };
                if let Some(i) = ITEMS.iter().position(|it| matches!(it.kind, Kind::Accent)) {
                    self.write(i, &string_literal(value));
                }
            }
            Hot::Slider(_) => {}
            Hot::PinUp(i) => self.move_pin(i, i - 1),
            Hot::PinDown(i) => self.move_pin(i, i + 1),
            Hot::PinRemove(i) => {
                let mut pins = self.cfg.dock.pinned.clone();
                if i < pins.len() {
                    pins.remove(i);
                    self.write_pins(pins);
                }
            }
            Hot::AddApp => return After::PickApp,
            Hot::AddSpecial(k) => self.add_pin(SPECIALS[k].0),
            Hot::Autostart => {
                crate::shell::set_autostart(!self.autostart);
                self.autostart = crate::shell::autostart_enabled();
            }
            Hot::OpenFile => crate::shell::open_settings(),
            Hot::OpenLogs => {
                if let Some(base) = std::env::var_os("LOCALAPPDATA") {
                    let dir = std::path::Path::new(&base).join("NotchIsland");
                    unsafe {
                        ShellExecuteW(None, w!("open"), &HSTRING::from(dir.as_os_str()), None, None, SW_SHOWNORMAL);
                    }
                }
            }
        }
        self.redraw(gfx);
        After::Nothing
    }

    /// Writes one setting, then reads the file back so the window shows what was saved.
    fn write(&mut self, i: usize, literal: &str) {
        let item = &ITEMS[i];
        match config::write_value(item.table, item.key, literal) {
            Ok(()) => self.cfg = Config::load(Some(&self.cfg)),
            Err(e) => log::error(&format!("settings: saving {}.{}: {e}", item.table, item.key)),
        }
    }

    fn write_pins(&mut self, pins: Vec<String>) {
        match config::write_dock_pins(&pins) {
            Ok(()) => self.cfg = Config::load(Some(&self.cfg)),
            Err(e) => log::error(&format!("settings: saving pins: {e}")),
        }
    }

    fn move_pin(&mut self, from: usize, to: usize) {
        let mut pins = self.cfg.dock.pinned.clone();
        if from < pins.len() && to < pins.len() {
            pins.swap(from, to);
            self.write_pins(pins);
        }
    }

    /// Adds a pin, ahead of a trailing Downloads stack so that stays at the end.
    pub fn add_pin(&mut self, entry: &str) {
        let mut pins = self.cfg.dock.pinned.clone();
        if pins.iter().any(|p| p.eq_ignore_ascii_case(entry)) {
            return;
        }
        let at = if pins.last().is_some_and(|p| p.eq_ignore_ascii_case("@downloads")) && !entry.eq_ignore_ascii_case("@downloads") { pins.len() - 1 } else { pins.len() };
        pins.insert(at, entry.to_string());
        self.write_pins(pins);
    }

    pub fn add_picked(&mut self, gfx: &Gfx, path: &str) {
        self.add_pin(path);
        self.redraw(gfx);
    }

}

impl Drop for Settings {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// The name the shell shows for a pin: "Terminal" for its app ID, "Task Manager" for taskmgr.exe.
fn friendly_name(raw: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::SearchPathW;
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    if raw.starts_with('@') {
        return None;
    }
    let id = raw.strip_prefix("shell:AppsFolder\\").unwrap_or(raw);
    if id.contains('!') && !id.contains('\\') {
        return crate::dock::icons::display_name(&format!("shell:AppsFolder\\{id}"));
    }
    if !raw.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    let mut buf = [0u16; 1024];
    let n = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(raw), Some(&mut buf)) } as usize;
    let mut path = String::from_utf16_lossy(&buf[..n.saturating_sub(1).min(buf.len())]);
    if !path.contains('\\') {
        // A bare name like chrome.exe or taskmgr.exe: look where the Run box would, App Paths first.
        path = app_path(&path).or_else(|| {
            let n = unsafe { SearchPathW(None, &HSTRING::from(path.as_str()), None, Some(&mut buf), None) } as usize;
            (n > 0 && n <= buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
        })?;
    }
    crate::dock::icons::display_name(&path).filter(|n| n.chars().count() <= 32)
}

/// The registered full path of an exe name (Software\Microsoft\Windows\CurrentVersion\App Paths).
fn app_path(exe: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}"));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| {
        let mut buf = [0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let ok = unsafe { RegGetValueW(root, &key, None, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) }.is_ok();
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        ok.then(|| String::from_utf16_lossy(&buf[..n]).trim_matches('"').to_string()).filter(|p| !p.is_empty())
    })
}

/// Outer window size for the fixed client area at this DPI.
fn outer_size(dpi: u32, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE) -> (i32, i32) {
    let k = dpi.max(96) as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (view::WIN_W * k).round() as i32, bottom: (view::WIN_H * k).round() as i32 };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi);
    }
    (r.right - r.left, r.bottom - r.top)
}

fn surface_for(gfx: &Gfx, scale: f32) -> Result<(CompositionDrawingSurface, Vector2)> {
    let (w, h) = ((view::WIN_W * scale).ceil(), (view::WIN_H * scale).ceil());
    Ok((gfx.surface(w as i32, h as i32)?, Vector2::new(w, h)))
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: c[3] }
}

fn render(p: &Pen, frame: &Frame) -> Result<()> {
    let f = p.fonts();
    for el in &frame.els {
        match el {
            El::Rect { r, radius, color: c } => p.round_rect(r.x, r.y, r.w, r.h, *radius, color(*c))?,
            El::Text { r, s, font, color: c } => {
                let fmt = match font {
                    Font::AppTitle => &f.title,
                    Font::PageTitle => &f.stat,
                    Font::Section | Font::NavActive => &f.title_small,
                    Font::Label => &f.time,
                    Font::Help => &f.small,
                    Font::Value => &f.pct,
                    Font::Nav => &f.sub,
                    Font::Button => &f.center_sub,
                };
                p.text(s, fmt, (r.x, r.y, r.right(), r.bottom()), color(*c))?;
            }
            El::Line { a, b, width, color: c } => p.line(a.0, a.1, b.0, b.1, *width, color(*c))?,
            El::Circle { c, r, color: k } => p.dot(c.0, c.1, *r, color(*k))?,
            El::Ring { c, r, width, color: k } => p.ring(c.0, c.1, *r, *width, color(*k))?,
            El::Glyph { g, c, color: k } => glyph(p, *g, c.0, c.1, color(*k))?,
            El::ClipBegin(r) => p.push_clip(r.x, r.y, r.w, r.h),
            El::ClipEnd => p.pop_clip(),
        }
    }
    Ok(())
}

fn glyph(p: &Pen, g: Glyph, cx: f32, cy: f32, c: D2D1_COLOR_F) -> Result<()> {
    let w = 1.7;
    match g {
        Glyph::Up => {
            p.line(cx - 4.5, cy + 2.0, cx, cy - 2.5, w, c)?;
            p.line(cx, cy - 2.5, cx + 4.5, cy + 2.0, w, c)
        }
        Glyph::Down => {
            p.line(cx - 4.5, cy - 2.0, cx, cy + 2.5, w, c)?;
            p.line(cx, cy + 2.5, cx + 4.5, cy - 2.0, w, c)
        }
        Glyph::Close => {
            p.line(cx - 4.0, cy - 4.0, cx + 4.0, cy + 4.0, w, c)?;
            p.line(cx + 4.0, cy - 4.0, cx - 4.0, cy + 4.0, w, c)
        }
        Glyph::Plus => {
            p.line(cx - 4.0, cy, cx + 4.0, cy, w, c)?;
            p.line(cx, cy - 4.0, cx, cy + 4.0, w, c)
        }
    }
}

/// Asks for an app or shortcut to pin. Runs a modal dialog: call outside the app borrow.
pub fn pick_app(owner: HWND) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC { pszName: w!("Apps and shortcuts"), pszSpec: w!("*.exe;*.lnk") },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dialog.SetFileTypes(&filters).ok()?;
        dialog.SetTitle(w!("Pin an app to the dock")).ok()?;
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use crate::app::with_settings;
    let handled = match msg {
        WM_MOUSEMOVE => with_settings(|s, g| s.on_move(g, lp)),
        WM_MOUSELEAVE => with_settings(|s, g| s.on_leave(g)),
        WM_LBUTTONDOWN => with_settings(|s, g| s.on_down(g, lp)),
        WM_LBUTTONUP => {
            if let Some(After::PickApp) = with_settings(|s, g| s.on_up(g, lp))
                && let Some(path) = pick_app(hwnd)
            {
                with_settings(|s, g| s.add_picked(g, &path));
            }
            Some(())
        }
        WM_CAPTURECHANGED => with_settings(|s, g| s.on_capture_lost(g)),
        WM_MOUSEWHEEL => with_settings(|s, g| s.on_wheel(g, ((wp.0 >> 16) & 0xffff) as u16 as i16)),
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let hand = with_settings(|s, _| s.hover.is_some() || s.drag.is_some()).unwrap_or(false);
            unsafe {
                let _ = SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
            }
            return LRESULT(1);
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            crate::app::close_settings();
            Some(())
        }
        WM_DPICHANGED => {
            let dpi = ((wp.0 >> 16) & 0xffff) as u32;
            let suggested = unsafe { *(lp.0 as *const RECT) };
            with_settings(|s, g| s.on_dpi(g, dpi, &suggested))
        }
        WM_CLOSE => {
            crate::app::close_settings();
            Some(())
        }
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
