//! What the dock shows: pinned apps first, in settings order, then running apps that aren't pinned.
//! Every open window belongs to exactly one tile. Pure logic, unit tested.

/// Built-in buttons that open parts of the shell rather than an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    Start,
    Search,
    TaskView,
    /// The Downloads stack: a click fans out the latest files.
    Downloads,
}

impl Special {
    pub const ALL: [(Special, &'static str, &'static str); 4] = [
        (Special::Start, "@start", "Start"),
        (Special::Search, "@search", "Search"),
        (Special::TaskView, "@taskview", "Task View"),
        (Special::Downloads, "@downloads", "Downloads"),
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, tag, _)| raw.eq_ignore_ascii_case(tag)).map(|(s, ..)| *s)
    }

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(s, ..)| *s == self).map_or("", |(_, _, n)| n)
    }
}

/// How a pin names its app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Full path to an .exe, lower-cased for matching.
    Exe(String),
    /// AppUserModelID, as listed in shell:AppsFolder (Store apps, packaged apps, Settings).
    Aumid(String),
    /// A shortcut: launched as is (it may carry arguments, like a browser web app), matched by the app ID
    /// stored in it or else by its target executable.
    Link { path: String, aumid: Option<String>, exe: Option<String> },
    /// A shell place opened as is: This PC, Recycle Bin, a folder. It never owns windows; the
    /// Explorer window it opens belongs to Explorer's tile.
    Shell(String),
    Special(Special),
}

impl Target {
    /// What ShellExecute opens to start the app.
    pub fn launch(&self) -> Option<String> {
        match self {
            Self::Exe(path) | Self::Link { path, .. } | Self::Shell(path) => Some(path.clone()),
            Self::Aumid(id) => Some(format!("shell:AppsFolder\\{id}")),
            Self::Special(_) => None,
        }
    }

    fn aumid(&self) -> Option<&str> {
        match self {
            Self::Aumid(id) | Self::Link { aumid: Some(id), .. } => Some(id),
            _ => None,
        }
    }

    fn exe(&self) -> Option<&str> {
        match self {
            Self::Exe(path) | Self::Link { aumid: None, exe: Some(path), .. } => Some(path),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub target: Target,
    /// The entry as written in settings, so it can be written back unchanged.
    pub raw: String,
}

/// One open top-level window, already filtered to the ones a taskbar would show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win {
    pub hwnd: isize,
    pub aumid: Option<String>,
    pub exe: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    /// Stable identity across rescans: visuals and icons are keyed by it.
    pub key: String,
    /// Index into the pins, for pinned tiles.
    pub pin: Option<usize>,
    pub special: Option<Special>,
    /// The app's windows, topmost first.
    pub windows: Vec<isize>,
    /// What to open for a new window or when the tile has none.
    pub launch: Option<String>,
    /// Shell parsing names to try, in order, for the icon.
    pub icon: Vec<String>,
    /// Short name, until the shell's display name arrives.
    pub label: String,
    /// App ID and executable of a running app, to pin it.
    pub aumid: Option<String>,
    pub exe: Option<String>,
}

impl Tile {
    pub fn pinned(&self) -> bool {
        self.pin.is_some()
    }
}

fn eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub fn file_stem(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_string()
}

fn label_of(target: &Target) -> String {
    match target {
        Target::Exe(path) | Target::Link { path, .. } => file_stem(path),
        // "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App" -> "WindowsTerminal"
        Target::Aumid(id) => {
            let family = id.split('!').next().unwrap_or(id);
            let name = family.split('_').next().unwrap_or(family);
            name.rsplit('.').next().unwrap_or(name).to_string()
        }
        // Placeholder until the shell's display name ("This PC") arrives.
        Target::Shell(path) => {
            let name = path.trim_end_matches(['\\', '/']);
            let name = name.rsplit(['\\', '/', ':']).next().unwrap_or(name);
            name.strip_suffix("Folder").filter(|n| !n.is_empty()).unwrap_or(name).to_string()
        }
        Target::Special(s) => s.name().to_string(),
    }
}

/// Which pin a window belongs to: an exact app ID match wins, then the same executable.
fn pin_for(pins: &[Pin], w: &Win) -> Option<usize> {
    let by_id = w.aumid.as_deref().and_then(|id| pins.iter().position(|p| p.target.aumid().is_some_and(|a| eq(a, id))));
    by_id.or_else(|| w.exe.as_deref().and_then(|exe| pins.iter().position(|p| p.target.exe().is_some_and(|e| eq(e, exe)))))
}

/// Builds the tile list. `order` remembers where each unpinned app sits, so running apps keep their
/// place instead of reshuffling with window z-order.
pub fn tiles(pins: &[Pin], wins: &[Win], order: &mut Vec<String>) -> Vec<Tile> {
    let mut out: Vec<Tile> = pins
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let launch = p.target.launch();
            let special = match p.target {
                Target::Special(s) => Some(s),
                _ => None,
            };
            Tile {
                key: format!("pin:{}", p.raw.to_ascii_lowercase()),
                pin: Some(i),
                special,
                windows: Vec::new(),
                icon: launch.iter().cloned().collect(),
                launch,
                label: label_of(&p.target),
                aumid: None,
                exe: None,
            }
        })
        .collect();

    let mut running: Vec<Tile> = Vec::new();
    for w in wins {
        if let Some(i) = pin_for(pins, w) {
            out[i].windows.push(w.hwnd);
            continue;
        }
        let key = match (&w.aumid, &w.exe) {
            (Some(id), _) => format!("app:{}", id.to_ascii_lowercase()),
            (None, Some(exe)) => format!("exe:{}", exe.to_ascii_lowercase()),
            (None, None) => continue,
        };
        if let Some(t) = running.iter_mut().find(|t| t.key == key) {
            t.windows.push(w.hwnd);
            continue;
        }
        let mut icon = Vec::new();
        if let Some(id) = &w.aumid {
            icon.push(format!("shell:AppsFolder\\{id}"));
        }
        if let Some(exe) = &w.exe {
            icon.push(exe.clone());
        }
        let label = match (&w.aumid, &w.exe) {
            (_, Some(exe)) => file_stem(exe),
            (Some(id), None) => label_of(&Target::Aumid(id.clone())),
            (None, None) => String::new(),
        };
        // Packaged apps can't be started from their exe; everything else can.
        let launch = match (&w.aumid, &w.exe) {
            (_, Some(exe)) if !exe.contains("\\windowsapps\\") => Some(exe.clone()),
            (Some(id), _) => Some(format!("shell:AppsFolder\\{id}")),
            _ => None,
        };
        running.push(Tile { key, pin: None, special: None, windows: vec![w.hwnd], launch, icon, label, aumid: w.aumid.clone(), exe: w.exe.clone() });
    }

    // Keep keys of apps that just closed only while something else still refers to them.
    order.retain(|k| running.iter().any(|t| &t.key == k));
    for t in &running {
        if !order.contains(&t.key) {
            order.push(t.key.clone());
        }
    }
    running.sort_by_key(|t| order.iter().position(|k| k == &t.key));
    out.extend(running);
    out
}

/// Where a dragged tile lands. `keys` is the current order (pinned first), `pinned` how many are pinned,
/// `from` the dragged tile's index and `to` the index it is dropped at, counted without it.
/// Returns the new order and the new pinned count. A drop right on the boundary keeps the tile's kind.
pub fn rearrange(keys: &[String], pinned: usize, from: usize, to: usize) -> (Vec<String>, usize) {
    let was_pinned = from < pinned;
    let mut rest: Vec<String> = keys.to_vec();
    let moved = rest.remove(from);
    let others_pinned = pinned - usize::from(was_pinned);
    let to = to.min(rest.len());
    let now_pinned = to < others_pinned || (to == others_pinned && was_pinned);
    rest.insert(to, moved);
    (rest, others_pinned + usize::from(now_pinned))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: isize, aumid: Option<&str>, exe: Option<&str>) -> Win {
        Win { hwnd, aumid: aumid.map(Into::into), exe: exe.map(Into::into) }
    }

    fn pin(target: Target, raw: &str) -> Pin {
        Pin { target, raw: raw.into() }
    }

    fn pins() -> Vec<Pin> {
        vec![
            pin(Target::Exe(r"c:\windows\explorer.exe".into()), "explorer.exe"),
            pin(Target::Aumid("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()), "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        ]
    }

    #[test]
    fn windows_join_their_pin() {
        let wins = [
            win(1, None, Some(r"C:\Windows\explorer.exe")),
            win(2, Some("microsoft.windowsterminal_8wekyb3d8bbwe!app"), Some(r"c:\program files\windowsapps\terminal\windowsterminal.exe")),
            win(3, None, Some(r"C:\Windows\Explorer.EXE")),
        ];
        let t = tiles(&pins(), &wins, &mut Vec::new());
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].windows, vec![1, 3]);
        assert_eq!(t[1].windows, vec![2]);
        assert_eq!(t[1].label, "WindowsTerminal");
    }

    #[test]
    fn shortcuts_match_by_their_app_id_first() {
        let pins = vec![
            pin(
                Target::Link { path: r"c:\yt.lnk".into(), aumid: Some("Vivaldi._crx_abc".into()), exe: Some(r"c:\vivaldi_proxy.exe".into()) },
                r"c:\yt.lnk",
            ),
            pin(Target::Exe(r"c:\vivaldi.exe".into()), "vivaldi.exe"),
        ];
        let wins = [win(1, Some("Vivaldi._crx_abc"), Some(r"c:\vivaldi.exe")), win(2, None, Some(r"c:\vivaldi.exe"))];
        let t = tiles(&pins, &wins, &mut Vec::new());
        assert_eq!(t[0].windows, vec![1], "the web app window goes to the web app");
        assert_eq!(t[1].windows, vec![2], "the browser keeps its own windows");
        assert_eq!(t[0].launch.as_deref(), Some(r"c:\yt.lnk"));
    }

    #[test]
    fn unpinned_apps_group_and_keep_their_order() {
        let mut order = Vec::new();
        let a = win(10, None, Some(r"c:\apps\code.exe"));
        let b = win(11, Some("Chrome"), Some(r"c:\apps\chrome.exe"));
        let a2 = win(12, None, Some(r"c:\apps\code.exe"));
        let t = tiles(&[], &[a.clone(), b.clone(), a2.clone()], &mut order);
        assert_eq!(t.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["code", "chrome"]);
        assert_eq!(t[0].windows, vec![10, 12]);
        assert_eq!(t[1].icon[0], "shell:AppsFolder\\Chrome");
        // Chrome comes to the front: z-order changes, tile order doesn't.
        let t = tiles(&[], &[b, a, a2], &mut order);
        assert_eq!(t[0].label, "code");
    }

    #[test]
    fn packaged_apps_relaunch_through_their_app_id() {
        let w = win(1, Some("Claude_pzs8sxrjxfjjc!Claude"), Some(r"c:\program files\windowsapps\claude_1\app\claude.exe"));
        let t = tiles(&[], &[w], &mut Vec::new());
        assert_eq!(t[0].launch.as_deref(), Some("shell:AppsFolder\\Claude_pzs8sxrjxfjjc!Claude"));
        let w = win(2, Some("Chrome"), Some(r"c:\chrome.exe"));
        assert_eq!(tiles(&[], &[w], &mut Vec::new())[0].launch.as_deref(), Some(r"c:\chrome.exe"));
    }

    #[test]
    fn closed_apps_leave_and_come_back_at_the_end() {
        let mut order = Vec::new();
        let a = win(1, None, Some(r"c:\a.exe"));
        let b = win(2, None, Some(r"c:\b.exe"));
        tiles(&[], &[a.clone(), b.clone()], &mut order);
        tiles(&[], &[b.clone()], &mut order);
        let t = tiles(&[], &[a, b], &mut order);
        assert_eq!(t[0].label, "b");
    }

    #[test]
    fn pins_stay_without_windows() {
        let mut p = pins();
        p.push(pin(Target::Special(Special::Start), "@start"));
        let t = tiles(&p, &[], &mut Vec::new());
        assert_eq!(t.len(), 3);
        assert!(t.iter().all(|t| t.pinned() && t.windows.is_empty()));
        assert_eq!(t[1].launch.as_deref(), Some("shell:AppsFolder\\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
        assert_eq!((t[2].special, t[2].launch.clone(), t[2].label.as_str()), (Some(Special::Start), None, "Start"));
    }

    #[test]
    fn shell_places_launch_as_is_and_own_no_windows() {
        let pins = vec![pin(Target::Shell("shell:MyComputerFolder".into()), "@thispc"), pin(Target::Exe(r"c:\windows\explorer.exe".into()), "explorer.exe")];
        let wins = vec![Win { hwnd: 1, aumid: None, exe: Some(r"c:\windows\explorer.exe".into()) }];
        let t = tiles(&pins, &wins, &mut Vec::new());
        assert_eq!((t[0].launch.as_deref(), t[0].label.as_str(), t[0].windows.len()), (Some("shell:MyComputerFolder"), "MyComputer", 0));
        assert_eq!(t[1].windows, vec![1]);
    }

    #[test]
    fn rearranging_moves_and_pins() {
        let keys: Vec<String> = ["a", "b", "c", "x", "y"].map(String::from).to_vec();
        // Pinned a, b, c; running x, y.
        assert_eq!(rearrange(&keys, 3, 0, 2), (["b", "c", "a", "x", "y"].map(String::from).to_vec(), 3));
        // Running x dragged in front of c: pinned.
        assert_eq!(rearrange(&keys, 3, 3, 2), (["a", "b", "x", "c", "y"].map(String::from).to_vec(), 4));
        // Pinned c dragged past x: unpinned.
        assert_eq!(rearrange(&keys, 3, 2, 3), (["a", "b", "x", "c", "y"].map(String::from).to_vec(), 2));
        // On the boundary each keeps its kind.
        assert_eq!(rearrange(&keys, 3, 2, 2).1, 3);
        assert_eq!(rearrange(&keys, 3, 3, 3).1, 3);
    }
}
