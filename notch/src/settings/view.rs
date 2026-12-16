//! Lays out the settings window as a display list (what to draw) plus hot rectangles (what reacts to the
//! pointer). Pure: no window or device here, so layout and hit-testing are unit tested.

use crate::config::Config;

use super::model::{ACCENTS, Item, Kind, PAGES, PageId, SPECIALS, items, pin_label};

pub const WIN_W: f32 = 860.0;
pub const WIN_H: f32 = 600.0;
pub const SIDEBAR_W: f32 = 210.0;
pub const CONTENT_X0: f32 = 246.0;
pub const CONTENT_X1: f32 = WIN_W - 36.0;
/// Below the page title; the content scrolls under it.
pub const CONTENT_TOP: f32 = 76.0;
const ROW_H: f32 = 64.0;
const PIN_ROW_H: f32 = 48.0;
const PAD: f32 = 16.0;
const SLIDER_W: f32 = 200.0;
const VALUE_W: f32 = 56.0;
const SEG_W: f32 = 74.0;
/// Grab room either side of a slider track.
pub const SLIDER_GRAB: f32 = 8.0;

pub type Rgba = [f32; 4];

const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

pub const BG: Rgba = rgb(16, 16, 18);
const SIDEBAR: Rgba = rgb(22, 22, 25);
const CARD: Rgba = rgb(29, 29, 33);
const HOVER: Rgba = rgb(40, 40, 46);
const RAISED: Rgba = rgb(52, 52, 59);
const LINE: Rgba = [1.0, 1.0, 1.0, 0.06];
const TRACK: Rgba = [1.0, 1.0, 1.0, 0.16];
const WHITE: Rgba = [1.0, 1.0, 1.0, 1.0];
const MUTED: Rgba = rgb(160, 160, 170);
const DIM: Rgba = rgb(90, 90, 98);
const ACCENT: Rgba = rgb(10, 132, 255);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Font {
    AppTitle,
    PageTitle,
    Section,
    Label,
    Help,
    Value,
    Nav,
    NavActive,
    Button,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Glyph {
    Up,
    Down,
    Close,
    Plus,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

pub enum El {
    Rect { r: Rect, radius: f32, color: Rgba },
    Text { r: Rect, s: String, font: Font, color: Rgba },
    Line { a: (f32, f32), b: (f32, f32), width: f32, color: Rgba },
    Circle { c: (f32, f32), r: f32, color: Rgba },
    Ring { c: (f32, f32), r: f32, width: f32, color: Rgba },
    Glyph { g: Glyph, c: (f32, f32), color: Rgba },
    /// Everything until `ClipEnd` is clipped to this rectangle (the scrolling content).
    ClipBegin(Rect),
    ClipEnd,
}

/// Something that reacts to the pointer. Item numbers index `model::ITEMS`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hot {
    Nav(usize),
    Toggle(usize),
    Slider(usize),
    Choice(usize, usize),
    /// 0 is Auto, then the `ACCENTS` swatches.
    Accent(usize),
    PinUp(usize),
    PinDown(usize),
    PinRemove(usize),
    AddApp,
    AddSpecial(usize),
    Autostart,
    OpenFile,
    OpenLogs,
}

pub struct Frame {
    pub els: Vec<El>,
    /// (rect, hot, inside the scrolling content)
    pub hots: Vec<(Rect, Hot, bool)>,
    /// Height of the scrolling content, unscrolled.
    pub content_h: f32,
}

pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub page: usize,
    pub scroll: f32,
    pub hover: Option<Hot>,
    /// A slider being dragged: its item and the value under the pointer (not yet written).
    pub drag: Option<(usize, f64)>,
    pub autostart: bool,
    pub settings_path: &'a str,
    /// Names the shell knows pinned apps by ("Terminal"), when found.
    pub names: &'a std::collections::HashMap<String, String>,
}

pub fn view_h() -> f32 {
    WIN_H - CONTENT_TOP
}

pub fn max_scroll(content_h: f32) -> f32 {
    (content_h - view_h()).max(0.0)
}

pub fn hit(frame: &Frame, x: f32, y: f32) -> Option<Hot> {
    let in_view = (CONTENT_TOP..WIN_H).contains(&y);
    frame.hots.iter().rev().find(|(r, _, scrolled)| r.contains(x, y) && (!scrolled || in_view)).map(|(_, h, _)| *h)
}

/// Where along a slider's hot rectangle the pointer is, 0 to 1.
pub fn slider_t(r: &Rect, x: f32) -> f64 {
    (((x - r.x - SLIDER_GRAB) / (r.w - 2.0 * SLIDER_GRAB)) as f64).clamp(0.0, 1.0)
}

struct B<'a> {
    ctx: &'a Ctx<'a>,
    els: Vec<El>,
    hots: Vec<(Rect, Hot, bool)>,
}

impl B<'_> {
    fn rect(&mut self, r: Rect, radius: f32, color: Rgba) {
        self.els.push(El::Rect { r, radius, color });
    }

    fn text(&mut self, s: impl Into<String>, font: Font, r: Rect, color: Rgba) {
        self.els.push(El::Text { r, s: s.into(), font, color });
    }

    fn hot(&mut self, r: Rect, hot: Hot) {
        self.hots.push((r, hot, true));
    }

    fn hovered(&self, hot: Hot) -> bool {
        self.ctx.hover == Some(hot)
    }

    /// A rounded button with centred text.
    fn button(&mut self, r: Rect, label: &str, hot: Hot) {
        let fill = if self.hovered(hot) { RAISED } else { HOVER };
        self.rect(r, 8.0, fill);
        self.text(label, Font::Button, r, WHITE);
        self.hot(r, hot);
    }

    fn switch(&mut self, row: Rect, on: bool, hot: Hot) {
        let r = Rect::new(CONTENT_X1 - PAD - 40.0, row.y + (row.h - 22.0) / 2.0, 40.0, 22.0);
        let lit = self.hovered(hot);
        let fill = match (on, lit) {
            (true, false) => ACCENT,
            (true, true) => rgb(40, 150, 255),
            (false, false) => TRACK,
            (false, true) => [1.0, 1.0, 1.0, 0.24],
        };
        self.rect(r, 11.0, fill);
        let knob_x = if on { r.right() - 11.0 } else { r.x + 11.0 };
        self.els.push(El::Circle { c: (knob_x, r.y + 11.0), r: 8.0, color: WHITE });
        // The whole row toggles: a bigger target than the switch.
        self.hot(row, hot);
    }

    /// Label and help text on the left of a row, stopping short of its control.
    fn caption(&mut self, row: Rect, label: &str, help: &str, control_x: f32) {
        let right = control_x - PAD;
        if help.is_empty() {
            self.text(label, Font::Label, Rect::new(row.x + PAD, row.y, right - row.x - PAD, row.h), WHITE);
        } else {
            self.text(label, Font::Label, Rect::new(row.x + PAD, row.y + 11.0, right - row.x - PAD, 20.0), WHITE);
            self.text(help, Font::Help, Rect::new(row.x + PAD, row.y + 32.0, right - row.x - PAD, 18.0), MUTED);
        }
    }

    /// A card of `rows` rows under a section title. Returns the row rectangles.
    fn card(&mut self, y: &mut f32, title: &str, heights: &[f32]) -> Vec<Rect> {
        self.text(title, Font::Section, Rect::new(CONTENT_X0 + 4.0, *y, CONTENT_X1 - CONTENT_X0, 20.0), MUTED);
        *y += 26.0;
        let total: f32 = heights.iter().sum();
        self.rect(Rect::new(CONTENT_X0, *y, CONTENT_X1 - CONTENT_X0, total), 12.0, CARD);
        let mut rows = Vec::new();
        for (i, h) in heights.iter().enumerate() {
            let r = Rect::new(CONTENT_X0, *y, CONTENT_X1 - CONTENT_X0, *h);
            if i > 0 {
                self.els.push(El::Line { a: (r.x + PAD, r.y), b: (r.right() - PAD, r.y), width: 1.0, color: LINE });
            }
            rows.push(r);
            *y += h;
        }
        *y += 24.0;
        rows
    }

    fn item(&mut self, i: usize, item: &Item, row: Rect) {
        let cfg = self.ctx.cfg;
        match &item.kind {
            Kind::Toggle(get) => {
                self.caption(row, item.label, item.help, CONTENT_X1 - PAD - 40.0);
                self.switch(row, get(cfg), Hot::Toggle(i));
            }
            Kind::Slider { get, min, max, unit, .. } => {
                let v = match self.ctx.drag {
                    Some((d, v)) if d == i => v,
                    _ => get(cfg),
                };
                let t = ((v - min) / (max - min)).clamp(0.0, 1.0) as f32;
                let x1 = CONTENT_X1 - PAD - VALUE_W;
                let x0 = x1 - SLIDER_W;
                let cy = row.y + row.h / 2.0;
                self.caption(row, item.label, item.help, x0);
                self.rect(Rect::new(x0, cy - 2.0, SLIDER_W, 4.0), 2.0, TRACK);
                self.rect(Rect::new(x0, cy - 2.0, SLIDER_W * t, 4.0), 2.0, ACCENT);
                let hot = Hot::Slider(i);
                let knob = if self.hovered(hot) || self.ctx.drag.is_some_and(|(d, _)| d == i) { 9.0 } else { 8.0 };
                self.els.push(El::Circle { c: (x0 + SLIDER_W * t, cy), r: knob, color: WHITE });
                self.text(unit.format(v), Font::Value, Rect::new(x1, row.y, VALUE_W, row.h), WHITE);
                self.hot(Rect::new(x0 - SLIDER_GRAB, cy - 14.0, SLIDER_W + 2.0 * SLIDER_GRAB, 28.0), hot);
            }
            Kind::Choice { get, options } => {
                let current = get(cfg);
                let w = SEG_W * options.len() as f32;
                let x0 = CONTENT_X1 - PAD - w;
                let r = Rect::new(x0, row.y + (row.h - 30.0) / 2.0, w, 30.0);
                self.caption(row, item.label, item.help, x0);
                self.rect(r, 9.0, [1.0, 1.0, 1.0, 0.06]);
                for (n, (value, label)) in options.iter().enumerate() {
                    let seg = Rect::new(x0 + n as f32 * SEG_W + 2.0, r.y + 2.0, SEG_W - 4.0, r.h - 4.0);
                    let hot = Hot::Choice(i, n);
                    let on = current == *value;
                    if on {
                        self.rect(seg, 7.0, RAISED);
                    } else if self.hovered(hot) {
                        self.rect(seg, 7.0, [1.0, 1.0, 1.0, 0.05]);
                    }
                    self.text(*label, Font::Button, seg, if on || self.hovered(hot) { WHITE } else { MUTED });
                    self.hot(seg, hot);
                }
            }
            Kind::Accent => {
                let current = cfg.look.accent.trim().to_ascii_lowercase();
                let selected = if current == "auto" { Some(0) } else { ACCENTS.iter().position(|(hex, _)| *hex == current).map(|p| p + 1) };
                let step = 30.0;
                let auto_w = 52.0;
                let x0 = CONTENT_X1 - PAD - auto_w - 10.0 - step * ACCENTS.len() as f32;
                let cy = row.y + row.h / 2.0;
                self.caption(row, item.label, item.help, x0);
                let auto = Rect::new(x0, cy - 13.0, auto_w, 26.0);
                let lit = self.hovered(Hot::Accent(0));
                self.rect(auto, 13.0, if selected == Some(0) { RAISED } else if lit { HOVER } else { [1.0, 1.0, 1.0, 0.06] });
                self.text("Auto", Font::Button, auto, if selected == Some(0) || lit { WHITE } else { MUTED });
                self.hot(auto, Hot::Accent(0));
                for (n, (_, c)) in ACCENTS.iter().enumerate() {
                    let cx = auto.right() + 10.0 + step * n as f32 + step / 2.0;
                    let color = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0];
                    let hot = Hot::Accent(n + 1);
                    if selected == Some(n + 1) {
                        self.els.push(El::Ring { c: (cx, cy), r: 12.5, width: 2.0, color: WHITE });
                    } else if self.hovered(hot) {
                        self.els.push(El::Ring { c: (cx, cy), r: 12.5, width: 2.0, color: TRACK });
                    }
                    self.els.push(El::Circle { c: (cx, cy), r: 9.0, color });
                    self.hot(Rect::new(cx - 14.0, cy - 14.0, 28.0, 28.0), hot);
                }
            }
        }
    }

    fn pins(&mut self, y: &mut f32) {
        let pins = &self.ctx.cfg.dock.pinned;
        let mut heights = vec![PIN_ROW_H; pins.len()];
        heights.push(ROW_H);
        let rows = self.card(y, "Pinned apps", &heights);
        let n = pins.len();
        for (i, raw) in pins.iter().enumerate() {
            let row = rows[i];
            let buttons_x = CONTENT_X1 - PAD - 3.0 * 32.0;
            let name = self.ctx.names.get(raw).cloned().unwrap_or_else(|| pin_label(raw));
            self.text(name, Font::Label, Rect::new(row.x + PAD, row.y + 6.0, 200.0, 20.0), WHITE);
            self.text(raw.as_str(), Font::Help, Rect::new(row.x + PAD, row.y + 25.0, buttons_x - row.x - 2.0 * PAD, 16.0), MUTED);
            let cy = row.y + row.h / 2.0;
            for (k, (glyph, hot, enabled)) in
                [(Glyph::Up, Hot::PinUp(i), i > 0), (Glyph::Down, Hot::PinDown(i), i + 1 < n), (Glyph::Close, Hot::PinRemove(i), true)].into_iter().enumerate()
            {
                let r = Rect::new(buttons_x + k as f32 * 32.0 + 2.0, cy - 14.0, 28.0, 28.0);
                if !enabled {
                    self.els.push(El::Glyph { g: glyph, c: (r.x + 14.0, cy), color: DIM });
                    continue;
                }
                if self.hovered(hot) {
                    self.rect(r, 8.0, if glyph == Glyph::Close { [1.0, 0.27, 0.23, 0.25] } else { HOVER });
                }
                self.els.push(El::Glyph { g: glyph, c: (r.x + 14.0, cy), color: if self.hovered(hot) { WHITE } else { MUTED } });
                self.hot(r, hot);
            }
        }
        // Add row: a file picker, then one-click built-ins that aren't pinned yet.
        let row = rows[n];
        let cy = row.y + row.h / 2.0;
        self.button(Rect::new(row.x + PAD, cy - 15.0, 108.0, 30.0), "Add app\u{2026}", Hot::AddApp);
        let mut x = row.x + PAD + 108.0 + 10.0;
        for (k, (tag, label)) in SPECIALS.iter().enumerate() {
            if pins.iter().any(|p| p.eq_ignore_ascii_case(tag)) {
                continue;
            }
            let w = label.chars().count() as f32 * 6.8 + 34.0;
            if x + w > row.right() - PAD {
                break;
            }
            let r = Rect::new(x, cy - 15.0, w, 30.0);
            let hot = Hot::AddSpecial(k);
            self.rect(r, 15.0, if self.hovered(hot) { HOVER } else { [1.0, 1.0, 1.0, 0.05] });
            self.els.push(El::Glyph { g: Glyph::Plus, c: (r.x + 14.0, cy), color: MUTED });
            self.text(*label, Font::Button, Rect::new(r.x + 20.0, r.y, w - 24.0, r.h), if self.hovered(hot) { WHITE } else { MUTED });
            self.hot(r, hot);
            x += w + 8.0;
        }
    }

    fn general(&mut self, y: &mut f32) {
        let rows = self.card(y, "Startup", &[ROW_H]);
        let help = if cfg!(debug_assertions) {
            "Open Notch Island when you sign in. (This is a dev build; startup uses this exe.)"
        } else {
            "Open Notch Island when you sign in. Also in Task Manager's Startup apps."
        };
        self.caption(rows[0], "Start with Windows", help, CONTENT_X1 - PAD - 40.0);
        self.switch(rows[0], self.ctx.autostart, Hot::Autostart);
    }

    fn about(&mut self, y: &mut f32) {
        let rows = self.card(y, "Files", &[ROW_H, ROW_H]);
        let bw = 112.0;
        let bx = CONTENT_X1 - PAD - bw;
        self.caption(rows[0], "Settings file", self.ctx.settings_path, bx);
        self.button(Rect::new(bx, rows[0].y + 17.0, bw, 30.0), "Open file", Hot::OpenFile);
        self.caption(rows[1], "Log", "Errors only. Set NOTCH_DEBUG=1 for a full trace.", bx);
        self.button(Rect::new(bx, rows[1].y + 17.0, bw, 30.0), "Open folder", Hot::OpenLogs);

        let rows = self.card(y, "Version", &[ROW_H]);
        self.caption(rows[0], "Notch Island", concat!("Version ", env!("CARGO_PKG_VERSION"), ". Changes here save to the settings file and apply at once."), CONTENT_X1);
    }
}

pub fn build(ctx: &Ctx) -> Frame {
    let mut b = B { ctx, els: Vec::new(), hots: Vec::new() };
    b.rect(Rect::new(0.0, 0.0, WIN_W, WIN_H), 0.0, BG);

    // Sidebar.
    b.rect(Rect::new(0.0, 0.0, SIDEBAR_W, WIN_H), 0.0, SIDEBAR);
    b.text("Notch Island", Font::AppTitle, Rect::new(24.0, 20.0, SIDEBAR_W - 40.0, 24.0), WHITE);
    b.text("Settings", Font::Help, Rect::new(24.0, 43.0, SIDEBAR_W - 40.0, 18.0), MUTED);
    for (i, (_, name)) in PAGES.iter().enumerate() {
        let r = Rect::new(12.0, 82.0 + i as f32 * 38.0, SIDEBAR_W - 24.0, 34.0);
        let active = i == ctx.page;
        let hot = Hot::Nav(i);
        if active {
            b.rect(r, 8.0, HOVER);
            b.rect(Rect::new(r.x + 1.0, r.y + 9.0, 3.0, 16.0), 1.5, ACCENT);
        } else if b.hovered(hot) {
            b.rect(r, 8.0, [1.0, 1.0, 1.0, 0.04]);
        }
        b.text(*name, if active { Font::NavActive } else { Font::Nav }, Rect::new(r.x + 16.0, r.y, r.w - 20.0, r.h), if active { WHITE } else { MUTED });
        b.hots.push((r, hot, false));
    }

    // Page title, then the scrolling content.
    let page = PAGES[ctx.page.min(PAGES.len() - 1)].0;
    b.text(PAGES[ctx.page.min(PAGES.len() - 1)].1, Font::PageTitle, Rect::new(CONTENT_X0, 20.0, CONTENT_X1 - CONTENT_X0, 40.0), WHITE);
    let clip = Rect::new(SIDEBAR_W, CONTENT_TOP, WIN_W - SIDEBAR_W, view_h());
    b.els.push(El::ClipBegin(clip));
    let top = CONTENT_TOP + 4.0;
    let mut y = top - ctx.scroll;

    let mut groups: Vec<&str> = Vec::new();
    for (_, item) in items(page) {
        if !groups.contains(&item.group) {
            groups.push(item.group);
        }
    }
    for group in groups {
        let members: Vec<(usize, &Item)> = items(page).filter(|(_, it)| it.group == group).collect();
        let rows = b.card(&mut y, group, &vec![ROW_H; members.len()]);
        for ((i, item), row) in members.into_iter().zip(rows) {
            b.item(i, item, row);
        }
    }
    match page {
        PageId::Dock => b.pins(&mut y),
        PageId::General => b.general(&mut y),
        PageId::About => b.about(&mut y),
        _ => {}
    }
    b.els.push(El::ClipEnd);
    let content_h = y + ctx.scroll - top;

    // A thin scroll thumb when the page is longer than the window.
    let max = max_scroll(content_h);
    if max > 0.0 {
        let track = view_h() - 16.0;
        let thumb = (track * view_h() / content_h).max(32.0);
        let ty = CONTENT_TOP + 8.0 + (track - thumb) * (ctx.scroll / max);
        b.rect(Rect::new(WIN_W - 9.0, ty, 4.0, thumb), 2.0, [1.0, 1.0, 1.0, 0.18]);
    }
    Frame { els: b.els, hots: b.hots, content_h }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::model::ITEMS;

    fn frame(cfg: &Config, page: PageId, scroll: f32) -> Frame {
        let page = PAGES.iter().position(|(p, _)| *p == page).unwrap();
        let names = Default::default();
        build(&Ctx { cfg, page, scroll, hover: None, drag: None, autostart: false, settings_path: "x", names: &names })
    }

    fn centre(f: &Frame, hot: Hot) -> (f32, f32) {
        let (r, ..) = f.hots.iter().find(|(_, h, _)| *h == hot).unwrap_or_else(|| panic!("{hot:?} not laid out"));
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    #[test]
    fn every_page_lays_out_and_its_controls_hit() {
        let cfg = Config::default();
        for (page, _) in PAGES {
            let f = frame(&cfg, page, 0.0);
            for (r, hot, _) in &f.hots {
                let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                if y < WIN_H {
                    assert_eq!(hit(&f, x, y), Some(*hot), "{page:?}");
                }
            }
        }
    }

    #[test]
    fn each_item_gets_its_control() {
        let cfg = Config::default();
        for (i, item) in ITEMS.iter().enumerate() {
            let f = frame(&cfg, item.page, 0.0);
            let want = match item.kind {
                Kind::Toggle(_) => Hot::Toggle(i),
                Kind::Slider { .. } => Hot::Slider(i),
                Kind::Choice { .. } => Hot::Choice(i, 0),
                Kind::Accent => Hot::Accent(0),
            };
            assert!(f.hots.iter().any(|(_, h, _)| *h == want), "{} has no control", item.key);
        }
    }

    #[test]
    fn scrolled_content_stays_under_the_title() {
        let mut cfg = Config::default();
        cfg.dock.pinned = (0..20).map(|i| format!("app{i}.exe")).collect();
        let f = frame(&cfg, PageId::Dock, 0.0);
        assert!(max_scroll(f.content_h) > 0.0);
        let f = frame(&cfg, PageId::Dock, max_scroll(f.content_h));
        let (x, y) = centre(&f, Hot::AddApp);
        assert!(y < WIN_H && hit(&f, x, y) == Some(Hot::AddApp));
        // A control scrolled up under the title doesn't take clicks there.
        let (r, ..) = f.hots.iter().find(|(_, h, _)| matches!(h, Hot::Toggle(_))).unwrap();
        if r.y < CONTENT_TOP {
            assert_ne!(hit(&f, r.x + 5.0, r.y + 1.0), Some(f.hots.iter().find(|(_, h, _)| matches!(h, Hot::Toggle(_))).unwrap().1));
        }
        // The sidebar never scrolls.
        let (x, y) = centre(&f, Hot::Nav(0));
        assert_eq!(hit(&f, x, y), Some(Hot::Nav(0)));
    }

    #[test]
    fn pin_arrows_stop_at_the_ends_and_pinned_specials_are_not_offered() {
        let mut cfg = Config::default();
        cfg.dock.pinned = vec!["@start".into(), "chrome.exe".into()];
        let f = frame(&cfg, PageId::Dock, 0.0);
        let has = |h: Hot| f.hots.iter().any(|(_, x, _)| *x == h);
        assert!(!has(Hot::PinUp(0)) && has(Hot::PinDown(0)) && has(Hot::PinUp(1)) && !has(Hot::PinDown(1)));
        assert!(!has(Hot::AddSpecial(0)) && has(Hot::AddSpecial(1)));
    }

    #[test]
    fn slider_position_maps_across_the_track() {
        let r = Rect::new(100.0, 0.0, 200.0 + 2.0 * SLIDER_GRAB, 28.0);
        assert_eq!(slider_t(&r, 100.0 + SLIDER_GRAB), 0.0);
        assert_eq!(slider_t(&r, 100.0 + SLIDER_GRAB + 100.0), 0.5);
        assert_eq!(slider_t(&r, 500.0), 1.0);
    }
}
