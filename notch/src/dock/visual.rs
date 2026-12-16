//! The dock's visual tree. Like the notch, all motion runs inside DWM: the pointer position goes into
//! a property set and expressions do the magnification every frame, so moving the mouse across the
//! dock costs one property write per mouse message and nothing per frame.

use windows::UI::Color;
use windows::UI::Composition::*;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_core::{HSTRING, Result, h};
use windows_numerics::{Vector2, Vector3};
use windows_reference::IReference;
use windows_time::TimeSpan;

use super::geom::{Geom, Slot};
use super::icons::Icon;
use super::model::Special;
use crate::gfx::{Gfx, Pen, WHITE};

/// Gap between the shelf and the bottom of the work area, in DIPs.
pub const MARGIN: f32 = 8.0;
/// Room above the tallest magnified icon for the launch bounce and the name label.
const HEADROOM: f32 = 52.0;
const LABEL_H: f32 = 26.0;
const LABEL_MAX_W: f32 = 280.0;
const LABEL_PAD: f32 = 11.0;
const LABEL_GAP: f32 = 8.0;
/// The label gliding from one icon to the next.
const LABEL_SLIDE_MS: i64 = 170;
const LABEL_BG: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.12, g: 0.12, b: 0.14, a: 0.94 };
const SHADOW_BLUR: f32 = 22.0;
const SHADOW_OPACITY: f32 = 0.38;
const SHADOW_DY: f32 = 5.0;
const DOT_R: f32 = 2.0;
const PI: &str = "3.14159265";

const SHELF_FILL: Color = Color { A: 196, R: 30, G: 30, B: 34 };
const SHELF_RIM: Color = Color { A: 46, R: 255, G: 255, B: 255 };
const DIVIDER: Color = Color { A: 70, R: 255, G: 255, B: 255 };
const FALLBACK_TILE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.27, g: 0.29, b: 0.36, a: 1.0 };

/// Where the dock window sits and where things go inside it, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub geom: Geom,
    pub scale: f32,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
    /// Dock centre, window x.
    pub cx: f32,
    pub shelf_top: f32,
    pub shelf_bottom: f32,
    pub icon_top: f32,
}

impl Frame {
    /// Bottom-centre of the primary monitor's work area, so it sits above a visible taskbar. `bottom`
    /// overrides the work area's bottom: the dock's own reserved strip, which the work area already excludes.
    pub fn current(geom: Geom, bottom: Option<i32>) -> Self {
        unsafe {
            let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let s = dx.max(96) as f32 / 96.0;
            let work = mi.rcWork;
            let win_h = ((MARGIN + geom.shelf_h() + geom.grow() + HEADROOM) * s).ceil() as i32;
            let win_w = work.right - work.left;
            let shelf_bottom = win_h as f32 - (MARGIN * s).round();
            let shelf_top = shelf_bottom - (geom.shelf_h() * s).round();
            Frame {
                geom,
                scale: s,
                win_x: work.left,
                win_y: bottom.unwrap_or(work.bottom) - win_h,
                win_w,
                win_h,
                cx: (win_w as f32 / 2.0).round(),
                shelf_top,
                shelf_bottom,
                icon_top: shelf_top + (geom.pad_top() * s).round(),
            }
        }
    }

    /// Height to reserve along the bottom so maximised windows end just above the shelf.
    pub fn reserve_px(&self) -> i32 {
        ((self.geom.shelf_h() + 2.0 * MARGIN) * self.scale).ceil() as i32
    }

    /// Icon bitmaps are drawn at their magnified size, so the hovered icon stays sharp.
    pub fn icon_px(&self) -> i32 {
        ((self.geom.icon * self.geom.mag.max(1.0) * self.scale).ceil() as i32).clamp(16, 256)
    }
}

/// The mark under an icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dot {
    Off,
    /// Open, in the background: a dim dot.
    Running,
    /// The app in front: a bright, wider dot.
    Active,
    /// The app is asking for attention: orange until it's brought forward.
    Attention,
}

struct TileVisual {
    key: String,
    slot: Slot,
    /// X: base centre (window px, sprung when tiles move). E: growth under the pointer (expression).
    props: CompositionPropertySet,
    x: f32,
    outer: ContainerVisual,
    sprite: SpriteVisual,
    surface: Option<CompositionDrawingSurface>,
    dot: Option<ShapeVisual>,
    dot_shape: Option<CompositionSpriteShape>,
    dot_state: Option<Dot>,
    has_icon: bool,
}

pub struct DockVisual {
    c: Compositor,
    pub root: ContainerVisual,
    /// Px (pointer x, window px), Hover (0..1), Show (0..1), BW (base shelf width, px).
    props: CompositionPropertySet,
    /// T: total growth of all tiles. Kept apart from `props` so no set depends on itself.
    total: CompositionPropertySet,
    frame: Frame,
    tiles: Vec<TileVisual>,
    layer: ContainerVisual,
    dots: ContainerVisual,
    dot_brush: CompositionColorBrush,
    attention_brush: CompositionColorBrush,
    divider_brush: CompositionColorBrush,
    ease: CubicBezierEasingFunction,
    hover: bool,
    shown: Option<bool>,
    bw: f32,
    label: ContainerVisual,
    label_surface: CompositionDrawingSurface,
    label_for: Option<String>,
    /// Tile the label rides on, and the 0..1 slide from the previous tile to it.
    label_at: Option<usize>,
    label_slide: CompositionPropertySet,
}

impl DockVisual {
    pub fn new(c: &Compositor, gfx: &Gfx, frame: Frame) -> Result<Self> {
        let s = frame.scale;
        let win = Vector2::new(frame.win_w as f32, frame.win_h as f32);
        let root = c.CreateContainerVisual()?;
        root.SetSize(win)?;

        let props = c.CreatePropertySet()?;
        props.InsertScalar(h!("Px"), frame.cx)?;
        props.InsertScalar(h!("Hover"), 0.0)?;
        props.InsertScalar(h!("Show"), 0.0)?;
        props.InsertScalar(h!("BW"), 0.0)?;
        let total = c.CreatePropertySet()?;
        total.InsertScalar(h!("T"), 0.0)?;

        // Slides the whole dock below the window's bottom edge when hidden; the window clips it.
        let slide = expr(c, &format!("Vector3(0, (1 - d.Show) * {}, 0)", frame.win_h), &props, &total)?;
        root.StartAnimation(h!("Offset"), &slide)?;

        let g = frame.geom;
        let width = "(d.BW + tt.T)";
        let shelf_h = (g.shelf_h() * s).round();

        // Shadow: a pre-blurred nine-grid that stretches with the shelf.
        let (surface, pad, corner) = gfx.soft_shadow(SHADOW_BLUR * s / 2.0, g.radius() * s, SHADOW_OPACITY)?;
        let source = c.CreateSurfaceBrushWithSurface(&surface)?;
        source.SetStretch(CompositionStretch::Fill)?;
        let nine = c.CreateNineGridBrush()?;
        nine.SetSource(&source)?;
        nine.SetInsets(corner)?;
        let shadow = c.CreateSpriteVisual()?;
        shadow.SetBrush(&nine)?;
        shadow.StartAnimation(h!("Size"), &expr(c, &format!("Vector2({width} + {p2}, {h})", p2 = pad * 2.0, h = shelf_h + pad * 2.0), &props, &total)?)?;
        let shadow_y = frame.shelf_top - pad + SHADOW_DY * s;
        shadow.StartAnimation(h!("Offset"), &expr(c, &format!("Vector3({cx} - {width} * 0.5 - {pad}, {shadow_y}, 0)", cx = frame.cx), &props, &total)?)?;
        root.Children()?.InsertAtTop(&shadow)?;

        // Shelf: translucent rounded rect with a faint rim.
        let geo = c.CreateRoundedRectangleGeometry()?;
        let r = (g.radius() * s).round();
        geo.SetCornerRadius(Vector2::new(r, r))?;
        geo.StartAnimation(h!("Size"), &expr(c, &format!("Vector2({width}, {shelf_h})"), &props, &total)?)?;
        geo.StartAnimation(h!("Offset"), &expr(c, &format!("Vector2({cx} - {width} * 0.5, {top})", cx = frame.cx, top = frame.shelf_top), &props, &total)?)?;
        let shelf_shape = c.CreateSpriteShapeWithGeometry(&geo)?;
        shelf_shape.SetFillBrush(&c.CreateColorBrushWithColor(SHELF_FILL)?)?;
        shelf_shape.SetStrokeBrush(&c.CreateColorBrushWithColor(SHELF_RIM)?)?;
        shelf_shape.SetStrokeThickness(1.0)?;
        let shelf = c.CreateShapeVisual()?;
        shelf.SetSize(win)?;
        shelf.Shapes()?.Append(&shelf_shape)?;
        root.Children()?.InsertAtTop(&shelf)?;

        let dots = c.CreateContainerVisual()?;
        dots.SetSize(win)?;
        root.Children()?.InsertAtTop(&dots)?;
        let layer = c.CreateContainerVisual()?;
        layer.SetSize(win)?;
        root.Children()?.InsertAtTop(&layer)?;

        // The app name over the hovered icon. One surface, redrawn when the hovered app changes.
        let (lw, lh) = ((LABEL_MAX_W * s).ceil(), (LABEL_H * s).ceil());
        let label_surface = gfx.surface(lw as i32, lh as i32)?;
        let label_brush = c.CreateSurfaceBrushWithSurface(&label_surface)?;
        let label_sprite = c.CreateSpriteVisual()?;
        label_sprite.SetSize(Vector2::new(lw, lh))?;
        label_sprite.SetBrush(&label_brush)?;
        let label = c.CreateContainerVisual()?;
        label.SetSize(Vector2::new(lw, lh))?;
        label.SetOpacity(0.0)?;
        label.Children()?.InsertAtTop(&label_sprite)?;
        root.Children()?.InsertAtTop(&label)?;

        Ok(Self {
            c: c.clone(),
            root,
            props,
            total,
            frame,
            tiles: Vec::new(),
            layer,
            dots,
            dot_brush: c.CreateColorBrushWithColor(Color { A: 255, R: 255, G: 255, B: 255 })?,
            attention_brush: c.CreateColorBrushWithColor(Color { A: 255, R: 255, G: 149, B: 0 })?,
            divider_brush: c.CreateColorBrushWithColor(DIVIDER)?,
            ease: c.CreateCubicBezierEasingFunction(Vector2::new(0.2, 0.0), Vector2::new(0.0, 1.0))?,
            hover: false,
            shown: None,
            bw: 0.0,
            label,
            label_surface,
            label_for: None,
            label_at: None,
            label_slide: {
                let p = c.CreatePropertySet()?;
                p.InsertScalar(h!("T"), 1.0)?;
                p
            },
        })
    }

    /// Lays out the tiles: (key, slot, dot). Tiles keep their visuals across calls by key, and slide
    /// to their new places. Returns the keys that are new and need an icon.
    pub fn set_tiles(&mut self, gfx: &Gfx, list: &[(String, Slot, Dot)]) -> Result<Vec<String>> {
        let s = self.frame.scale;
        let g = self.frame.geom;
        let slots: Vec<Slot> = list.iter().map(|(_, slot, _)| *slot).collect();
        let (centers, bw) = g.centers(&slots);

        let mut old = std::mem::take(&mut self.tiles);
        let mut fresh = Vec::new();
        for ((key, slot, dot), center) in list.iter().zip(&centers) {
            let x = self.frame.cx + center * s;
            let tile = match old.iter().position(|t| &t.key == key && t.slot == *slot) {
                Some(i) => {
                    let t = old.remove(i);
                    if (t.x - x).abs() > 0.5 {
                        spring(&self.c, &t.props, "X", x, 0.86, 70)?;
                    }
                    TileVisual { x, ..t }
                }
                None => {
                    if *slot == Slot::Icon {
                        fresh.push(key.clone());
                    }
                    self.make_tile(gfx, key, *slot, x)?
                }
            };
            self.tiles.push(tile);
            self.apply_dot(idx_of_last(&self.tiles), *dot)?;
        }
        for gone in old {
            self.layer.Children()?.Remove(&gone.outer)?;
            if let Some(dot) = &gone.dot {
                self.dots.Children()?.Remove(dot)?;
            }
        }

        // Positions depend on the growth of every tile before them, so rebind after any change.
        let mut before = Vec::new();
        for (i, t) in self.tiles.iter().enumerate() {
            let centre = self.centre_expr(i);
            let half = (g.width(t.slot) * s / 2.0).round();
            let e = self.tile_expr(&format!("Vector3({centre} - {half}, {}, 0)", self.frame.icon_top), i)?;
            t.outer.StartAnimation(h!("Offset"), &e)?;
            if let Some(dot) = &t.dot {
                let r = DOT_R * s;
                let y = self.frame.shelf_bottom - (g.pad_bottom() * s * 0.45).round() - r;
                dot.StartAnimation(h!("Offset"), &self.tile_expr(&format!("Vector3({centre} - {r}, {y}, 0)"), i)?)?;
            }
            before.push(format!("t{i}.E"));
        }
        if before.is_empty() {
            self.total.StopAnimation(h!("T"))?;
            self.total.InsertScalar(h!("T"), 0.0)?;
        } else {
            let e = self.tile_expr(&before.join(" + "), self.tiles.len().saturating_sub(1))?;
            self.total.StartAnimation(h!("T"), &e)?;
        }

        // Tile indices may have moved under the label's expression: let the next hover rebind it.
        self.label_at = None;
        if self.label_for.take().is_some() {
            self.label.SetOpacity(0.0)?;
        }

        let bw = (bw * s).round();
        if self.bw == 0.0 {
            self.props.InsertScalar(h!("BW"), bw)?;
        } else if (self.bw - bw).abs() > 0.5 {
            spring(&self.c, &self.props, "BW", bw, 0.86, 70)?;
        }
        self.bw = bw;
        Ok(fresh)
    }

    /// An expression with `d`, `tt` and every tile's property set up to `last` as t0..tN.
    fn tile_expr(&self, text: &str, last: usize) -> Result<ExpressionAnimation> {
        let e = expr(&self.c, text, &self.props, &self.total)?;
        for (i, t) in self.tiles.iter().enumerate().take(last + 1) {
            e.SetReferenceParameter(&HSTRING::from(format!("t{i}")), &t.props)?;
        }
        Ok(e)
    }

    fn make_tile(&self, gfx: &Gfx, key: &str, slot: Slot, x: f32) -> Result<TileVisual> {
        let c = &self.c;
        let s = self.frame.scale;
        let g = self.frame.geom;
        let (w, h) = ((g.width(slot) * s).round(), (g.icon * s).round());

        let props = c.CreatePropertySet()?;
        props.InsertScalar(h!("X"), x)?;
        props.InsertScalar(h!("E"), 0.0)?;
        let outer = c.CreateContainerVisual()?;
        outer.SetSize(Vector2::new(w, h))?;
        let sprite = c.CreateSpriteVisual()?;
        let mut surface = None;
        let mut dot = None;
        let mut dot_shape = None;

        match slot {
            Slot::Icon => {
                // Grow from the bottom centre, like the shelf is the floor.
                outer.SetCenterPoint(Vector3::new(w / 2.0, h, 0.0))?;
                let grow = g.grow() * s;
                let range = g.range() * s;
                let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
                    "{grow} * d.Hover * (Cos(Clamp((d.Px - t.X) / {range}, -1, 1) * {PI}) + 1) * 0.5"
                )))?;
                e.SetReferenceParameter(h!("d"), &self.props)?;
                e.SetReferenceParameter(h!("t"), &props)?;
                props.StartAnimation(h!("E"), &e)?;
                let k = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector3(1 + t.E / {w}, 1 + t.E / {w}, 1)")))?;
                k.SetReferenceParameter(h!("t"), &props)?;
                outer.StartAnimation(h!("Scale"), &k)?;

                let px = self.frame.icon_px();
                let surf = gfx.surface(px, px)?;
                let brush = c.CreateSurfaceBrushWithSurface(&surf)?;
                brush.SetStretch(CompositionStretch::Uniform)?;
                sprite.SetBrush(&brush)?;
                sprite.SetSize(Vector2::new(w, h))?;
                sprite.SetCenterPoint(Vector3::new(w / 2.0, h, 0.0))?;
                // Invisible until its icon arrives, then it pops in.
                sprite.SetOpacity(0.0)?;
                surface = Some(surf);

                let r = DOT_R * s;
                let geo = c.CreateEllipseGeometry()?;
                geo.SetRadius(Vector2::new(r, r))?;
                geo.SetCenter(Vector2::new(r, r))?;
                let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
                shape.SetFillBrush(&self.dot_brush)?;
                let v = c.CreateShapeVisual()?;
                v.SetSize(Vector2::new(r * 2.0, r * 2.0))?;
                v.SetCenterPoint(Vector3::new(r, r, 0.0))?;
                v.Shapes()?.Append(&shape)?;
                v.SetOpacity(0.0)?;
                self.dots.Children()?.InsertAtTop(&v)?;
                dot = Some(v);
                dot_shape = Some(shape);
            }
            Slot::Separator => {
                let line_h = (g.icon * 0.62 * s).round();
                let line_w = s.round().max(1.0);
                sprite.SetBrush(&self.divider_brush)?;
                sprite.SetSize(Vector2::new(line_w, line_h))?;
                sprite.SetOffset(Vector3::new(((w - line_w) / 2.0).round(), ((h - line_h) / 2.0).round(), 0.0))?;
            }
        }
        outer.Children()?.InsertAtTop(&sprite)?;
        self.layer.Children()?.InsertAtTop(&outer)?;
        Ok(TileVisual { key: key.into(), slot, props, x, outer, sprite, surface, dot, dot_shape, dot_state: None, has_icon: false })
    }

    /// Draws the icon (or a lettered tile if it couldn't be loaded) and pops the tile in.
    pub fn set_icon(&mut self, gfx: &Gfx, key: &str, icon: Option<&Icon>, label: &str, special: Option<Special>) -> Result<()> {
        let Some(t) = self.tiles.iter_mut().find(|t| t.key == key) else { return Ok(()) };
        let Some(surface) = &t.surface else { return Ok(()) };
        let px = self.frame.icon_px() as f32;
        gfx.draw(surface, 1.0, |p| match (icon, special) {
            (_, Some(sp)) => glyph(p, sp, px),
            (Some(i), None) => p.image(&i.pixels, i.w, i.h, 0.0, 0.0, px),
            (None, None) => {
                p.round_rect(px * 0.06, px * 0.06, px * 0.88, px * 0.88, px * 0.22, FALLBACK_TILE)?;
                let letter: String = label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                p.text(&letter, &p.fonts().big_time, (0.0, 0.0, px, px), WHITE)
            }
        })?;
        if !t.has_icon {
            t.has_icon = true;
            t.sprite.SetScale(Vector3::new(0.6, 0.6, 1.0))?;
            fade(&self.c, &t.sprite, 1.0, 180)?;
            let pop = self.c.CreateSpringVector3Animation()?;
            pop.SetFinalValue(&IReference::from(Vector3::new(1.0, 1.0, 1.0)))?;
            pop.SetDampingRatio(0.6)?;
            pop.SetPeriod(ms(55))?;
            t.sprite.StartAnimation(h!("Scale"), &pop)?;
        }
        Ok(())
    }

    /// The launch hop: up, down, a smaller hop, settle.
    pub fn bounce(&self, key: &str) -> Result<()> {
        let Some(t) = self.tiles.iter().find(|t| t.key == key) else { return Ok(()) };
        let up = -(self.frame.geom.icon * 0.32 * self.frame.scale).round();
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(0.22, up, &self.ease)?;
        a.InsertKeyFrame(0.5, 0.0)?;
        a.InsertKeyFrameWithEasingFunction(0.68, up * 0.4, &self.ease)?;
        a.InsertKeyFrame(0.84, 0.0)?;
        a.InsertKeyFrame(1.0, 0.0)?;
        a.SetDuration(ms(820))?;
        t.sprite.StartAnimation(h!("Offset.Y"), &a)?;
        Ok(())
    }

    pub fn set_label_hidden(&mut self) -> Result<()> {
        self.label_at = None;
        if self.label_for.take().is_some() {
            fade(&self.c, &self.label, 0.0, 90)?;
        }
        Ok(())
    }

    /// Shows `text` over the tile `key`, or hides the label.
    pub fn set_label(&mut self, gfx: &Gfx, target: Option<(&str, &str)>) -> Result<()> {
        let Some((key, text)) = target else { return self.set_label_hidden() };
        if self.label_for.as_deref() == Some(key) {
            return Ok(());
        }
        let Some(i) = self.tiles.iter().position(|t| t.key == key) else { return Ok(()) };
        let s = self.frame.scale;
        let font = &gfx.fonts.title_small;
        let text_w = gfx.text_width(text, font).min(LABEL_MAX_W - 2.0 * LABEL_PAD);
        let pill_w = text_w + 2.0 * LABEL_PAD;
        let x0 = (LABEL_MAX_W - pill_w) / 2.0;
        gfx.draw(&self.label_surface, s, |p| {
            p.round_rect(x0, 0.0, pill_w, LABEL_H, 8.0, LABEL_BG)?;
            p.text(text, font, (x0 + LABEL_PAD, 0.0, x0 + LABEL_PAD + text_w + 1.0, LABEL_H), WHITE)
        })?;
        // Rides on the hovered icon: centred on it, just above its magnified top.
        let half = (LABEL_MAX_W * s / 2.0).round();
        let above = ((LABEL_H + LABEL_GAP) * s).round();
        let at = |i: usize| format!("Vector3({} - {half}, {top} - t{i}.E - {above}, 0)", self.centre_expr(i), top = self.frame.icon_top);
        // Moving from one icon to the next: glide across, still riding both icons' magnification.
        let from = self.label_at.filter(|&a| a != i && a < self.tiles.len() && self.label_for.is_some());
        let e = match from {
            Some(a) => {
                let e = self.tile_expr(&format!("Lerp({}, {}, ls.T)", at(a), at(i)), a.max(i))?;
                e.SetReferenceParameter(h!("ls"), &self.label_slide)?;
                self.label_slide.InsertScalar(h!("T"), 0.0)?;
                let a = self.c.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &self.ease)?;
                a.SetDuration(ms(LABEL_SLIDE_MS))?;
                self.label_slide.StartAnimation(h!("T"), &a)?;
                e
            }
            None => self.tile_expr(&at(i), i)?,
        };
        self.label.StartAnimation(h!("Offset"), &e)?;
        self.label_at = Some(i);
        if self.label_for.is_none() {
            fade(&self.c, &self.label, 1.0, 120)?;
        }
        self.label_for = Some(key.to_string());
        Ok(())
    }

    /// A dragged tile is lifted (dimmed), and dimmer still when it is about to leave the dock.
    pub fn set_lifted(&self, key: Option<&str>, removing: bool) -> Result<()> {
        for t in &self.tiles {
            if t.slot != Slot::Icon || !t.has_icon {
                continue;
            }
            let to = match key {
                Some(k) if k == t.key => if removing { 0.3 } else { 0.62 },
                _ => 1.0,
            };
            if (t.sprite.Opacity()? - to).abs() > 0.01 {
                fade(&self.c, &t.sprite, to, 120)?;
            }
        }
        Ok(())
    }

    fn centre_expr(&self, i: usize) -> String {
        let sum = if i == 0 { "0".to_string() } else { (0..i).map(|k| format!("t{k}.E")).collect::<Vec<_>>().join(" + ") };
        format!("(t{i}.X + {sum} + t{i}.E * 0.5 - tt.T * 0.5)")
    }

    /// Updates the dots alone (front app or attention changed), without touching the layout.
    pub fn set_dots(&mut self, states: &[(String, Dot)]) -> Result<()> {
        for (key, state) in states {
            if let Some(i) = self.tiles.iter().position(|t| &t.key == key) {
                self.apply_dot(i, *state)?;
            }
        }
        Ok(())
    }

    fn apply_dot(&mut self, i: usize, state: Dot) -> Result<()> {
        let t = &mut self.tiles[i];
        if t.dot_state == Some(state) {
            return Ok(());
        }
        t.dot_state = Some(state);
        let (Some(dot), Some(shape)) = (&t.dot, &t.dot_shape) else { return Ok(()) };
        let (opacity, width) = match state {
            Dot::Off => (0.0, 1.0),
            Dot::Running => (0.5, 1.0),
            Dot::Active => (1.0, 2.6),
            Dot::Attention => (1.0, 1.4),
        };
        shape.SetFillBrush(if state == Dot::Attention { &self.attention_brush } else { &self.dot_brush })?;
        fade(&self.c, dot, opacity, 160)?;
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(width, 1.0, 1.0), &self.ease)?;
        a.SetDuration(ms(200))?;
        dot.StartAnimation(h!("Scale"), &a)
    }

    pub fn set_pointer(&self, x: f32) -> Result<()> {
        self.props.InsertScalar(h!("Px"), x)
    }

    pub fn set_hover(&mut self, on: bool) -> Result<()> {
        if self.hover != on {
            self.hover = on;
            spring(&self.c, &self.props, "Hover", if on { 1.0 } else { 0.0 }, 1.0, if on { 45 } else { 60 })?;
        }
        Ok(())
    }

    pub fn set_shown(&mut self, on: bool) -> Result<()> {
        if self.shown != Some(on) {
            if self.shown.is_none() && !on {
                self.props.InsertScalar(h!("Show"), 0.0)?;
            } else {
                spring(&self.c, &self.props, "Show", if on { 1.0 } else { 0.0 }, if on { 0.78 } else { 1.0 }, if on { 70 } else { 55 })?;
            }
            self.shown = Some(on);
        }
        Ok(())
    }
}

fn ms(v: i64) -> TimeSpan {
    TimeSpan::from_ticks(v * 10_000)
}

fn expr(c: &Compositor, text: &str, props: &CompositionPropertySet, total: &CompositionPropertySet) -> Result<ExpressionAnimation> {
    let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(text))?;
    e.SetReferenceParameter(h!("d"), props)?;
    e.SetReferenceParameter(h!("tt"), total)?;
    Ok(e)
}

fn spring(c: &Compositor, props: &CompositionPropertySet, name: &str, to: f32, damping: f32, period_ms: i64) -> Result<()> {
    let a = c.CreateSpringScalarAnimation()?;
    a.SetFinalValue(&IReference::from(to))?;
    a.SetDampingRatio(damping)?;
    a.SetPeriod(ms(period_ms))?;
    props.StartAnimation(&HSTRING::from(name), &a)
}

fn fade<V: windows_core::Interface>(c: &Compositor, v: &V, to: f32, dur: i64) -> Result<()> {
    let visual: Visual = v.cast()?;
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
    a.InsertKeyFrame(1.0, to)?;
    a.SetDuration(ms(dur))?;
    visual.StartAnimation(h!("Opacity"), &a)
}

/// Built-in buttons are drawn here rather than borrowed from the shell, so they match the dock.
fn glyph(p: &Pen, special: Special, px: f32) -> Result<()> {
    let (x, y, w) = (px * 0.06, px * 0.06, px * 0.88);
    p.round_rect(x, y, w, w, px * 0.22, D2D1_COLOR_F { r: 0.13, g: 0.14, b: 0.17, a: 1.0 })?;
    let c = px / 2.0;
    let k = px / 48.0;
    match special {
        Special::Start => {
            // Four panes, Windows 11 blue.
            let blue = D2D1_COLOR_F { r: 0.16, g: 0.58, b: 1.0, a: 1.0 };
            let (q, gap) = (9.5 * k, 1.6 * k);
            let (near, far) = (c + gap / 2.0, c - gap / 2.0 - q);
            for (px0, py0) in [(far, far), (near, far), (far, near), (near, near)] {
                p.round_rect(px0, py0, q, q, 1.4 * k, blue)?;
            }
        }
        Special::Search => {
            let r = 8.0 * k;
            let (cx, cy) = (c - 2.0 * k, c - 2.0 * k);
            p.round_rect_outline(cx - r, cy - r, r * 2.0, r * 2.0, r, 2.6 * k, WHITE)?;
            let d = r * std::f32::consts::FRAC_1_SQRT_2;
            p.line(cx + d + 1.0 * k, cy + d + 1.0 * k, cx + d + 6.5 * k, cy + d + 6.5 * k, 3.0 * k, WHITE)?;
        }
        // Only drawn until the folder's own icon arrives.
        Special::Downloads => {
            p.line(c, c - 9.0 * k, c, c + 6.0 * k, 2.8 * k, WHITE)?;
            p.line(c - 6.5 * k, c, c, c + 6.5 * k, 2.8 * k, WHITE)?;
            p.line(c + 6.5 * k, c, c, c + 6.5 * k, 2.8 * k, WHITE)?;
        }
        Special::TaskView => {
            let grey = D2D1_COLOR_F { r: 0.62, g: 0.64, b: 0.70, a: 1.0 };
            p.round_rect_outline(c - 9.0 * k, c - 9.5 * k, 14.0 * k, 12.0 * k, 2.5 * k, 2.2 * k, grey)?;
            p.round_rect(c - 4.5 * k, c - 3.5 * k, 14.0 * k, 12.0 * k, 2.5 * k, D2D1_COLOR_F { r: 0.13, g: 0.14, b: 0.17, a: 1.0 })?;
            p.round_rect_outline(c - 4.5 * k, c - 3.5 * k, 14.0 * k, 12.0 * k, 2.5 * k, 2.2 * k, WHITE)?;
        }
    }
    Ok(())
}

fn idx_of_last<T>(v: &[T]) -> usize {
    v.len() - 1
}
