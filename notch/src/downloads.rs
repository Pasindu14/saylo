//! Finished downloads. One parked thread watches the Downloads folder for file-name changes; no polling.
//!
//! Browsers write to a temporary name (`.crdownload`, `.part`) and rename it when the download is done,
//! so a rename from a temporary name onto a real one is a finished download. Anything else that lands
//! there under its final name (curl, chat apps, a copy from Explorer) is announced once it stops growing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION, FILE_ACTION_ADDED, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{HSTRING, Result};

use crate::log;

/// A file written in place must hold the same size for this long before it counts as finished.
const SETTLE: Duration = Duration::from_millis(1500);
/// Give up on a file that is still growing (or still empty) after this long.
const MAX_PENDING: Duration = Duration::from_secs(30 * 60);
/// The same name finishing twice this close together is one download (e.g. a browser re-scan).
const REPEAT: Duration = Duration::from_secs(10);

/// Names browsers and download managers use while a file is still arriving.
const TEMP_EXTENSIONS: [&str; 9] = ["crdownload", "part", "partial", "download", "opdownload", "tmp", "!ut", "aria2", "downloading"];

#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub path: PathBuf,
    pub bytes: u64,
}

pub struct Downloads {
    rx: Receiver<Finished>,
    stop: Arc<Handle>,
}

impl Downloads {
    /// Starts watching. The worker posts `msg` to `hwnd` whenever a download finishes.
    pub fn start(hwnd: HWND, msg: u32) -> Result<Self> {
        let dir = folder();
        let stop = Arc::new(Handle(unsafe { CreateEventW(None, true, false, None)? }));
        let (tx, rx) = mpsc::channel();
        let (target, stop2) = (hwnd.0 as isize, stop.clone());
        std::thread::Builder::new()
            .name("downloads".into())
            .spawn(move || {
                if let Err(e) = watch(&dir, &stop2, &tx, target, msg) {
                    log::error(&format!("downloads watch ({}): {e:?}", dir.display()));
                }
            })
            .map_err(|e| windows_core::Error::new(E_FAIL, e.to_string()))?;
        Ok(Self { rx, stop })
    }

    /// The most recent finished download since the last call, if any.
    pub fn take(&self) -> Option<Finished> {
        self.rx.try_iter().last()
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}

/// The user's Downloads folder, wherever they moved it.
pub fn folder() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let path = p.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some(path) = path {
                return path;
            }
        }
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Downloads")
}

/// An owned kernel handle. The stop event is shared between the UI (which signals it) and the worker.
struct Handle(HANDLE);

// A kernel handle is just a number; the objects behind it are thread-safe.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn watch(dir: &Path, stop: &Handle, tx: &Sender<Finished>, target: isize, msg: u32) -> Result<()> {
    unsafe {
        let handle = CreateFileW(
            &HSTRING::from(dir.as_os_str()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )?;
        let dir_handle = Handle(handle);
        let done = Handle(CreateEventW(None, false, false, None)?);
        // DWORD-aligned, as ReadDirectoryChangesW requires.
        let mut buf = vec![0u32; 16 * 1024];
        let mut tracker = Tracker::default();
        let mut last_poll = Instant::now();
        let probe = |name: &str| std::fs::metadata(dir.join(name)).ok().filter(|m| m.is_file()).map(|m| m.len());
        let announce = |name: String| {
            let path = dir.join(&name);
            let bytes = probe(&name).unwrap_or(0);
            if tx.send(Finished { path, bytes }).is_ok() {
                let _ = PostMessageW(Some(HWND(target as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        };

        loop {
            let mut ov = OVERLAPPED { hEvent: done.0, ..Default::default() };
            ReadDirectoryChangesW(
                dir_handle.0,
                buf.as_mut_ptr() as *mut _,
                (buf.len() * 4) as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME,
                None,
                Some(&mut ov),
                None,
            )?;
            loop {
                // Sleep for good unless a file written in place is waiting to settle.
                let timeout = if tracker.waiting() { SETTLE.saturating_sub(last_poll.elapsed()).as_millis() as u32 } else { INFINITE };
                let woke = WaitForMultipleObjects(&[done.0, stop.0], false, timeout);
                let read_done = woke == WAIT_OBJECT_0;
                if read_done {
                    let mut bytes = 0u32;
                    GetOverlappedResult(dir_handle.0, &ov, &mut bytes, false)?;
                    // Zero bytes means the buffer overflowed: the batch is lost, carry on.
                    let raw = std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes as usize);
                    for (action, name) in parse(raw) {
                        if let Some(name) = tracker.on_change(action, &name, Instant::now(), probe) {
                            announce(name);
                        }
                    }
                } else if woke != WAIT_TIMEOUT {
                    // Stop signalled (or the wait failed): cancel the read and wait for it so `buf` outlives it.
                    let _ = CancelIoEx(dir_handle.0, Some(&ov));
                    let mut bytes = 0u32;
                    let _ = GetOverlappedResult(dir_handle.0, &ov, &mut bytes, true);
                    return Ok(());
                }
                if tracker.waiting() && last_poll.elapsed() >= SETTLE {
                    last_poll = Instant::now();
                    for name in tracker.poll(last_poll, probe) {
                        announce(name);
                    }
                }
                if read_done {
                    break;
                }
            }
        }
    }
}

/// Walks a FILE_NOTIFY_INFORMATION chain.
fn parse(raw: &[u8]) -> Vec<(FILE_ACTION, String)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let word = |i: usize| raw.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    while let (Some(next), Some(action), Some(len)) = (word(at), word(at + 4), word(at + 8)) {
        let name_at = at + 12;
        let Some(bytes) = raw.get(name_at..name_at + len as usize) else { break };
        let wide: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        out.push((FILE_ACTION(action), String::from_utf16_lossy(&wide)));
        if next == 0 {
            break;
        }
        at += next as usize;
    }
    out
}

fn is_temp(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    TEMP_EXTENSIONS.contains(&ext)
        || lower.starts_with('.')
        || lower.starts_with("~$")
        || lower == "desktop.ini"
        || lower == "thumbs.db"
}

/// Decides which file-name changes are finished downloads. Pure, so it is unit tested.
#[derive(Default)]
struct Tracker {
    /// Files that appeared under their final name: (name, first seen, size at the last check).
    pending: Vec<(String, Instant, Option<u64>)>,
    /// The old half of the rename in progress was a temporary name.
    renaming_temp: bool,
    recent: Vec<(String, Instant)>,
}

impl Tracker {
    fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// `probe` gives a regular file's size, or None for a folder or a file that is gone.
    fn on_change(&mut self, action: FILE_ACTION, name: &str, now: Instant, probe: impl Fn(&str) -> Option<u64>) -> Option<String> {
        match action {
            FILE_ACTION_RENAMED_OLD_NAME => {
                self.renaming_temp = is_temp(name);
                self.forget(name);
                None
            }
            FILE_ACTION_RENAMED_NEW_NAME => {
                let from_temp = std::mem::take(&mut self.renaming_temp);
                self.forget(name);
                (from_temp && !is_temp(name) && probe(name).is_some()).then(|| self.announce(name, now)).flatten()
            }
            FILE_ACTION_ADDED if !is_temp(name) => {
                self.forget(name);
                self.pending.push((name.to_string(), now, None));
                None
            }
            FILE_ACTION_REMOVED => {
                self.forget(name);
                None
            }
            _ => None,
        }
    }

    /// Announces files written in place once their size has held steady between two checks.
    fn poll(&mut self, now: Instant, probe: impl Fn(&str) -> Option<u64>) -> Vec<String> {
        let mut done = Vec::new();
        self.pending.retain_mut(|(name, since, last)| {
            if now.duration_since(*since) > MAX_PENDING {
                return false;
            }
            // Gone, or a folder (an extracted archive, say): nothing to announce.
            let Some(size) = probe(name) else { return false };
            // Firefox reserves the final name with an empty file long before the data arrives.
            if size > 0 && *last == Some(size) {
                done.push(name.clone());
                return false;
            }
            *last = Some(size);
            true
        });
        done.into_iter().filter_map(|name| self.announce(&name, now)).collect()
    }

    fn forget(&mut self, name: &str) {
        self.pending.retain(|(n, ..)| !n.eq_ignore_ascii_case(name));
    }

    fn announce(&mut self, name: &str, now: Instant) -> Option<String> {
        self.recent.retain(|(_, at)| now.duration_since(*at) < REPEAT);
        if self.recent.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return None;
        }
        self.recent.push((name.to_string(), now));
        Some(name.to_string())
    }
}

/// "12.3 MB", in the binary units Explorer uses.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if v < 10.0 {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(table: &'static [(&'static str, u64)]) -> impl Fn(&str) -> Option<u64> {
        move |name| table.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
    }

    #[test]
    fn chrome_rename_announces() {
        let (mut t, now, probe) = (Tracker::default(), Instant::now(), sizes(&[("report.pdf", 900)]));
        assert_eq!(t.on_change(FILE_ACTION_ADDED, "Unconfirmed 4123.crdownload", now, &probe), None);
        assert_eq!(t.on_change(FILE_ACTION_RENAMED_OLD_NAME, "Unconfirmed 4123.crdownload", now, &probe), None);
        assert_eq!(t.on_change(FILE_ACTION_RENAMED_NEW_NAME, "report.pdf.crdownload", now, &probe), None);
        assert_eq!(t.on_change(FILE_ACTION_RENAMED_OLD_NAME, "report.pdf.crdownload", now, &probe), None);
        assert_eq!(t.on_change(FILE_ACTION_RENAMED_NEW_NAME, "report.pdf", now, &probe), Some("report.pdf".into()));
        assert!(!t.waiting());
    }

    #[test]
    fn firefox_placeholder_announces_once_on_rename() {
        let (mut t, now) = (Tracker::default(), Instant::now());
        let empty = sizes(&[("song.mp3", 0)]);
        t.on_change(FILE_ACTION_ADDED, "song.mp3", now, &empty);
        t.on_change(FILE_ACTION_ADDED, "song.mp3.part", now, &empty);
        // The placeholder stays empty while the .part fills up: never announced on its own.
        assert!(t.poll(now + SETTLE, &empty).is_empty());
        assert!(t.poll(now + SETTLE * 2, &empty).is_empty());
        let full = sizes(&[("song.mp3", 4_000_000)]);
        t.on_change(FILE_ACTION_RENAMED_OLD_NAME, "song.mp3.part", now + SETTLE * 3, &full);
        assert_eq!(t.on_change(FILE_ACTION_RENAMED_NEW_NAME, "song.mp3", now + SETTLE * 3, &full), Some("song.mp3".into()));
        assert!(!t.waiting(), "the rename settles the placeholder");
    }

    #[test]
    fn written_in_place_waits_until_it_stops_growing() {
        let (mut t, now) = (Tracker::default(), Instant::now());
        t.on_change(FILE_ACTION_ADDED, "data.csv", now, sizes(&[]));
        assert!(t.poll(now + SETTLE, sizes(&[("data.csv", 100)])).is_empty());
        assert!(t.poll(now + SETTLE * 2, sizes(&[("data.csv", 250)])).is_empty());
        assert_eq!(t.poll(now + SETTLE * 3, sizes(&[("data.csv", 250)])), vec!["data.csv".to_string()]);
        assert!(!t.waiting());
    }

    #[test]
    fn plain_renames_folders_and_deletes_are_ignored() {
        let (mut t, now, probe) = (Tracker::default(), Instant::now(), sizes(&[("b.pdf", 10)]));
        t.on_change(FILE_ACTION_RENAMED_OLD_NAME, "a.pdf", now, &probe);
        assert_eq!(t.on_change(FILE_ACTION_RENAMED_NEW_NAME, "b.pdf", now, &probe), None, "user renamed a file");
        t.on_change(FILE_ACTION_ADDED, "Extracted", now, &probe);
        assert!(t.poll(now + SETTLE, &probe).is_empty() && !t.waiting(), "folders are dropped");
        t.on_change(FILE_ACTION_ADDED, "gone.zip", now, &probe);
        t.on_change(FILE_ACTION_REMOVED, "gone.zip", now, &probe);
        assert!(!t.waiting());
        assert_eq!(t.on_change(FILE_ACTION_ADDED, "x.tmp", now, &probe), None);
        assert!(!t.waiting(), "temp names never wait");
    }

    #[test]
    fn same_name_twice_is_one_download() {
        let (mut t, now, probe) = (Tracker::default(), Instant::now(), sizes(&[("a.zip", 5)]));
        let finish = |t: &mut Tracker, at| {
            t.on_change(FILE_ACTION_RENAMED_OLD_NAME, "a.zip.part", at, &probe);
            t.on_change(FILE_ACTION_RENAMED_NEW_NAME, "a.zip", at, &probe)
        };
        assert!(finish(&mut t, now).is_some());
        assert!(finish(&mut t, now + Duration::from_secs(2)).is_none());
        assert!(finish(&mut t, now + REPEAT * 2).is_some());
    }

    #[test]
    fn parses_a_notify_chain() {
        let entry = |next: u32, action: u32, name: &str| {
            let wide: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut e = [next.to_le_bytes(), action.to_le_bytes(), (wide.len() as u32).to_le_bytes()].concat();
            e.extend(wide);
            e.resize(next.max(e.len() as u32).div_ceil(4) as usize * 4, 0);
            e
        };
        let first = entry(24, 4, "a.part");
        assert_eq!(first.len(), 24);
        let raw = [first, entry(0, 5, "a")].concat();
        assert_eq!(parse(&raw), vec![(FILE_ACTION_RENAMED_OLD_NAME, "a.part".into()), (FILE_ACTION_RENAMED_NEW_NAME, "a".into())]);
    }

    #[test]
    fn sizes_read_like_explorer() {
        assert_eq!(human_size(812), "812 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(25 * 1024 * 1024), "25 MB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024 + 1), "3.0 GB");
    }
}
