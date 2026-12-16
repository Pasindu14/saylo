//! The Downloads stack: a card over the Downloads tile with the latest files as a grid of previews.
//! Click a file to open it, right-click to show it in its folder, or open the whole folder from the header.
//! Like the window previews, it's its own window so it can take clicks.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, Compositor, ContainerVisual};
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use super::icons::Icon;
use crate::gfx::{DIM, Gfx, WHITE};
use crate::log;

pub const CLASS: PCWSTR = w!("NotchIsland.DockStack");

// Layout, in DIPs.
const COLS: usize = 4;
pub const MAX_FILES: usize = 12;
const CELL_W: f32 = 100.0;
const CELL_H: f32 = 96.0;
const THUMB: f32 = 60.0;
const PAD: f32 = 12.0;
const HEADER_H: f32 = 32.0;
const EMPTY_H: f32 = 70.0;
const RADIUS: f32 = 16.0;
const EDGE: f32 = 8.0;
/// Icons are drawn at this size (pixels, before DPI): sharp on 200 % screens.
pub const THUMB_PX: i32 = 128;

const CARD: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.11, g: 0.11, b: 0.13, a: 0.96 };
const HOT: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.10 };
const NAME: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.86, g: 0.86, b: 0.90, a: 1.0 };
const LINK: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.40, g: 0.68, b: 1.0, a: 1.0 };
const LINK_HOT: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.62, g: 0.80, b: 1.0, a: 1.0 };
const SLOT: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.06 };

/// Names that are still arriving or that Windows keeps in every folder.
const SKIP_EXT: [&str; 9] = ["crdownload", "part", "partial", "download", "opdownload", "tmp", "!ut", "aria2", "downloading"];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
}

impl Entry {
    /// Icon cache key.
    pub fn key(&self) -> String {
        format!("file:{}", self.path.to_string_lossy().to_ascii_lowercase())
    }
}

/// The newest finished files in `dir`, newest first.
pub fn recent(dir: &Path, n: usize) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(SystemTime, Entry)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let meta = e.metadata().ok()?;
            let ext = Path::new(&name).extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let hidden = name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini");
            if !meta.is_file() || hidden || SKIP_EXT.contains(&ext.as_str()) {
                return None;
            }
            let when = meta.modified().ok().max(meta.created().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
            Some((when, Entry { path: e.path(), name }))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.into_iter().take(n).map(|(_, e)| e).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    File(usize),
    OpenFolder,
}

/// Card size for `n` files, in DIPs.
pub fn card_size(n: usize) -> (f32, f32) {
    let rows = n.div_ceil(COLS);
    let body = if n == 0 { EMPTY_H } else { rows as f32 * CELL_H };
    (2.0 * PAD + COLS as f32 * CELL_W, PAD + HEADER_H + body + PAD)
}

/// What's at card point (x, y), in DIPs.
pub fn hit(n: usize, x: f32, y: f32) -> Option<Hit> {
    let (w, _) = card_size(n);
    if (PAD..PAD + HEADER_H).contains(&y) && x > w / 2.0 && x < w - PAD / 2.0 {
        return Some(Hit::OpenFolder);
    }
    let (cx, cy) = (x - PAD, y - PAD - HEADER_H);
    if cx < 0.0 || cy < 0.0 {
        return None;
    }
    let (col, row) = ((cx / CELL_W) as usize, (cy / CELL_H) as usize);
    let i = row * COLS + col;
    (col < COLS && i < n).then_some(Hit::File(i))
}

pub struct Stack {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    compositor: Compositor,
    surface: Option<CompositionDrawingSurface>,
    entries: Vec<Entry>,
    icons: Vec<Option<Icon>>,
    hot: Option<Hit>,
    scale: f32,
    origin: POINT,
    open: bool,
}

impl Stack {
    pub fn new(instance: HINSTANCE, compositor: &Compositor) -> Result<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!("Notch Island Downloads"),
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
            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, false)?;
            let root = compositor.CreateContainerVisual()?;
            target.SetRoot(&root)?;
            Ok(Self {
                hwnd,
                _target: target,
                root,
                compositor: compositor.clone(),
                surface: None,
                entries: Vec::new(),
                icons: Vec::new(),
                hot: None,
                scale: 1.0,
                origin: POINT::default(),
                open: false,
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Opens the card centred on `anchor_x`, its bottom at `bottom` (screen pixels). `icons` holds any
    /// previews already loaded, one per entry.
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self, gfx: &Gfx, entries: Vec<Entry>, icons: Vec<Option<Icon>>, anchor_x: i32, bottom: i32, work: RECT, scale: f32) {
        self.entries = entries;
        self.icons = icons;
        self.icons.resize(self.entries.len(), None);
        self.scale = scale;
        let (w_dip, h_dip) = card_size(self.entries.len());
        let (w, h) = ((w_dip * scale).ceil() as i32, (h_dip * scale).ceil() as i32);
        let edge = (EDGE * scale) as i32;
        let x = (anchor_x - w / 2).clamp(work.left + edge, (work.right - edge - w).max(work.left + edge));
        let y = (bottom - h).max(work.top + edge);
        self.origin = POINT { x, y };
        self.hot = None;
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        self.open = true;
        log::check("dock stack", self.build(gfx, w, h));
    }

    pub fn set_icon(&mut self, gfx: &Gfx, key: &str, icon: Option<Icon>) {
        if let Some(i) = self.entries.iter().position(|e| e.key() == key) {
            self.icons[i] = icon;
            log::check("dock stack", self.paint(gfx));
        }
    }

    fn build(&mut self, gfx: &Gfx, w: i32, h: i32) -> Result<()> {
        let surface = gfx.surface(w, h)?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        let sprite = self.compositor.CreateSpriteVisual()?;
        sprite.SetSize(Vector2::new(w as f32, h as f32))?;
        sprite.SetBrush(&brush)?;
        self.root.Children()?.RemoveAll()?;
        self.root.Children()?.InsertAtTop(&sprite)?;
        self.surface = Some(surface);
        self.paint(gfx)
    }

    fn paint(&self, gfx: &Gfx) -> Result<()> {
        let Some(surface) = &self.surface else { return Ok(()) };
        let (cw, ch) = card_size(self.entries.len());
        gfx.draw(surface, self.scale, |p| {
            let f = p.fonts();
            p.round_rect(0.0, 0.0, cw, ch, RADIUS, CARD)?;
            p.text("Downloads", &f.title, (PAD + 4.0, PAD, cw / 2.0, PAD + HEADER_H - 6.0), WHITE)?;
            let link = if self.hot == Some(Hit::OpenFolder) { LINK_HOT } else { LINK };
            p.text("Open folder \u{203A}", &f.pct, (cw / 2.0, PAD, cw - PAD - 4.0, PAD + HEADER_H - 6.0), link)?;
            if self.entries.is_empty() {
                let top = PAD + HEADER_H;
                return p.text("No downloads yet", &f.center_sub, (PAD, top, cw - PAD, top + EMPTY_H), DIM);
            }
            for (i, e) in self.entries.iter().enumerate() {
                let x = PAD + (i % COLS) as f32 * CELL_W;
                let y = PAD + HEADER_H + (i / COLS) as f32 * CELL_H;
                if self.hot == Some(Hit::File(i)) {
                    p.round_rect(x + 3.0, y, CELL_W - 6.0, CELL_H - 4.0, 10.0, HOT)?;
                }
                let tx = x + (CELL_W - THUMB) / 2.0;
                match &self.icons[i] {
                    Some(icon) => p.image(&icon.pixels, icon.w, icon.h, tx, y + 6.0, THUMB)?,
                    None => p.round_rect(tx, y + 6.0, THUMB, THUMB, 10.0, SLOT)?,
                }
                p.text(&e.name, &f.small_c, (x + 6.0, y + 6.0 + THUMB + 4.0, x + CELL_W - 6.0, y + CELL_H - 6.0), NAME)?;
            }
            Ok(())
        })
    }

    fn hit_under_cursor(&self) -> Option<Hit> {
        if !self.open {
            return None;
        }
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let (x, y) = ((p.x - self.origin.x) as f32 / self.scale, (p.y - self.origin.y) as f32 / self.scale);
        hit(self.entries.len(), x, y)
    }

    /// Highlights what's under the pointer and returns it.
    pub fn track(&mut self, gfx: &Gfx) -> Option<Hit> {
        let hot = self.hit_under_cursor();
        if hot != self.hot {
            self.hot = hot;
            log::check("dock stack", self.paint(gfx));
        }
        hot
    }

    pub fn contains_cursor(&self) -> bool {
        if !self.open {
            return false;
        }
        let mut p = POINT::default();
        let mut r = RECT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
    }

    pub fn hide(&mut self) {
        if self.open {
            self.open = false;
            self.hot = None;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_hits() {
        assert_eq!(hit(6, PAD + 5.0, PAD + HEADER_H + 5.0), Some(Hit::File(0)));
        assert_eq!(hit(6, PAD + CELL_W + 5.0, PAD + HEADER_H + CELL_H + 5.0), Some(Hit::File(5)));
        assert_eq!(hit(6, PAD + 2.0 * CELL_W + 5.0, PAD + HEADER_H + CELL_H + 5.0), None, "past the last file");
        let (w, _) = card_size(6);
        assert_eq!(hit(6, w - PAD - 10.0, PAD + 10.0), Some(Hit::OpenFolder));
        assert_eq!(hit(6, PAD + 10.0, PAD + 10.0), None, "the title isn't a button");
    }

    #[test]
    fn newest_files_first_and_partial_ones_skipped() {
        let dir = std::env::temp_dir().join(format!("notch-stack-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for name in ["old.pdf", "new.zip", "half.zip.crdownload", "desktop.ini"] {
            std::fs::write(dir.join(name), b"x").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let names: Vec<String> = recent(&dir, 10).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["new.zip", "old.pdf"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
