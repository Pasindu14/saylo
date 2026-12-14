use super::*;
use std::process::Stdio;
use tauri_plugin_opener::OpenerExt;
use tokio::io::AsyncWriteExt;

pub fn foreground() -> isize {
    #[cfg(windows)]
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub async fn desktop(
    action: &str,
    target: isize,
    text: &str,
    original: &str,
) -> Result<String, String> {
    if !cfg!(windows) {
        return Err("windows".into());
    }
    #[cfg(windows)]
    if action == "replace" {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                windows::Win32::Foundation::HWND(target as *mut _),
            );
        }
    }
    let mut child = crate::voice_commands::hidden_command("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            include_str!("desktop.ps1"),
        ])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(err)?;
    let data = json!({"action":action,"target":target,"text":text,"original":original});
    child
        .stdin
        .take()
        .ok_or("input")?
        .write_all(data.to_string().as_bytes())
        .await
        .map_err(err)?;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(if action == "speak" { 600 } else { 12 }),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| "timeout".to_string())?
    .map_err(err)?;
    if !result.status.success() {
        return Err("selection".into());
    }
    String::from_utf8(result.stdout).map_err(err)
}

fn validate_steps(steps: &str) -> Result<(), String> {
    let mut project = false;
    let mut end = false;
    let mut count = 0;
    for line in steps.lines().map(str::trim).filter(|s| !s.is_empty()) {
        count += 1;
        if end || count > 32 {
            return Err("step".into());
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let value = value.trim();
        match key {
            "app" if !value.is_empty() => {}
            "project" if PathBuf::from(value).is_absolute() && PathBuf::from(value).is_dir() => {
                project = true
            }
            "dev" if project && value.is_empty() => {}
            "meeting" if value.is_empty() => end = true,
            "url"
                if reqwest::Url::parse(value).is_ok_and(|url| {
                    url.scheme() == "https"
                        || (url.scheme() == "http"
                            && url.host_str() == Some("localhost")
                            && url.port().is_some())
                }) => {}
            "wait" if value.parse::<u64>().is_ok_and(|s| s <= 30) => {}
            _ => return Err("step".into()),
        }
    }
    if count == 0 {
        return Err("step".into());
    }
    Ok(())
}
// Closing the pipe restores the previous notification state on stop, cancel or exit.
fn quiet_during_meeting(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Ok(mut child) = crate::voice_commands::hidden_command("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("meeting.ps1"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let rm = app.state::<Arc<AudioRecordingManager>>();
        for _ in 0..40 {
            if rm.is_recording() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(125)).await;
        }
        while rm.is_recording() {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await
        }
        drop(child.stdin.take());
        if !child.wait().await.is_ok_and(|s| s.success()) {
            log::warn!("Meeting notification toggle unavailable")
        }
    });
}

pub async fn workflow(app: &AppHandle, steps: &str) -> Result<(), String> {
    validate_steps(steps)?;
    let mut folder = None;
    for line in steps.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let value = value.trim();
        match key {
            "app" if !value.is_empty() => {
                crate::voice_commands::open_app(app, value).await?;
            }
            "url" if value.starts_with("https://") || value.starts_with("http://localhost:") => {
                app.opener().open_url(value, None::<String>).map_err(err)?;
            }
            "project" if PathBuf::from(value).is_absolute() && PathBuf::from(value).is_dir() => {
                folder = Some(value);
                let mut cmd = crate::voice_commands::hidden_command("explorer.exe");
                let code = ["LOCALAPPDATA", "ProgramFiles"]
                    .into_iter()
                    .filter_map(std::env::var_os)
                    .flat_map(|dir| {
                        [
                            "Programs/Microsoft VS Code/Code.exe",
                            "Microsoft VS Code/Code.exe",
                        ]
                        .map(|p| PathBuf::from(&dir).join(p))
                    })
                    .find(|p| p.is_file());
                if let Some(path) = code {
                    cmd = crate::voice_commands::hidden_command(path.to_str().ok_or("folder")?);
                }
                cmd.arg(value).spawn().map_err(err)?;
            }
            "dev" if value.is_empty() => {
                let path = folder.ok_or("folder")?;
                let bun = PathBuf::from(std::env::var_os("USERPROFILE").ok_or("folder")?)
                    .join(".bun/bin/bun.exe");
                let mut cmd = crate::voice_commands::hidden_command(
                    bun.to_str().filter(|_| bun.is_file()).unwrap_or("bun.exe"),
                );
                cmd.args(["run", "dev"])
                    .current_dir(path)
                    .spawn()
                    .map_err(err)?;
            }
            "wait" => {
                tokio::time::sleep(std::time::Duration::from_secs(
                    value.parse::<u64>().map_err(err)?.min(30),
                ))
                .await
            }
            "meeting" => {
                if super::private() || app.state::<Arc<AudioRecordingManager>>().is_recording() {
                    return Err("busy".into());
                }
                let mut prefs = config(app);
                prefs.mode = "meeting".into();
                save_config(app, prefs)?;
                app.opener()
                    .open_url("ms-settings:notifications", None::<String>)
                    .map_err(err)?;
                if let Some(c) = app.try_state::<crate::TranscriptionCoordinator>() {
                    c.send_external_input("transcribe", "meeting");
                    quiet_during_meeting(app.clone());
                }
            }
            _ => return Err("step".into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workflow_validation() {
        assert!(validate_steps("app notepad\nwait 2\nurl https://example.com").is_ok());
        for steps in [
            "dev",
            "app notepad\nshell x",
            "wait 45",
            "url file:///C:/",
            "meeting\napp chrome",
            "url http://localhost:80@other.com",
        ] {
            assert!(validate_steps(steps).is_err(), "{steps}");
        }
    }
}
