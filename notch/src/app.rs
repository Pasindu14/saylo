//! Windows, input and state. Two top-level windows:
//! - the visual window: click-through, holds the Composition tree, sized for the largest state;
//! - the input window: invisible (alpha 1), sized to the current shape, so only the notch itself takes clicks.

use std::time::Instant;
use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::System::DispatcherQueueController;
use windows::UI::Composition::Compositor;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification, UnregisterPowerSettingNotification};
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_VOLUME_DOWN, VK_VOLUME_MUTE,
    VK_VOLUME_UP,
};
use windows::Win32::UI::Shell::{
    ABM_NEW, ABM_REMOVE, ABN_FULLSCREENAPP, APPBARDATA, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    SHAppBarMessage, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Interface, PCWSTR, Result, w};

use crate::activity::{Activity, Battery};
use crate::audio::{Audio, VOLUME_SCALE};
use crate::brightness::Brightness;
use crate::clock::{self, Clock};
use crate::config::{self, Config};
use crate::dock::Dock;
use crate::downloads::{self, Downloads, Finished};
use crate::eq::Analyzer;
use crate::gfx::Gfx;
use crate::island::Island;
use crate::keys::{self, KeyHook, WheelHook};
use crate::layout::{
    EAR, Metrics, OsdKind, Page, Pill, TrayHit, View, control_at, osd_bar_hit, osd_bar_value, page_arrow_at, page_dot_at, page_dots_hit, shape_for, tile_at,
    tray_hit, tray_pills, volume_bar,
};
use crate::log;
use crate::media::{Media, Snapshot};
use crate::monitor::Monitor;
use crate::saylo::{self, Phase};
use crate::settings::Settings;
use crate::shell::{self, Tray};
use crate::status::{self, TrayView};
use crate::tray::{self, TrayHost};

const WM_APP_MEDIA: u32 = WM_APP + 1;
const WM_APP_FOREGROUND: u32 = WM_APP + 2;
const WM_APP_TRAY: u32 = WM_APP + 3;
const WM_APP_APPBAR: u32 = WM_APP + 4;
const WM_APP_CONFIG: u32 = WM_APP + 5;
const WM_APP_VOLUME: u32 = WM_APP + 6;
const WM_APP_AUDIO_DEVICE: u32 = WM_APP + 7;
const WM_APP_VOLUME_KEY: u32 = WM_APP + 8;
const WM_APP_WHEEL: u32 = WM_APP + 9;
const WM_APP_STATS: u32 = WM_APP + 10;
const WM_APP_DOWNLOAD: u32 = WM_APP + 11;
const WM_APP_TRAY_ICONS: u32 = WM_APP + 12;
const WM_APP_NETWORK: u32 = WM_APP + 13;
/// Sent by a second copy started with `--settings`.
const WM_APP_OPEN_SETTINGS: u32 = WM_APP + 14;
// Lives in Win32_UI_Controls; not worth a whole feature for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;

const TIMER_CLOCK: usize = 1;
const TIMER_COLLAPSE: usize = 2;
const TIMER_CONFIG: usize = 3;
const TIMER_HOVER_OPEN: usize = 4;
const TIMER_OSD: usize = 5;
const TIMER_TOAST: usize = 6;
const TIMER_DEMO: usize = 7;
const TIMER_EQ: usize = 8;
const TIMER_RETRACT: usize = 9;
const TIMER_PEEK: usize = 10;
const TIMER_PILL: usize = 11;
const TIMER_TUCK: usize = 12;
/// Ticks the dictation view's clock while Saylo listens.
const TIMER_DICTATION: usize = 13;
const TUCK_SCROLL_END_MS: u32 = 110;
const TUCK_COMMIT: f32 = 0.65;
const TUCK_GRIP: f32 = 10.0;
/// Brightness change per scroll notch, in percent.
const BRIGHTNESS_STEP: i32 = 5;
/// After we set the brightness, the system's own reports lag behind; ignore them this long.
const BRIGHTNESS_SETTLE_MS: u64 = 700;
/// Dwell on the lip before the notch comes back, so flicking the pointer to the top edge doesn't pop it.
const PEEK_MS: u32 = 140;
/// Meter sampling for the live eq. Runs only while music plays and the bars are on screen.
const EQ_TICK_MS: u32 = 33;
const TOAST_LINGER_MS: u32 = 2600;
/// Downloads stay longer: they are there to be clicked.
const DOWNLOAD_LINGER_MS: u32 = 5000;
/// How long the slider stays after the last change.
const OSD_LINGER_MS: u32 = 1500;
/// Editors write a file in several steps; wait for them to finish before reloading.
const CONFIG_DEBOUNCE_MS: u32 = 150;
const HOVER_OPEN_MS: u32 = 220;
/// A touchpad swipe sends a burst of sideways scrolls; one page turn per swipe.
const PAGE_TURN_COOLDOWN_MS: u64 = 450;

const VISUAL_CLASS: PCWSTR = w!("NotchIsland.Visual");
const INPUT_CLASS: PCWSTR = w!("NotchIsland.Input");

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` against the app. Returns None when re-entered (e.g. from a nested modal loop), which callers
/// treat as "let Windows handle it".
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Runs `f` against the open settings window and the shared drawing device. None when it's closed or on re-entry.
pub(crate) fn with_settings<R>(f: impl FnOnce(&mut Settings, &Gfx) -> R) -> Option<R> {
    with_app(|a| a.settings.as_mut().map(|s| f(s, &a.gfx))).flatten()
}

/// Closes the settings window. The window is destroyed after the app state is let go, since destroying
/// it sends messages back to its own window procedure.
pub(crate) fn close_settings() {
    let closed = with_app(|a| a.settings.take()).flatten();
    drop(closed);
}

/// Opens the settings window on a page (see `settings::page_of`) once the caller has let go of the app state.
pub(crate) fn request_settings(page: Option<usize>) {
    let hwnd = HWND(MAIN_HWND.load(Ordering::Relaxed) as *mut _);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_OPEN_SETTINGS, WPARAM(page.map_or(0, |p| p + 1)), LPARAM(0));
    }
}

/// Runs `f` against the dock and the shared drawing device. None when the dock is off or on re-entry.
pub(crate) fn with_dock<R>(f: impl FnOnce(&mut Dock, &Gfx) -> R) -> Option<R> {
    with_app(|a| a.dock.as_mut().map(|d| f(d, &a.gfx))).flatten()
}

struct App {
    hwnd: HWND,
    input: HWND,
    /// Last rect given to `input`, so update() only moves the window when it changes.
    input_rect: (i32, i32, i32, i32),
    compositor: Compositor,
    target: DesktopWindowTarget,
    gfx: Gfx,
    island: Island,
    metrics: Metrics,
    config: Config,
    media: Media,
    tray: Option<Tray>,
    snap: Snapshot,
    clock: Clock,
    expanded: bool,
    hover: bool,
    tracking: bool,
    /// Fullscreen as reported by the shell's appbar notification (catches F11 without a focus change).
    fs_appbar: bool,
    /// Fullscreen as reported by SHQueryUserNotificationState on focus change.
    fs_query: bool,
    audio: Option<Audio>,
    key_hook: Option<KeyHook>,
    wheel_hook: Option<WheelHook>,
    osd: Option<(OsdKind, f32, bool)>,
    /// Last known screen brightness; None until the first report, which is the current value, not a change.
    brightness: Option<u32>,
    power: Vec<HPOWERNOTIFY>,
    battery: Battery,
    toast: Option<Activity>,
    /// Saylo is dictating: its session outranks everything but fullscreen hiding.
    dictation: Option<Dictating>,
    /// NOTCH_DEMO=1 plays every activity once, to preview them without unplugging anything.
    demo: Vec<Activity>,
    dragging: bool,
    tuck: Option<Tuck>,
    eq: Analyzer,
    eq_running: bool,
    /// Shrunk to the lip after a quiet spell (see `behavior.retract`).
    retracted: bool,
    monitor: Option<Monitor>,
    /// Which page the open notch shows.
    page: Page,
    stats_visible: bool,
    /// Sideways scroll accumulated towards a page turn, and when the last turn happened.
    page_scroll: (i32, u64),
    pill_running: bool,
    /// Started on first use: most sessions never set the brightness from here.
    brightness_ctl: Option<Brightness>,
    /// The brightness we last asked for, and when.
    brightness_target: Option<(u32, u64)>,
    /// Watches the Downloads folder while `activities.downloads` is on.
    downloads: Option<Downloads>,
    /// A file to open (or show in Explorer) once the input handler has let go of the app state:
    /// the shell can run a nested message loop (e.g. the "open with" dialog).
    launch: Option<Launch>,
    /// The bottom dock (`[dock]` in settings).
    dock: Option<Dock>,
    /// The settings window, while it's open.
    settings: Option<Settings>,
    /// Receives other apps' tray icons (`[tray]` in settings).
    tray_host: Option<TrayHost>,
    /// What the tray page shows, and the pill or tile under the pointer.
    tray_view: TrayView,
    tray_hover: Option<TrayHit>,
    _queue: DispatcherQueueController,
}

enum Launch {
    Open(std::path::PathBuf),
    Reveal(std::path::PathBuf),
}

impl Launch {
    fn run(self) {
        match self {
            Self::Open(path) => shell::open_download(&path),
            Self::Reveal(path) => shell::show_in_folder(&path),
        }
    }
}

enum Tuck {
    Drag { top: i32, distance: f32, moved: bool },
    Scroll(f32),
}

impl Tuck {
    fn progress(&self) -> f32 {
        match *self {
            Self::Drag { distance, .. } | Self::Scroll(distance) => distance,
        }
    }
}

/// `parent`: Saylo's process id when Saylo started this; the notch closes when Saylo does.
pub fn run(open_settings: bool, parent: Option<u32>) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _single = CreateMutexW(None, true, w!("Local\\NotchIsland.Singleton"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if open_settings && let Ok(running) = FindWindowW(VISUAL_CLASS, None) {
                // Let the running copy bring its window to the front.
                let mut pid = 0;
                GetWindowThreadProcessId(running, Some(&mut pid));
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
                let _ = PostMessageW(Some(running), WM_APP_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // Composition needs a dispatcher queue on the UI thread.
        let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })?;
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        register(instance, VISUAL_CLASS, Some(visual_proc))?;
        register(instance, INPUT_CLASS, Some(input_proc))?;
        Dock::register(instance)?;
        TrayHost::register(instance)?;
        Settings::register(instance)?;

        let config = Config::load(None);
        let metrics = Metrics::current(config.look.size);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            VISUAL_CLASS,
            w!("Notch Island"),
            WS_POPUP,
            metrics.win_x,
            metrics.win_y,
            metrics.win_w,
            metrics.win_h,
            None,
            None,
            Some(instance),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        let input = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            INPUT_CLASS,
            w!("Notch Island Input"),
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
        // Alpha 1 is invisible but still hit-testable; alpha 0 would let clicks fall through.
        SetLayeredWindowAttributes(input, COLORREF(0), 1, LWA_ALPHA)?;
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        if let Some(pid) = parent {
            saylo::follow_parent(pid, hwnd);
        }

        let compositor = Compositor::new()?;
        let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)?;
        let gfx = Gfx::new(&compositor)?;
        let island = Island::new(&compositor, &gfx, &metrics, &config)?;
        target.SetRoot(&island.root)?;
        let media = Media::start(hwnd, WM_APP_MEDIA);
        let tray = log::check("tray", Tray::add(hwnd, WM_APP_TRAY));
        config::watch(hwnd, WM_APP_CONFIG);
        if parent.is_some() {
            // Saylo starts the notch with itself; a second sign-in entry would race it.
        } else if shell::packaged() {
            shell::migrate_autostart();
        } else if shell::autostart_enabled() {
            // Keep the registry entry pointing at this exe if it has moved since it was enabled.
            shell::set_autostart(true);
        }

        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        // Registering as an appbar (without reserving space) gets us ABN_FULLSCREENAPP from the shell.
        let mut appbar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: WM_APP_APPBAR, ..Default::default() };
        SHAppBarMessage(ABM_NEW, &mut appbar);

        let audio = log::check("audio", Audio::new(hwnd, WM_APP_VOLUME, WM_APP_AUDIO_DEVICE));
        let mut power = Vec::new();
        let mut watch = vec![GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS];
        if Battery::has_battery() {
            watch.extend([GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING]);
        }
        for guid in &watch {
            if let Some(h) = log::check("power notifications", RegisterPowerSettingNotification(HANDLE(hwnd.0), guid, DEVICE_NOTIFY_WINDOW_HANDLE)) {
                power.push(h);
            }
        }

        let mut app = App {
            hwnd,
            input,
            input_rect: (0, 0, 0, 0),
            compositor,
            target,
            gfx,
            island,
            metrics,
            config,
            media,
            tray,
            snap: Snapshot::default(),
            clock: Clock::default(),
            expanded: false,
            hover: false,
            tracking: false,
            fs_appbar: false,
            fs_query: fullscreen_query(),
            audio,
            key_hook: None,
            wheel_hook: None,
            osd: None,
            brightness: None,
            power,
            battery: Battery::default(),
            toast: None,
            dictation: None,
            demo: if std::env::var_os("NOTCH_DEMO").is_some() {
                vec![
                    Activity::AudioDevice("Headphones (AirPods Pro)".into()),
                    Activity::LowBattery(18),
                    Activity::OnBattery(76),
                    Activity::Charging(76),
                    Activity::Download(Finished { path: downloads::folder().join("Notch Island demo.pdf"), bytes: 2_516_582 }),
                ]
            } else {
                Vec::new()
            },
            dragging: false,
            tuck: None,
            eq: Analyzer::default(),
            eq_running: false,
            retracted: false,
            monitor: None,
            page: Page::Media,
            stats_visible: false,
            page_scroll: (0, 0),
            pill_running: false,
            brightness_ctl: None,
            brightness_target: None,
            downloads: None,
            launch: None,
            dock: None,
            settings: None,
            tray_host: None,
            tray_view: TrayView::default(),
            tray_hover: None,
            _queue: queue,
        };
        app.sync_key_hook();
        app.sync_monitor();
        app.sync_downloads();
        app.sync_dock(false);
        app.sync_tray();
        if !app.demo.is_empty() {
            SetTimer(Some(hwnd), TIMER_DEMO, 1200, None);
        }
        app.tick_clock();
        app.redraw_media();
        app.update();
        app.arm_retract();
        if open_settings {
            app.open_settings();
        }
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SHAppBarMessage(ABM_REMOVE, &mut appbar);
        APP.with(|cell| {
            if let Some(a) = cell.borrow_mut().as_mut() {
                a.key_hook = None;
                a.wheel_hook = None;
                for p in a.power.drain(..) {
                    let _ = UnregisterPowerSettingNotification(p);
                }
            }
        });
        let _ = UnhookWinEvent(hook);
        APP.with(|cell| cell.borrow_mut().take());
        Ok(())
    }
}

struct Dictating {
    phase: Phase,
    /// When the mic opened, for the clock.
    since: Instant,
    /// The voice agent's current step, shown instead of the meter.
    label: Option<String>,
}

impl App {
    fn hidden(&self) -> bool {
        self.config.behavior.hide_in_fullscreen && (self.fs_appbar || self.fs_query)
    }

    fn view(&self) -> View {
        if self.hidden() {
            View::Hidden
        } else if self.dictation.is_some() {
            View::Dictation
        } else if self.osd.is_some() {
            View::Osd
        } else if self.toast.is_some() && !self.expanded && !self.toast_docked() {
            View::Toast
        } else if self.expanded {
            match self.page {
                Page::Stats if self.monitor.is_some() => View::Stats,
                Page::Tray if self.tray_host.is_some() => View::Tray,
                _ => View::Expanded,
            }
        } else if self.retracted {
            View::Lip
        } else if self.snap.active && (self.snap.playing || !self.pill_enabled()) {
            View::Compact
        } else if self.pill_enabled() {
            // Paused media lingers for hours in browsers; the readings are more useful than a stale title.
            View::IdleStats
        } else {
            View::Idle
        }
    }

    fn pill_enabled(&self) -> bool {
        self.config.monitor.pill && self.monitor.is_some()
    }

    fn hover_grow(&self) -> bool {
        self.hover && self.config.motion.hover_grow
    }

    fn can_dock_activity(&self) -> bool {
        self.metrics.dock_fits && self.snap.active && self.snap.playing
            && !(self.expanded && self.page != Page::Media)
    }

    /// The current activity sits in the dock beside the player rather than replacing the notch.
    fn toast_docked(&self) -> bool {
        self.toast.as_ref().is_some_and(|t| !t.actionable()) && self.can_dock_activity()
    }

    fn can_tuck(view: View) -> bool {
        matches!(view, View::Idle | View::IdleStats | View::Compact | View::Expanded | View::Stats | View::Tray)
    }

    fn update(&mut self) {
        let view = self.view();
        if self.tuck.is_some() && !Self::can_tuck(view) {
            self.clear_tuck();
        }
        let tuck = self.tuck.as_ref().map(Tuck::progress).filter(|&progress| progress > 0.0);
        keys::set_active(self.key_hook.is_some() && view != View::Hidden);
        self.sync_eq(view);
        self.sync_stats(view);
        self.sync_pill(view);
        log::check("show", self.island.show(view, self.hover_grow(), self.snap.active, tuck));
        let dock = self.toast_docked() && tuck.is_none() && matches!(view, View::Compact | View::Expanded);
        log::check("show dock", self.island.show_dock(dock));
        unsafe {
            if view == View::Hidden {
                let _ = ShowWindow(self.input, SW_HIDE);
                self.input_rect = (0, 0, 0, 0);
                return;
            }
            let rect = self.metrics.hit_rect(shape_for(view, self.hover_grow(), self.island.tray_apps()));
            // SetWindowPos on a topmost window costs ~1.5 ms; update() runs on every hover move.
            if rect != self.input_rect || !IsWindowVisible(self.input).as_bool() {
                let (x, y, w, h) = rect;
                let _ = SetWindowPos(self.input, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                self.input_rect = rect;
            }
        }
    }

    /// Wakes the UI for samples only while the monitor page is on screen; draws the latest one first.
    fn sync_stats(&mut self, view: View) {
        let Some(m) = &self.monitor else { return };
        let on = view == View::Stats;
        if on != self.stats_visible {
            self.stats_visible = on;
            m.set_visible(on);
            if on {
                self.on_stats();
            }
        }
    }

    fn on_stats(&mut self) {
        if let Some(s) = self.monitor.as_ref().and_then(Monitor::latest) {
            log::check("draw stats", self.island.draw_stats(&self.gfx, &s));
        }
    }

    /// Pill readings refresh on their own slow timer, only while the pill is on screen.
    fn sync_pill(&mut self, view: View) {
        let on = view == View::IdleStats;
        if on == self.pill_running {
            return;
        }
        self.pill_running = on;
        if on {
            self.tick_pill();
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PILL);
            }
        }
    }

    fn tick_pill(&mut self) {
        let stats = self.monitor.as_ref().and_then(Monitor::latest);
        let n = self.config.monitor.pill_refresh_s as usize;
        // The average over the refresh period, so a one-second spike doesn't sit there for five.
        let avg = |h: &[f32]| (!h.is_empty()).then(|| h[h.len().saturating_sub(n)..].iter().sum::<f32>() / h.len().min(n) as f32);
        let loads = stats.as_ref().map_or([None; 3], |s| {
            [s.cpu.and(avg(&s.hist_cpu)), avg(&s.hist_ram), s.gpu.and(avg(&s.hist_gpu))]
        });
        log::check("draw pill", self.island.draw_pill(&self.gfx, &self.clock, loads));
        // Retry soon if the sampler hasn't produced anything yet.
        let wait = if stats.is_some() { self.config.monitor.pill_refresh_s * 1000 } else { 1000 };
        unsafe { SetTimer(Some(self.hwnd), TIMER_PILL, wait, None) };
    }

    fn sync_downloads(&mut self) {
        let want = self.config.activities.downloads;
        if want && self.downloads.is_none() {
            self.downloads = log::check("downloads watch", Downloads::start(self.hwnd, WM_APP_DOWNLOAD));
        } else if !want {
            self.downloads = None;
        }
    }

    fn on_download(&mut self) {
        if let Some(done) = self.downloads.as_ref().and_then(Downloads::take) {
            if let Some(d) = &mut self.dock {
                d.on_download(&self.gfx);
            }
            log::debug(|| format!("download finished: {} ({} bytes)", done.path.display(), done.bytes));
            self.show_toast(Activity::Download(done));
        }
    }

    fn sync_monitor(&mut self) {
        self.monitor = self.config.monitor.enabled.then(|| Monitor::start(self.hwnd, WM_APP_STATS));
        self.stats_visible = false;
    }

    fn turn_page(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            if page == Page::Tray {
                self.refresh_tray(true);
            }
            self.update();
        }
    }

    /// The page `step` places along from the current one (+1 right, -1 left), staying within the pages.
    fn page_along(&self, step: i32) -> Page {
        let pages = self.island.pages();
        let at = pages.iter().position(|p| *p == self.page).unwrap_or(0) as i32;
        pages[(at + step).clamp(0, pages.len() as i32 - 1) as usize]
    }

    /// Starts or stops meter sampling so it only runs when someone can see the bars move.
    fn sync_eq(&mut self, view: View) {
        let want = self.island.live_eq()
            && self.snap.playing
            && self.audio.is_some()
            && matches!(view, View::Compact | View::Expanded);
        if want == self.eq_running {
            return;
        }
        self.eq_running = want;
        unsafe {
            if want {
                SetTimer(Some(self.hwnd), TIMER_EQ, EQ_TICK_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_EQ);
                self.eq.reset();
                log::check("eq rest", self.island.set_levels([crate::eq::FLOOR; crate::eq::BARS]));
            }
        }
    }

    fn tick_eq(&mut self) {
        let (l, r) = self.audio.as_ref().and_then(Audio::peaks).unwrap_or((0.0, 0.0));
        let levels = self.eq.step(l, r, EQ_TICK_MS as f32 / 1000.0);
        log::check("eq levels", self.island.set_levels(levels));
    }

    fn tick_clock(&mut self) {
        let (now, wait) = clock::now();
        if now != self.clock {
            self.clock = now;
            log::check("draw idle", self.island.draw_idle(&self.gfx, &self.clock));
            if self.pill_running {
                self.tick_pill();
            }
            if !self.snap.active {
                log::check("draw expanded", self.island.draw_expanded(&self.gfx, &self.snap, &self.clock));
            }
        }
        unsafe { SetTimer(Some(self.hwnd), TIMER_CLOCK, wait, None) };
    }

    fn redraw_media(&mut self) {
        log::check("draw cover", self.island.draw_cover(&self.gfx, &self.snap));
        log::check("draw compact", self.island.draw_compact(&self.gfx, &self.snap));
        log::check("draw expanded", self.island.draw_expanded(&self.gfx, &self.snap, &self.clock));
        let accent = self.config.accent().unwrap_or(self.snap.accent());
        log::check("eq", self.island.set_playing(self.snap.active, self.snap.playing, accent));
    }

    fn on_media(&mut self) {
        // NOTCH_NO_MEDIA=1 forces the idle look, handy when designing it with music playing.
        if let Some(snap) = self.media.take().filter(|_| std::env::var_os("NOTCH_NO_MEDIA").is_none()) {
            // Only a new track is worth un-retracting for. Play/pause flips constantly on autoplay feeds,
            // and progress or artwork refreshes arrive all the time.
            let news = snap.active && (snap.title != self.snap.title || snap.artist != self.snap.artist);
            self.snap = snap;
            self.redraw_media();
            if news {
                self.bring_back();
            }
            self.update();
        }
    }

    /// Rebuilds the visual tree. Needed when the monitor, DPI, size or look settings change.
    fn rebuild(&mut self, force: bool) {
        let m = Metrics::current(self.config.look.size);
        if m == self.metrics && !force {
            return;
        }
        self.metrics = m;
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), m.win_x, m.win_y, m.win_w, m.win_h, SWP_NOACTIVATE);
        }
        match Island::new(&self.compositor, &self.gfx, &m, &self.config) {
            Ok(island) => {
                self.island = island;
                log::check("set root", self.target.SetRoot(&self.island.root));
                log::check("draw idle", self.island.draw_idle(&self.gfx, &self.clock));
                self.redraw_media();
                if let Some((kind, value, muted)) = self.osd {
                    log::check("draw osd", self.island.set_osd(&self.gfx, kind, value, muted));
                }
                if let Some(act) = &self.toast {
                    log::check("draw toast", self.island.draw_toast(&self.gfx, act));
                }
                self.draw_tray();
                self.update();
            }
            Err(e) => log::error(&format!("rebuild: {e:?}")),
        }
    }

    fn reload_config(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CONFIG);
        }
        let next = Config::load(Some(&self.config));
        if let Some(s) = &mut self.settings {
            s.set_config(&self.gfx, &next);
        }
        if next == self.config {
            return;
        }
        let needs_rebuild = next.look != self.config.look
            || next.motion != self.config.motion
            || next.monitor != self.config.monitor
            || next.tray != self.config.tray;
        let monitor_changed = next.monitor != self.config.monitor;
        let dock_changed = next.dock != self.config.dock;
        let previous_dock = self.config.dock.clone();
        self.config = next;
        let pins_only = dock_changed && config::DockCfg { pinned: self.config.dock.pinned.clone(), ..previous_dock } == self.config.dock;
        if pins_only && self.dock.is_some() {
            // Pins edited (or dragged in the dock): update in place, no rebuild flash.
            if let Some(d) = &mut self.dock {
                d.set_pins(&self.gfx, &self.config.dock);
            }
        } else if dock_changed {
            self.sync_dock(true);
        } else if let Some(d) = &mut self.dock {
            d.set_suppressed(self.config.behavior.hide_in_fullscreen && (self.fs_appbar || self.fs_query));
        }
        if monitor_changed {
            self.sync_monitor();
        }
        self.sync_tray();
        self.bring_back();
        self.sync_key_hook();
        self.sync_downloads();
        if needs_rebuild {
            self.rebuild(true);
        } else {
            self.update();
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        if self.dragging {
            self.drag_to(x);
        }
        if self.osd.is_some() {
            self.linger_osd();
        }
        self.drag_tuck(y);
        self.hover_tray(x, y);
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.input,
                dwHoverTime: 0,
            };
            self.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_COLLAPSE);
            let _ = KillTimer(Some(self.hwnd), TIMER_RETRACT);
        }
        if !self.hover {
            self.hover = true;
            let wants_wheel = Self::can_tuck(self.view()) || self.retracted || (self.config.osd.scroll_volume && self.audio.is_some())
                || self.monitor.is_some()
                || self.brightness_controllable();
            if wants_wheel && self.wheel_hook.is_none() {
                self.wheel_hook = log::check("wheel hook", WheelHook::install(self.hwnd, self.input, WM_APP_WHEEL));
                log::debug(|| format!("wheel hook installed: {}", self.wheel_hook.is_some()));
            }
            if self.retracted {
                unsafe { SetTimer(Some(self.hwnd), TIMER_PEEK, PEEK_MS, None) };
            } else {
                self.hover_open();
            }
            self.update();
        }
    }

    fn on_mouse_leave(&mut self) {
        self.tracking = false;
        self.hover = false;
        if self.tray_hover.take().is_some() {
            self.draw_tray();
        }
        self.wheel_hook = None;
        log::debug(|| "mouse leave, wheel hook removed".into());
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_HOVER_OPEN);
            let _ = KillTimer(Some(self.hwnd), TIMER_PEEK);
            if self.expanded && !matches!(self.tuck, Some(Tuck::Drag { .. })) {
                SetTimer(Some(self.hwnd), TIMER_COLLAPSE, self.config.behavior.collapse_delay_ms.max(1), None);
            }
        }
        self.arm_retract();
        self.update();
    }

    fn on_timer(&mut self, id: usize) {
        if id == TIMER_EQ {
            return self.tick_eq();
        }
        unsafe {
            if id != TIMER_CLOCK {
                let _ = KillTimer(Some(self.hwnd), id);
            }
        }
        match id {
            TIMER_CLOCK => self.tick_clock(),
            TIMER_COLLAPSE => self.set_expanded(false),
            TIMER_HOVER_OPEN => self.set_expanded(true),
            TIMER_PILL if self.pill_running => self.tick_pill(),
            TIMER_PEEK if self.hover => {
                self.retracted = false;
                self.hover_open();
                self.update();
            }
            // The user is using it; leaving or collapsing re-arms the timer.
            TIMER_RETRACT if self.hover || self.expanded || self.dragging || self.tuck.is_some() || self.toast.is_some() || self.dictation.is_some() => {}
            TIMER_DICTATION if self.dictation.as_ref().is_some_and(|d| d.phase == Phase::Listening) => {
                self.draw_dictation();
                unsafe { SetTimer(Some(self.hwnd), TIMER_DICTATION, 1000, None) };
            }
            TIMER_RETRACT => {
                self.retracted = true;
                self.update();
            }
            TIMER_CONFIG => self.reload_config(),
            // Keep the slider while the pointer is on it; otherwise go back to what was there before.
            TIMER_OSD if self.hover || self.dragging => self.linger_osd(),
            TIMER_OSD => {
                self.osd = None;
                self.arm_retract();
                self.update();
            }
            TIMER_TUCK => self.finish_tuck(),
            TIMER_TOAST if self.hover && !self.toast_docked() => unsafe {
                SetTimer(Some(self.hwnd), TIMER_TOAST, TOAST_LINGER_MS, None);
            },
            TIMER_TOAST => {
                self.toast = None;
                self.arm_retract();
                self.update();
            }
            TIMER_DEMO => {
                if !self.demo.is_empty() {
                    let next = self.demo.remove(0);
                    self.show_toast(next);
                    unsafe { SetTimer(Some(self.hwnd), TIMER_DEMO, TOAST_LINGER_MS + 900, None) };
                }
            }
            _ => {}
        }
    }

    fn set_expanded(&mut self, on: bool) {
        if self.expanded != on {
            self.expanded = on;
            // With nothing playing the media page is just a clock: open on the monitor instead.
            if on && !self.snap.active && self.monitor.is_some() {
                self.page = Page::Stats;
            }
            if on {
                self.refresh_tray(true);
            }
            if !on {
                self.arm_retract();
            }
            self.update();
        }
    }

    fn hover_open(&self) {
        // Hovering a download pop-in is reaching for it, not asking to open the notch.
        let reaching = self.toast.as_ref().is_some_and(Activity::actionable) || self.dictation.is_some();
        if self.config.behavior.open_on_hover && !self.expanded && self.tuck.is_none() && !reaching {
            unsafe { SetTimer(Some(self.hwnd), TIMER_HOVER_OPEN, HOVER_OPEN_MS, None) };
        }
    }

    /// Starts (or restarts) the quiet-spell countdown to the lip.
    fn arm_retract(&self) {
        unsafe {
            if self.config.behavior.retract {
                SetTimer(Some(self.hwnd), TIMER_RETRACT, self.config.behavior.retract_after_ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_RETRACT);
            }
        }
    }

    /// Something worth seeing happened: show the full notch, then retract again later.
    /// A message from Saylo. True when the notch shows it, so Saylo can skip its own pill.
    fn on_saylo(&mut self, msg: saylo::Msg) -> bool {
        if !self.config.saylo.enabled {
            self.end_dictation();
            return false;
        }
        match msg {
            saylo::Msg::Show(phase) => {
                let now = Instant::now();
                let d = self.dictation.get_or_insert(Dictating { phase, since: now, label: None });
                // A new recording right after the last one finished processing restarts the clock.
                if phase == Phase::Listening && d.phase != Phase::Listening {
                    d.since = now;
                }
                if phase != Phase::Processing {
                    d.label = None;
                }
                d.phase = phase;
                unsafe {
                    if phase == Phase::Listening {
                        SetTimer(Some(self.hwnd), TIMER_DICTATION, 1000, None);
                    } else {
                        let _ = KillTimer(Some(self.hwnd), TIMER_DICTATION);
                    }
                }
                self.expanded = false;
                self.retracted = false;
                self.draw_dictation();
                self.update();
            }
            saylo::Msg::Label(text) => {
                if let Some(d) = &mut self.dictation {
                    d.label = (!text.is_empty()).then_some(text);
                    self.draw_dictation();
                }
            }
            saylo::Msg::Levels(levels) => {
                if self.view() == View::Dictation {
                    log::check("dictation levels", self.island.dictation().set_levels(&levels));
                }
            }
            saylo::Msg::Hide => self.end_dictation(),
        }
        !self.hidden()
    }

    fn draw_dictation(&self) {
        if let Some(d) = &self.dictation {
            log::check("dictation phase", self.island.dictation().set_phase(d.phase, d.label.is_some()));
            log::check("draw dictation", self.island.draw_dictation(&self.gfx, d.phase, d.label.as_deref(), d.since.elapsed()));
        }
    }

    fn end_dictation(&mut self) {
        if self.dictation.take().is_none() {
            return;
        }
        self.island.dictation().reset();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_DICTATION);
        }
        self.arm_retract();
        self.update();
    }

    fn bring_back(&mut self) {
        self.retracted = false;
        self.arm_retract();
    }

    fn on_click(&mut self, x: i32, y: i32) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_HOVER_OPEN);
        }
        if self.dragging {
            self.dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            return;
        }
        self.drag_tuck(y);
        if matches!(self.tuck, Some(Tuck::Drag { moved: true, .. })) {
            return self.finish_tuck();
        }
        if self.tuck.is_some() {
            self.clear_tuck();
            self.update();
        }
        if self.view() == View::Dictation {
            return;
        }
        if self.view() == View::Toast
            && let Some(Activity::Download(done)) = &self.toast
        {
            self.launch = Some(Launch::Open(done.path.clone()));
            return self.dismiss_toast();
        }
        if self.osd.is_some() || (self.toast.is_some() && !self.toast_docked()) {
            // A click off the track (or on an activity) dismisses it and opens the notch.
            self.osd = None;
            self.toast = None;
            return self.set_expanded(true);
        }
        if !self.expanded {
            return self.set_expanded(true);
        }
        // Input-window coords to notch coords (DIPs): the window starts one ear-width left of the body.
        let s = self.metrics.scale;
        let (lx, ly) = (x as f32 / s - EAR, y as f32 / s);
        let pages = self.island.pages().len();
        let height = shape_for(self.view(), false, self.island.tray_apps()).h;
        // The media buttons win where their round targets reach down into the arrow strip.
        let on_control = self.view() == View::Expanded && self.snap.active && control_at(lx, ly).is_some();
        if let Some(step) = page_arrow_at(lx, ly, height, pages).filter(|_| !on_control) {
            return self.turn_page(self.page_along(step));
        }
        if pages > 1 && page_dots_hit(lx, ly, height, pages) {
            let page = self.island.pages()[page_dot_at(lx, pages)];
            return self.turn_page(page);
        }
        if self.island.page_sliding() {
            return;
        }
        if self.view() == View::Stats {
            if tile_at(lx, ly).is_some() {
                shell::open_task_manager();
            }
            return self.set_expanded(false);
        }
        if self.view() == View::Tray {
            return match self.tray_hit(lx, ly) {
                Some(hit) => self.tray_click(hit, false, lx),
                None => self.set_expanded(false),
            };
        }
        match control_at(lx, ly).filter(|_| self.snap.active) {
            Some(c) => self.media.control(c),
            None => self.set_expanded(false),
        }
    }

    /// Right-click on a download pop-in shows the file in Explorer, and on a tray icon opens its menu.
    /// False: neither, show the app menu.
    fn on_right_click(&mut self, x: i32, y: i32) -> bool {
        if self.view() == View::Tray {
            let s = self.metrics.scale;
            let (lx, ly) = (x as f32 / s - EAR, y as f32 / s);
            if let Some(hit) = self.tray_hit(lx, ly) {
                self.tray_click(hit, true, lx);
                return true;
            }
        }
        if self.view() == View::Toast
            && let Some(Activity::Download(done)) = &self.toast
        {
            self.launch = Some(Launch::Reveal(done.path.clone()));
            self.dismiss_toast();
            return true;
        }
        false
    }

    fn dismiss_toast(&mut self) {
        self.toast = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TOAST);
        }
        self.arm_retract();
        self.update();
    }

    /// Creates, rebuilds or removes the dock to match settings.
    fn sync_dock(&mut self, rebuild: bool) {
        if rebuild || !self.config.dock.enabled {
            self.dock = None;
        }
        if self.config.dock.enabled && self.dock.is_none() {
            let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default();
            self.dock = log::check("dock", Dock::new(instance, &self.compositor, &self.gfx, &self.config.dock, self.hidden()));
        }
    }

    /// Starts or stops hosting tray icons to match settings.
    fn sync_tray(&mut self) {
        let want = self.config.tray.enabled;
        if want && self.tray_host.is_none() {
            let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default();
            self.tray_host = log::check("tray host", TrayHost::start(instance, self.hwnd, WM_APP_TRAY_ICONS));
        } else if !want && self.tray_host.is_some() {
            self.tray_host = None;
        }
        self.refresh_tray(self.expanded);
    }

    /// Refreshes the tray page. The network is looked up only when asked (opening the page); volume,
    /// battery and the icon list are cheap.
    fn refresh_tray(&mut self, network: bool) {
        let Some(host) = &self.tray_host else { return };
        if network {
            // The lookup is a COM call to another process, which COM refuses while a sent (input-synchronous)
            // message is being handled. Do it from our own queue instead.
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_NETWORK, WPARAM(0), LPARAM(0));
            }
        }
        self.tray_view.volume = self.audio.as_ref().and_then(Audio::get);
        self.tray_view.battery = status::battery();
        self.tray_view.apps = host.icons();
        log::debug(|| format!("tray: {:?}", self.tray_view.apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>()));
        if let Some(TrayHit::Tile(i)) = self.tray_hover
            && i >= self.tray_view.apps.len()
        {
            self.tray_hover = None;
        }
        self.draw_tray();
    }

    fn draw_tray(&mut self) {
        if self.tray_host.is_some() {
            log::check("draw tray", self.island.draw_tray(&self.gfx, &self.tray_view, self.tray_hover));
        }
    }

    fn on_tray_icons(&mut self) {
        if self.view() == View::Tray {
            let before = self.island.tray_apps();
            self.refresh_tray(false);
            if self.island.tray_apps() != before {
                self.update();
            }
        } else if let Some(h) = &self.tray_host {
            // Nothing on screen; just let the host know it may post again. The page refreshes when shown.
            drop(h.icons());
        }
    }

    fn tray_hit(&self, lx: f32, ly: f32) -> Option<TrayHit> {
        tray_hit(lx, ly, self.tray_view.battery.is_some(), self.tray_view.apps.len())
    }

    fn hover_tray(&mut self, x: i32, y: i32) {
        let s = self.metrics.scale;
        let over = if self.view() == View::Tray { self.tray_hit(x as f32 / s - EAR, y as f32 / s) } else { None };
        if over != self.tray_hover {
            self.tray_hover = over;
            self.draw_tray();
        }
    }

    /// `lx`: the click's notch-local x, for the volume bar.
    fn tray_click(&mut self, hit: TrayHit, right: bool, lx: f32) {
        match (hit, right) {
            (TrayHit::Tile(i), _) => {
                if let (Some(app), Some(h)) = (self.tray_view.apps.get(i), &self.tray_host) {
                    h.click(&app.key, right);
                }
            }
            (TrayHit::Pill(Pill::Volume), false) => {
                let Some(audio) = &self.audio else { return };
                let Some((_, x0, x1)) = tray_pills(self.tray_view.battery.is_some()).into_iter().find(|(p, ..)| *p == Pill::Volume) else { return };
                let (b0, b1) = volume_bar(x0, x1);
                if lx < b0 - 4.0 {
                    audio.toggle_mute();
                } else {
                    audio.set(((lx - b0) / (b1 - b0)).clamp(0.0, 1.0));
                }
            }
            (TrayHit::Pill(Pill::Notifications), false) => tray::open_notifications(),
            (TrayHit::Pill(_), false) => tray::open_quick_settings(),
            (TrayHit::Pill(pill), true) => tray::open_settings_page(match pill {
                Pill::Network => "ms-settings:network-status",
                Pill::Volume => "ms-settings:sound",
                Pill::Battery => "ms-settings:batterysaver",
                Pill::Notifications => "ms-settings:notifications",
            }),
        }
    }

    fn on_fullscreen_change(&mut self) {
        let was = self.hidden();
        self.fs_query = fullscreen_query();
        let hidden = self.hidden();
        if let Some(d) = &mut self.dock {
            d.set_suppressed(hidden);
        }
        if hidden != was {
            self.expanded = false;
            self.update();
        }
    }

    /// Notch-local DIP x from an input-window x. The input window starts one ear-width left of the body.
    fn local_x(&self, x: i32) -> f32 {
        x as f32 / self.metrics.scale - EAR
    }

    fn on_mouse_down(&mut self, x: i32, y: i32) {
        let draggable = match self.osd {
            Some((OsdKind::Volume, ..)) => self.audio.is_some(),
            Some((OsdKind::Brightness, ..)) => self.brightness_controllable(),
            None => false,
        };
        if draggable && osd_bar_hit(self.local_x(x)) {
            self.dragging = true;
            unsafe { SetCapture(self.input) };
            self.drag_to(x);
        } else if Self::can_tuck(self.view()) {
            self.clear_tuck();
            self.tuck = Some(Tuck::Drag { top: y, distance: 0.0, moved: false });
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HOVER_OPEN);
                let _ = KillTimer(Some(self.hwnd), TIMER_COLLAPSE);
                SetCapture(self.input);
            }
        }
    }

    fn drag_tuck(&mut self, y: i32) {
        if let Some(Tuck::Drag { top, distance, moved }) = &mut self.tuck {
            let rise = (*top - y) as f32 / self.metrics.scale;
            let travel = (*top as f32 / self.metrics.scale).clamp(9.0, 36.0);
            let progress = if rise > 3.0 { (rise / travel).min(1.0) } else { 0.0 };
            *moved |= progress > 0.0;
            if *distance != progress {
                *distance = progress;
                self.update();
            }
        }
    }

    fn clear_tuck(&mut self) {
        let was_drag = matches!(self.tuck.take(), Some(Tuck::Drag { .. }));
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TUCK);
            if was_drag && GetCapture() == self.input {
                let _ = ReleaseCapture();
            }
        }
    }

    fn finish_tuck(&mut self) {
        let commit = self.tuck.as_ref().is_some_and(|tuck| tuck.progress() >= TUCK_COMMIT);
        self.clear_tuck();
        if commit {
            self.expanded = false;
            self.retracted = true;
            self.toast = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_TOAST);
                let _ = KillTimer(Some(self.hwnd), TIMER_HOVER_OPEN);
                let _ = KillTimer(Some(self.hwnd), TIMER_PEEK);
            }
        } else if self.expanded && !self.hover {
            unsafe { SetTimer(Some(self.hwnd), TIMER_COLLAPSE, self.config.behavior.collapse_delay_ms.max(1), None) };
        }
        self.arm_retract();
        self.update();
    }

    fn on_capture_lost(&mut self) {
        self.dragging = false;
        if matches!(self.tuck, Some(Tuck::Drag { .. })) {
            self.clear_tuck();
            self.arm_retract();
            self.update();
        }
    }

    fn scroll_tuck(&mut self, delta: i16, screen_y: i32) -> bool {
        let y = (screen_y - self.metrics.win_y) as f32 / self.metrics.scale;
        let in_grip = (0.0..TUCK_GRIP).contains(&y);
        if self.retracted && in_grip && delta > 0 {
            return true;
        }
        let progress = match self.tuck {
            Some(Tuck::Scroll(progress)) => progress,
            None if delta > 0 && in_grip && Self::can_tuck(self.view()) => 0.0,
            _ => return false,
        };
        let progress = (progress + f32::from(delta) / (WHEEL_DELTA as f32 * 1.5)).clamp(0.0, 1.0);
        self.tuck = Some(Tuck::Scroll(progress));
        unsafe { SetTimer(Some(self.hwnd), TIMER_TUCK, TUCK_SCROLL_END_MS, None) };
        self.update();
        true
    }

    fn drag_to(&mut self, x: i32) {
        let v = osd_bar_value(self.local_x(x));
        match self.osd {
            Some((OsdKind::Volume, ..)) => {
                if let Some(a) = &self.audio {
                    a.set(v);
                }
            }
            Some((OsdKind::Brightness, ..)) => self.set_brightness((v * 100.0).round() as i32),
            None => {}
        }
    }

    /// A built-in panel reports its brightness; without one (desktops, lid closed) there's nothing to set.
    fn brightness_controllable(&self) -> bool {
        self.config.osd.brightness && self.brightness.is_some()
    }

    fn driving_brightness(&self) -> Option<u32> {
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        self.brightness_target.filter(|(_, at)| now.saturating_sub(*at) < BRIGHTNESS_SETTLE_MS).map(|(v, _)| v)
    }

    fn set_brightness(&mut self, percent: i32) {
        let percent = percent.clamp(0, 100) as u32;
        self.brightness_ctl.get_or_insert_with(Brightness::start).set(percent as u8);
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        self.brightness_target = Some((percent, now));
        // Show the target straight away; the panel catches up a moment later.
        self.show_osd(OsdKind::Brightness, percent as f32 / 100.0, false);
    }

    fn on_wheel(&mut self, delta: i16, horizontal: bool, screen_y: i32) {
        log::debug(|| format!("wheel {delta} horizontal={horizontal}"));
        if horizontal {
            return self.on_side_scroll(delta);
        }
        if delta == 0 {
            return;
        }
        // Ctrl+scroll sets the brightness, and so does any scroll while its slider is up.
        let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0;
        let on_slider = matches!(self.osd, Some((OsdKind::Brightness, ..)));
        if (ctrl || on_slider) && self.brightness_controllable() {
            let base = self.driving_brightness().or(self.brightness).unwrap_or(50) as i32;
            return self.set_brightness(base + BRIGHTNESS_STEP * delta.signum() as i32);
        }
        if !ctrl && self.osd.is_none() && self.scroll_tuck(delta, screen_y) {
            return;
        }
        if !self.config.osd.scroll_volume {
            return;
        }
        if let Some(a) = &self.audio {
            a.step(self.step() * delta.signum() as f32);
        }
    }

    /// Sideways scroll on the open notch turns the page: right for the monitor, left for media.
    fn on_side_scroll(&mut self, delta: i16) {
        if !self.expanded || self.island.pages().len() < 2 {
            return;
        }
        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        let (acc, last) = self.page_scroll;
        if now.saturating_sub(last) < PAGE_TURN_COOLDOWN_MS {
            return;
        }
        let acc = acc + delta as i32;
        if acc.abs() >= WHEEL_DELTA as i32 {
            self.page_scroll = (0, now);
            self.turn_page(self.page_along(if acc > 0 { 1 } else { -1 }));
        } else {
            self.page_scroll = (acc, last);
        }
    }

    fn step(&self) -> f32 {
        self.config.osd.step_percent as f32 / 100.0
    }

    fn on_volume_key(&mut self, vk: u16) {
        let Some(a) = &self.audio else { return };
        match vk {
            v if v == VK_VOLUME_UP.0 => a.step(self.step()),
            v if v == VK_VOLUME_DOWN.0 => a.step(-self.step()),
            v if v == VK_VOLUME_MUTE.0 => a.toggle_mute(),
            _ => {}
        }
    }

    fn on_volume(&mut self, level: f32, muted: bool) {
        log::debug(|| format!("volume event {level} muted={muted}"));
        // On the tray page the volume pill shows it; no slider over the page.
        if self.view() == View::Tray {
            return self.refresh_tray(false);
        }
        if self.config.osd.volume {
            self.show_osd(OsdKind::Volume, level, muted);
        }
    }

    fn on_brightness(&mut self, value: u32) {
        let changed = self.brightness.is_some_and(|b| b != value);
        self.brightness = Some(value);
        // While we're setting it, the slider already shows the target; late reports would make it jump back.
        if changed && self.config.osd.brightness && self.driving_brightness().is_none() {
            self.show_osd(OsdKind::Brightness, value as f32 / 100.0, false);
        }
    }

    fn show_osd(&mut self, kind: OsdKind, value: f32, muted: bool) {
        if self.hidden() {
            return;
        }
        log::check("draw osd", self.island.set_osd(&self.gfx, kind, value, muted));
        self.osd = Some((kind, value, muted));
        self.linger_osd();
        self.update();
    }

    fn show_toast(&mut self, act: Activity) {
        let dock = self.can_dock_activity() && !act.actionable();
        if self.hidden() || (self.expanded && !dock) {
            return;
        }
        log::check("draw toast", self.island.draw_toast(&self.gfx, &act));
        let linger = if act.actionable() { DOWNLOAD_LINGER_MS } else { TOAST_LINGER_MS };
        self.toast = Some(act);
        if dock {
            self.bring_back();
        }
        unsafe { SetTimer(Some(self.hwnd), TIMER_TOAST, linger, None) };
        self.update();
    }

    fn on_power_setting(&mut self, guid: &windows_core::GUID, value: u32) {
        if self.view() == View::Tray && *guid != GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS {
            self.refresh_tray(false);
        }
        let act = if *guid == GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS {
            return self.on_brightness(value.min(100));
        } else if *guid == GUID_ACDC_POWER_SOURCE {
            self.battery.on_source(value).filter(|_| self.config.activities.charging)
        } else if *guid == GUID_BATTERY_PERCENTAGE_REMAINING {
            self.battery.on_percent(value).filter(|_| self.config.activities.low_battery)
        } else {
            None
        };
        if let Some(act) = act {
            self.show_toast(act);
        }
    }

    fn on_audio_device(&mut self) {
        let Some(audio) = &mut self.audio else { return };
        audio.bind_default();
        let name = audio.device_name();
        if let (Some(name), true) = (name, self.config.activities.audio_device) {
            self.show_toast(Activity::AudioDevice(name));
        }
    }

    fn linger_osd(&self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_OSD, OSD_LINGER_MS, None) };
    }

    /// The hook exists only while the volume slider is enabled and there is an output device.
    fn sync_key_hook(&mut self) {
        let want = self.config.osd.volume && self.audio.is_some();
        if want && self.key_hook.is_none() {
            self.key_hook = log::check("volume key hook", KeyHook::install(self.hwnd, WM_APP_VOLUME_KEY));
        } else if !want {
            self.key_hook = None;
        }
        keys::set_active(self.key_hook.is_some() && !self.hidden());
    }

    fn open_settings(&mut self) {
        match &self.settings {
            Some(s) => s.focus(),
            None => {
                let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default();
                self.settings = log::check("settings window", Settings::open(instance, &self.compositor, &self.gfx, &self.config));
                if self.settings.is_none() {
                    // Never leave the user without a way in: the file still works.
                    shell::open_settings();
                }
            }
        }
    }

    fn on_menu_choice(&mut self, id: usize) {
        match id {
            shell::MENU_SETTINGS => self.open_settings(),
            shell::MENU_AUTOSTART => shell::set_autostart(!shell::autostart_enabled()),
            shell::MENU_QUIT => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => {}
        }
    }
}

fn fullscreen_query() -> bool {
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => state == QUNS_BUSY || state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE,
        Err(_) => false,
    }
}

pub(crate) unsafe fn register(instance: HINSTANCE, class: PCWSTR, proc: WNDPROC) -> Result<()> {
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: proc,
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: HBRUSH::default(),
        lpszClassName: class,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(windows_core::Error::from_thread());
    }
    Ok(())
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let hwnd = HWND(MAIN_HWND.load(Ordering::Relaxed) as *mut _);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_FOREGROUND, WPARAM(0), LPARAM(0));
    }
}

/// Opens what a click asked for, outside any app borrow (the shell may run a nested message loop).
fn launch_pending() {
    if let Some(launch) = with_app(|a| a.launch.take()).flatten() {
        launch.run();
    }
}

/// Shows the menu outside any app borrow (it runs a nested message loop), then applies the choice.
pub(crate) fn menu_from(owner: HWND) {
    let choice = shell::menu(owner);
    if choice != 0 {
        with_app(|a| a.on_menu_choice(choice));
    }
}

unsafe extern "system" fn visual_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_TIMER => with_app(|a| a.on_timer(wp.0)),
        WM_APP_MEDIA => with_app(App::on_media),
        WM_APP_VOLUME => with_app(|a| a.on_volume(wp.0 as f32 / VOLUME_SCALE, lp.0 != 0)),
        WM_APP_VOLUME_KEY => with_app(|a| a.on_volume_key(wp.0 as u16)),
        WM_APP_WHEEL => with_app(|a| a.on_wheel(wp.0 as u16 as i16, lp.0 & 1 != 0, (lp.0 >> 1) as i32)),
        WM_APP_STATS => with_app(App::on_stats),
        WM_APP_DOWNLOAD => with_app(App::on_download),
        WM_APP_TRAY_ICONS => with_app(App::on_tray_icons),
        WM_COPYDATA => {
            let text = unsafe { saylo::read(lp) };
            let shown = text.as_deref().and_then(saylo::parse).and_then(|m| with_app(|a| a.on_saylo(m))).unwrap_or(false);
            return LRESULT(shown as isize);
        }
        WM_APP_OPEN_SETTINGS => with_app(|a| {
            a.open_settings();
            if let (Some(s), Some(page)) = (&mut a.settings, wp.0.checked_sub(1)) {
                s.show_page(&a.gfx, page);
            }
        }),
        WM_APP_NETWORK => with_app(|a| {
            a.tray_view.net = status::network();
            a.draw_tray();
        }),
        WM_APP_AUDIO_DEVICE => with_app(App::on_audio_device),
        WM_POWERBROADCAST if wp.0 as u32 == PBT_POWERSETTINGCHANGE => with_app(|a| {
            let setting = unsafe { &*(lp.0 as *const POWERBROADCAST_SETTING) };
            if setting.DataLength >= 4 {
                let value = unsafe { std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32) };
                a.on_power_setting(&setting.PowerSetting, value);
            }
        }),
        WM_APP_FOREGROUND => with_app(App::on_fullscreen_change),
        WM_APP_APPBAR if wp.0 as u32 == ABN_FULLSCREENAPP => with_app(|a| {
            a.fs_appbar = lp.0 != 0;
            a.on_fullscreen_change();
        }),
        WM_APP_CONFIG => with_app(|a| unsafe {
            SetTimer(Some(a.hwnd), TIMER_CONFIG, CONFIG_DEBOUNCE_MS, None);
        }),
        WM_APP_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => with_app(|a| a.set_expanded(!a.expanded)),
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                menu_from(hwnd);
                Some(())
            }
            _ => Some(()),
        },
        WM_DISPLAYCHANGE | WM_DPICHANGED => with_app(|a| a.rebuild(false)),
        WM_SETTINGCHANGE => {
            with_app(|a| a.rebuild(false));
            None
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            Some(())
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => with_app(|a| {
            if let Some(t) = &a.tray {
                t.show();
            }
        }),
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32);
    let handled = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => with_app(|a| a.on_mouse_move(x, y)),
        WM_LBUTTONDOWN => with_app(|a| a.on_mouse_down(x, y)),
        WM_CAPTURECHANGED => with_app(App::on_capture_lost),
        WM_MOUSELEAVE => with_app(App::on_mouse_leave),
        WM_LBUTTONUP => {
            let r = with_app(|a| a.on_click(x, y));
            launch_pending();
            r
        }
        WM_RBUTTONUP => {
            if with_app(|a| a.on_right_click(x, y)) == Some(true) {
                launch_pending();
            } else {
                menu_from(hwnd);
            }
            Some(())
        }
        _ => None,
    };
    if handled.is_some() {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
