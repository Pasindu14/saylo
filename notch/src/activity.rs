//! Live activities: short pop-ins for system events (charger, low battery, audio device, downloads).

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use crate::downloads::Finished;

#[derive(Clone, Debug, PartialEq)]
pub enum Activity {
    Charging(u32),
    OnBattery(u32),
    LowBattery(u32),
    AudioDevice(String),
    Download(Finished),
}

impl Activity {
    /// A download is something to act on (open it, show it in its folder), so it never sits in the
    /// dock beside the player, which takes no clicks; it gets the full pop-in instead.
    pub fn actionable(&self) -> bool {
        matches!(self, Self::Download(_))
    }
}

/// Thresholds for the low-battery warning, highest first. Each fires once per discharge.
const LOW_LEVELS: [u32; 2] = [20, 10];

/// Tracks power state so only real changes produce an activity. The first report after
/// registering is the current state, not a change, so it is only recorded.
#[derive(Default)]
pub struct Battery {
    on_ac: Option<bool>,
    percent: Option<u32>,
    /// Lowest threshold already warned about during this discharge.
    warned: Option<u32>,
}

impl Battery {
    pub fn has_battery() -> bool {
        let mut st = SYSTEM_POWER_STATUS::default();
        // BatteryFlag 128 = no system battery (desktop).
        unsafe { GetSystemPowerStatus(&mut st) }.is_ok() && st.BatteryFlag != 128
    }

    fn current_percent() -> Option<u32> {
        let mut st = SYSTEM_POWER_STATUS::default();
        unsafe { GetSystemPowerStatus(&mut st) }.ok()?;
        (st.BatteryLifePercent <= 100).then_some(st.BatteryLifePercent as u32)
    }

    /// Power source report: 0 = AC, 1 = battery, 2 = short-term (UPS).
    pub fn on_source(&mut self, source: u32) -> Option<Activity> {
        let ac = source == 0;
        let prev = self.on_ac.replace(ac);
        if ac {
            self.warned = None;
        }
        if prev.is_none() || prev == Some(ac) {
            return None;
        }
        let pct = self.percent.or_else(Self::current_percent)?;
        Some(if ac { Activity::Charging(pct) } else { Activity::OnBattery(pct) })
    }

    pub fn on_percent(&mut self, pct: u32) -> Option<Activity> {
        let pct = pct.min(100);
        let first = self.percent.replace(pct).is_none();
        if first || self.on_ac != Some(false) {
            return None;
        }
        let level = LOW_LEVELS.iter().copied().filter(|&l| pct <= l).min()?;
        if self.warned.is_some_and(|w| w <= level) {
            return None;
        }
        self.warned = Some(level);
        Some(Activity::LowBattery(pct))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_reports_are_silent() {
        let mut b = Battery::default();
        assert_eq!(b.on_source(0), None);
        assert_eq!(b.on_percent(80), None);
    }

    #[test]
    fn plug_and_unplug_announce() {
        let mut b = Battery::default();
        b.on_source(1);
        b.on_percent(64);
        assert_eq!(b.on_source(0), Some(Activity::Charging(64)));
        assert_eq!(b.on_source(0), None);
        assert_eq!(b.on_source(1), Some(Activity::OnBattery(64)));
    }

    #[test]
    fn low_battery_warns_once_per_level() {
        let mut b = Battery::default();
        b.on_source(1);
        b.on_percent(25);
        assert_eq!(b.on_percent(21), None);
        assert_eq!(b.on_percent(20), Some(Activity::LowBattery(20)));
        assert_eq!(b.on_percent(19), None);
        assert_eq!(b.on_percent(10), Some(Activity::LowBattery(10)));
        assert_eq!(b.on_percent(9), None);
    }

    #[test]
    fn charging_resets_warnings_and_silences_them() {
        let mut b = Battery::default();
        b.on_source(1);
        b.on_percent(30);
        assert!(b.on_percent(18).is_some());
        b.on_source(0);
        assert_eq!(b.on_percent(17), None);
        b.on_source(1);
        assert_eq!(b.on_percent(16), Some(Activity::LowBattery(16)));
    }
}
