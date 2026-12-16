//! The visual tree. Shape and motion live in DWM: we set spring targets and expressions once,
//! and the compositor animates every frame without waking this process.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::UI::Color;
use windows::UI::Composition::*;
use windows_core::{HSTRING, Result, h};
use windows_numerics::{Vector2, Vector3};
use windows_reference::IReference;
use windows_time::TimeSpan;

use crate::clock::Clock;
use crate::dictation::{self, DictationVisual};
use crate::saylo::Phase;
use crate::config::{Config, EqMode};
use crate::eq;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use crate::activity::Activity;
use crate::downloads::human_size;
use crate::gfx::{DIM, Gfx, MUTED, WHITE};
use crate::layout::*;
use crate::media::{Art, Snapshot};
use crate::monitor::Stats;
use crate::status::{Net, TrayView};

// Morph spring comes from settings (motion.damping / motion.period_ms). Measured: 70 ms settles in ~200 ms.
const POP_DAMPING: f32 = 0.68;
const POP_PERIOD_MS: i64 = 55;
const PAGE_SLIDE_MS: i64 = 240;
const MEDIA_LAYER: usize = 2;
const STATS_LAYER: usize = 5;
const DICTATION_LAYER: usize = 7;
const COVER_SIZE: f32 = 64.0;

// Shadow, pre-blurred once into a nine-grid image that stretches with the notch.
// (A LayerVisual + DropShadow was tried first: DWM intermittently rendered the body cut short with it.)
const SHADOW_BLUR: f32 = 18.0;
/// Body height (DIPs) below which ears and shadow start shrinking away. Above every real view, below none.
const FLAT_H: f32 = 24.0;
const SHADOW_OPACITY: f32 = 0.32;
const SHADOW_DY: f32 = 4.0;
const SHADOW_CORNER: f32 = 18.0;

// The slider fill: critically damped so it never overshoots past the real value.
const SLIDER_DAMPING: f32 = 1.0;
const SLIDER_PERIOD_MS: i64 = 45;

const EQ_BARS: usize = 4;
const EQ_W: f32 = 3.0;
const EQ_H: f32 = 14.0;
const EQ_GAP: f32 = 4.5;

struct Layer {
    visual: ContainerVisual,
    surface: CompositionDrawingSurface,
}

pub struct Island {
    c: Compositor,
    pub root: ContainerVisual,
    props: CompositionPropertySet,
    scale: f32,
    layers: Vec<Layer>,
    shown: Option<usize>,
    page_panel: ContainerVisual,
    /// The open notch's pages in swipe order, and the one showing.
    pages: Vec<Page>,
    page: usize,
    page_slide_end: Option<Instant>,
    cover: Layer,
    cover_art: Option<Arc<Art>>,
    cover_expanded: bool,
    cover_visible: bool,
    dock_surface: Option<CompositionDrawingSurface>,
    dock_visible: bool,
    eq_brush: CompositionColorBrush,
    eq_bars: Vec<ShapeVisual>,
    playing: bool,
    ease: CubicBezierEasingFunction,
    hidden: bool,
    damping: f32,
    period_ms: i64,
    osd_props: CompositionPropertySet,
    osd_fill: CompositionColorBrush,
    /// Last spring targets, so repeated updates don't restart springs and kill their velocity.
    target: Option<(f32, f32, f32)>,
    eq_mode: EqMode,
    /// Live mode: one scale per bar position, shared by the compact and expanded bars.
    eq_levels: CompositionPropertySet,
    /// Reused every tick (creating WinRT objects 120 times a second was the main cost), plus the last
    /// value sent per bar so unchanged bars are skipped.
    eq_springs: Vec<(HSTRING, SpringScalarNaturalMotionAnimation, std::cell::Cell<f32>)>,
    accent: Option<[u8; 3]>,
    osd_muted: Option<bool>,
    /// The tray page, and how many app tiles it has (its height follows).
    tray: Layer,
    tray_apps: usize,
    dictation: DictationVisual,
}

impl Island {
    pub fn new(c: &Compositor, gfx: &Gfx, m: &Metrics, cfg: &Config) -> Result<Self> {
        let s = m.scale;
        let win = Vector2::new(m.win_w as f32, m.win_h as f32);

        let root = c.CreateContainerVisual()?;
        root.SetSize(win)?;
        root.SetOpacity(0.0)?;

        // W, H, R drive everything. Springs animate them; expressions derive the rest.
        let props = c.CreatePropertySet()?;
        props.InsertScalar(h!("W"), HIDDEN.w * s)?;
        props.InsertScalar(h!("H"), HIDDEN.h * s)?;
        props.InsertScalar(h!("R"), HIDDEN.r * s)?;
        props.InsertScalar(h!("Page"), 0.0)?;
        props.InsertScalar(h!("Cover"), 0.0)?;
        props.InsertScalar(h!("Dock"), 0.0)?;

        let black = c.CreateColorBrushWithColor(Color { A: 255, R: 0, G: 0, B: 0 })?;

        // Body: a rounded rect pushed up by R so only its bottom corners show. The top edge is the screen edge.
        let body_geo = c.CreateRoundedRectangleGeometry()?;
        bind_body(c, &body_geo, &props, m.cx)?;
        let body = c.CreateSpriteShapeWithGeometry(&body_geo)?;
        body.SetFillBrush(&black)?;
        let shapes = c.CreateShapeVisual()?;
        shapes.SetSize(win)?;
        shapes.SetClip(&c.CreateInsetClip()?)?;
        shapes.Shapes()?.Append(&body)?;

        if cfg.look.shadow {
            root.Children()?.InsertAtTop(&shadow(c, gfx, &props, m.cx, s)?)?;
        }
        root.Children()?.InsertAtTop(&shapes)?;
        root.Children()?.InsertAtTop(&ear(c, &black, &props, m.cx, s, true)?)?;
        root.Children()?.InsertAtTop(&ear(c, &black, &props, m.cx, s, false)?)?;

        // Content is clipped by a twin of the body geometry, so nothing ever spills past the curve mid-morph.
        let content = c.CreateContainerVisual()?;
        content.SetSize(win)?;
        let clip_geo = c.CreateRoundedRectangleGeometry()?;
        bind_body(c, &clip_geo, &props, m.cx)?;
        content.SetClip(&c.CreateGeometricClipWithGeometry(&clip_geo)?)?;
        root.Children()?.InsertAtTop(&content)?;

        // The open views share one panel. Move both pages together beneath its fixed dots.
        let page_panel = c.CreateContainerVisual()?;
        page_panel.SetSize(win)?;
        page_panel.SetCenterPoint(Vector3::new(m.cx, 0.0, 0.0))?;
        page_panel.SetOpacity(0.0)?;
        let page_strip = c.CreateContainerVisual()?;
        page_panel.Children()?.InsertAtTop(&page_strip)?;

        let mut layers = Vec::new();
        for (i, shape) in [IDLE, COMPACT, EXPANDED, OSD, TOAST, EXPANDED, IDLE_STATS, DICTATION].into_iter().enumerate() {
            if i == MEDIA_LAYER {
                content.Children()?.InsertAtTop(&page_panel)?;
            }
            let is_page = matches!(i, MEDIA_LAYER | STATS_LAYER);
            let entry = layer(c, gfx, if is_page { &page_strip } else { &content }, shape, m)?;
            if is_page {
                entry.visual.SetOpacity(1.0)?;
            }
            layers.push(entry);
        }
        let tray = layer(c, gfx, &page_strip, Shape { h: tray_page_h(usize::MAX), ..EXPANDED }, m)?;
        tray.visual.SetOpacity(1.0)?;
        let mut pages = vec![Page::Media];
        if cfg.monitor.enabled {
            pages.push(Page::Stats);
        }
        if cfg.tray.enabled {
            pages.push(Page::Tray);
        }
        let page_w = layers[MEDIA_LAYER].visual.Size()?.x;
        for (page, visual) in [(Page::Stats, &layers[STATS_LAYER].visual), (Page::Tray, &tray.visual)] {
            match pages.iter().position(|p| *p == page) {
                Some(i) => {
                    let left = visual.Offset()?.x;
                    visual.SetOffset(Vector3::new(left + page_w * i as f32, 0.0, 0.0))?;
                }
                None => visual.SetIsVisible(false)?,
            }
        }
        if pages.len() > 1 {
            page_strip.StartAnimation(h!("Offset"), &expr(c, &format!("Vector3(-p.Page * {page_w}, 0, 0)"), &props, m.cx)?)?;
            page_panel.Children()?.InsertAtTop(&page_dots(c, &props, m, pages.len())?)?;
        }
        let cover = album_cover(c, gfx, &props, m)?;
        content.Children()?.InsertAbove(&cover.visual, &page_panel)?;
        let dock_surface = if m.dock_fits { Some(activity_dock(c, gfx, &root, &props, m)?) } else { None };
        let osd_props = c.CreatePropertySet()?;
        osd_props.InsertScalar(h!("V"), 0.0)?;
        let osd_fill = c.CreateColorBrushWithColor(Color { A: 255, R: 255, G: 255, B: 255 })?;
        slider(c, &layers[3].visual, &osd_props, &osd_fill, m)?;

        let eq_brush = c.CreateColorBrushWithColor(rgb(crate::media::DEFAULT_ACCENT))?;
        let mut eq_bars = Vec::new();
        eq_bars.extend(eq(c, &eq_brush, &layers[1].visual, COMPACT.w - 32.0, COMPACT.h / 2.0, s)?);
        eq_bars.extend(eq(c, &eq_brush, &layers[MEDIA_LAYER].visual, EXPANDED.w - 50.0, 36.0, s)?);

        let ease = c.CreateCubicBezierEasingFunction(Vector2::new(0.2, 0.0), Vector2::new(0.0, 1.0))?;

        let eq_mode = cfg.eq_mode();
        let eq_levels = c.CreatePropertySet()?;
        for i in 0..eq::BARS {
            eq_levels.InsertScalar(&HSTRING::from(format!("L{i}")), eq::FLOOR)?;
        }
        if eq_mode == EqMode::Live {
            for (n, bar) in eq_bars.iter().enumerate() {
                let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector3(1, p.L{}, 1)", n % eq::BARS)))?;
                e.SetReferenceParameter(h!("p"), &eq_levels)?;
                bar.StartAnimation(h!("Scale"), &e)?;
            }
        }

        let dictation = DictationVisual::new(c, &layers[DICTATION_LAYER].visual, s)?;
        Ok(Self {
            c: c.clone(),
            root,
            props,
            scale: s,
            layers,
            shown: None,
            page_panel,
            pages,
            page: 0,
            page_slide_end: None,
            cover,
            cover_art: None,
            cover_expanded: false,
            cover_visible: false,
            dock_surface,
            dock_visible: false,
            eq_brush,
            eq_bars,
            playing: false,
            ease,
            hidden: true,
            damping: cfg.motion.damping,
            period_ms: cfg.motion.period_ms as i64,
            osd_props,
            osd_fill,
            target: None,
            eq_mode,
            eq_springs: (0..eq::BARS)
                .map(|i| -> Result<_> {
                    let a = c.CreateSpringScalarAnimation()?;
                    a.SetDampingRatio(1.0)?;
                    a.SetPeriod(ms(32))?;
                    Ok((HSTRING::from(format!("L{i}")), a, std::cell::Cell::new(-1.0)))
                })
                .collect::<Result<_>>()?,
            eq_levels,
            accent: None,
            osd_muted: None,
            dictation,
            tray,
            tray_apps: 0,
        })
    }

    /// Morphs to a view. Cheap to call repeatedly: springs retarget from wherever they are.
    pub fn show(&mut self, view: View, hover: bool, media_active: bool, tuck: Option<f32>) -> Result<()> {
        let s = self.scale;
        let shape = shape_for(view, hover, self.tray_apps);
        let mix = |from: f32, to: f32| (from + (to - from) * tuck.unwrap_or(0.0)) * s;
        let target = (mix(shape.w, LIP.w), mix(shape.h, LIP.h), mix(shape.r, LIP.r));
        if self.target != Some(target) {
            for (name, v) in [("W", target.0), ("H", target.1), ("R", target.2)] {
                if tuck.is_some() {
                    self.spring_with(name, v, 1.0, 25)?;
                } else {
                    self.spring(name, v)?;
                }
            }
            self.target = Some(target);
        }

        // The lip is too thin for content: it shows no layer at all.
        let idx = match view {
            View::Lip => None,
            View::Hidden | View::Idle => Some(0),
            View::Compact => Some(1),
            View::Expanded | View::Stats | View::Tray => Some(MEDIA_LAYER),
            View::Osd => Some(3),
            View::Toast => Some(4),
            View::IdleStats => Some(6),
            View::Dictation => Some(DICTATION_LAYER),
        };
        if idx == Some(MEDIA_LAYER) {
            let page = match view {
                View::Stats => Page::Stats,
                View::Tray => Page::Tray,
                _ => Page::Media,
            };
            self.show_page(self.pages.iter().position(|p| *p == page).unwrap_or(0))?;
        }
        self.show_cover(view, media_active)?;
        if self.shown != idx {
            if let Some(old) = self.shown {
                let v = self.transition_visual(old);
                self.fade(v, 0.0, 110, 0)?;
                self.scale_to(v, 0.96, 140)?;
            }
            if let Some(new) = idx {
                let v = self.transition_visual(new);
                v.SetScale(Vector3::new(0.94, 0.94, 1.0))?;
                self.fade(v, 1.0, 230, 70)?;
                self.pop(v)?;
            }
            self.shown = idx;
        }

        // Only on a real change: restarting a fade would replay it from its start value (a visible blink).
        let hidden = view == View::Hidden;
        if hidden != self.hidden {
            self.fade(&self.root, if hidden { 0.0 } else { 1.0 }, if hidden { 160 } else { 220 }, 0)?;
            self.hidden = hidden;
        }
        Ok(())
    }

    pub fn show_dock(&mut self, visible: bool) -> Result<()> {
        if self.dock_visible != visible {
            let slide = self.c.CreateScalarKeyFrameAnimation()?;
            slide.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
            slide.InsertKeyFrameWithEasingFunction(1.0, if visible { 1.0 } else { 0.0 }, &self.ease)?;
            slide.SetDuration(ms(230))?;
            self.props.StartAnimation(h!("Dock"), &slide)?;
            self.dock_visible = visible;
        }
        Ok(())
    }

    fn transition_visual(&self, layer: usize) -> &ContainerVisual {
        if layer == MEDIA_LAYER { &self.page_panel } else { &self.layers[layer].visual }
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    fn show_page(&mut self, page: usize) -> Result<()> {
        let target = page as f32;
        if self.shown != Some(MEDIA_LAYER) {
            self.props.StopAnimation(h!("Page"))?;
            self.props.InsertScalar(h!("Page"), target)?;
            self.page_slide_end = None;
        } else if self.page != page {
            let slide = self.c.CreateScalarKeyFrameAnimation()?;
            // A second dot click can reverse the slide from the current compositor position.
            slide.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
            slide.InsertKeyFrameWithEasingFunction(1.0, target, &self.ease)?;
            slide.SetDuration(ms(PAGE_SLIDE_MS))?;
            self.props.StartAnimation(h!("Page"), &slide)?;
            self.page_slide_end = Some(Instant::now() + Duration::from_millis(PAGE_SLIDE_MS as u64));
        }
        self.page = page;
        Ok(())
    }

    pub fn page_sliding(&self) -> bool {
        self.page_slide_end.is_some_and(|end| Instant::now() < end)
    }

    fn show_cover(&mut self, view: View, media_active: bool) -> Result<()> {
        let expanded = matches!(view, View::Expanded | View::Stats | View::Tray);
        let visible = media_active && (expanded || view == View::Compact);
        if visible {
            let target = if expanded { 1.0 } else { 0.0 };
            if !self.cover_visible {
                self.props.StopAnimation(h!("Cover"))?;
                self.props.InsertScalar(h!("Cover"), target)?;
            } else if expanded != self.cover_expanded {
                self.spring("Cover", target)?;
            }
            self.cover_expanded = expanded;
        }
        if visible != self.cover_visible {
            self.fade(&self.cover.visual, if visible { 1.0 } else { 0.0 }, if visible { 180 } else { 110 }, 0)?;
            self.cover_visible = visible;
        }
        Ok(())
    }

    pub fn set_playing(&mut self, active: bool, playing: bool, accent: [u8; 3]) -> Result<()> {
        for bar in &self.eq_bars {
            bar.SetIsVisible(active && self.eq_mode != EqMode::Off)?;
        }
        // Media refreshes arrive often (seek, progress, art); only animate when the colour really changes.
        if self.accent != Some(accent) {
            let from = self.accent.unwrap_or(accent);
            self.accent = Some(accent);
            let color = self.c.CreateColorKeyFrameAnimation()?;
            color.InsertKeyFrame(0.0, rgb(from))?;
            color.InsertKeyFrame(1.0, rgb(accent))?;
            color.SetDuration(ms(450))?;
            self.eq_brush.StartAnimation(h!("Color"), &color)?;
        }

        if playing == self.playing {
            return Ok(());
        }
        self.playing = playing;
        if self.eq_mode != EqMode::Classic {
            if !playing {
                self.set_levels([eq::FLOOR; eq::BARS])?;
            }
            return Ok(());
        }
        // Each bar loops at its own tempo so the pattern never visibly repeats.
        const TEMPO: [i64; EQ_BARS] = [820, 1090, 690, 950];
        for (i, bar) in self.eq_bars.iter().enumerate() {
            bar.StopAnimation(h!("Scale"))?;
            if playing {
                let a = self.c.CreateVector3KeyFrameAnimation()?;
                a.InsertKeyFrame(0.0, Vector3::new(1.0, 0.3, 1.0))?;
                a.InsertKeyFrameWithEasingFunction(0.5, Vector3::new(1.0, 1.0, 1.0), &self.ease)?;
                a.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 0.3, 1.0), &self.ease)?;
                a.SetDuration(ms(TEMPO[i % EQ_BARS]))?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                bar.StartAnimation(h!("Scale"), &a)?;
            } else {
                self.scale_to_bar(bar)?;
            }
        }
        Ok(())
    }

    pub fn live_eq(&self) -> bool {
        self.eq_mode == EqMode::Live
    }

    /// Live mode: glide each bar to its new height. A short critically-damped spring smooths the
    /// ~30 Hz meter readings up to the display's refresh rate inside DWM.
    pub fn set_levels(&self, levels: [f32; eq::BARS]) -> Result<()> {
        for ((name, spring, last), v) in self.eq_springs.iter().zip(levels) {
            if (last.get() - v).abs() < 0.008 {
                continue;
            }
            last.set(v);
            spring.SetFinalValue(&IReference::from(v))?;
            self.eq_levels.StartAnimation(name, spring)?;
        }
        Ok(())
    }

    pub fn draw_idle(&self, gfx: &Gfx, clock: &Clock) -> Result<()> {
        gfx.draw(&self.layers[0].surface, self.scale, |p| {
            let f = p.fonts();
            p.text(&clock.time, &f.time, (16.0, 0.0, 120.0, IDLE.h), WHITE)?;
            p.text(&clock.date, &f.date, (70.0, 0.0, IDLE.w - 16.0, IDLE.h), MUTED)
        })
    }

    pub fn draw_compact(&self, gfx: &Gfx, m: &Snapshot) -> Result<()> {
        gfx.draw(&self.layers[1].surface, self.scale, |p| {
            let title = if m.title.is_empty() { "Playing" } else { &m.title };
            p.text(title, &p.fonts().title_small, (36.0, 0.0, COMPACT.w - 46.0, COMPACT.h), WHITE)
        })
    }

    pub fn draw_cover(&mut self, gfx: &Gfx, m: &Snapshot) -> Result<()> {
        let unchanged = match (&self.cover_art, &m.art) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !m.active || unchanged {
            return Ok(());
        }
        gfx.draw(&self.cover.surface, self.scale, |p| p.art(m.art.as_deref(), 0.0, 0.0, COVER_SIZE, 0.0))?;
        self.cover_art = m.art.clone();
        Ok(())
    }

    pub fn draw_expanded(&self, gfx: &Gfx, m: &Snapshot, clock: &Clock) -> Result<()> {
        gfx.draw(&self.layers[MEDIA_LAYER].surface, self.scale, |p| {
            let f = p.fonts();
            if !m.active {
                p.text(&clock.time, &f.big_time, (0.0, 18.0, EXPANDED.w, 70.0), WHITE)?;
                p.text(&clock.date, &f.center_sub, (0.0, 70.0, EXPANDED.w, 92.0), MUTED)?;
                return p.text("Nothing playing", &f.center_sub, (0.0, 104.0, EXPANDED.w, 128.0), DIM);
            }
            p.text(&m.title, &f.title, (100.0, 22.0, EXPANDED.w - 64.0, 46.0), WHITE)?;
            p.text(&m.artist, &f.sub, (100.0, 46.0, EXPANDED.w - 64.0, 66.0), MUTED)?;

            let mid = EXPANDED.w / 2.0;
            p.icon(&gfx.icons.prev, mid - CTRL_DX - 1.5, CTRL_Y, 1.0, WHITE)?;
            p.bar(mid - CTRL_DX - 8.0, CTRL_Y, 1.0, WHITE)?;
            if m.playing {
                p.round_rect(mid - 8.5, CTRL_Y - 10.0, 6.0, 20.0, 2.0, WHITE)?;
                p.round_rect(mid + 2.5, CTRL_Y - 10.0, 6.0, 20.0, 2.0, WHITE)?;
            } else {
                p.icon(&gfx.icons.play, mid, CTRL_Y, 1.3, WHITE)?;
            }
            p.icon(&gfx.icons.next, mid + CTRL_DX + 1.5, CTRL_Y, 1.0, WHITE)?;
            p.bar(mid + CTRL_DX + 8.0, CTRL_Y, 1.0, WHITE)
        })
    }

    pub fn tray_apps(&self) -> usize {
        self.tray_apps
    }

    /// The tray page: status pills on top (network, volume with a live bar, battery, notifications), then one
    /// icon tile per tray icon. The hovered pill or tile lights up.
    pub fn draw_tray(&mut self, gfx: &Gfx, t: &TrayView, hover: Option<TrayHit>) -> Result<()> {
        self.tray_apps = tray_apps_shown(t.apps.len());
        gfx.draw(&self.tray.surface, self.scale, |p| {
            let f = p.fonts();
            for (pill, x0, x1) in tray_pills(t.battery.is_some()) {
                let lit = hover == Some(TrayHit::Pill(pill));
                p.round_rect(x0, PILL_Y, x1 - x0, PILL_H, 14.0, if lit { TILE_HOVER } else { TILE_BG })?;
                let (gx, cy) = (x0 + 17.0, PILL_Y + PILL_H / 2.0);
                let two_lines = |title: &str, sub: &str| -> Result<()> {
                    p.text(title, &f.title_small, (x0 + 32.0, PILL_Y + 3.0, x1 - 8.0, cy + 1.0), WHITE)?;
                    p.text(sub, &f.small, (x0 + 32.0, cy - 1.0, x1 - 8.0, PILL_Y + PILL_H - 4.0), MUTED)
                };
                match pill {
                    Pill::Network => {
                        draw_net(p, &t.net, gx, cy)?;
                        let (title, sub) = t.net.lines();
                        two_lines(&title, sub)?;
                    }
                    Pill::Volume => {
                        let (level, muted) = t.volume.unwrap_or((0.0, true));
                        draw_speaker(p, gfx, gx, cy, level, muted)?;
                        let (b0, b1) = volume_bar(x0, x1);
                        p.round_rect(b0, cy - 2.0, b1 - b0, 4.0, 2.0, TRACK)?;
                        p.round_rect(b0, cy - 2.0, (b1 - b0) * level.clamp(0.0, 1.0), 4.0, 2.0, if muted { MUTED } else { WHITE })?;
                        let pct = if t.volume.is_none() { "\u{2014}".to_string() } else { format!("{}", (level * 100.0).round() as i32) };
                        p.text(&pct, &f.pct, (b1 + 4.0, PILL_Y, x1 - 10.0, PILL_Y + PILL_H), if muted { DIM } else { WHITE })?;
                    }
                    Pill::Battery => {
                        if let Some(pw) = t.battery {
                            draw_battery(p, gfx, gx, cy, pw.percent, pw.charging)?;
                            two_lines(&format!("{}%", pw.percent), pw.subtitle())?;
                        }
                    }
                    Pill::Notifications => draw_bell(p, (x0 + x1) / 2.0, cy)?,
                }
            }
            for (i, app) in t.apps.iter().take(self.tray_apps).enumerate() {
                let (x, y) = tray_tile(i);
                let lit = hover == Some(TrayHit::Tile(i));
                p.round_rect(x, y, APP_W, APP_H, 12.0, if lit { TILE_HOVER } else { TILE_BG })?;
                let (ix, iy) = (x + (APP_W - APP_ICON) / 2.0, y + (APP_H - APP_ICON) / 2.0);
                if app.icon.dark {
                    // Icons drawn for a light taskbar vanish on black: give them a light plate.
                    p.round_rect(ix - 4.0, iy - 4.0, APP_ICON + 8.0, APP_ICON + 8.0, 7.0, PLATE)?;
                }
                p.image(&app.icon.data, app.icon.w, app.icon.h, ix, iy, APP_ICON)?;
            }
            if t.apps.is_empty() {
                let y = APP_Y0 + 20.0;
                p.text("No tray icons yet", &f.center_sub, (0.0, y, EXPANDED.w, y + 30.0), DIM)?;
            }
            Ok(())
        })
    }

    /// The idle pill with readings: clock, then CPU, RAM and GPU load. `None` shows a dash.
    pub fn draw_pill(&self, gfx: &Gfx, clock: &Clock, loads: [Option<f32>; 3]) -> Result<()> {
        gfx.draw(&self.layers[6].surface, self.scale, |p| {
            let f = p.fonts();
            let h = IDLE_STATS.h;
            p.text(&clock.time, &f.time, (16.0, 0.0, 80.0, h), WHITE)?;
            for (i, (label, load)) in ["CPU", "RAM", "GPU"].iter().zip(loads).enumerate() {
                let x = 82.0 + i as f32 * 68.0;
                p.text(label, &f.small, (x, 0.0, x + 26.0, h), MUTED)?;
                let value = load.map_or("\u{2014}".to_string(), |v| format!("{:.0}%", v * 100.0));
                p.text(&value, &f.title_small, (x + 26.0, 0.0, x + 64.0, h), load.map_or(DIM, level_color))?;
            }
            Ok(())
        })
    }

    /// The monitor page: one tile each for CPU, RAM and GPU, with a 60-second sparkline.
    pub fn draw_stats(&self, gfx: &Gfx, s: &Stats) -> Result<()> {
        let gb = |v: f32| format!("{v:.1}");
        let cpu_foot = s.cpu_ghz.map_or(String::new(), |g| format!("{g:.2} GHz"));
        let ram_foot = format!("{} / {} GB", gb(s.ram_used_gb), gb(s.ram_total_gb));
        let gpu_foot = s.vram.map_or(String::new(), |(u, t)| format!("{} / {} GB", gb(u), gb(t)));
        let temp = |t: Option<f32>| t.map_or(String::new(), |c| format!("{c:.0}\u{00B0}C"));
        let tiles = [
            ("CPU", s.cpu, &s.hist_cpu, temp(s.cpu_temp), cpu_foot),
            ("RAM", Some(s.ram), &s.hist_ram, String::new(), ram_foot),
            ("GPU", s.gpu, &s.hist_gpu, temp(s.gpu_temp), gpu_foot),
        ];
        gfx.draw(&self.layers[STATS_LAYER].surface, self.scale, |p| {
            let f = p.fonts();
            for (i, (label, load, hist, corner, foot)) in tiles.iter().enumerate() {
                let x = TILE_X0 + i as f32 * (TILE_W + TILE_GAP);
                let (y, w) = (TILE_Y0, TILE_W);
                let color = load.map_or(DIM, level_color);
                p.round_rect(x, y, w, TILE_H, 16.0, TILE_BG)?;
                p.dot(x + 14.0, y + 16.0, 3.0, color)?;
                p.text(label, &f.title_small, (x + 22.0, y + 6.0, x + w - 40.0, y + 26.0), WHITE)?;
                p.text(corner, &f.small_r, (x + w - 50.0, y + 6.0, x + w - 11.0, y + 26.0), MUTED)?;
                let pct = load.map_or("\u{2014}".to_string(), |v| format!("{:.0}%", v * 100.0));
                p.text(&pct, &f.stat, (x + 11.0, y + 26.0, x + w - 8.0, y + 58.0), color)?;
                p.spark(hist, crate::monitor::HISTORY, (x + 11.0, y + 64.0, x + w - 11.0, y + 96.0), color)?;
                p.text(foot, &f.small, (x + 12.0, y + 100.0, x + w - 8.0, y + 118.0), MUTED)?;
            }
            Ok(())
        })
    }

    /// Updates the slider: the fill glides on a spring; icon and number are redrawn (a tiny surface).
    pub fn set_osd(&mut self, gfx: &Gfx, kind: OsdKind, value: f32, muted: bool) -> Result<()> {
        let a = self.c.CreateSpringScalarAnimation()?;
        a.SetDampingRatio(SLIDER_DAMPING)?;
        a.SetPeriod(ms(SLIDER_PERIOD_MS))?;
        a.SetFinalValue(&IReference::from(value.clamp(0.0, 1.0)))?;
        self.osd_props.StartAnimation(h!("V"), &a)?;

        if self.osd_muted != Some(muted) {
            let pick = |m: bool| if m { Color { A: 255, R: 110, G: 110, B: 118 } } else { Color { A: 255, R: 255, G: 255, B: 255 } };
            let color = self.c.CreateColorKeyFrameAnimation()?;
            color.InsertKeyFrame(0.0, pick(self.osd_muted.unwrap_or(muted)))?;
            color.InsertKeyFrame(1.0, pick(muted))?;
            color.SetDuration(ms(160))?;
            self.osd_fill.StartAnimation(h!("Color"), &color)?;
            self.osd_muted = Some(muted);
        }

        gfx.draw(&self.layers[3].surface, self.scale, |p| {
            let ink = if muted { MUTED } else { WHITE };
            let (cx, cy) = (OSD_ICON_X, OSD.h / 2.0);
            match kind {
                OsdKind::Volume => {
                    p.icon(&gfx.icons.speaker, cx, cy, 1.0, ink)?;
                    if muted || value <= 0.0 {
                        p.line(cx + 3.5, cy - 3.0, cx + 8.5, cy + 2.0, 2.0, ink)?;
                        p.line(cx + 8.5, cy - 3.0, cx + 3.5, cy + 2.0, 2.0, ink)?;
                    } else {
                        p.stroke(&gfx.icons.wave_small, cx, cy, 2.0, ink)?;
                        if value >= 0.5 {
                            p.stroke(&gfx.icons.wave_big, cx, cy, 2.0, ink)?;
                        }
                    }
                }
                OsdKind::Brightness => {
                    p.dot(cx, cy, 3.8, ink)?;
                    for i in 0..8 {
                        let a = i as f32 * std::f32::consts::FRAC_PI_4;
                        let (x, y) = (a.cos(), a.sin());
                        p.line(cx + x * 6.6, cy + y * 6.6, cx + x * 8.6, cy + y * 8.6, 1.8, ink)?;
                    }
                }
            }
            let pct = format!("{}", (value * 100.0).round() as i32);
            p.text(&pct, &p.fonts().pct, (OSD_BAR_X1 + 8.0, 0.0, OSD.w - 18.0, OSD.h), if muted { DIM } else { WHITE })
        })
    }

    pub fn dictation(&self) -> &DictationVisual {
        &self.dictation
    }

    /// The dictation view's text: how long the mic has been open, or what Saylo is doing now.
    pub fn draw_dictation(&self, gfx: &Gfx, phase: Phase, label: Option<&str>, elapsed: Duration) -> Result<()> {
        let shape = DICTATION;
        gfx.draw(&self.layers[DICTATION_LAYER].surface, self.scale, |p| {
            let f = p.fonts();
            let left = dictation::DOT_X + 12.0;
            if let Some(label) = label {
                return p.text(label, &f.title_small, (left, 0.0, shape.w - 18.0, shape.h), WHITE);
            }
            let right = (shape.w - 84.0, 0.0, shape.w - 18.0, shape.h);
            match phase {
                Phase::Listening => {
                    let secs = elapsed.as_secs();
                    p.text(&format!("{}:{:02}", secs / 60, secs % 60), &f.date, right, MUTED)
                }
                Phase::Transcribing => p.text("Writing", &f.date, right, MUTED),
                Phase::Processing => p.text("Polishing", &f.date, right, MUTED),
            }
        })
    }

    pub fn draw_toast(&self, gfx: &Gfx, act: &Activity) -> Result<()> {
        self.draw_activity(gfx, act, &self.layers[4].surface, TOAST, false)?;
        if let Some(surface) = &self.dock_surface {
            self.draw_activity(gfx, act, surface, DOCK, true)?;
        }
        Ok(())
    }

    fn draw_activity(&self, gfx: &Gfx, act: &Activity, surface: &CompositionDrawingSurface, shape: Shape, docked: bool) -> Result<()> {
        const GREEN: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.20, g: 0.78, b: 0.35, a: 1.0 };
        const RED: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 0.27, b: 0.23, a: 1.0 };
        const BLUE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.30, g: 0.62, b: 1.0, a: 1.0 };
        gfx.draw(surface, self.scale, |p| {
            if docked {
                p.round_rect(0.0, 0.0, shape.w, shape.h, shape.r, TILE_BG)?;
            }
            let f = p.fonts();
            let (cx, cy) = (OSD_ICON_X, shape.h / 2.0);
            let text_box = (50.0, 0.0, shape.w - 64.0, shape.h);
            let right_box = (shape.w - 60.0, 0.0, shape.w - 16.0, shape.h);
            let battery = |pct: u32, fill: D2D1_COLOR_F, bolt: bool| -> windows_core::Result<()> {
                p.round_rect_outline(cx - 11.0, cy - 6.0, 21.0, 12.0, 3.5, 1.3, MUTED)?;
                p.round_rect(cx + 11.2, cy - 2.2, 1.8, 4.4, 0.9, MUTED)?;
                let w = 17.0 * (pct.max(4) as f32 / 100.0);
                p.round_rect(cx - 9.0, cy - 4.0, w, 8.0, 2.0, fill)?;
                if bolt {
                    p.icon(&gfx.icons.bolt, cx - 0.5, cy, 0.5, WHITE)?;
                }
                Ok(())
            };
            match act {
                Activity::Charging(pct) => {
                    battery(*pct, GREEN, true)?;
                    p.text("Charging", &f.title_small, text_box, WHITE)?;
                    p.text(&format!("{pct}%"), &f.pct, right_box, GREEN)
                }
                Activity::OnBattery(pct) => {
                    battery(*pct, WHITE, false)?;
                    p.text("On battery", &f.title_small, text_box, WHITE)?;
                    p.text(&format!("{pct}%"), &f.pct, right_box, WHITE)
                }
                Activity::LowBattery(pct) => {
                    battery(*pct, RED, false)?;
                    p.text("Low battery", &f.title_small, text_box, WHITE)?;
                    p.text(&format!("{pct}%"), &f.pct, right_box, RED)
                }
                Activity::AudioDevice(name) => {
                    p.stroke(&gfx.icons.headband, cx, cy, 2.0, WHITE)?;
                    p.round_rect(cx - 8.0, cy + 1.0, 4.5, 7.5, 1.8, WHITE)?;
                    p.round_rect(cx + 3.5, cy + 1.0, 4.5, 7.5, 1.8, WHITE)?;
                    p.text(name, &f.title_small, text_box, WHITE)?;
                    p.text("Output", &f.date, right_box, MUTED)
                }
                Activity::Download(done) => {
                    // Arrow into a tray.
                    p.line(cx, cy - 7.5, cx, cy + 2.5, 2.2, BLUE)?;
                    p.line(cx - 4.5, cy - 2.0, cx, cy + 2.5, 2.2, BLUE)?;
                    p.line(cx + 4.5, cy - 2.0, cx, cy + 2.5, 2.2, BLUE)?;
                    p.line(cx - 7.0, cy + 7.0, cx + 7.0, cy + 7.0, 2.2, BLUE)?;
                    let name = done.path.file_name().map_or_else(|| done.path.to_string_lossy(), |n| n.to_string_lossy());
                    // Sizes like "1.5 GB" need a wider column than a percentage.
                    p.text(&name, &f.title_small, (50.0, 0.0, shape.w - 86.0, shape.h), WHITE)?;
                    p.text(&human_size(done.bytes), &f.date, (shape.w - 80.0, 0.0, shape.w - 16.0, shape.h), MUTED)
                }
            }
        })
    }

    fn spring(&self, name: &str, value: f32) -> Result<()> {
        self.spring_with(name, value, self.damping, self.period_ms)
    }

    fn spring_with(&self, name: &str, value: f32, damping: f32, period_ms: i64) -> Result<()> {
        let a = self.c.CreateSpringScalarAnimation()?;
        a.SetDampingRatio(damping)?;
        a.SetPeriod(ms(period_ms))?;
        a.SetFinalValue(&IReference::from(value))?;
        self.props.StartAnimation(&HSTRING::from(name), &a)
    }

    fn pop(&self, v: &ContainerVisual) -> Result<()> {
        let a = self.c.CreateSpringVector3Animation()?;
        a.SetDampingRatio(POP_DAMPING)?;
        a.SetPeriod(ms(POP_PERIOD_MS))?;
        a.SetFinalValue(&IReference::from(Vector3::new(1.0, 1.0, 1.0)))?;
        v.StartAnimation(h!("Scale"), &a)
    }

    fn fade(&self, v: &ContainerVisual, to: f32, dur: i64, delay: i64) -> Result<()> {
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
        a.SetDuration(ms(dur))?;
        if delay > 0 {
            a.SetDelayTime(ms(delay))?;
        }
        v.StartAnimation(h!("Opacity"), &a)
    }

    fn scale_to(&self, v: &ContainerVisual, k: f32, dur: i64) -> Result<()> {
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(k, k, 1.0), &self.ease)?;
        a.SetDuration(ms(dur))?;
        v.StartAnimation(h!("Scale"), &a)
    }

    fn scale_to_bar(&self, bar: &ShapeVisual) -> Result<()> {
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 0.3, 1.0), &self.ease)?;
        a.SetDuration(ms(260))?;
        bar.StartAnimation(h!("Scale"), &a)
    }
}

fn activity_dock(c: &Compositor, gfx: &Gfx, root: &ContainerVisual, props: &CompositionPropertySet, m: &Metrics) -> Result<CompositionDrawingSurface> {
    let w = (DOCK.w * m.scale).ceil();
    let h = (DOCK.h * m.scale).ceil();
    let surface = gfx.surface(w as i32, h as i32)?;
    let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
    let clip = c.CreateContainerVisual()?;
    clip.SetSize(Vector2::new(w, h))?;
    clip.SetClip(&c.CreateInsetClip()?)?;
    let gap = DOCK_GAP * m.scale;
    clip.StartAnimation(h!("Offset"), &expr(c, &format!("Vector3(cx + p.W * 0.5 + {gap}, 0, 0)"), props, m.cx)?)?;

    let card = c.CreateSpriteVisual()?;
    card.SetSize(Vector2::new(w, h))?;
    card.SetBrush(&brush)?;
    card.StartAnimation(h!("Offset"), &expr(c, &format!("Vector3((p.Dock - 1) * {w}, 0, 0)"), props, m.cx)?)?;
    clip.Children()?.InsertAtTop(&card)?;
    root.Children()?.InsertAtTop(&clip)?;
    Ok(surface)
}

const TILE_HOVER: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.19, g: 0.19, b: 0.21, a: 1.0 };
const TRACK: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.2 };
const PLATE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.86, g: 0.86, b: 0.88, a: 1.0 };

/// Wi-Fi waves (lit by signal), a screen for a wired link, or struck-out waves when offline.
fn draw_net(p: &crate::gfx::Pen, net: &Net, cx: f32, cy: f32) -> Result<()> {
    let (lit, ink) = match net {
        Net::Wifi { bars, internet, .. } => (match bars { 0 => 0, 1 | 2 => 1, 3 | 4 => 2, _ => 3 }, if *internet { WHITE } else { MUTED }),
        Net::Wired { internet, .. } => {
            let ink = if *internet { WHITE } else { MUTED };
            p.round_rect_outline(cx - 7.5, cy - 6.5, 15.0, 10.0, 2.0, 1.5, ink)?;
            p.line(cx, cy + 3.5, cx, cy + 6.5, 1.5, ink)?;
            return p.line(cx - 4.0, cy + 7.0, cx + 4.0, cy + 7.0, 1.5, ink);
        }
        Net::Offline => (0, MUTED),
    };
    let base = cy + 6.0;
    p.dot(cx, base - 1.0, 1.6, if lit > 0 { ink } else { DIM })?;
    for (k, r) in [5.5f32, 9.0, 12.5].into_iter().enumerate() {
        p.arc_up(cx, base, r, 42.0, 1.7, if k < lit { ink } else { DIM })?;
    }
    if matches!(net, Net::Offline) {
        p.line(cx - 6.0, cy - 6.0, cx + 6.0, cy + 6.0, 1.7, WHITE)?;
    }
    Ok(())
}

fn draw_speaker(p: &crate::gfx::Pen, gfx: &Gfx, cx: f32, cy: f32, level: f32, muted: bool) -> Result<()> {
    let ink = if muted { MUTED } else { WHITE };
    let sx = cx - 3.0;
    p.icon(&gfx.icons.speaker, sx, cy, 0.75, ink)?;
    if muted || level <= 0.0 {
        p.line(sx + 3.0, cy - 3.0, sx + 8.0, cy + 2.0, 1.8, ink)?;
        return p.line(sx + 8.0, cy - 3.0, sx + 3.0, cy + 2.0, 1.8, ink);
    }
    p.stroke(&gfx.icons.wave_small, sx - 1.0, cy, 1.7, ink)?;
    if level >= 0.5 {
        p.stroke(&gfx.icons.wave_big, sx - 1.0, cy, 1.7, ink)?;
    }
    Ok(())
}

fn draw_battery(p: &crate::gfx::Pen, gfx: &Gfx, cx: f32, cy: f32, percent: u32, charging: bool) -> Result<()> {
    let fill = if charging {
        D2D1_COLOR_F { r: 0.20, g: 0.78, b: 0.35, a: 1.0 }
    } else if percent <= 20 {
        D2D1_COLOR_F { r: 1.0, g: 0.27, b: 0.23, a: 1.0 }
    } else {
        WHITE
    };
    p.round_rect_outline(cx - 9.0, cy - 5.0, 16.0, 10.0, 3.0, 1.3, MUTED)?;
    p.round_rect(cx + 7.8, cy - 2.0, 1.7, 4.0, 0.8, MUTED)?;
    p.round_rect(cx - 7.2, cy - 3.2, 12.4 * (percent.max(6) as f32 / 100.0), 6.4, 1.6, fill)?;
    if charging {
        p.icon(&gfx.icons.bolt, cx - 1.0, cy, 0.42, WHITE)?;
    }
    Ok(())
}

/// A bell: dome, flared rim, clapper.
fn draw_bell(p: &crate::gfx::Pen, cx: f32, cy: f32) -> Result<()> {
    p.round_rect(cx - 5.0, cy - 7.0, 10.0, 11.0, 5.0, WHITE)?;
    p.round_rect(cx - 5.0, cy - 2.0, 10.0, 6.0, 0.0, WHITE)?;
    p.line(cx - 7.0, cy + 4.0, cx + 7.0, cy + 4.0, 1.8, WHITE)?;
    p.dot(cx, cy + 6.6, 1.7, WHITE)
}

const TILE_BG: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.11, g: 0.11, b: 0.12, a: 1.0 };

/// Green while there's headroom, amber when busy, red when maxed out.
fn level_color(v: f32) -> D2D1_COLOR_F {
    if v < 0.6 {
        D2D1_COLOR_F { r: 0.20, g: 0.82, b: 0.40, a: 1.0 }
    } else if v < 0.85 {
        D2D1_COLOR_F { r: 1.0, g: 0.66, b: 0.10, a: 1.0 }
    } else {
        D2D1_COLOR_F { r: 1.0, g: 0.32, b: 0.28, a: 1.0 }
    }
}

/// One dot per page, centred, with a chevron either side to step through them; the white dot slides
/// with the page, and each chevron hides on the page it can't go past. They ride the body's bottom edge,
/// so a taller page (the tray) carries them down.
fn page_dots(c: &Compositor, props: &CompositionPropertySet, m: &Metrics, pages: usize) -> Result<ContainerVisual> {
    let s = m.scale;
    let size = Vector2::new(m.win_w as f32, m.win_h as f32);
    let bar = c.CreateContainerVisual()?;
    bar.SetSize(size)?;
    bar.StartAnimation(h!("Offset"), &expr(c, &format!("Vector3(0, p.H - {}, 0)", EXPANDED.h * s), props, m.cx)?)?;

    let visual = c.CreateShapeVisual()?;
    visual.SetSize(size)?;
    let dx = PAGE_DOT_DX * s;
    let y = PAGE_DOT_Y * s;
    let r = 2.4 * s;
    let half = (pages as f32 - 1.0) / 2.0;
    for i in 0..pages {
        let geo = c.CreateEllipseGeometry()?;
        geo.SetRadius(Vector2::new(r, r))?;
        geo.SetCenter(Vector2::new(m.cx + (i as f32 - half) * 2.0 * dx, y))?;
        let dot = c.CreateSpriteShapeWithGeometry(&geo)?;
        dot.SetFillBrush(&c.CreateColorBrushWithColor(rgb([107, 107, 117]))?)?;
        visual.Shapes()?.Append(&dot)?;
    }
    let geo = c.CreateEllipseGeometry()?;
    geo.SetRadius(Vector2::new(r, r))?;
    geo.StartAnimation(h!("Center"), &expr(c, &format!("Vector2(cx + (p.Page - {half}) * {}, {y})", 2.0 * dx), props, m.cx)?)?;
    let active = c.CreateSpriteShapeWithGeometry(&geo)?;
    active.SetFillBrush(&c.CreateColorBrushWithColor(rgb([255, 255, 255]))?)?;
    visual.Shapes()?.Append(&active)?;
    bar.Children()?.InsertAtTop(&visual)?;

    let ink = c.CreateColorBrushWithColor(rgb([170, 170, 180]))?;
    let arm = page_arrow_dx(pages) * s;
    for (dir, shown) in [(-1.0f32, "Clamp(p.Page, 0, 1)".to_string()), (1.0, format!("Clamp({} - p.Page, 0, 1)", pages - 1))] {
        let chevron = c.CreateShapeVisual()?;
        chevron.SetSize(size)?;
        let (tx, ty) = (m.cx + dir * arm, y);
        // Tip pointing the way it goes; two strokes meeting at the tip.
        let (w, hgt) = (2.5 * s, 4.5 * s);
        for end in [-hgt, hgt] {
            let line = c.CreateLineGeometry()?;
            line.SetStart(Vector2::new(tx + dir * w, ty))?;
            line.SetEnd(Vector2::new(tx - dir * w, ty + end))?;
            let stroke = c.CreateSpriteShapeWithGeometry(&line)?;
            stroke.SetStrokeBrush(&ink)?;
            stroke.SetStrokeThickness(1.8 * s)?;
            stroke.SetStrokeStartCap(CompositionStrokeCap::Round)?;
            stroke.SetStrokeEndCap(CompositionStrokeCap::Round)?;
            chevron.Shapes()?.Append(&stroke)?;
        }
        chevron.StartAnimation(h!("Opacity"), &expr(c, &shown, props, m.cx)?)?;
        bar.Children()?.InsertAtTop(&chevron)?;
    }
    Ok(bar)
}

fn album_cover(c: &Compositor, gfx: &Gfx, props: &CompositionPropertySet, m: &Metrics) -> Result<Layer> {
    let s = m.scale;
    let resolution = (COVER_SIZE * s).round() as i32;
    let surface = gfx.surface(resolution, resolution)?;
    gfx.draw(&surface, s, |p| p.art(None, 0.0, 0.0, COVER_SIZE, 0.0))?;
    let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::Fill)?;
    let sprite = c.CreateSpriteVisual()?;
    sprite.SetBrush(&brush)?;

    // Clamp the shape spring's overshoot so the artwork lands on the same corners each time.
    let progress = "Clamp(p.Cover, 0, 1)";
    let size = format!("(20 + {} * {progress}) * {s}", COVER_SIZE - 20.0);
    let size = expr(c, &format!("Vector2({size}, {size})"), props, m.cx)?;
    sprite.StartAnimation(h!("Size"), &size)?;
    let clip = c.CreateRoundedRectangleGeometry()?;
    clip.StartAnimation(h!("Size"), &size)?;
    let radius = format!("(6 + 9 * {progress}) * {s}");
    clip.StartAnimation(h!("CornerRadius"), &expr(c, &format!("Vector2({radius}, {radius})"), props, m.cx)?)?;
    sprite.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;

    let page_w = (EXPANDED.w * s).ceil();
    let compact_x = (m.cx - (COMPACT.w * s).ceil() / 2.0).round() + 8.0 * s;
    let expanded_x = (m.cx - page_w / 2.0).round() + 22.0 * s;
    let x = format!("{compact_x} + ({}) * {progress} - p.Page * {page_w} * {progress}", expanded_x - compact_x);
    let y = format!("(7 + 13 * {progress}) * {s}");
    let visual = c.CreateContainerVisual()?;
    visual.SetOpacity(0.0)?;
    visual.StartAnimation(h!("Offset"), &expr(c, &format!("Vector3({x}, {y}, 0)"), props, m.cx)?)?;
    visual.Children()?.InsertAtTop(&sprite)?;
    Ok(Layer { visual, surface })
}

fn ms(v: i64) -> TimeSpan {
    TimeSpan::from_ticks(v * 10_000)
}

fn rgb(c: [u8; 3]) -> Color {
    Color { A: 255, R: c[0], G: c[1], B: c[2] }
}

fn expr(c: &Compositor, text: &str, props: &CompositionPropertySet, cx: f32) -> Result<ExpressionAnimation> {
    let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(text))?;
    e.SetReferenceParameter(h!("p"), props)?;
    e.SetScalarParameter(h!("cx"), cx)?;
    Ok(e)
}

fn bind_body(c: &Compositor, geo: &CompositionRoundedRectangleGeometry, props: &CompositionPropertySet, cx: f32) -> Result<()> {
    geo.StartAnimation(h!("Size"), &expr(c, "Vector2(p.W, p.H + p.R)", props, cx)?)?;
    geo.StartAnimation(h!("Offset"), &expr(c, "Vector2(cx - p.W * 0.5, -p.R)", props, cx)?)?;
    geo.StartAnimation(h!("CornerRadius"), &expr(c, "Vector2(p.R, p.R)", props, cx)?)
}

/// A concave fillet joining the body to the screen edge. It is a thick ring clipped to a square,
/// so the inner edge of the ring is the anti-aliased curve. It overlaps the body by 1px so no seam shows.
fn ear(c: &Compositor, black: &CompositionColorBrush, props: &CompositionPropertySet, cx: f32, s: f32, left: bool) -> Result<ShapeVisual> {
    let er = EAR * s;
    let v = c.CreateShapeVisual()?;
    v.SetSize(Vector2::new(er + 1.0, er))?;
    v.SetClip(&c.CreateInsetClip()?)?;

    let geo = c.CreateEllipseGeometry()?;
    let thick = er;
    geo.SetRadius(Vector2::new(er + thick / 2.0, er + thick / 2.0))?;
    geo.SetCenter(Vector2::new(if left { 0.0 } else { er + 1.0 }, er))?;
    let ring = c.CreateSpriteShapeWithGeometry(&geo)?;
    ring.SetStrokeBrush(black)?;
    ring.SetStrokeThickness(thick)?;
    v.Shapes()?.Append(&ring)?;

    let text = if left {
        format!("Vector3(cx - p.W * 0.5 - {er}, 0, 0)")
    } else {
        "Vector3(cx + p.W * 0.5 - 1, 0, 0)".to_string()
    };
    v.StartAnimation(h!("Offset"), &expr(c, &text, props, cx)?)?;
    // Shrink with the body around the corner it joins, so the lip gets tiny ears instead of tall ones.
    v.SetCenterPoint(Vector3::new(if left { er + 1.0 } else { 0.0 }, 0.0, 0.0))?;
    let k = format!("Clamp(p.H / {}, 0, 1)", FLAT_H * s);
    v.StartAnimation(h!("Scale"), &expr(c, &format!("Vector3({k}, {k}, 1)"), props, cx)?)?;
    Ok(v)
}

fn layer(c: &Compositor, gfx: &Gfx, parent: &ContainerVisual, shape: Shape, m: &Metrics) -> Result<Layer> {
    let w = (shape.w * m.scale).ceil();
    let h = (shape.h * m.scale).ceil();
    let surface = gfx.surface(w as i32, h as i32)?;
    let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;

    let sprite = c.CreateSpriteVisual()?;
    sprite.SetSize(Vector2::new(w, h))?;
    sprite.SetBrush(&brush)?;

    let visual = c.CreateContainerVisual()?;
    visual.SetSize(Vector2::new(w, h))?;
    // Whole-pixel offset keeps text crisp once the transition settles.
    visual.SetOffset(Vector3::new((m.cx - w / 2.0).round(), 0.0, 0.0))?;
    visual.SetCenterPoint(Vector3::new(w / 2.0, 0.0, 0.0))?;
    visual.SetOpacity(0.0)?;
    visual.Children()?.InsertAtTop(&sprite)?;
    parent.Children()?.InsertAtTop(&visual)?;
    Ok(Layer { visual, surface })
}

fn eq(c: &Compositor, brush: &CompositionColorBrush, parent: &ContainerVisual, x: f32, cy: f32, s: f32) -> Result<Vec<ShapeVisual>> {
    let (w, h) = (EQ_W * s, EQ_H * s);
    let mut bars = Vec::new();
    for i in 0..EQ_BARS {
        let geo = c.CreateRoundedRectangleGeometry()?;
        geo.SetSize(Vector2::new(w, h))?;
        geo.SetCornerRadius(Vector2::new(w / 2.0, w / 2.0))?;
        let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
        shape.SetFillBrush(brush)?;
        let v = c.CreateShapeVisual()?;
        v.SetSize(Vector2::new(w, h))?;
        v.Shapes()?.Append(&shape)?;
        v.SetOffset(Vector3::new(((x + i as f32 * EQ_GAP) * s).round(), (cy * s - h / 2.0).round(), 0.0))?;
        v.SetCenterPoint(Vector3::new(w / 2.0, h / 2.0, 0.0))?;
        v.SetScale(Vector3::new(1.0, 0.3, 1.0))?;
        parent.Children()?.InsertAtTop(&v)?;
        bars.push(v);
    }
    Ok(bars)
}

/// Track plus fill. The fill width is an expression on V, so a spring on V animates it inside DWM.
fn slider(c: &Compositor, parent: &ContainerVisual, props: &CompositionPropertySet, fill_brush: &CompositionColorBrush, m: &Metrics) -> Result<()> {
    let s = m.scale;
    let (x, w) = (OSD_BAR_X0 * s, (OSD_BAR_X1 - OSD_BAR_X0) * s);
    let h = OSD_BAR_H * s;
    let y = ((OSD.h / 2.0) * s - h / 2.0).round();
    let radius = Vector2::new(h / 2.0, h / 2.0);

    let track_geo = c.CreateRoundedRectangleGeometry()?;
    track_geo.SetOffset(Vector2::new(x, y))?;
    track_geo.SetSize(Vector2::new(w, h))?;
    track_geo.SetCornerRadius(radius)?;
    let track = c.CreateSpriteShapeWithGeometry(&track_geo)?;
    track.SetFillBrush(&c.CreateColorBrushWithColor(Color { A: 56, R: 255, G: 255, B: 255 })?)?;

    let fill_geo = c.CreateRoundedRectangleGeometry()?;
    fill_geo.SetOffset(Vector2::new(x, y))?;
    fill_geo.SetCornerRadius(radius)?;
    let e = c.CreateExpressionAnimationWithExpression(h!("Vector2(bw * p.V, bh)"))?;
    e.SetReferenceParameter(h!("p"), props)?;
    e.SetScalarParameter(h!("bw"), w)?;
    e.SetScalarParameter(h!("bh"), h)?;
    fill_geo.StartAnimation(h!("Size"), &e)?;
    let fill = c.CreateSpriteShapeWithGeometry(&fill_geo)?;
    fill.SetFillBrush(fill_brush)?;

    let v = c.CreateShapeVisual()?;
    let size = parent.Size()?;
    v.SetSize(size)?;
    v.Shapes()?.Append(&track)?;
    v.Shapes()?.Append(&fill)?;
    parent.Children()?.InsertAtTop(&v)?;
    Ok(())
}

/// Soft shadow under the body: a blurred rounded rect rendered once on the CPU (analytic Gaussian edge),
/// shown through a nine-grid brush so it stretches with W/H without re-rendering.
fn shadow(c: &Compositor, gfx: &Gfx, props: &CompositionPropertySet, cx: f32, s: f32) -> Result<SpriteVisual> {
    let (surface, pad, corner) = gfx.soft_shadow(SHADOW_BLUR * s / 2.0, SHADOW_CORNER * s, SHADOW_OPACITY)?;
    let source = c.CreateSurfaceBrushWithSurface(&surface)?;
    source.SetStretch(CompositionStretch::Fill)?;
    let nine = c.CreateNineGridBrush()?;
    nine.SetSource(&source)?;
    nine.SetInsets(corner)?;

    let v = c.CreateSpriteVisual()?;
    v.SetBrush(&nine)?;
    let size_expr = expr(c, &format!("Vector2(p.W + {q2}, p.H + p.R + {q2})", q2 = pad * 2.0), props, cx)?;
    v.StartAnimation(h!("Size"), &size_expr)?;
    let offset_expr = expr(c, &format!("Vector3(cx - p.W * 0.5 - {pad}, {dy} - p.R - {pad}, 0)", dy = SHADOW_DY * s), props, cx)?;
    v.StartAnimation(h!("Offset"), &offset_expr)?;
    // Fade out as the body flattens into the lip, or the shadow reads as a smudge under a thin line.
    v.StartAnimation(h!("Opacity"), &expr(c, &format!("Clamp(p.H / {}, 0, 1)", FLAT_H * s), props, cx)?)?;
    Ok(v)
}
