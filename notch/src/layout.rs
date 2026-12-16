//! Every size here is in DIPs (1/96 inch). Composition works in physical pixels, so multiply by `Metrics::scale`.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Hidden,
    Idle,
    /// The idle pill with live CPU, RAM and GPU readings next to the clock.
    IdleStats,
    Compact,
    Expanded,
    /// Volume or brightness slider.
    Osd,
    /// A short live activity (charger, battery, audio device).
    Toast,
    /// The open notch's second page: CPU, RAM and GPU.
    Stats,
    /// The open notch's tray page: status pills and other apps' tray icons.
    Tray,
    /// Retracted to a thin line so it never covers tabs or title bars; hover brings it back.
    Lip,
    /// Saylo dictation: a live mic meter while recording, then its progress.
    Dictation,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OsdKind {
    Volume,
    Brightness,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Prev,
    Toggle,
    Next,
}

#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

/// Radius of the concave "ears" that fuse the notch into the screen edge.
pub const EAR: f32 = 10.0;
/// Room around the notch for its soft shadow.
pub const SHADOW_PAD: f32 = 30.0;

pub const HIDDEN: Shape = Shape { w: 120.0, h: 0.0, r: 0.0 };
pub const IDLE: Shape = Shape { w: 184.0, h: 32.0, r: 13.0 };
pub const COMPACT: Shape = Shape { w: 300.0, h: 34.0, r: 14.0 };
pub const EXPANDED: Shape = Shape { w: 420.0, h: 156.0, r: 30.0 };
pub const OSD: Shape = Shape { w: 300.0, h: 40.0, r: 17.0 };
pub const TOAST: Shape = Shape { w: 340.0, h: 40.0, r: 17.0 };
pub const DICTATION: Shape = Shape { w: 300.0, h: 38.0, r: 16.0 };
pub const DOCK: Shape = Shape { w: 214.0, h: 40.0, r: 14.0 };
pub const DOCK_GAP: f32 = 14.0;
pub const IDLE_STATS: Shape = Shape { w: 294.0, h: 32.0, r: 13.0 };
pub const LIP: Shape = Shape { w: 150.0, h: 3.0, r: 1.5 };
const HOVER_GROW: (f32, f32) = (10.0, 3.0);

// Slider track inside the OSD, relative to the notch's top-left.
pub const OSD_BAR_X0: f32 = 50.0;
pub const OSD_BAR_X1: f32 = OSD.w - 62.0;
pub const OSD_BAR_H: f32 = 6.0;
pub const OSD_ICON_X: f32 = 27.0;
/// Extra grab room either side of the track so the ends are easy to hit.
const OSD_GRAB: f32 = 10.0;

pub fn osd_bar_hit(x: f32) -> bool {
    (OSD_BAR_X0 - OSD_GRAB..=OSD_BAR_X1 + OSD_GRAB).contains(&x)
}

pub fn osd_bar_value(x: f32) -> f32 {
    ((x - OSD_BAR_X0) / (OSD_BAR_X1 - OSD_BAR_X0)).clamp(0.0, 1.0)
}

// Media controls in the expanded view, relative to the notch's top-left.
pub const CTRL_Y: f32 = 118.0;
pub const CTRL_DX: f32 = 62.0;
const CTRL_HIT_R: f32 = 24.0;

/// The open notch's pages, in swipe order. Media is always there; the others follow settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Media,
    Stats,
    Tray,
}

/// `tray_apps`: tray icons on the tray page, which grows to fit them.
pub fn shape_for(view: View, hover: bool, tray_apps: usize) -> Shape {
    let base = match view {
        View::Hidden => return HIDDEN,
        View::Idle => IDLE,
        View::IdleStats => IDLE_STATS,
        View::Compact => COMPACT,
        View::Lip => LIP,
        // No hover growth on interactive views: controls must not drift under the cursor.
        View::Expanded | View::Stats => return EXPANDED,
        View::Tray => return Shape { h: tray_page_h(tray_apps), ..EXPANDED },
        View::Osd => return OSD,
        View::Toast => return TOAST,
        View::Dictation => return DICTATION,
    };
    if hover {
        Shape { w: base.w + HOVER_GROW.0, h: base.h + HOVER_GROW.1, r: base.r + 1.0 }
    } else {
        base
    }
}

// The tray page: status pills along the top, app tiles below. Taller than the other pages when it needs to be.
pub const PILL_X0: f32 = 14.0;
pub const PILL_Y: f32 = 12.0;
pub const PILL_H: f32 = 40.0;
const PILL_GAP: f32 = 8.0;
pub const APP_COLS: usize = 8;
pub const APP_MAX_ROWS: usize = 3;
pub const APP_Y0: f32 = PILL_Y + PILL_H + 8.0;
pub const APP_GAP: f32 = 6.0;
pub const APP_H: f32 = 44.0;
pub const APP_W: f32 = (EXPANDED.w - 2.0 * PILL_X0 - (APP_COLS as f32 - 1.0) * APP_GAP) / APP_COLS as f32;
pub const APP_ICON: f32 = 22.0;
/// Room under the last tiles for the page dots.
const DOTS_ROOM: f32 = 26.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pill {
    Network,
    Volume,
    Battery,
    Notifications,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayHit {
    Pill(Pill),
    Tile(usize),
}

/// The pills and their x spans. Battery only on machines that have one.
pub fn tray_pills(battery: bool) -> Vec<(Pill, f32, f32)> {
    let mut list = vec![(Pill::Network, 1.0), (Pill::Volume, 1.4)];
    if battery {
        list.push((Pill::Battery, 1.0));
    }
    list.push((Pill::Notifications, 0.45));
    let total: f32 = list.iter().map(|(_, w)| w).sum();
    let room = EXPANDED.w - 2.0 * PILL_X0 - PILL_GAP * (list.len() - 1) as f32;
    let mut x = PILL_X0;
    list.into_iter()
        .map(|(pill, weight)| {
            let w = room * weight / total;
            let span = (pill, x, x + w);
            x += w + PILL_GAP;
            span
        })
        .collect()
}

/// The slider track inside the volume pill.
pub fn volume_bar(x0: f32, x1: f32) -> (f32, f32) {
    (x0 + 32.0, x1 - 40.0)
}

pub fn tray_apps_shown(apps: usize) -> usize {
    apps.min(APP_COLS * APP_MAX_ROWS)
}

pub fn tray_page_h(apps: usize) -> f32 {
    let rows = tray_apps_shown(apps).div_ceil(APP_COLS);
    if rows == 0 {
        return EXPANDED.h;
    }
    (APP_Y0 + rows as f32 * (APP_H + APP_GAP) - APP_GAP + DOTS_ROOM).max(EXPANDED.h)
}

/// Top-left of an app tile on the tray page.
pub fn tray_tile(i: usize) -> (f32, f32) {
    (PILL_X0 + (i % APP_COLS) as f32 * (APP_W + APP_GAP), APP_Y0 + (i / APP_COLS) as f32 * (APP_H + APP_GAP))
}

pub fn tray_hit(x: f32, y: f32, battery: bool, apps: usize) -> Option<TrayHit> {
    if (PILL_Y..=PILL_Y + PILL_H).contains(&y) {
        return tray_pills(battery).into_iter().find(|(_, x0, x1)| (*x0..=*x1).contains(&x)).map(|(p, ..)| TrayHit::Pill(p));
    }
    (0..tray_apps_shown(apps))
        .find(|&i| {
            let (tx, ty) = tray_tile(i);
            (tx..=tx + APP_W).contains(&x) && (ty..=ty + APP_H).contains(&y)
        })
        .map(TrayHit::Tile)
}

// Page dots at the bottom of the open notch, and the three monitor tiles above them.
pub const PAGE_DOT_Y: f32 = EXPANDED.h - 10.0;
pub const PAGE_DOT_DX: f32 = 5.0;
pub const TILE_X0: f32 = 14.0;
pub const TILE_Y0: f32 = 10.0;
pub const TILE_GAP: f32 = 8.0;
pub const TILE_H: f32 = 126.0;
pub const TILE_W: f32 = (EXPANDED.w - 2.0 * TILE_X0 - 2.0 * TILE_GAP) / 3.0;

/// The dots sit at the bottom of whichever page is showing; `h` is the open notch's current height.
pub fn page_dots_hit(x: f32, y: f32, h: f32, pages: usize) -> bool {
    y >= h - PAGE_BAR_H && (x - EXPANDED.w / 2.0).abs() <= PAGE_DOT_DX * pages as f32 + 4.0
}

/// Height of the strip at the bottom of the open notch holding the dots and arrows.
pub const PAGE_BAR_H: f32 = 26.0;
/// Arrow centres, either side of the dots.
pub fn page_arrow_dx(pages: usize) -> f32 {
    PAGE_DOT_DX * pages as f32 + 22.0
}
const ARROW_HIT: f32 = 15.0;

/// The previous (-1) or next (+1) arrow under the point, if any.
pub fn page_arrow_at(x: f32, y: f32, h: f32, pages: usize) -> Option<i32> {
    if pages < 2 || y < h - PAGE_BAR_H {
        return None;
    }
    let dx = x - EXPANDED.w / 2.0;
    let arm = page_arrow_dx(pages);
    if (dx + arm).abs() <= ARROW_HIT {
        Some(-1)
    } else if (dx - arm).abs() <= ARROW_HIT {
        Some(1)
    } else {
        None
    }
}

/// The dot nearest to x, out of `pages`.
pub fn page_dot_at(x: f32, pages: usize) -> usize {
    let first = EXPANDED.w / 2.0 - PAGE_DOT_DX * (pages as f32 - 1.0);
    (((x - first) / (2.0 * PAGE_DOT_DX)).round().max(0.0) as usize).min(pages.saturating_sub(1))
}

pub fn tile_at(x: f32, y: f32) -> Option<usize> {
    if !(TILE_Y0..=TILE_Y0 + TILE_H).contains(&y) {
        return None;
    }
    (0..3).find(|i| {
        let x0 = TILE_X0 + *i as f32 * (TILE_W + TILE_GAP);
        (x0..=x0 + TILE_W).contains(&x)
    })
}

pub fn control_at(x: f32, y: f32) -> Option<Control> {
    let mid = EXPANDED.w / 2.0;
    [(mid - CTRL_DX, Control::Prev), (mid, Control::Toggle), (mid + CTRL_DX, Control::Next)]
        .into_iter()
        .find(|(cx, _)| (x - cx).powi(2) + (y - CTRL_Y).powi(2) <= CTRL_HIT_R.powi(2))
        .map(|(_, c)| c)
}

/// Where the overlay window sits, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub scale: f32,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
    pub dock_fits: bool,
    /// Horizontal centre of the notch inside the window.
    pub cx: f32,
}

impl Metrics {
    /// `size` is the user's size multiplier from settings.
    pub fn current(size: f32) -> Self {
        unsafe {
            let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx.max(96) as f32 / 96.0 * size;

            let r = mi.rcMonitor;
            let base_w = EXPANDED.w + HOVER_GROW.0 + 2.0 * EAR + 2.0 * SHADOW_PAD;
            let dock_w = EXPANDED.w + 2.0 * (DOCK.w + DOCK_GAP + SHADOW_PAD);
            let dock_fits = (dock_w * scale).ceil() as i32 + 1 <= r.right - r.left;
            let w_dip = if dock_fits { dock_w } else { base_w };
            let h_dip = tray_page_h(usize::MAX) + HOVER_GROW.1 + SHADOW_PAD;
            let win_w = ((w_dip * scale).ceil() as i32 + 1) & !1;
            let win_h = (h_dip * scale).ceil() as i32;

            let mid = r.left as f32 + (r.right - r.left) as f32 / 2.0;
            let win_x = (mid - win_w as f32 / 2.0).round() as i32;
            Metrics { scale, win_x, win_y: r.top, win_w, win_h, dock_fits, cx: mid - win_x as f32 }
        }
    }

    /// Screen rectangle covered by a shape, ears included: (x, y, w, h).
    pub fn hit_rect(&self, s: Shape) -> (i32, i32, i32, i32) {
        let half = (s.w / 2.0 + EAR) * self.scale;
        let left = (self.win_x as f32 + self.cx - half).floor() as i32;
        let right = (self.win_x as f32 + self.cx + half).ceil() as i32;
        let h = (s.h * self.scale).ceil() as i32;
        (left, self.win_y, right - left, h.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_page_grows_with_its_tiles() {
        assert_eq!(shape_for(View::Tray, false, 0).h, EXPANDED.h);
        assert_eq!(shape_for(View::Tray, false, 8).h, EXPANDED.h);
        assert!(shape_for(View::Tray, false, 9).h > EXPANDED.h);
        assert_eq!(tray_page_h(99), tray_page_h(24));
        assert_eq!(shape_for(View::Stats, false, 30).h, EXPANDED.h);
    }

    #[test]
    fn tray_hits() {
        let pills = tray_pills(false);
        assert_eq!(pills.len(), 3);
        assert!((pills.last().unwrap().2 - (EXPANDED.w - PILL_X0)).abs() < 0.01);
        assert_eq!(tray_hit(PILL_X0 + 2.0, PILL_Y + 5.0, false, 0), Some(TrayHit::Pill(Pill::Network)));
        assert_eq!(tray_hit(EXPANDED.w - PILL_X0 - 2.0, PILL_Y + 5.0, true, 0), Some(TrayHit::Pill(Pill::Notifications)));
        let (x, y) = tray_tile(7);
        assert_eq!(tray_hit(x + 3.0, y + 3.0, false, 8), Some(TrayHit::Tile(7)));
        assert_eq!(tray_hit(x + 3.0, y + 3.0, false, 7), None);
        assert_eq!(tray_hit(x + APP_W + APP_GAP / 2.0, y + 3.0, false, 12), None);
    }

    #[test]
    fn page_dots_pick_the_nearest() {
        let mid = EXPANDED.w / 2.0;
        assert_eq!((page_dot_at(mid - 10.0, 3), page_dot_at(mid, 3), page_dot_at(mid + 9.0, 3)), (0, 1, 2));
        assert_eq!((page_dot_at(mid - 6.0, 2), page_dot_at(mid + 6.0, 2)), (0, 1));
        assert!(page_dots_hit(mid, 240.0, 250.0, 3) && !page_dots_hit(mid, 140.0, 250.0, 3));
        let arm = page_arrow_dx(3);
        assert_eq!((page_arrow_at(mid - arm, 245.0, 250.0, 3), page_arrow_at(mid + arm + 10.0, 245.0, 250.0, 3)), (Some(-1), Some(1)));
        assert_eq!((page_arrow_at(mid, 245.0, 250.0, 3), page_arrow_at(mid + arm, 200.0, 250.0, 3), page_arrow_at(mid + arm, 245.0, 250.0, 1)), (None, None, None));
        // Arrows and dots never claim the same spot.
        assert!(!page_dots_hit(mid + arm - ARROW_HIT, 245.0, 250.0, 3));
    }
}
