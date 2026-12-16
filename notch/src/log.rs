use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

/// Appends a line to %LOCALAPPDATA%\NotchIsland\notch.log. Errors only, so the file stays tiny.
pub fn error(msg: &str) {
    #[cfg(debug_assertions)]
    eprintln!("{msg}");
    // Unit tests exercise error paths on purpose; keep them out of the real log.
    if cfg!(test) {
        return;
    }

    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return };
    let dir = std::path::Path::new(&base).join("NotchIsland");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("notch.log")) {
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

/// Logs an error result and carries on. Rendering hiccups must never take the island down.
pub fn check<T>(what: &str, r: windows_core::Result<T>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            error(&format!("{what}: {e:?}"));
            None
        }
    }
}

/// Verbose trace, only when NOTCH_DEBUG is set. Free otherwise.
pub fn debug(msg: impl FnOnce() -> String) {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("NOTCH_DEBUG").is_some()) {
        error(&format!("debug: {}", msg()));
    }
}
