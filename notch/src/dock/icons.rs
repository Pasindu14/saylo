//! App icons, loaded on a worker thread: the shell can take a while on a cold cache, and the UI thread
//! must never stall. Results are posted back to the dock window.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{HSTRING, Result, w};

use crate::log;

/// Premultiplied BGRA, top row first.
#[derive(Clone)]
pub struct Icon {
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

struct Request {
    key: String,
    sources: Vec<String>,
    px: i32,
    /// File previews (a photo's picture, a PDF's first page) instead of the plain type icon.
    thumb: bool,
}

/// What the worker found for one tile.
pub struct Loaded {
    pub key: String,
    pub icon: Option<Icon>,
    /// The name people know the app by ("Google Chrome", "Calculator"), when the shell has one.
    pub name: Option<String>,
}

type Done = Arc<Mutex<Vec<Loaded>>>;

pub struct IconLoader {
    tx: Sender<Request>,
    done: Done,
}

impl IconLoader {
    /// Posts `msg` to `hwnd` whenever icons are ready to `take`.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = channel();
        let done: Done = Arc::default();
        let shared = done.clone();
        let target = hwnd.0 as isize;
        let spawned = std::thread::Builder::new().name("dock-icons".into()).spawn(move || worker(rx, shared, target, msg));
        if let Err(e) = spawned {
            log::error(&format!("dock icon thread: {e}"));
        }
        Self { tx, done }
    }

    /// Loads the first source that resolves, at `px` square. A failed load still reports back (as None).
    pub fn request(&self, key: &str, sources: &[String], px: i32) {
        let _ = self.tx.send(Request { key: key.into(), sources: sources.to_vec(), px, thumb: false });
    }

    /// Like `request`, but a file's own preview where it has one.
    pub fn request_thumb(&self, key: &str, path: &str, px: i32) {
        let _ = self.tx.send(Request { key: key.into(), sources: vec![path.into()], px, thumb: true });
    }

    pub fn take(&self) -> Vec<Loaded> {
        self.done.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
    }
}

fn worker(rx: Receiver<Request>, done: Done, target: isize, msg: u32) {
    unsafe {
        if let Err(e) = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() {
            return log::error(&format!("dock icons: COM init: {e:?}"));
        }
    }
    // Ends when the loader (and with it the sender) is dropped.
    while let Ok(req) = rx.recv() {
        let icon = req.sources.iter().find_map(|s| match load(s, req.px, req.thumb) {
            Ok(icon) => Some(icon),
            Err(e) => {
                log::debug(|| format!("dock icon {s}: {e:?}"));
                None
            }
        });
        if icon.is_none() && !req.thumb {
            log::error(&format!("dock: no icon for {:?}", req.sources));
        }
        let name = if req.thumb { None } else { req.sources.iter().find_map(|s| display_name(s)) };
        if let Ok(mut d) = done.lock() {
            d.push(Loaded { key: req.key, icon, name });
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(target as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

pub(crate) fn display_name(source: &str) -> Option<String> {
    let lower = source.to_ascii_lowercase();
    // Apps and shell places ("This PC", "Recycle Bin", folders) take the shell's own name.
    if lower.starts_with("shell:") || lower.starts_with("::{") || std::path::Path::new(source).is_dir() {
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(source), None).ok()?;
            let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
            let name = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            return name.filter(|n| !n.is_empty());
        }
    }
    if lower.ends_with(".exe") {
        return file_description(source);
    }
    None
}

/// The FileDescription from an executable's version resource: "Google Chrome" rather than "chrome".
pub(crate) fn file_description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr() as *mut _).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let (lang, cp) = if VerQueryValueW(data.as_ptr() as *const _, w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() && len >= 4 {
            let pair = std::slice::from_raw_parts(ptr as *const u16, 2);
            (pair[0], pair[1])
        } else {
            (0x0409, 0x04B0)
        };
        let key = HSTRING::from(format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\FileDescription"));
        if !VerQueryValueW(data.as_ptr() as *const _, &key, &mut ptr, &mut len).as_bool() || len <= 1 {
            return None;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize - 1));
        let text = text.trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

fn load(source: &str, px: i32, thumb: bool) -> Result<Icon> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(source), None)?;
        let flags = if thumb { SIIGBF_RESIZETOFIT } else { SIIGBF_ICONONLY };
        let bmp = factory.GetImage(SIZE { cx: px, cy: px }, flags)?;
        let icon = read_bitmap(bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        icon
    }
}

unsafe fn read_bitmap(bmp: HBITMAP) -> Result<Icon> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(HGDIOBJ(bmp.0), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _)) == 0 {
            return Err(windows_core::Error::from_thread());
        }
        let (w, h) = (info.bmWidth.max(1) as u32, info.bmHeight.unsigned_abs().max(1));
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                // Negative: top-down rows.
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bmp, 0, h, Some(pixels.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines == 0 {
            return Err(windows_core::Error::from_thread());
        }
        fix_alpha(&mut pixels);
        Ok(Icon { w, h, pixels })
    }
}

/// The shell hands back premultiplied pixels for icons with alpha, but old icons come without any
/// alpha at all, and a few with straight alpha. Normalise all three to premultiplied.
fn fix_alpha(px: &mut [u8]) {
    let (pixels, _) = px.as_chunks_mut::<4>();
    if pixels.iter().all(|p| p[3] == 0) {
        pixels.iter_mut().for_each(|p| p[3] = 255);
        return;
    }
    if pixels.iter().any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]) {
        for p in pixels.iter_mut() {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fix_alpha;

    #[test]
    fn alpha_is_normalised() {
        let mut none = vec![10, 20, 30, 0, 40, 50, 60, 0];
        fix_alpha(&mut none);
        assert_eq!(none, [10, 20, 30, 255, 40, 50, 60, 255]);

        let mut straight = vec![255, 255, 255, 128, 0, 0, 0, 0];
        fix_alpha(&mut straight);
        assert_eq!(straight, [128, 128, 128, 128, 0, 0, 0, 0]);

        let mut pre = vec![100, 100, 100, 128];
        fix_alpha(&mut pre);
        assert_eq!(pre, [100, 100, 100, 128]);
    }
}
