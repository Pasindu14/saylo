// No console window in any build: Windows starts this at sign-in, where a console would pop up. Errors go to the log.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod activity;
mod downloads;
mod app;
mod audio;
mod brightness;
mod clock;
mod config;
mod dictation;
mod dock;
mod eq;
mod gfx;
mod island;
mod keys;
mod layout;
mod log;
mod media;
mod monitor;
mod settings;
mod saylo;
mod shell;
mod status;
mod tray;

fn main() {
    // The taskbar watchdog (see dock/taskbar.rs) is this same exe with a flag; it never starts the app.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(dock::GUARD_ARG) {
        if let Some(pid) = args.get(2).and_then(|p| p.parse().ok()) {
            dock::guard_taskbar(pid);
        }
        return;
    }
    // `--settings` opens the settings window, in the copy that's already running if there is one.
    let settings = args.iter().skip(1).any(|a| a == "--settings");
    // `--parent <pid>`: started by Saylo, which owns start-up and shutdown.
    let parent = args.iter().position(|a| a == "--parent").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok());
    if let Err(e) = app::run(settings, parent) {
        log::error(&format!("fatal: {e:?}"));
        std::process::exit(1);
    }
}
