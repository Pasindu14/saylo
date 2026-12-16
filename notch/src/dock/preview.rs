//! Live window previews over a dock icon, like the taskbar's: one card, a cell per window with its
//! title and a DWM thumbnail. DWM draws and updates the thumbnails itself; this process only places them.
//!
//! The card is its own window (thumbnails can only be drawn into a window), non-layered so it takes
//! clicks everywhere, with no redirection surface so only the Composition card shows.
//!
//! The window spans a strip over the dock and a region cuts it down to the card, so the card can glide
//! between apps inside it: Composition morphs the card, the old windows fade out, the new ones fade in.
//! DWM thumbnails can't be animated by Composition, so a short timer steps their opacity alongside.

use std::time::{Duration, Instant};

use windows::UI::Color;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionRoundedRectangleGeometry, CompositionStretch, Compositor, ContainerVisual, CubicBezierEasingFunction, SpriteVisual,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize,
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Interface, PCWSTR, Result, h, w};
use windows_numerics::{Vector2, Vector3};
use windows_time::TimeSpan;

use super::apps;
use super::icons::Icon;
use crate::gfx::{Gfx, WHITE};
use crate::log;

pub const CLASS: PCWSTR = w!("NotchIsland.DockPreview");

// Card layout, in DIPs.
const CELL_W: f32 = 212.0;
const THUMB_H: f32 = 128.0;
const TITLE_H: f32 = 24.0;
const PAD: f32 = 10.0;
const GAP: f32 = 8.0;
const RADIUS: f32 = 14.0;
const MAX_CELLS: usize = 8;
/// Space kept between the card and the screen edges.
const EDGE: f32 = 8.0;

/// The card gliding and resizing to the next app.
const MORPH_MS: u64 = 240;
/// The previous app's windows fading out.
const OUT_MS: u64 = 110;
/// The next app's windows fading in, after a short wait so the two don't muddle.
const IN_DELAY_MS: u64 = 70;
const IN_MS: u64 = 170;
/// Opening: the card fades and grows in from just under full size.
const OPEN_MS: u64 = 170;
const OPEN_SCALE: f32 = 0.94;
/// Closing fade.
const CLOSE_MS: u64 = 120;
/// Steps the thumbnails' opacity while anything is moving (DWM rounds this up to its own tick).
const TIMER_ANIM: usize = 1;
const FRAME_MS: u32 = 10;

const CARD: Color = Color { A: 245, R: 28, G: 28, B: 33 };
const HOT: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.10 };
const TITLE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.80, g: 0.80, b: 0.84, a: 1.0 };
const SLOT: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.05 };

/// Card size for `n` cells, in DIPs.
pub fn card_size(n: usize) -> (f32, f32) {
    let n = n.max(1) as f32;
    (2.0 * PAD + n * CELL_W + (n - 1.0) * GAP, 2.0 * PAD + TITLE_H + THUMB_H)
}

/// The cell at card point (x, y), in DIPs.
pub fn cell_at(n: usize, x: f32, y: f32) -> Option<usize> {
    if !(PAD - GAP / 2.0..=PAD + TITLE_H + THUMB_H + GAP / 2.0).contains(&y) || x < PAD - GAP / 2.0 {
        return None;
    }
    let i = ((x - PAD + GAP / 2.0) / (CELL_W + GAP)).floor() as usize;
    (i < n).then_some(i)
}

/// A source of `w` x `h` fitted into the thumbnail box, centred: (x, y, w, h) within the cell.
pub fn fit(w: f32, h: f32) -> (f32, f32, f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (0.0, TITLE_H, CELL_W, THUMB_H);
    }
    let k = (CELL_W / w).min(THUMB_H / h);
    let (fw, fh) = (w * k, h * k);
    ((CELL_W - fw) / 2.0, TITLE_H + (THUMB_H - fh) / 2.0, fw, fh)
}

struct Cell {
    hwnd: isize,
    thumb: Option<isize>,
    title: String,
    minimized: bool,
}

/// One app's windows on the card: titles and slots in a Composition surface, thumbnails in DWM.
struct Layer {
    sprite: SpriteVisual,
    surface: CompositionDrawingSurface,
    cells: Vec<Cell>,
    /// Card position in the window, physical pixels.
    x: i32,
    /// When the fade in starts (may be ahead of now) and, once replaced, when the fade out started.
    born: Instant,
    gone: Option<Instant>,
    /// Opacity last given to the thumbnails, so unchanged steps skip DWM.
    alpha: u8,
}

impl Layer {
    fn opacity(&self, now: Instant) -> f32 {
        let fade_in = progress(now, self.born, IN_MS);
        match self.gone {
            // Fading from wherever the fade in had got to.
            Some(g) => progress(g, self.born, IN_MS) * (1.0 - progress(now, g, OUT_MS)),
            None => fade_in,
        }
    }

    fn done(&self, now: Instant) -> bool {
        self.gone.is_some_and(|g| now >= g + Duration::from_millis(OUT_MS))
    }

    fn set_thumbs(&mut self, alpha: u8) {
        if alpha == self.alpha {
            return;
        }
        self.alpha = alpha;
        for t in self.cells.iter().filter_map(|c| c.thumb) {
            let props = DWM_THUMBNAIL_PROPERTIES { dwFlags: DWM_TNP_OPACITY, opacity: alpha, ..Default::default() };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(t, &props);
            }
        }
    }

    fn release(&mut self) {
        for cell in self.cells.drain(..) {
            if let Some(t) = cell.thumb {
                unsafe {
                    let _ = DwmUnregisterThumbnail(t);
                }
            }
        }
    }
}

/// 0..1 through a `ms` span that starts at `from`.
fn progress(now: Instant, from: Instant, ms: u64) -> f32 {
    if now <= from {
        return 0.0;
    }
    ((now - from).as_secs_f32() * 1000.0 / ms as f32).min(1.0)
}

fn ms(v: u64) -> TimeSpan {
    TimeSpan::from_ticks(v as i64 * 10_000)
}

pub struct Preview {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    /// The card background: a rounded rect Composition can morph from one app's size to the next.
    card: CompositionRoundedRectangleGeometry,
    ease: CubicBezierEasingFunction,
    compositor: Compositor,
    cur: Option<Layer>,
    /// Layers fading out.
    old: Vec<Layer>,
    /// Tile shown, the screen x it is centred on, and the screen y its bottom sits on.
    shown: Option<(String, i32, i32)>,
    hot: Option<usize>,
    scale: f32,
    /// The window on screen (physical pixels) while it is visible.
    strip: Option<RECT>,
    /// Card size and its left edge in the window, physical pixels.
    size: (i32, i32),
    card_x: i32,
    /// Everything settles by then; the timer runs until it does.
    until: Option<Instant>,
}

impl Preview {
    pub fn new(instance: HINSTANCE, compositor: &Compositor) -> Result<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!("Notch Island Dock Preview"),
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
            // Behind the window's content: DWM draws the thumbnails over the card.
            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, false)?;
            let root = compositor.CreateContainerVisual()?;
            target.SetRoot(&root)?;

            let card = compositor.CreateRoundedRectangleGeometry()?;
            let shape = compositor.CreateSpriteShapeWithGeometry(&card)?;
            shape.SetFillBrush(&compositor.CreateColorBrushWithColor(CARD)?)?;
            let bg = compositor.CreateShapeVisual()?;
            bg.SetRelativeSizeAdjustment(Vector2::new(1.0, 1.0))?;
            bg.Shapes()?.Append(&shape)?;
            root.SetRelativeSizeAdjustment(Vector2::new(1.0, 1.0))?;
            root.Children()?.InsertAtBottom(&bg)?;

            Ok(Self {
                hwnd,
                _target: target,
                root,
                card,
                ease: compositor.CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?,
                compositor: compositor.clone(),
                cur: None,
                old: Vec::new(),
                shown: None,
                hot: None,
                scale: 1.0,
                strip: None,
                size: (0, 0),
                card_x: 0,
                until: None,
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// The tile being previewed.
    pub fn key(&self) -> Option<&str> {
        self.shown.as_ref().map(|(k, ..)| k.as_str())
    }

    /// Shows the windows of tile `key` in a card centred on `anchor_x`, its bottom at `bottom`
    /// (screen pixels), kept inside `work`. Already showing another app: glides over to this one.
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self, gfx: &Gfx, key: &str, windows: &[isize], icon: Option<&Icon>, anchor_x: i32, bottom: i32, work: RECT, scale: f32) {
        let fits = (((work.right - work.left) as f32 / scale - 2.0 * EDGE - 2.0 * PAD + GAP) / (CELL_W + GAP)).floor().max(1.0) as usize;
        let n = windows.len().min(MAX_CELLS).min(fits);
        if n == 0 {
            return self.hide();
        }
        let (w_dip, h_dip) = card_size(n);
        let (w, h) = ((w_dip * scale).ceil() as i32, (h_dip * scale).ceil() as i32);
        let edge = (EDGE * scale) as i32;
        let strip = RECT { left: work.left + edge, top: (bottom - h).max(work.top + edge), right: (work.right - edge).max(work.left + edge + w), bottom: 0 };
        let strip = RECT { bottom: strip.top + h, ..strip };
        let x = (anchor_x - w / 2).clamp(strip.left, strip.right - w) - strip.left;

        let now = Instant::now();
        // Gliding needs the window where it is; a new place or scale starts over.
        let glide = self.strip == Some(strip) && self.scale == scale && (self.cur.is_some() || !self.old.is_empty());
        if !glide {
            self.clear();
        }
        self.scale = scale;
        // Where the card was, still on screen while it glides.
        let before = glide.then_some((self.card_x, self.size.0));
        if let Some(mut l) = self.cur.take() {
            l.gone = Some(now);
            fade(&self.compositor, &l.sprite, 0.0, 0, OUT_MS);
            self.old.push(l);
        }
        self.size = (w, h);
        self.card_x = x;

        let radius = RADIUS * scale;
        log::check("dock preview card", self.card.SetCornerRadius(Vector2::new(radius, radius)));
        if glide {
            log::check("dock preview card", self.morph(x, w, h));
        } else {
            log::check("dock preview card", self.card.SetOffset(Vector2::new(x as f32, 0.0)));
            log::check("dock preview card", self.card.SetSize(Vector2::new(w as f32, h as f32)));
            log::check("dock preview open", self.open(x, w, h));
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), strip.left, strip.top, strip.right - strip.left, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            self.strip = Some(strip);
        }
        // Clicks go through the strip everywhere but the card (and, mid-glide, where it was).
        let (l, r) = before.map_or((x, x + w), |(bx, bw)| (x.min(bx), (x + w).max(bx + bw)));
        self.clip(l, r);

        let born = if glide { now + Duration::from_millis(IN_DELAY_MS) } else { now };
        match self.layer(gfx, windows, n, icon, x, born, glide) {
            Ok(layer) => self.cur = Some(layer),
            Err(e) => log::error(&format!("dock preview: {e}")),
        }
        self.shown = Some((key.to_string(), anchor_x, bottom));
        self.hot = None;
        let settle = if glide { MORPH_MS.max(IN_DELAY_MS + IN_MS) } else { OPEN_MS.max(IN_MS) };
        self.animate(now + Duration::from_millis(settle));
        self.tick();
    }

    /// Redraws after the app's windows changed, in the same place.
    pub fn refresh(&mut self, gfx: &Gfx, windows: &[isize], icon: Option<&Icon>, work: RECT) {
        let Some((key, x, bottom)) = self.shown.clone() else { return };
        let cells = self.cur.as_ref().map_or(&[][..], |l| &l.cells);
        let same = windows.len() == cells.len() && windows.iter().zip(cells).all(|(w, c)| *w == c.hwnd);
        if !same {
            self.show(gfx, &key, windows, icon, x, bottom, work, self.scale);
        }
    }

    /// Glides the card to `x`, `w` wide.
    fn morph(&self, x: i32, w: i32, h: i32) -> Result<()> {
        let c = &self.compositor;
        for (prop, to) in [("Offset", Vector2::new(x as f32, 0.0)), ("Size", Vector2::new(w as f32, h as f32))] {
            let a = c.CreateVector2KeyFrameAnimation()?;
            a.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
            a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
            a.SetDuration(ms(MORPH_MS))?;
            self.card.StartAnimation(&windows_core::HSTRING::from(prop), &a)?;
        }
        // Back from a closing fade, if it was one.
        fade(c, &self.root, 1.0, 0, OPEN_MS);
        let s = c.CreateVector3KeyFrameAnimation()?;
        s.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        s.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 1.0, 1.0), &self.ease)?;
        s.SetDuration(ms(MORPH_MS))?;
        self.root.StartAnimation(h!("Scale"), &s)
    }

    /// Fades and grows the card in from its bottom centre, over the icon.
    fn open(&self, x: i32, w: i32, h: i32) -> Result<()> {
        let c = &self.compositor;
        self.root.SetCenterPoint(Vector3::new(x as f32 + w as f32 / 2.0, h as f32, 0.0))?;
        self.root.SetOpacity(0.0)?;
        self.root.SetScale(Vector3::new(OPEN_SCALE, OPEN_SCALE, 1.0))?;
        fade(c, &self.root, 1.0, 0, OPEN_MS);
        let s = c.CreateVector3KeyFrameAnimation()?;
        s.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 1.0, 1.0), &self.ease)?;
        s.SetDuration(ms(OPEN_MS + 60))?;
        self.root.StartAnimation(h!("Scale"), &s)
    }

    #[allow(clippy::too_many_arguments)]
    fn layer(&self, gfx: &Gfx, windows: &[isize], n: usize, icon: Option<&Icon>, x: i32, born: Instant, glide: bool) -> Result<Layer> {
        let (w, h) = self.size;
        let scale = self.scale;
        let surface = gfx.surface(w, h)?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        let sprite = self.compositor.CreateSpriteVisual()?;
        sprite.SetSize(Vector2::new(w as f32, h as f32))?;
        sprite.SetOffset(Vector3::new(x as f32, 0.0, 0.0))?;
        sprite.SetBrush(&brush)?;
        sprite.SetOpacity(0.0)?;
        self.root.Children()?.InsertAtTop(&sprite)?;
        fade(&self.compositor, &sprite, 1.0, if glide { IN_DELAY_MS } else { 0 }, IN_MS);

        let mut cells: Vec<Cell> = windows
            .iter()
            .take(n)
            .map(|&hwnd| Cell { hwnd, thumb: None, title: apps::title(hwnd), minimized: apps::is_minimized(hwnd) })
            .collect();
        // Minimised windows have nothing live to show: they get their app icon instead.
        for (i, cell) in cells.iter_mut().enumerate() {
            if cell.minimized {
                continue;
            }
            let thumb = unsafe { DwmRegisterThumbnail(self.hwnd, HWND(cell.hwnd as *mut _)) };
            let Some(thumb) = log::check("dock thumbnail", thumb) else { continue };
            let size = unsafe { DwmQueryThumbnailSourceSize(thumb) }.unwrap_or_default();
            let (fx, fy, fw, fh) = fit(size.cx as f32, size.cy as f32);
            let x0 = PAD + i as f32 * (CELL_W + GAP);
            let r = RECT {
                left: x + ((x0 + fx) * scale).round() as i32,
                top: ((PAD + fy) * scale).round() as i32,
                right: x + ((x0 + fx + fw) * scale).round() as i32,
                bottom: ((PAD + fy + fh) * scale).round() as i32,
            };
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: r,
                opacity: 0,
                fVisible: true.into(),
                fSourceClientAreaOnly: true.into(),
                ..Default::default()
            };
            log::check("dock thumbnail props", unsafe { DwmUpdateThumbnailProperties(thumb, &props) });
            cell.thumb = Some(thumb);
        }
        let layer = Layer { sprite, surface, cells, x, born, gone: None, alpha: 0 };
        self.paint(gfx, &layer, icon)?;
        Ok(layer)
    }

    fn paint(&self, gfx: &Gfx, layer: &Layer, icon: Option<&Icon>) -> Result<()> {
        gfx.draw(&layer.surface, self.scale, |p| {
            for (i, cell) in layer.cells.iter().enumerate() {
                let x0 = PAD + i as f32 * (CELL_W + GAP);
                if self.hot == Some(i) {
                    p.round_rect(x0 - 5.0, PAD - 5.0, CELL_W + 10.0, TITLE_H + THUMB_H + 10.0, 9.0, HOT)?;
                }
                let color = if self.hot == Some(i) { WHITE } else { TITLE };
                p.text(&cell.title, &p.fonts().sub, (x0 + 2.0, PAD, x0 + CELL_W - 2.0, PAD + TITLE_H - 4.0), color)?;
                if cell.minimized || cell.thumb.is_none() {
                    p.round_rect(x0, PAD + TITLE_H, CELL_W, THUMB_H, 8.0, SLOT)?;
                    if let Some(i) = icon {
                        let size = 56.0;
                        p.image(&i.pixels, i.w, i.h, x0 + (CELL_W - size) / 2.0, PAD + TITLE_H + (THUMB_H - size) / 2.0, size)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Highlights the cell under the pointer. Returns the window under it.
    pub fn track(&mut self, gfx: &Gfx, icon: Option<&Icon>) -> Option<isize> {
        let hot = self.cell_under_cursor();
        if hot != self.hot {
            self.hot = hot;
            if let Some(l) = &self.cur {
                log::check("dock preview", self.paint(gfx, l, icon));
            }
        }
        hot.and_then(|i| self.cur.as_ref().map(|l| l.cells[i].hwnd))
    }

    pub fn window_under_cursor(&self) -> Option<isize> {
        self.cell_under_cursor().and_then(|i| self.cur.as_ref().map(|l| l.cells[i].hwnd))
    }

    /// The card on screen, physical pixels.
    fn card_rect(&self) -> Option<RECT> {
        let (strip, l) = (self.strip?, self.cur.as_ref()?);
        let left = strip.left + l.x;
        Some(RECT { left, top: strip.top, right: left + self.size.0, bottom: strip.top + self.size.1 })
    }

    fn cell_under_cursor(&self) -> Option<usize> {
        self.shown.as_ref()?;
        let r = self.card_rect()?;
        let p = cursor();
        let (x, y) = ((p.x - r.left) as f32 / self.scale, (p.y - r.top) as f32 / self.scale);
        cell_at(self.cur.as_ref()?.cells.len(), x, y)
    }

    pub fn contains_cursor(&self) -> bool {
        if self.shown.is_none() {
            return false;
        }
        let (Some(r), p) = (self.card_rect(), cursor()) else { return false };
        p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
    }

    /// Fades the card out; the window goes once it has.
    pub fn hide(&mut self) {
        self.shown = None;
        self.hot = None;
        let Some(mut l) = self.cur.take() else {
            if self.old.is_empty() {
                self.clear();
            }
            return;
        };
        let now = Instant::now();
        l.gone = Some(now);
        self.old.push(l);
        fade(&self.compositor, &self.root, 0.0, 0, CLOSE_MS);
        self.animate(now + Duration::from_millis(CLOSE_MS.max(OUT_MS)));
    }

    /// Steps the thumbnails' fades; called on the animation timer.
    pub fn tick(&mut self) {
        let now = Instant::now();
        for l in self.cur.iter_mut().chain(self.old.iter_mut()) {
            let a = (l.opacity(now) * 255.0).round() as u8;
            l.set_thumbs(a);
        }
        let root = &self.root;
        self.old.retain_mut(|l| {
            if !l.done(now) {
                return true;
            }
            l.release();
            if let Ok(children) = root.Children() {
                let _ = children.Remove(&l.sprite);
            }
            false
        });
        if self.until.is_some_and(|t| now < t) {
            return;
        }
        // Settled.
        self.until = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
        }
        match self.cur.as_ref().map(|l| l.x) {
            Some(x) => self.clip(x, x + self.size.0),
            None => self.clear(),
        }
    }

    fn animate(&mut self, until: Instant) {
        self.until = Some(self.until.map_or(until, |t| t.max(until)));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ANIM, FRAME_MS, None);
        }
    }

    /// Lets clicks reach the card between `left` and `right` (window pixels) and nothing else.
    fn clip(&self, left: i32, right: i32) {
        unsafe {
            let rgn = CreateRectRgn(left, 0, right, self.size.1);
            SetWindowRgn(self.hwnd, Some(rgn), true);
        }
    }

    /// Drops every layer and hides the window at once.
    fn clear(&mut self) {
        for mut l in self.cur.take().into_iter().chain(self.old.drain(..)) {
            l.release();
            if let Ok(children) = self.root.Children() {
                let _ = children.Remove(&l.sprite);
            }
        }
        self.strip = None;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

/// Fades `v` to `to` after `delay_ms`.
fn fade<V: Interface>(c: &Compositor, v: &V, to: f32, delay_ms: u64, dur_ms: u64) {
    let run = || -> Result<()> {
        let visual: windows::UI::Composition::Visual = v.cast()?;
        let a = c.CreateScalarKeyFrameAnimation()?;
        a.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        a.InsertKeyFrame(1.0, to)?;
        a.SetDuration(ms(dur_ms))?;
        if delay_ms > 0 {
            a.SetDelayTime(ms(delay_ms))?;
        }
        visual.StartAnimation(h!("Opacity"), &a)
    };
    log::check("dock preview fade", run());
}

fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

impl Drop for Preview {
    fn drop(&mut self) {
        for l in self.cur.iter_mut().chain(self.old.iter_mut()) {
            l.release();
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_keep_their_shape() {
        let (x, y, w, h) = fit(1920.0, 1080.0);
        assert!((w / h - 1920.0 / 1080.0).abs() < 1e-3);
        assert!(w <= CELL_W + 1e-3 && h <= THUMB_H + 1e-3);
        assert!((x * 2.0 + w - CELL_W).abs() < 1e-3 && y >= TITLE_H);
        // Tall windows are limited by height and centred across.
        let (x, _, w, h) = fit(400.0, 1200.0);
        assert!((h - THUMB_H).abs() < 1e-3 && x > 0.0 && w < CELL_W);
    }

    #[test]
    fn cells_are_hit_in_order() {
        let (w, h) = card_size(3);
        assert_eq!(cell_at(3, PAD + 1.0, PAD + 30.0), Some(0));
        assert_eq!(cell_at(3, PAD + CELL_W + GAP + 5.0, PAD + 30.0), Some(1));
        assert_eq!(cell_at(3, w - PAD - 1.0, h - PAD - 1.0), Some(2));
        assert_eq!(cell_at(3, w + 50.0, PAD + 30.0), None);
        assert_eq!(cell_at(3, PAD + 1.0, h + 5.0), None);
    }
}
