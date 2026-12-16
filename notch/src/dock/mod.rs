//! A floating, macOS-style dock along the bottom of the primary screen: pinned apps first, then
//! whatever else is running, a dot under running apps, and icons that grow under the pointer.
//!
//! Three windows, same trick as the notch:
//! - visual: click-through, holds the Composition tree;
//! - input: invisible (alpha 1), sized to the shelf, so only the dock itself takes clicks;
//! - trigger: a 2 px strip on the bottom edge that reveals the dock when auto-hide is on.
//!
//! Click an app to open or switch to it, middle-click for a new window, right-click for its windows
//! and options, drag to reorder (drag into the pinned side to pin, drag up and off to unpin).

mod appbar;
mod apps;
mod geom;
pub(crate) mod icons;
mod model;
mod preview;
mod stack;
mod taskbar;
mod visual;

pub use taskbar::{GUARD_ARG, guard as guard_taskbar};

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::UI::Composition::Compositor;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, Interface, PCWSTR, Result, w};


use crate::config::{self, DockCfg, HideMode};
use crate::gfx::Gfx;
use crate::log;
use apps::{Change, Scanner, Watch};
use geom::{Geom, Slot};
use icons::{Icon, IconLoader};
use model::{Pin, Tile};
use preview::Preview;
use stack::{Hit, Stack};
use taskbar::TaskbarHider;
use visual::{Dot, DockVisual, Frame};

const VISUAL_CLASS: PCWSTR = w!("NotchIsland.Dock");
const INPUT_CLASS: PCWSTR = w!("NotchIsland.DockInput");

const WM_APP_WINDOWS: u32 = WM_APP + 1;
const WM_APP_ICONS: u32 = WM_APP + 2;
/// Appbar notifications for the reserved strip.
const WM_APP_APPBAR: u32 = WM_APP + 3;
/// ABN_POSCHANGED: other appbars (the taskbar) moved or resized.
const ABN_POSCHANGED: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

const TIMER_RESCAN: usize = 1;
const TIMER_REVEAL: usize = 2;
const TIMER_HIDE: usize = 3;
const TIMER_PREVIEW: usize = 4;
const TIMER_PREVIEW_HIDE: usize = 5;
const TIMER_PEEK: usize = 6;
const TIMER_STACK_HIDE: usize = 7;
/// How long the dock peeks out for an app asking for attention or a finished download.
const PEEK_MS: u32 = 2600;
/// Apps flash their taskbar button over and over; bounce at most this often.
const REBOUNCE: Duration = Duration::from_secs(4);
/// HSHELL_FLASH: a window called FlashWindow (the taskbar turns its button orange).
const HSHELL_FLASH: usize = 0x8006;
/// Rest on a running app this long to see its windows.
const PREVIEW_DWELL_MS: u32 = 380;
/// Time to cross the gap between the dock and the preview card.
const PREVIEW_LINGER_MS: u32 = 300;
/// Window events come in bursts (an app opening shows, names and uncloaks several windows): one rescan per burst.
const RESCAN_MS: u32 = 90;
/// Rest on the bottom edge this long to bring the dock up, so passing through doesn't pop it.
const REVEAL_MS: u32 = 140;
/// How long the dock stays up after the pointer leaves it.
const HIDE_MS: u32 = 450;
/// Revealed but never entered: give up after this.
const UNUSED_HIDE_MS: u32 = 1500;
const TRIGGER_PX: i32 = 2;
/// Pointer travel (DIPs) before a press becomes a drag.
const DRAG_DIP: f32 = 6.0;
const MENU_TITLES: usize = 10;
const SEPARATOR_KEY: &str = "--separator--";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn contains(&self, p: POINT) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }
}

/// A left button held on a tile. Becomes a drag once the pointer travels.
struct Press {
    key: String,
    start: POINT,
    dragging: bool,
    /// Dragged up and off the dock: dropping it here unpins it.
    removing: bool,
}

#[derive(Clone, Debug)]
enum Action {
    Activate(isize),
    NewWindow,
    Pin,
    Unpin,
    Close,
    Settings,
}

/// A right-click menu, built while holding the dock and shown after letting go of it (menus run a
/// nested message loop).
pub struct Menu {
    key: String,
    items: Vec<(String, Option<Action>)>,
}

pub struct Dock {
    hwnd: HWND,
    input: HWND,
    trigger: HWND,
    compositor: Compositor,
    target: DesktopWindowTarget,
    visual: DockVisual,
    frame: Frame,
    cfg: DockCfg,
    pins: Vec<Pin>,
    tiles: Vec<Tile>,
    /// Slot layout shown on screen, and the tile behind each slot (None for the divider).
    slots: Vec<Slot>,
    slot_tile: Vec<Option<usize>>,
    order: Vec<String>,
    scanner: Scanner,
    icons: IconLoader,
    icon_cache: HashMap<String, Option<Icon>>,
    names: HashMap<String, String>,
    requested: HashSet<String>,
    watch: Watch,
    hover: bool,
    tracking: bool,
    /// Auto-hide: the pointer rested on the edge and the dock is up.
    revealed: bool,
    /// Hidden for a fullscreen app.
    suppressed: bool,
    rescan_pending: bool,
    menu_open: bool,
    input_rect: Rect,
    /// The widest the magnified icons get, for the current tiles: the input window is sized to it once
    /// per hover instead of following the pointer (resizing a window on every mouse move made hover lag).
    hover_extent: Option<f32>,
    trigger_rect: Rect,
    press: Option<Press>,
    /// While dragging: tile keys in their live order, and how many of them are pinned.
    arrangement: Option<(Vec<String>, usize)>,
    preview: Option<Preview>,
    preview_hover: bool,
    preview_tracking: bool,
    /// The tile under the pointer, for the label and the preview dwell.
    hovered: Option<String>,
    stack: Option<Stack>,
    stack_hover: bool,
    stack_tracking: bool,
    taskbar: Option<TaskbarHider>,
    /// The strip kept clear of maximised windows (`dock.reserve_space`).
    reserve: Option<appbar::Reservation>,
    /// Smart hide: the front window overlaps the dock.
    dodge: bool,
    /// Showing briefly for an attention request or a download, though it would be hidden.
    peek: bool,
    /// The tile of the window in front.
    active: Option<String>,
    /// Tiles asking for attention, and when each last bounced.
    attention: HashMap<String, Instant>,
}

impl Dock {
    pub fn register(instance: HINSTANCE) -> Result<()> {
        unsafe {
            crate::app::register(instance, VISUAL_CLASS, Some(visual_proc))?;
            crate::app::register(instance, INPUT_CLASS, Some(input_proc))?;
            crate::app::register(instance, preview::CLASS, Some(preview_proc))?;
            crate::app::register(instance, stack::CLASS, Some(stack_proc))
        }
    }

    pub fn new(instance: HINSTANCE, compositor: &Compositor, gfx: &Gfx, cfg: &DockCfg, suppressed: bool) -> Result<Self> {
        // First, so the work area (and with it the dock's place) already counts the taskbar as gone.
        let taskbar = if cfg.hide_taskbar {
            Some(TaskbarHider::start())
        } else {
            // A run that hid it may have died before restoring it.
            taskbar::restore();
            None
        };
        let mut frame = Frame::current(geom_of(cfg), None);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                VISUAL_CLASS,
                w!("Notch Island Dock"),
                WS_POPUP,
                frame.win_x,
                frame.win_y,
                frame.win_w,
                frame.win_h,
                None,
                None,
                Some(instance),
                None,
            )?;
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            let input_window = |name: PCWSTR| -> Result<HWND> {
                let h = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    INPUT_CLASS,
                    name,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(instance),
                    None,
                )?;
                // Alpha 1 is invisible but still hit-testable; alpha 0 would let clicks fall through.
                SetLayeredWindowAttributes(h, COLORREF(0), 1, LWA_ALPHA)?;
                Ok(h)
            };
            // Keep maximised windows above the dock: reserve its strip, then sit in it.
            let reserve = if cfg.reserve_space { appbar::Reservation::new(hwnd, WM_APP_APPBAR, frame.reserve_px()) } else { None };
            if let Some(r) = &reserve {
                frame = Frame::current(geom_of(cfg), Some(r.bottom()));
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), frame.win_x, frame.win_y, frame.win_w, frame.win_h, SWP_NOACTIVATE);
            }
            let input = input_window(w!("Notch Island Dock Input"))?;
            let trigger = input_window(w!("Notch Island Dock Edge"))?;

            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)?;
            let visual = DockVisual::new(compositor, gfx, frame)?;
            target.SetRoot(&visual.root)?;

            let mut dock = Self {
                hwnd,
                input,
                trigger,
                compositor: compositor.clone(),
                target,
                visual,
                frame,
                cfg: cfg.clone(),
                pins: resolve_pins(&cfg.pinned),
                tiles: Vec::new(),
                slots: Vec::new(),
                slot_tile: Vec::new(),
                order: Vec::new(),
                scanner: Scanner::default(),
                icons: IconLoader::start(hwnd, WM_APP_ICONS),
                icon_cache: HashMap::new(),
                names: HashMap::new(),
                requested: HashSet::new(),
                watch: Watch::start(hwnd, WM_APP_WINDOWS, cfg.hide_taskbar),
                hover: false,
                tracking: false,
                revealed: false,
                suppressed,
                rescan_pending: false,
                menu_open: false,
                input_rect: Rect::default(),
                hover_extent: None,
                trigger_rect: Rect::default(),
                press: None,
                arrangement: None,
                preview: log::check("dock preview window", Preview::new(instance, compositor)),
                preview_hover: false,
                preview_tracking: false,
                hovered: None,
                stack: log::check("dock stack window", Stack::new(instance, compositor)),
                stack_hover: false,
                stack_tracking: false,
                taskbar,
                reserve,
                dodge: false,
                peek: false,
                active: None,
                attention: HashMap::new(),
            };
            // Flash requests come through the shell hook, the same signal the taskbar listens to.
            if !RegisterShellHookWindow(hwnd).as_bool() {
                log::error("dock: shell hook registration failed; no attention bounce");
            }
            dock.on_foreground();
            dock.rescan(gfx, true);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            dock.sync();
            Ok(dock)
        }
    }

    /// Settings changed only the pins: apply them in place instead of rebuilding the dock.
    pub fn set_pins(&mut self, gfx: &Gfx, cfg: &DockCfg) {
        if cfg.pinned != self.cfg.pinned {
            self.cfg = cfg.clone();
            self.pins = resolve_pins(&cfg.pinned);
            self.rescan(gfx, true);
        }
    }

    pub fn set_suppressed(&mut self, on: bool) {
        if self.suppressed != on {
            self.suppressed = on;
            if on {
                self.revealed = false;
            }
            self.sync();
        }
    }

    /// Whether the dock wants to be out of the way right now (before the pointer has its say).
    fn hides(&self) -> bool {
        match self.cfg.auto_hide.mode() {
            HideMode::Never => false,
            HideMode::Always => true,
            HideMode::Smart => self.dodge,
        }
    }

    fn stack_open(&self) -> bool {
        self.stack.as_ref().is_some_and(Stack::is_open)
    }

    fn shown(&self) -> bool {
        !self.suppressed
            && (!self.hides()
                || self.revealed
                || self.hover
                || self.menu_open
                || self.press.is_some()
                || self.preview_hover
                || self.stack_hover
                || self.stack_open()
                || self.peek)
    }

    /// Applies show/hide to the visuals and the input and trigger windows.
    fn sync(&mut self) {
        let shown = self.shown();
        if !shown {
            self.hide_preview();
            self.hide_stack();
        }
        log::check("dock show", self.visual.set_shown(shown));
        self.place_input();
        let want_trigger = !self.suppressed && self.hides() && !shown;
        unsafe {
            if want_trigger {
                let r = self.trigger_rect;
                let _ = SetWindowPos(self.trigger, Some(HWND_TOPMOST), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                let _ = ShowWindow(self.trigger, SW_HIDE);
            }
        }
    }

    /// Sizes the input window to the shelf (and the magnified icons above it while hovered).
    fn place_input(&mut self) {
        let f = &self.frame;
        let s = f.scale;
        let (_, bw) = f.geom.centers(&self.slots);
        let mut half = bw * s / 2.0;
        let mut top = f.shelf_top;
        if self.hover {
            let geom = f.geom;
            let slots = &self.slots;
            let extent = *self.hover_extent.get_or_insert_with(|| geom.max_growth(slots));
            half += extent * s / 2.0;
            top -= f.geom.grow() * s;
        }
        let x0 = (f.win_x as f32 + f.cx - half).floor() as i32 - 1;
        let x1 = (f.win_x as f32 + f.cx + half).ceil() as i32 + 1;
        let y0 = f.win_y + top.floor() as i32;
        // Down to the screen edge: the margin under the shelf belongs to the dock too.
        let rect = Rect { x: x0, y: y0, w: x1 - x0, h: f.win_y + f.win_h - y0 };
        self.trigger_rect = Rect { x: x0, y: f.win_y + f.win_h - TRIGGER_PX, w: x1 - x0, h: TRIGGER_PX };
        unsafe {
            if !self.shown() || self.slots.is_empty() {
                let _ = ShowWindow(self.input, SW_HIDE);
                self.input_rect = Rect::default();
                return;
            }
            if rect != self.input_rect || !IsWindowVisible(self.input).as_bool() {
                let _ = SetWindowPos(self.input, Some(HWND_TOPMOST), rect.x, rect.y, rect.w, rect.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                self.input_rect = rect;
            }
        }
    }

    /// A screen x in DIPs from the dock centre.
    fn px_at(&self, p: POINT) -> f32 {
        (p.x as f32 - self.frame.win_x as f32 - self.frame.cx) / self.frame.scale
    }

    fn geom(&self) -> Geom {
        if self.cfg.magnification > 1.0 { self.frame.geom } else { Geom { mag: 1.0, ..self.frame.geom } }
    }

    /// The tile under a screen point, if it's over an icon.
    fn tile_at(&self, p: POINT) -> Option<usize> {
        self.geom().hit(&self.slots, self.px_at(p)).and_then(|slot| self.slot_tile[slot])
    }

    fn tile(&self, key: &str) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.key == key)
    }

    fn name_of(&self, t: &Tile) -> String {
        self.names.get(&t.key).cloned().unwrap_or_else(|| t.label.clone())
    }

    fn on_windows_changed(&mut self) {
        if !self.rescan_pending {
            self.rescan_pending = true;
            unsafe { SetTimer(Some(self.hwnd), TIMER_RESCAN, RESCAN_MS, None) };
        }
    }

    fn rescan(&mut self, gfx: &Gfx, force: bool) {
        self.rescan_pending = false;
        let wins = self.scanner.scan();
        let tiles = model::tiles(&self.pins, &wins, &mut self.order);
        if force || tiles != self.tiles {
            self.tiles = tiles;
            self.apply_tiles(gfx);
        }
    }

    /// Tile indices in display order and how many are pinned: the live drag order while dragging.
    fn display_order(&self) -> (Vec<usize>, usize) {
        if let Some((keys, pinned)) = &self.arrangement {
            let mut idx: Vec<usize> = keys.iter().filter_map(|k| self.tiles.iter().position(|t| &t.key == k)).collect();
            let pinned = (*pinned).min(idx.len());
            // Apps that opened mid-drag go at the end.
            idx.extend((0..self.tiles.len()).filter(|i| !keys.contains(&self.tiles[*i].key)));
            return (idx, pinned);
        }
        ((0..self.tiles.len()).collect(), self.tiles.iter().filter(|t| t.pinned()).count())
    }

    fn apply_tiles(&mut self, gfx: &Gfx) {
        let (order, pinned) = self.display_order();
        let mut list = Vec::new();
        self.slot_tile.clear();
        for (n, &i) in order.iter().enumerate() {
            if n == pinned && pinned > 0 {
                list.push((SEPARATOR_KEY.to_string(), Slot::Separator, Dot::Off));
                self.slot_tile.push(None);
            }
            let t = &self.tiles[i];
            list.push((t.key.clone(), Slot::Icon, self.dot_for(t)));
            self.slot_tile.push(Some(i));
        }
        self.slots = list.iter().map(|(_, s, _)| *s).collect();
        self.hover_extent = None;
        let fresh = match self.visual.set_tiles(gfx, &list) {
            Ok(f) => f,
            Err(e) => return log::error(&format!("dock tiles: {e:?}")),
        };
        let px = self.frame.icon_px();
        for key in fresh {
            let Some(tile) = self.tiles.iter().find(|t| t.key == key) else { continue };
            let sources = match tile.special {
                // The Downloads tile wears the folder's own icon.
                Some(model::Special::Downloads) => vec![crate::downloads::folder().to_string_lossy().into_owned()],
                Some(_) => {
                    log::check("dock glyph", self.visual.set_icon(gfx, &key, None, &tile.label, tile.special));
                    continue;
                }
                None => tile.icon.clone(),
            };
            match self.icon_cache.get(&key) {
                Some(icon) => {
                    log::check("dock icon", self.visual.set_icon(gfx, &key, icon.as_ref(), &tile.label, None));
                }
                None => {
                    if self.requested.insert(key.clone()) {
                        self.icons.request(&key, &sources, px);
                    }
                }
            }
        }
        self.refresh_preview(gfx);
        if let Some(p) = &self.press
            && p.dragging
        {
            log::check("dock lift", self.visual.set_lifted(Some(&p.key), p.removing));
        }
        self.place_input();
        self.sync();
    }

    fn on_icons(&mut self, gfx: &Gfx) {
        for loaded in self.icons.take() {
            self.requested.remove(&loaded.key);
            if loaded.key.starts_with("file:") {
                if let Some(stack) = &mut self.stack {
                    stack.set_icon(gfx, &loaded.key, loaded.icon.clone());
                }
                self.icon_cache.insert(loaded.key, loaded.icon);
                continue;
            }
            if let Some(tile) = self.tiles.iter().find(|t| t.key == loaded.key) {
                log::check("dock icon", self.visual.set_icon(gfx, &loaded.key, loaded.icon.as_ref(), &tile.label, None));
            }
            if let Some(name) = loaded.name {
                self.names.insert(loaded.key.clone(), name);
            }
            self.icon_cache.insert(loaded.key, loaded.icon);
        }
    }

    /// Monitor, DPI or work area changed: rebuild the tree at the new size.
    fn relayout(&mut self, gfx: &Gfx) {
        if let Some(r) = &mut self.reserve {
            r.set_height(self.frame.reserve_px());
        }
        let frame = Frame::current(geom_of(&self.cfg), self.reserve.as_ref().map(appbar::Reservation::bottom));
        if frame == self.frame {
            return;
        }
        if frame.icon_px() != self.frame.icon_px() {
            self.icon_cache.clear();
            self.requested.clear();
        }
        self.frame = frame;
        self.hover_extent = None;
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), frame.win_x, frame.win_y, frame.win_w, frame.win_h, SWP_NOACTIVATE);
        }
        match DockVisual::new(&self.compositor, gfx, frame) {
            Ok(v) => {
                self.visual = v;
                log::check("dock root", self.target.SetRoot(&self.visual.root));
                self.apply_tiles(gfx);
            }
            Err(e) => log::error(&format!("dock relayout: {e:?}")),
        }
    }

    fn on_timer(&mut self, gfx: &Gfx, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
        match id {
            TIMER_RESCAN => self.rescan(gfx, false),
            TIMER_REVEAL => {
                if self.cursor_in(self.trigger_rect, 1) && !self.suppressed {
                    self.revealed = true;
                    self.sync();
                    unsafe { SetTimer(Some(self.hwnd), TIMER_HIDE, UNUSED_HIDE_MS, None) };
                }
            }
            TIMER_PREVIEW => {
                if let Some(key) = self.hovered.clone()
                    && self.press.is_none()
                    && !self.menu_open
                    && !self.stack_open()
                {
                    self.show_preview(gfx, &key);
                }
            }
            TIMER_PREVIEW_HIDE => {
                let on_its_icon = self.hover && self.hovered.as_deref().is_some_and(|k| self.preview.as_ref().and_then(Preview::key) == Some(k));
                if !self.preview_hover && !on_its_icon && !self.preview.as_ref().is_some_and(Preview::contains_cursor) {
                    self.hide_preview();
                    self.after_input();
                }
            }
            TIMER_PEEK => {
                self.peek = false;
                self.after_input();
            }
            TIMER_STACK_HIDE => {
                let on_tile = self.hover && self.hovered.as_deref().is_some_and(|k| self.tile(k).is_some_and(|t| t.special == Some(model::Special::Downloads)));
                if !self.stack_hover && !on_tile && !self.stack.as_ref().is_some_and(Stack::contains_cursor) {
                    self.hide_stack();
                    self.after_input();
                }
            }
            TIMER_HIDE if self.hover || self.menu_open || self.press.is_some() || self.preview_hover || self.stack_hover || self.stack_open() => {}
            TIMER_HIDE => {
                if self.cursor_in(self.input_rect, 0) {
                    // Resting on the dock's bottom margin without moving: no mouse messages, but still there.
                    unsafe { SetTimer(Some(self.hwnd), TIMER_HIDE, HIDE_MS, None) };
                } else {
                    self.revealed = false;
                    self.sync();
                }
            }
            _ => {}
        }
    }

    fn cursor_in(&self, r: Rect, slack: i32) -> bool {
        Rect { x: r.x - slack, y: r.y - slack, w: r.w + 2 * slack, h: r.h + 2 * slack }.contains(cursor())
    }

    fn on_trigger(&mut self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_REVEAL, REVEAL_MS, None) };
    }

    fn on_mouse_move(&mut self, gfx: &Gfx) {
        let p = cursor();
        log::check("dock pointer", self.visual.set_pointer((p.x - self.frame.win_x) as f32));
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.input, dwHoverTime: 0 };
            self.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
        }
        if !self.hover {
            self.hover = true;
            log::check("dock hover", self.visual.set_hover(self.cfg.magnification > 1.0));
        }
        self.place_input();

        let s = self.frame.scale;
        if let Some(press) = &mut self.press
            && !press.dragging
            && ((p.x - press.start.x).abs() as f32 > DRAG_DIP * s || (p.y - press.start.y).abs() as f32 > DRAG_DIP * s)
        {
            press.dragging = true;
            let (order, pinned) = self.display_order();
            self.arrangement = Some((order.iter().map(|&i| self.tiles[i].key.clone()).collect(), pinned));
            log::check("dock label", self.visual.set_label(gfx, None));
        }
        if self.press.as_ref().is_some_and(|p| p.dragging) {
            return self.drag_to(gfx, p);
        }
        let previewing = self.preview.as_ref().and_then(Preview::key).is_some();
        // Heading up to the open preview usually crosses other icons: above the icons' resting row,
        // keep the app that is being previewed.
        if previewing && p.y < self.frame.win_y + self.frame.icon_top as i32 {
            return;
        }
        let hovered = self.tile_at(p).map(|i| (self.tiles[i].key.clone(), self.name_of(&self.tiles[i]), !self.tiles[i].windows.is_empty()));
        let key = hovered.as_ref().map(|(k, ..)| k.clone());
        if key != self.hovered {
            self.hovered = key.clone();
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW);
            }
            let running = hovered.as_ref().is_some_and(|(.., r)| *r);
            match (key, running, previewing) {
                // Already showing a preview: slide straight over to the next app's windows.
                (Some(k), true, true) => self.show_preview(gfx, &k),
                (Some(_), true, false) => unsafe {
                    SetTimer(Some(self.hwnd), TIMER_PREVIEW, PREVIEW_DWELL_MS, None);
                },
                // Passing over an app with no windows: give the pointer time to reach the card.
                _ if previewing => unsafe {
                    SetTimer(Some(self.hwnd), TIMER_PREVIEW_HIDE, PREVIEW_LINGER_MS, None);
                },
                _ => self.hide_preview(),
            }
        }
        let previewing = self.preview.as_ref().and_then(Preview::key).is_some();
        let label = hovered.as_ref().filter(|_| !previewing).map(|(k, n, _)| (k.as_str(), n.as_str()));
        log::check("dock label", self.visual.set_label(gfx, label));
    }

    fn dot_for(&self, t: &Tile) -> Dot {
        if self.attention.contains_key(&t.key) {
            Dot::Attention
        } else if t.windows.is_empty() {
            Dot::Off
        } else if self.active.as_deref() == Some(t.key.as_str()) {
            Dot::Active
        } else {
            Dot::Running
        }
    }

    fn update_dots(&mut self) {
        let states: Vec<(String, Dot)> = self.tiles.iter().map(|t| (t.key.clone(), self.dot_for(t))).collect();
        log::check("dock dots", self.visual.set_dots(&states));
    }

    fn tile_of_window(&self, hwnd: isize) -> Option<&Tile> {
        let root = apps::root_owner(hwnd);
        self.tiles.iter().find(|t| t.windows.contains(&hwnd) || t.windows.contains(&root))
    }

    fn on_change(&mut self, change: Change) {
        match change {
            Change::Windows => self.on_windows_changed(),
            Change::Foreground => self.on_foreground(),
            Change::Moved => {
                self.watch.moved_handled();
                self.update_dodge();
            }
            Change::Taskbar => {
                if let Some(t) = &self.taskbar {
                    t.rehide();
                }
            }
        }
    }

    /// Another window came forward: move the active dot, settle its attention request, and (smart hide)
    /// start following that window's moves.
    fn on_foreground(&mut self) {
        let fg = apps::foreground();
        let ours = [self.hwnd, self.input, self.trigger].iter().any(|h| h.0 as isize == fg)
            || self.preview.as_ref().is_some_and(|p| p.hwnd().0 as isize == fg)
            || self.stack.as_ref().is_some_and(|s| s.hwnd().0 as isize == fg);
        if ours {
            return;
        }
        self.active = self.tile_of_window(fg).map(|t| t.key.clone());
        if let Some(k) = &self.active {
            self.attention.remove(k);
        }
        self.update_dots();
        if self.cfg.auto_hide.mode() == HideMode::Smart {
            self.watch.follow(Some(fg));
        }
        self.update_dodge();
    }

    /// Smart hide: does the front window cover the dock's spot?
    fn update_dodge(&mut self) {
        let dodge = self.cfg.auto_hide.mode() == HideMode::Smart && {
            let f = &self.frame;
            let (_, bw) = f.geom.centers(&self.slots);
            let half = bw * f.scale / 2.0;
            let zone = RECT {
                left: (f.win_x as f32 + f.cx - half) as i32,
                right: (f.win_x as f32 + f.cx + half) as i32,
                top: f.win_y + f.shelf_top as i32,
                bottom: f.win_y + f.win_h,
            };
            apps::window_bounds(apps::foreground())
                .is_some_and(|r| r.left < zone.right && r.right > zone.left && r.top < zone.bottom && r.bottom > zone.top)
        };
        if dodge != self.dodge {
            self.dodge = dodge;
            if !dodge {
                self.revealed = false;
            }
            self.sync();
        }
    }

    /// An app flashed its taskbar button: bounce its icon, mark it, and peek out if the dock is hidden.
    fn on_flash(&mut self, hwnd: isize) {
        let Some(key) = self.tile_of_window(hwnd).map(|t| t.key.clone()) else { return };
        if self.active.as_deref() == Some(key.as_str()) && apps::foreground() == apps::root_owner(hwnd) {
            return;
        }
        let now = Instant::now();
        let due = self.attention.get(&key).is_none_or(|at| now.duration_since(*at) >= REBOUNCE);
        self.attention.insert(key.clone(), if due { now } else { self.attention[&key] });
        self.update_dots();
        if due {
            log::check("dock bounce", self.visual.bounce(&key));
            self.peek();
        }
    }

    /// A download finished: bounce the Downloads tile, and refresh the stack if it's open.
    pub fn on_download(&mut self, gfx: &Gfx) {
        let Some(key) = self.tiles.iter().find(|t| t.special == Some(model::Special::Downloads)).map(|t| t.key.clone()) else { return };
        log::check("dock bounce", self.visual.bounce(&key));
        self.peek();
        self.refresh_stack(gfx);
    }

    fn peek(&mut self) {
        if self.suppressed || self.shown() {
            return;
        }
        self.peek = true;
        self.sync();
        unsafe { SetTimer(Some(self.hwnd), TIMER_PEEK, PEEK_MS, None) };
    }

    fn show_stack(&mut self, gfx: &Gfx, key: &str) {
        self.hide_preview();
        log::check("dock label", self.visual.set_label_hidden());
        let Some(slot) = self.slot_tile.iter().position(|t| t.is_some_and(|i| self.tiles[i].key == key)) else { return };
        let f = self.frame;
        let (boxes, _) = self.geom().layout(&self.slots, self.px_at(cursor()));
        let anchor = (f.win_x as f32 + f.cx + boxes[slot].0 * f.scale).round() as i32;
        let bottom = f.win_y + (f.icon_top - f.geom.grow() * f.scale - 6.0 * f.scale) as i32;
        let entries = stack::recent(&crate::downloads::folder(), stack::MAX_FILES);
        let icons: Vec<Option<Icon>> = entries.iter().map(|e| self.icon_cache.get(&e.key()).cloned().flatten()).collect();
        for e in &entries {
            let k = e.key();
            if !self.icon_cache.contains_key(&k) && self.requested.insert(k.clone()) {
                self.icons.request_thumb(&k, &e.path.to_string_lossy(), stack::THUMB_PX);
            }
        }
        let work = work_area();
        if let Some(st) = &mut self.stack {
            st.show(gfx, entries, icons, anchor, bottom, work, f.scale);
        }
        self.sync();
    }

    fn hide_stack(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STACK_HIDE);
        }
        self.stack_hover = false;
        if let Some(st) = &mut self.stack {
            st.hide();
        }
    }

    /// Re-reads the folder for an open stack (a download just finished).
    pub fn refresh_stack(&mut self, gfx: &Gfx) {
        if !self.stack_open() {
            return;
        }
        if let Some(key) = self.tiles.iter().find(|t| t.special == Some(model::Special::Downloads)).map(|t| t.key.clone()) {
            self.show_stack(gfx, &key);
        }
    }

    fn on_stack_move(&mut self, gfx: &Gfx) {
        if !self.stack_tracking
            && let Some(st) = &self.stack
        {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: st.hwnd(), dwHoverTime: 0 };
            self.stack_tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        self.stack_hover = true;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STACK_HIDE);
            let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
        }
        if let Some(st) = &mut self.stack {
            st.track(gfx);
        }
    }

    fn on_stack_leave(&mut self, gfx: &Gfx) {
        self.stack_tracking = false;
        self.stack_hover = false;
        if let Some(st) = &mut self.stack {
            st.track(gfx);
        }
        unsafe { SetTimer(Some(self.hwnd), TIMER_STACK_HIDE, PREVIEW_LINGER_MS + 100, None) };
    }

    /// Left click opens the file (or the folder from the header); right click shows it in Explorer.
    fn on_stack_click(&mut self, gfx: &Gfx, right: bool) {
        let Some(st) = &mut self.stack else { return };
        let Some(hit) = st.track(gfx) else { return };
        let path = match hit {
            Hit::File(i) => st.entries()[i].path.to_string_lossy().into_owned(),
            Hit::OpenFolder => crate::downloads::folder().to_string_lossy().into_owned(),
        };
        match (hit, right) {
            (Hit::File(_), true) => apps::show_in_folder(&path),
            (_, true) => return,
            _ => launch(path),
        }
        self.hide_stack();
        self.after_input();
    }

    fn show_preview(&mut self, gfx: &Gfx, key: &str) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW_HIDE);
        }
        if self.preview.as_ref().and_then(Preview::key) == Some(key) {
            return;
        }
        let Some(tile) = self.tile(key).cloned() else { return };
        if tile.windows.is_empty() {
            return self.hide_preview();
        }
        let Some(slot) = self.slot_tile.iter().position(|t| t.is_some_and(|i| self.tiles[i].key == key)) else { return };
        let f = self.frame;
        let (boxes, _) = self.geom().layout(&self.slots, self.px_at(cursor()));
        let anchor = (f.win_x as f32 + f.cx + boxes[slot].0 * f.scale).round() as i32;
        let bottom = f.win_y + (f.icon_top - f.geom.grow() * f.scale - 6.0 * f.scale) as i32;
        let icon = self.icon_cache.get(key).and_then(Option::as_ref);
        let work = work_area();
        if let Some(p) = &mut self.preview {
            p.show(gfx, key, &tile.windows, icon, anchor, bottom, work, f.scale);
        }
        log::check("dock label", self.visual.set_label_hidden());
    }

    fn refresh_preview(&mut self, gfx: &Gfx) {
        let Some(key) = self.preview.as_ref().and_then(Preview::key).map(String::from) else { return };
        match self.tile(&key).filter(|t| !t.windows.is_empty()).cloned() {
            Some(t) => {
                let icon = self.icon_cache.get(&key).and_then(Option::as_ref);
                let work = work_area();
                if let Some(p) = &mut self.preview {
                    p.refresh(gfx, &t.windows, icon, work);
                }
            }
            None => self.hide_preview(),
        }
    }

    fn hide_preview(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW);
            let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW_HIDE);
        }
        self.preview_hover = false;
        if let Some(p) = &mut self.preview
            && p.key().is_some()
        {
            p.hide();
        }
    }

    fn on_preview_tick(&mut self) {
        if let Some(p) = &mut self.preview {
            p.tick();
        }
    }

    fn on_preview_move(&mut self, gfx: &Gfx) {
        // A closing card still under the pointer for its fade isn't somewhere to stay.
        if self.preview.as_ref().and_then(Preview::key).is_none() {
            return;
        }
        if !self.preview_tracking
            && let Some(p) = &self.preview
        {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: p.hwnd(), dwHoverTime: 0 };
            self.preview_tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        self.preview_hover = true;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW_HIDE);
            let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
        }
        let key = self.preview.as_ref().and_then(Preview::key).map(String::from);
        let icon = key.and_then(|k| self.icon_cache.get(&k)).and_then(Option::as_ref);
        if let Some(p) = &mut self.preview {
            p.track(gfx, icon);
        }
    }

    fn on_preview_leave(&mut self, gfx: &Gfx) {
        self.preview_tracking = false;
        self.preview_hover = false;
        let key = self.preview.as_ref().and_then(Preview::key).map(String::from);
        let icon = key.and_then(|k| self.icon_cache.get(&k)).and_then(Option::as_ref);
        if let Some(p) = &mut self.preview {
            p.track(gfx, icon);
        }
        unsafe { SetTimer(Some(self.hwnd), TIMER_PREVIEW_HIDE, PREVIEW_LINGER_MS, None) };
    }

    /// Left click switches to the window; middle click closes it.
    fn on_preview_click(&mut self, close: bool) {
        let Some(hwnd) = self.preview.as_ref().and_then(Preview::window_under_cursor) else { return };
        if close {
            apps::close(hwnd);
        } else {
            apps::activate(hwnd);
            self.hide_preview();
            self.after_input();
        }
    }

    fn drag_to(&mut self, gfx: &Gfx, p: POINT) {
        let (Some(press), Some((keys, pinned))) = (&self.press, &self.arrangement) else { return };
        let Some(from) = keys.iter().position(|k| *k == press.key) else { return };
        let px = self.px_at(p);
        let (boxes, _) = self.geom().layout(&self.slots, px);
        // Where it goes: after every other tile whose centre is left of the pointer.
        let to = self
            .slot_tile
            .iter()
            .zip(&boxes)
            .filter(|(t, (c, _))| t.is_some_and(|i| self.tiles[i].key != press.key) && *c < px)
            .count();
        let (next, next_pinned) = model::rearrange(keys, *pinned, from, to);
        let lifted_above = (self.frame.win_y as f32 + self.frame.shelf_top - (self.frame.geom.icon + self.frame.geom.grow()) * self.frame.scale) as i32;
        let removing = from < *pinned && p.y < lifted_above;
        let changed = !removing && (next != *keys || next_pinned != *pinned);
        let key = press.key.clone();
        if let Some(press) = &mut self.press {
            press.removing = removing;
        }
        if changed {
            self.arrangement = Some((next, next_pinned));
            self.apply_tiles(gfx);
        } else {
            log::check("dock lift", self.visual.set_lifted(Some(&key), removing));
        }
    }

    fn on_mouse_down(&mut self) {
        self.hide_preview();
        let p = cursor();
        if let Some(i) = self.tile_at(p) {
            self.press = Some(Press { key: self.tiles[i].key.clone(), start: p, dragging: false, removing: false });
            unsafe { SetCapture(self.input) };
        }
    }

    fn on_mouse_up(&mut self, gfx: &Gfx) {
        let press = self.press.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        match press {
            Some(p) if p.dragging => self.finish_drag(gfx, &p),
            // A click only counts on the tile it started on.
            Some(p) if self.tile_at(cursor()).is_some_and(|i| self.tiles[i].key == p.key) => self.click(gfx, &p.key),
            _ => {}
        }
        self.after_input();
    }

    fn on_capture_lost(&mut self, gfx: &Gfx) {
        // Alt+Tab or a system dialog took the mouse mid-drag: put everything back.
        if self.press.take().is_some_and(|p| p.dragging) {
            self.arrangement = None;
            log::check("dock lift", self.visual.set_lifted(None, false));
            self.apply_tiles(gfx);
        }
        self.after_input();
    }

    /// The press ended; if the pointer is gone by now, let auto-hide take it from here.
    fn after_input(&mut self) {
        if self.hides() && !self.hover {
            unsafe { SetTimer(Some(self.hwnd), TIMER_HIDE, HIDE_MS, None) };
        }
        self.sync();
    }

    fn finish_drag(&mut self, gfx: &Gfx, press: &Press) {
        let Some((keys, pinned)) = self.arrangement.take() else { return };
        log::check("dock lift", self.visual.set_lifted(None, false));
        let mut raws = Vec::new();
        for key in &keys[..pinned] {
            if press.removing && *key == press.key {
                continue;
            }
            let Some(t) = self.tile(key) else { continue };
            match t.pin {
                Some(i) => raws.push(self.pins[i].raw.clone()),
                None => {
                    if let Some(raw) = self.adopt(t.clone()) {
                        raws.push(raw);
                    }
                }
            }
        }
        // Running apps keep the order they were dropped in.
        self.order = keys[pinned..].iter().filter(|k| !k.starts_with("pin:")).cloned().collect();
        if raws != self.cfg.pinned {
            self.save_pins(gfx, raws);
        } else {
            self.rescan(gfx, true);
        }
    }

    /// The settings entry that pins a running app, carrying its icon and name over to the pinned tile.
    fn adopt(&mut self, t: Tile) -> Option<String> {
        let raw = apps::pin_entry(t.launch.as_deref()?);
        let key = format!("pin:{}", raw.to_ascii_lowercase());
        if let Some(icon) = self.icon_cache.get(&t.key).cloned() {
            self.icon_cache.insert(key.clone(), icon);
        }
        if let Some(name) = self.names.get(&t.key).cloned() {
            self.names.insert(key, name);
        }
        Some(raw)
    }

    /// Writes the pins to settings and shows them straight away (the reload that follows is a no-op).
    fn save_pins(&mut self, gfx: &Gfx, raws: Vec<String>) {
        if let Err(e) = config::write_dock_pins(&raws) {
            log::error(&format!("dock: saving pins: {e}"));
        }
        self.pins = resolve_pins(&raws);
        self.cfg.pinned = raws;
        self.rescan(gfx, true);
    }

    fn click(&mut self, gfx: &Gfx, key: &str) {
        let Some(tile) = self.tile(key).cloned() else { return };
        if tile.special == Some(model::Special::Downloads) {
            return if self.stack_open() { self.hide_stack() } else { self.show_stack(gfx, key) };
        }
        self.hide_stack();
        if let Some(special) = tile.special {
            return apps::press(special);
        }
        if tile.windows.is_empty() {
            return self.open(&tile);
        }
        let fg = apps::foreground();
        let windows = &tile.windows;
        if windows.contains(&fg) && !apps::is_minimized(fg) {
            if windows.len() == 1 {
                apps::minimize(fg);
            } else {
                // Cycle: the window furthest back comes forward.
                apps::activate(*windows.last().expect("not empty"));
            }
        } else {
            apps::activate(windows[0]);
        }
    }

    fn open(&self, tile: &Tile) {
        if let Some(target) = tile.launch.clone() {
            log::check("dock bounce", self.visual.bounce(&tile.key));
            launch(target);
        }
    }

    fn on_middle_click(&mut self) {
        if let Some(i) = self.tile_at(cursor()) {
            let t = self.tiles[i].clone();
            match t.special {
                Some(model::Special::Downloads) => launch(crate::downloads::folder().to_string_lossy().into_owned()),
                Some(s) => apps::press(s),
                None => self.open(&t),
            }
        }
    }

    /// The menu for the tile under the pointer, or None to fall back to the app menu.
    fn menu(&mut self) -> Option<Menu> {
        let t = self.tiles.get(self.tile_at(cursor())?)?.clone();
        let mut items: Vec<(String, Option<Action>)> = Vec::new();
        for &hwnd in t.windows.iter().take(MENU_TITLES) {
            let mut title = apps::title(hwnd);
            if title.chars().count() > 60 {
                title = title.chars().take(57).collect::<String>() + "\u{2026}";
            }
            items.push((title.replace('&', "&&"), Some(Action::Activate(hwnd))));
        }
        if !items.is_empty() {
            items.push(("-".into(), None));
        }
        if t.launch.is_some() {
            let open = if t.windows.is_empty() { "Open" } else { "New window" };
            items.push((open.into(), Some(Action::NewWindow)));
        }
        match (t.pin, &t.launch) {
            (Some(_), _) => items.push(("Remove from Dock".into(), Some(Action::Unpin))),
            (None, Some(_)) => items.push(("Keep in Dock".into(), Some(Action::Pin))),
            (None, None) => {}
        }
        match t.windows.len() {
            0 => {}
            1 => items.push(("Close window".into(), Some(Action::Close))),
            n => items.push((format!("Close all {n} windows"), Some(Action::Close))),
        }
        items.push(("-".into(), None));
        items.push(("Dock settings\u{2026}".into(), Some(Action::Settings)));
        self.menu_open = true;
        self.hide_preview();
        log::check("dock label", self.visual.set_label_hidden());
        Some(Menu { key: t.key, items })
    }

    fn menu_done(&mut self, gfx: &Gfx, menu: &Menu, choice: Option<usize>) {
        self.menu_open = false;
        let action = choice.and_then(|i| menu.items.get(i)).and_then(|(_, a)| a.clone());
        let tile = self.tile(&menu.key).cloned();
        match (action, tile) {
            (Some(Action::Activate(hwnd)), _) => apps::activate(hwnd),
            (Some(Action::NewWindow), Some(t)) => self.open(&t),
            (Some(Action::Pin), Some(t)) => {
                if let Some(raw) = self.adopt(t) {
                    let mut raws = self.cfg.pinned.clone();
                    raws.push(raw);
                    self.save_pins(gfx, raws);
                }
            }
            (Some(Action::Unpin), Some(t)) => {
                if let Some(i) = t.pin {
                    let raw = &self.pins[i].raw;
                    let raws = self.cfg.pinned.iter().filter(|r| *r != raw).cloned().collect();
                    self.save_pins(gfx, raws);
                }
            }
            (Some(Action::Close), Some(t)) => t.windows.iter().for_each(|&h| apps::close(h)),
            (Some(Action::Settings), _) => crate::app::request_settings(Some(crate::settings::dock_page())),
            _ => {}
        }
        self.after_input();
    }

    fn on_leave(&mut self, gfx: &Gfx) {
        self.tracking = false;
        if self.press.is_some() {
            // Dragging off the shelf: capture keeps the messages coming.
            return;
        }
        self.hover = false;
        self.hovered = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW);
        }
        if self.preview.as_ref().and_then(Preview::key).is_some() {
            unsafe { SetTimer(Some(self.hwnd), TIMER_PREVIEW_HIDE, PREVIEW_LINGER_MS, None) };
        }
        log::check("dock hover", self.visual.set_hover(false));
        log::check("dock label", self.visual.set_label(gfx, None));
        self.place_input();
        if self.stack_open() {
            unsafe { SetTimer(Some(self.hwnd), TIMER_STACK_HIDE, PREVIEW_LINGER_MS + 100, None) };
        }
        if self.hides() && self.revealed {
            unsafe { SetTimer(Some(self.hwnd), TIMER_HIDE, HIDE_MS, None) };
        }
        self.sync();
    }
}

impl Drop for Dock {
    fn drop(&mut self) {
        // Give the space back while the window still exists.
        self.reserve = None;
        unsafe {
            let _ = DeregisterShellHookWindow(self.hwnd);
            let _ = DestroyWindow(self.input);
            let _ = DestroyWindow(self.trigger);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn geom_of(cfg: &DockCfg) -> Geom {
    Geom { icon: cfg.icon_size, mag: cfg.magnification }
}

fn resolve_pins(raw: &[String]) -> Vec<Pin> {
    let mut pins: Vec<Pin> = Vec::new();
    for p in raw.iter().filter_map(|r| apps::resolve_pin(r)) {
        // The same app pinned twice would give two tiles one key.
        if !pins.iter().any(|q| q.raw.eq_ignore_ascii_case(&p.raw)) {
            pins.push(p);
        }
    }
    pins
}

fn work_area() -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcWork
    }
}

fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

/// ShellExecute can block on a cold start or a slow network path; keep it off the UI thread.
/// We just received the click, so we may hand the foreground on to whatever starts.
fn launch(target: String) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let spawned = std::thread::Builder::new().name("dock-launch".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        apps::launch(&target);
    });
    if let Err(e) = spawned {
        log::error(&format!("dock launch thread: {e}"));
    }
}

/// Shows a menu at the pointer and returns the index of the chosen item.
fn show_menu(owner: HWND, items: &[(String, Option<Action>)]) -> Option<usize> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        for (i, (text, action)) in items.iter().enumerate() {
            if text == "-" {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            } else {
                let flags = if action.is_some() { MF_STRING } else { MF_STRING | MF_GRAYED };
                let _ = AppendMenuW(m, flags, i + 1, &HSTRING::from(text.as_str()));
            }
        }
        let p = cursor();
        // Menus only dismiss properly when their owner is in front.
        let _ = SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_CENTERALIGN, p.x, p.y, None, owner, None);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        (cmd.0 > 0).then(|| cmd.0 as usize - 1)
    }
}

unsafe extern "system" fn visual_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_TIMER => crate::app::with_dock(|d, g| d.on_timer(g, wp.0)),
        WM_APP_WINDOWS => crate::app::with_dock(|d, _| d.on_change(Change::from_wparam(wp.0))),
        m if m == shell_hook_msg() && wp.0 == HSHELL_FLASH => crate::app::with_dock(|d, _| d.on_flash(lp.0)),
        m if m == taskbar_created_msg() => {
            // Explorer restarted and built a fresh taskbar.
            crate::app::with_dock(|d, _| d.on_change(Change::Taskbar));
            None
        }
        WM_APP_ICONS => crate::app::with_dock(|d, g| d.on_icons(g)),
        WM_APP_APPBAR if wp.0 == ABN_POSCHANGED => crate::app::with_dock(|d, g| {
            if let Some(r) = &mut d.reserve {
                r.place();
            }
            d.relayout(g);
        }),
        WM_DISPLAYCHANGE | WM_DPICHANGED => crate::app::with_dock(|d, g| d.relayout(g)),
        WM_SETTINGCHANGE => {
            // The work area moves when the taskbar is resized or set to auto-hide.
            crate::app::with_dock(|d, g| d.relayout(g));
            None
        }
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn shell_hook_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) })
}

fn taskbar_created_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

unsafe extern "system" fn stack_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => crate::app::with_dock(|d, g| d.on_stack_move(g)),
        WM_MOUSELEAVE => crate::app::with_dock(|d, g| d.on_stack_leave(g)),
        WM_LBUTTONUP => crate::app::with_dock(|d, g| d.on_stack_click(g, false)),
        WM_RBUTTONUP => crate::app::with_dock(|d, g| d.on_stack_click(g, true)),
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn preview_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => crate::app::with_dock(|d, g| d.on_preview_move(g)),
        WM_MOUSELEAVE => crate::app::with_dock(|d, g| d.on_preview_leave(g)),
        WM_TIMER => crate::app::with_dock(|d, _| d.on_preview_tick()),
        WM_LBUTTONUP => crate::app::with_dock(|d, _| d.on_preview_click(false)),
        WM_MBUTTONUP => crate::app::with_dock(|d, _| d.on_preview_click(true)),
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => crate::app::with_dock(|d, g| if hwnd == d.trigger { d.on_trigger() } else { d.on_mouse_move(g) }),
        WM_MOUSELEAVE => crate::app::with_dock(|d, g| if hwnd == d.input { d.on_leave(g) }),
        WM_LBUTTONDOWN => crate::app::with_dock(|d, _| if hwnd == d.input { d.on_mouse_down() }),
        WM_LBUTTONUP => crate::app::with_dock(|d, g| if hwnd == d.input { d.on_mouse_up(g) }),
        WM_CAPTURECHANGED => crate::app::with_dock(|d, g| d.on_capture_lost(g)),
        WM_MBUTTONUP => crate::app::with_dock(|d, _| if hwnd == d.input { d.on_middle_click() }),
        WM_RBUTTONUP => {
            match crate::app::with_dock(|d, _| d.menu()).flatten() {
                Some(menu) => {
                    let choice = show_menu(hwnd, &menu.items);
                    crate::app::with_dock(|d, g| d.menu_done(g, &menu, choice));
                }
                None => crate::app::menu_from(hwnd),
            }
            Some(())
        }
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
