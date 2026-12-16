//! Now-playing via GSMTC (the same source as the Windows volume flyout).
//! Everything blocking runs on one worker thread; the UI thread only receives finished snapshots.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::IRandomAccessStreamReference;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IStream};
use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::Result;

use crate::layout::Control;
use crate::log;

/// Decoded art edge in pixels: enough for the 64-DIP tile at 300% scale.
const ART_PX: u32 = 192;
/// Bitlabs orange, used when there is no art to sample a colour from.
pub const DEFAULT_ACCENT: [u8; 3] = [0xff, 0x5a, 0x0a];

pub struct Art {
    pub size: u32,
    /// Premultiplied BGRA, `size * size * 4` bytes.
    pub pixels: Vec<u8>,
    pub accent: [u8; 3],
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub art: Option<Arc<Art>>,
}

impl Snapshot {
    pub fn accent(&self) -> [u8; 3] {
        self.art.as_ref().map_or(DEFAULT_ACCENT, |a| a.accent)
    }
}

enum Cmd {
    Refresh,
    SessionChanged,
    Control(Control),
    Quit,
}

pub struct Media {
    tx: Sender<Cmd>,
    latest: Arc<Mutex<Option<Snapshot>>>,
}

impl Media {
    /// Starts the worker. It posts `msg` to `hwnd` whenever a new snapshot is ready.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let (tx2, latest2, target) = (tx.clone(), latest.clone(), hwnd.0 as isize);
        let spawned = std::thread::Builder::new().name("media".into()).spawn(move || {
            if let Err(e) = worker(rx, tx2, latest2, target, msg) {
                log::error(&format!("media worker stopped: {e:?}"));
            }
        });
        if let Err(e) = spawned {
            log::error(&format!("media worker failed to start: {e}"));
        }
        Self { tx, latest }
    }

    pub fn control(&self, c: Control) {
        let _ = self.tx.send(Cmd::Control(c));
    }

    pub fn take(&self) -> Option<Snapshot> {
        self.latest.lock().ok()?.take()
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // Not joined: an in-flight WinRT call must never stall app exit.
        let _ = self.tx.send(Cmd::Quit);
    }
}

/// A session plus its event subscriptions, removed again on drop.
struct Watched {
    session: Session,
    props_token: i64,
    play_token: i64,
}

impl Watched {
    fn new(session: Session, tx: &Sender<Cmd>) -> Result<Self> {
        let (a, b) = (tx.clone(), tx.clone());
        let props_token = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Cmd::Refresh);
            Ok(())
        }))?;
        let play_token = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Cmd::Refresh);
            Ok(())
        }))?;
        Ok(Self { session, props_token, play_token })
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.props_token);
        let _ = self.session.RemovePlaybackInfoChanged(self.play_token);
    }
}

#[derive(Default)]
struct ArtCache {
    key: String,
    art: Option<Arc<Art>>,
}

fn worker(rx: Receiver<Cmd>, tx: Sender<Cmd>, latest: Arc<Mutex<Option<Snapshot>>>, hwnd: isize, msg: u32) -> Result<()> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let manager = Manager::RequestAsync()?.join()?;
    let t = tx.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = t.send(Cmd::SessionChanged);
        Ok(())
    }))?;

    let mut watched: Option<Watched> = None;
    let mut cache = ArtCache::default();
    let _ = tx.send(Cmd::SessionChanged);

    while let Ok(first) = rx.recv() {
        // Events arrive in bursts (title, then art, then status). Coalesce them into one refresh.
        let (mut refresh, mut resubscribe) = (false, false);
        for cmd in std::iter::once(first).chain(rx.try_iter()) {
            match cmd {
                Cmd::Quit => return Ok(()),
                Cmd::Refresh => refresh = true,
                Cmd::SessionChanged => (refresh, resubscribe) = (true, true),
                Cmd::Control(c) => {
                    if let Some(w) = &watched {
                        log::check("media control", control(&w.session, c));
                    }
                }
            }
        }
        if resubscribe {
            watched = None;
            if let Ok(s) = manager.GetCurrentSession() {
                watched = log::check("subscribe session", Watched::new(s, &tx));
            }
        }
        if refresh {
            let snap = match &watched {
                Some(w) => log::check("read session", snapshot(&w.session, &mut cache)).unwrap_or_default(),
                None => Snapshot::default(),
            };
            if let Ok(mut slot) = latest.lock() {
                *slot = Some(snap);
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    }
    Ok(())
}

fn control(s: &Session, c: Control) -> Result<()> {
    let op = match c {
        Control::Toggle => s.TryTogglePlayPauseAsync()?,
        Control::Next => s.TrySkipNextAsync()?,
        Control::Prev => s.TrySkipPreviousAsync()?,
    };
    op.join().map(|_| ())
}

fn snapshot(s: &Session, cache: &mut ArtCache) -> Result<Snapshot> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let title = props.Title()?.to_string_lossy();
    let artist = props.Artist()?.to_string_lossy();
    let status = s.GetPlaybackInfo()?.PlaybackStatus()?;
    let playing = status == Status::Playing;
    let active = !title.is_empty() && (playing || status == Status::Paused || status == Status::Changing);

    let key = format!("{title}\u{1f}{artist}");
    if key != cache.key {
        cache.key = key;
        cache.art = None;
    }
    // Apps often publish the thumbnail a moment after the title, so retry until it shows up.
    if cache.art.is_none() {
        if let Ok(r) = props.Thumbnail() {
            cache.art = log::check("decode art", decode(&r)).map(Arc::new);
        }
    }
    Ok(Snapshot { active, playing, title, artist, art: cache.art.clone() })
}

fn decode(r: &IRandomAccessStreamReference) -> Result<Art> {
    unsafe {
        let stream = r.OpenReadAsync()?.join()?;
        let istream: IStream = CreateStreamOverRandomAccessStream(&stream)?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = wic.CreateDecoderFromStream(&istream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;

        // Centre-crop to a square: video thumbnails are 16:9.
        let side = w.min(h).max(1);
        let crop = WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        let clipper = wic.CreateBitmapClipper()?;
        clipper.Initialize(&frame, &crop)?;

        let n = side.min(ART_PX);
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&clipper, n, n, WICBitmapInterpolationModeHighQualityCubic)?;

        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut pixels = vec![0u8; (n * n * 4) as usize];
        conv.CopyPixels(std::ptr::null(), n * 4, &mut pixels)?;

        let accent = accent_of(&pixels);
        Ok(Art { size: n, pixels, accent })
    }
}

/// Picks a vivid colour from the art: an average weighted towards saturated, bright pixels,
/// then pushed bright enough to read on black.
fn accent_of(bgra: &[u8]) -> [u8; 3] {
    let (mut r, mut g, mut b, mut total) = (0f32, 0f32, 0f32, 0f32);
    for px in bgra.chunks_exact(4).step_by(3) {
        let (pb, pg, pr) = (px[0] as f32, px[1] as f32, px[2] as f32);
        let max = pr.max(pg).max(pb);
        let min = pr.min(pg).min(pb);
        if max < 40.0 {
            continue;
        }
        let sat = (max - min) / max;
        let weight = sat * sat * (max / 255.0);
        r += pr * weight;
        g += pg * weight;
        b += pb * weight;
        total += weight;
    }
    if total < 1.0 {
        return DEFAULT_ACCENT;
    }
    let (r, g, b) = (r / total, g / total, b / total);
    let max = r.max(g).max(b);
    if max - r.min(g).min(b) < 30.0 {
        return DEFAULT_ACCENT;
    }
    let k = 235.0 / max;
    [(r * k) as u8, (g * k) as u8, (b * k) as u8]
}
