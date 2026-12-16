//! Turns two peak-meter readings into four lively bar heights.
//! The Windows peak meter gives loudness, not a spectrum, so each bar gets its own character:
//! outer bars follow the left/right channels, inner bars the mix, each with a slow wobble at its
//! own rate. Fast attack and slower release make it read as rhythm rather than noise.

pub const BARS: usize = 4;
/// Bar scale at silence, matching the paused look.
pub const FLOOR: f32 = 0.3;

const DB_RANGE: f32 = 48.0;
const ATTACK: f32 = 0.7;
const RELEASE: f32 = 0.22;
/// (wobble rate in rad/s, phase) per bar, chosen to never line up.
const WOBBLE: [(f32, f32); BARS] = [(9.1, 0.0), (13.7, 1.3), (11.3, 2.1), (7.9, 0.7)];

#[derive(Default)]
pub struct Analyzer {
    levels: [f32; BARS],
    t: f32,
}

impl Analyzer {
    /// `left`/`right` are linear peaks (0..1) since the last call; `dt` is seconds elapsed.
    /// Returns bar scales in FLOOR..=1.
    pub fn step(&mut self, left: f32, right: f32, dt: f32) -> [f32; BARS] {
        self.t += dt.clamp(0.0, 0.2);
        let loud = |p: f32| ((20.0 * p.max(1e-6).log10() + DB_RANGE) / DB_RANGE).clamp(0.0, 1.0);
        let (l, r) = (loud(left), loud(right));
        let mid = (l + r) / 2.0;
        let source = [l, mid, mid, r];

        let mut out = [FLOOR; BARS];
        for i in 0..BARS {
            let (rate, phase) = WOBBLE[i];
            let wobble = 0.72 + 0.28 * (self.t * rate + phase).sin();
            let target = source[i] * wobble;
            let k = if target > self.levels[i] { ATTACK } else { RELEASE };
            self.levels[i] += (target - self.levels[i]) * k;
            out[i] = FLOOR + (1.0 - FLOOR) * self.levels[i].clamp(0.0, 1.0);
        }
        out
    }

    pub fn reset(&mut self) {
        self.levels = [0.0; BARS];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_sits_on_the_floor() {
        let mut a = Analyzer::default();
        for _ in 0..30 {
            assert!(a.step(0.0, 0.0, 0.033).iter().all(|&v| (v - FLOOR).abs() < 1e-4));
        }
    }

    #[test]
    fn loud_audio_lifts_every_bar_and_stays_in_range() {
        let mut a = Analyzer::default();
        let mut last = [0.0; BARS];
        for _ in 0..30 {
            last = a.step(0.9, 0.9, 0.033);
            assert!(last.iter().all(|&v| (FLOOR..=1.0).contains(&v)));
        }
        assert!(last.iter().all(|&v| v > 0.6), "{last:?}");
    }

    #[test]
    fn release_is_slower_than_attack() {
        let mut a = Analyzer::default();
        let up = a.step(0.9, 0.9, 0.033)[0];
        for _ in 0..20 {
            a.step(0.9, 0.9, 0.033);
        }
        let peak = a.step(0.9, 0.9, 0.033)[0];
        let down = a.step(0.0, 0.0, 0.033)[0];
        assert!(up - FLOOR > (peak - down) * 1.5, "attack {up}, drop {peak} -> {down}");
    }
}
