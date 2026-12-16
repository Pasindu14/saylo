//! The system status the taskbar used to show next to its tray icons: network, battery.
//! Read on demand (when the notch opens), never polled.

use windows::Networking::Connectivity::{ConnectionProfile, NetworkConnectivityLevel, NetworkInformation};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

#[derive(Clone, Debug, PartialEq)]
pub enum Net {
    /// Signal 0 to 5 bars, the network name, and whether it reaches the internet.
    Wifi { bars: u8, name: String, internet: bool },
    Wired { name: String, internet: bool },
    Offline,
}

impl Net {
    /// Title and subtitle for the network pill.
    pub fn lines(&self) -> (String, &'static str) {
        match self {
            Self::Wifi { name, internet, .. } | Self::Wired { name, internet } => (name.clone(), if *internet { "Connected" } else { "No internet" }),
            Self::Offline => ("Offline".into(), "Not connected"),
        }
    }
}

/// The connection Windows uses for the internet (the same one the taskbar icon shows).
pub fn network() -> Net {
    // The internet profile is sometimes missing in a long-running process even while connected;
    // then take the best-connected profile from the full list.
    let level_of = |p: &ConnectionProfile| p.GetNetworkConnectivityLevel().unwrap_or(NetworkConnectivityLevel::None);
    let profile = NetworkInformation::GetInternetConnectionProfile().ok().or_else(|| {
        let all = NetworkInformation::GetConnectionProfiles().ok()?;
        all.into_iter().max_by_key(|p| level_of(p).0)
    });
    let Some(profile) = profile else { return Net::Offline };
    let level = level_of(&profile);
    if level == NetworkConnectivityLevel::None {
        return Net::Offline;
    }
    let internet = level == NetworkConnectivityLevel::InternetAccess;
    let name = profile.ProfileName().map(|n| n.to_string_lossy()).unwrap_or_default();
    if profile.IsWlanConnectionProfile().unwrap_or(false) {
        let bars = profile.GetSignalBars().ok().and_then(|b| b.Value().ok()).unwrap_or(5);
        Net::Wifi { bars, name, internet }
    } else {
        let name = if name.is_empty() { "Ethernet".into() } else { name };
        Net::Wired { name, internet }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Power {
    pub percent: u32,
    pub charging: bool,
}

impl Power {
    pub fn subtitle(&self) -> &'static str {
        match (self.charging, self.percent >= 100) {
            (true, true) => "Full",
            (true, false) => "Charging",
            (false, _) => "On battery",
        }
    }
}

/// None on a desktop without a battery.
pub fn battery() -> Option<Power> {
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut st) }.ok()?;
    // 128 = no system battery, 255 = unknown.
    if st.BatteryFlag == 128 || st.BatteryFlag == 255 || st.BatteryLifePercent > 100 {
        return None;
    }
    Some(Power { percent: st.BatteryLifePercent as u32, charging: st.ACLineStatus == 1 })
}

/// Everything the tray page shows.
pub struct TrayView {
    pub net: Net,
    /// Level and mute, when there is an output device.
    pub volume: Option<(f32, bool)>,
    pub battery: Option<Power>,
    pub apps: Vec<crate::tray::Entry>,
}

impl Default for TrayView {
    fn default() -> Self {
        Self { net: Net::Offline, volume: None, battery: None, apps: Vec::new() }
    }
}
