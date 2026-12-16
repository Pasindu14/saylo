//! Dock layout and magnification, in DIPs, x measured from the dock's centre.
//!
//! Each slot j at base centre `c_j` grows by `e_j = (mag - 1) * icon * bump((px - c_j) / range)`.
//! Slots keep their gaps, so the magnified centre is `c_j + sum(e_k, k < j) + e_j / 2 - T / 2`,
//! with `T` the total growth: the shelf widens evenly on both sides. The compositor evaluates the
//! same formula every frame (see `visual.rs`); this copy does hit-testing and sizes the input window.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Icon,
    /// Thin divider between pinned and running apps. Never grows.
    Separator,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geom {
    pub icon: f32,
    /// Size multiplier under the pointer; 1.0 turns magnification off.
    pub mag: f32,
}

/// Smooth bump: 1 at the centre, 0 from one range away.
pub fn bump(d: f32) -> f32 {
    ((d.clamp(-1.0, 1.0) * std::f32::consts::PI).cos() + 1.0) * 0.5
}

impl Geom {
    pub fn gap(&self) -> f32 {
        (self.icon * 0.16).round()
    }
    pub fn pad_x(&self) -> f32 {
        (self.icon * 0.2).round()
    }
    pub fn pad_top(&self) -> f32 {
        (self.icon * 0.16).round()
    }
    /// Room under the icons for the running dot.
    pub fn pad_bottom(&self) -> f32 {
        (self.icon * 0.27).round()
    }
    pub fn shelf_h(&self) -> f32 {
        self.pad_top() + self.icon + self.pad_bottom()
    }
    pub fn radius(&self) -> f32 {
        (self.shelf_h() * 0.3).round()
    }
    /// How far the pointer's influence reaches: about two neighbours either side.
    pub fn range(&self) -> f32 {
        3.0 * (self.icon + self.gap())
    }
    /// Growth of the slot right under the pointer.
    pub fn grow(&self) -> f32 {
        (self.mag - 1.0) * self.icon
    }

    pub fn width(&self, slot: Slot) -> f32 {
        match slot {
            Slot::Icon => self.icon,
            Slot::Separator => (self.icon * 0.3).round(),
        }
    }

    /// Base centres of each slot and the shelf width, with nothing magnified.
    pub fn centers(&self, slots: &[Slot]) -> (Vec<f32>, f32) {
        let gap = self.gap();
        let inner: f32 = slots.iter().map(|s| self.width(*s)).sum::<f32>() + gap * slots.len().saturating_sub(1) as f32;
        let total = inner + 2.0 * self.pad_x();
        let mut x = -inner / 2.0;
        let centers = slots
            .iter()
            .map(|s| {
                let w = self.width(*s);
                let c = x + w / 2.0;
                x += w + gap;
                c
            })
            .collect();
        (centers, total)
    }

    /// Growth of one slot with the pointer at `px`, fully hovered.
    pub fn extra(&self, slot: Slot, center: f32, px: f32) -> f32 {
        match slot {
            Slot::Icon => self.grow() * bump((px - center) / self.range()),
            Slot::Separator => 0.0,
        }
    }

    /// Magnified (centre, width) of every slot, and the total growth, with the pointer at `px`.
    pub fn layout(&self, slots: &[Slot], px: f32) -> (Vec<(f32, f32)>, f32) {
        let (centers, _) = self.centers(slots);
        let extras: Vec<f32> = slots.iter().zip(&centers).map(|(s, c)| self.extra(*s, *c, px)).collect();
        let total: f32 = extras.iter().sum();
        let mut before = 0.0;
        let out = slots
            .iter()
            .zip(centers.iter().zip(&extras))
            .map(|(s, (c, e))| {
                let r = (c + before + e / 2.0 - total / 2.0, self.width(*s) + e);
                before += e;
                r
            })
            .collect();
        (out, total)
    }

    /// The most magnification widens the dock, wherever the pointer is along it (sampled every 2 DIPs).
    pub fn max_growth(&self, slots: &[Slot]) -> f32 {
        let (_, width) = self.centers(slots);
        let reach = width / 2.0 + self.range();
        let steps = reach.ceil() as i32;
        (0..=steps).map(|i| self.layout(slots, -reach + i as f32 * 2.0).1).fold(0.0, f32::max)
    }

    /// The icon slot under `x` with the pointer there. Gaps belong half to each neighbour.
    pub fn hit(&self, slots: &[Slot], x: f32) -> Option<usize> {
        let (boxes, _) = self.layout(slots, x);
        let half_gap = self.gap() / 2.0;
        boxes
            .iter()
            .zip(slots)
            .position(|((c, w), s)| *s == Slot::Icon && (x - c).abs() <= w / 2.0 + half_gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Geom = Geom { icon: 48.0, mag: 1.6 };

    fn slots() -> Vec<Slot> {
        vec![Slot::Icon, Slot::Icon, Slot::Icon, Slot::Separator, Slot::Icon, Slot::Icon]
    }

    #[test]
    fn max_growth_covers_every_pointer_position() {
        let max = G.max_growth(&slots());
        for px in (-400..=400).map(|x| x as f32 * 0.5) {
            assert!(G.layout(&slots(), px).1 <= max + 0.5, "growth at {px} beyond {max}");
        }
        assert!(max > G.grow());
    }

    #[test]
    fn base_layout_is_centred() {
        let (c, w) = G.centers(&slots());
        assert!((c[0] + c[5]).abs() < 1e-3);
        let inner = 5.0 * 48.0 + G.width(Slot::Separator) + 5.0 * G.gap();
        assert!((w - inner - 2.0 * G.pad_x()).abs() < 1e-3);
    }

    #[test]
    fn hit_finds_the_icon_under_the_pointer() {
        let (c, _) = G.centers(&slots());
        for i in [0, 1, 2, 4, 5] {
            // Anywhere on the base icon: magnification keeps the hovered icon under the pointer.
            for dx in [-20.0, 0.0, 20.0] {
                let x = c[i] + dx;
                let (boxes, _) = G.layout(&slots(), x);
                let hit = G.hit(&slots(), x).unwrap();
                assert!((x - boxes[hit].0).abs() <= boxes[hit].1 / 2.0 + G.gap() / 2.0);
            }
        }
        assert_eq!(G.hit(&slots(), c[3]), None, "the separator is not a target");
        assert_eq!(G.hit(&slots(), 1000.0), None);
    }

    #[test]
    fn magnified_slots_never_overlap() {
        let s = slots();
        for px in (-260..260).step_by(7) {
            let (boxes, total) = G.layout(&s, px as f32);
            for pair in boxes.windows(2) {
                let ((c0, w0), (c1, w1)) = (pair[0], pair[1]);
                let space = (c1 - w1 / 2.0) - (c0 + w0 / 2.0);
                assert!((space - G.gap()).abs() < 1e-2, "gap {space} at px {px}");
            }
            assert!(total <= G.grow() * 3.1);
        }
    }

    #[test]
    fn no_magnification_at_1x() {
        let g = Geom { icon: 48.0, mag: 1.0 };
        let (boxes, total) = g.layout(&slots(), 0.0);
        assert_eq!(total, 0.0);
        assert!(boxes.iter().all(|(_, w)| *w <= 48.0));
    }
}
