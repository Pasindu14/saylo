//! The notch's Saylo dictation view: a pulsing record dot and a 16-bar mic meter while Saylo listens,
//! then a travelling wave while it transcribes or processes. Everything moves inside DWM: levels drive
//! springs on a property set, and the waiting wave is a looping keyframe on the same values.

use std::cell::Cell;

use windows::UI::Color;
use windows::UI::Composition::*;
use windows_core::{HSTRING, Result, h};
use windows_numerics::{Vector2, Vector3};
use windows_reference::IReference;
use windows_time::TimeSpan;

use crate::layout::DICTATION;
use crate::saylo::{BARS, Phase};

const BAR_W: f32 = 3.0;
const BAR_GAP: f32 = 3.0;
const BAR_H: f32 = 20.0;
/// Shortest bar, as a share of BAR_H, so silence still reads as a meter.
const FLOOR: f32 = 0.12;
pub const DOT_X: f32 = 24.0;
const DOT_R: f32 = 4.5;

const RED: Color = Color { A: 255, R: 255, G: 69, B: 58 };
const WHITE: Color = Color { A: 255, R: 255, G: 255, B: 255 };
const BLUE: Color = Color { A: 255, R: 100, G: 170, B: 255 };
const VIOLET: Color = Color { A: 255, R: 175, G: 140, B: 255 };

fn ms(v: i64) -> TimeSpan {
    TimeSpan::from_ticks(v * 10_000)
}

pub struct DictationVisual {
    c: Compositor,
    bars: ContainerVisual,
    bar_brush: CompositionColorBrush,
    dot: ShapeVisual,
    dot_brush: CompositionColorBrush,
    levels: CompositionPropertySet,
    /// Reused spring per bar plus the last value sent, so a still meter costs nothing.
    springs: Vec<(HSTRING, SpringScalarNaturalMotionAnimation, Cell<f32>)>,
    phase: Cell<Option<Phase>>,
    labelled: Cell<bool>,
}

impl DictationVisual {
    /// Builds the dot and the meter inside `parent`, the dictation layer (DICTATION-sized, at scale `s`).
    pub fn new(c: &Compositor, parent: &ContainerVisual, s: f32) -> Result<Self> {
        let levels = c.CreatePropertySet()?;
        for i in 0..BARS {
            levels.InsertScalar(&HSTRING::from(format!("D{i}")), 0.0)?;
        }

        let bar_brush = c.CreateColorBrushWithColor(WHITE)?;
        let bars = c.CreateContainerVisual()?;
        parent.Children()?.InsertAtTop(&bars)?;
        let total = BARS as f32 * BAR_W + (BARS as f32 - 1.0) * BAR_GAP;
        let x0 = DICTATION.w / 2.0 - total / 2.0;
        let (w, h) = (BAR_W * s, BAR_H * s);
        for i in 0..BARS {
            let geo = c.CreateRoundedRectangleGeometry()?;
            geo.SetSize(Vector2::new(w, h))?;
            geo.SetCornerRadius(Vector2::new(w / 2.0, w / 2.0))?;
            let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
            shape.SetFillBrush(&bar_brush)?;
            let v = c.CreateShapeVisual()?;
            v.SetSize(Vector2::new(w, h))?;
            v.Shapes()?.Append(&shape)?;
            v.SetOffset(Vector3::new(((x0 + i as f32 * (BAR_W + BAR_GAP)) * s).round(), (DICTATION.h / 2.0 * s - h / 2.0).round(), 0.0))?;
            v.SetCenterPoint(Vector3::new(w / 2.0, h / 2.0, 0.0))?;
            let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector3(1, {FLOOR} + {} * p.D{i}, 1)", 1.0 - FLOOR)))?;
            e.SetReferenceParameter(h!("p"), &levels)?;
            v.StartAnimation(h!("Scale"), &e)?;
            bars.Children()?.InsertAtTop(&v)?;
        }

        let dot_brush = c.CreateColorBrushWithColor(RED)?;
        let geo = c.CreateEllipseGeometry()?;
        geo.SetRadius(Vector2::new(DOT_R * s, DOT_R * s))?;
        geo.SetCenter(Vector2::new(DOT_R * s, DOT_R * s))?;
        let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
        shape.SetFillBrush(&dot_brush)?;
        let dot = c.CreateShapeVisual()?;
        dot.SetSize(Vector2::new(2.0 * DOT_R * s, 2.0 * DOT_R * s))?;
        dot.Shapes()?.Append(&shape)?;
        dot.SetOffset(Vector3::new(((DOT_X - DOT_R) * s).round(), ((DICTATION.h / 2.0 - DOT_R) * s).round(), 0.0))?;
        parent.Children()?.InsertAtTop(&dot)?;

        let springs = (0..BARS)
            .map(|i| -> Result<_> {
                let a = c.CreateSpringScalarAnimation()?;
                a.SetDampingRatio(0.9)?;
                a.SetPeriod(ms(30))?;
                Ok((HSTRING::from(format!("D{i}")), a, Cell::new(-1.0)))
            })
            .collect::<Result<_>>()?;

        Ok(Self { c: c.clone(), bars, bar_brush, dot, dot_brush, levels, springs, phase: Cell::new(None), labelled: Cell::new(false) })
    }

    /// Switches the dot and meter to `phase`. Cheap to repeat: nothing restarts unless the phase changed.
    /// `labelled`: an agent step's text takes the meter's place.
    pub fn set_phase(&self, phase: Phase, labelled: bool) -> Result<()> {
        if self.labelled.replace(labelled) != labelled || self.phase.get().is_none() {
            self.bars.SetOpacity(if labelled { 0.0 } else { 1.0 })?;
        }
        if self.phase.replace(Some(phase)) == Some(phase) {
            return Ok(());
        }
        match phase {
            Phase::Listening => {
                self.bar_brush.SetColor(WHITE)?;
                self.dot_brush.SetColor(RED)?;
                let pulse = self.c.CreateScalarKeyFrameAnimation()?;
                pulse.InsertKeyFrame(0.0, 1.0)?;
                pulse.InsertKeyFrame(0.5, 0.3)?;
                pulse.InsertKeyFrame(1.0, 1.0)?;
                pulse.SetDuration(ms(1200))?;
                pulse.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                self.dot.StartAnimation(h!("Opacity"), &pulse)?;
                // The springs take over from the wave on the next levels.
                for (name, _, last) in &self.springs {
                    last.set(-1.0);
                    self.levels.StopAnimation(name)?;
                    self.levels.InsertScalar(name, 0.0)?;
                }
            }
            Phase::Transcribing | Phase::Processing => {
                let color = if phase == Phase::Transcribing { BLUE } else { VIOLET };
                self.bar_brush.SetColor(color)?;
                self.dot_brush.SetColor(color)?;
                self.dot.StopAnimation(h!("Opacity"))?;
                self.dot.SetOpacity(1.0)?;
                for (i, (name, _, last)) in self.springs.iter().enumerate() {
                    last.set(-1.0);
                    let wave = self.c.CreateScalarKeyFrameAnimation()?;
                    wave.InsertKeyFrame(0.0, 0.05)?;
                    wave.InsertKeyFrame(0.5, 0.45)?;
                    wave.InsertKeyFrame(1.0, 0.05)?;
                    wave.SetDuration(ms(900))?;
                    wave.SetDelayTime(ms(i as i64 * 45))?;
                    wave.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
                    wave.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                    self.levels.StartAnimation(name, &wave)?;
                }
            }
        }
        Ok(())
    }

    /// Glides each bar to its new level (only while listening; the wave owns them otherwise).
    pub fn set_levels(&self, levels: &[f32; BARS]) -> Result<()> {
        if self.phase.get() != Some(Phase::Listening) {
            return Ok(());
        }
        for ((name, spring, last), &v) in self.springs.iter().zip(levels) {
            // Speech meters sit low; a gentle curve lifts quiet talk without pinning loud bits.
            let v = v.clamp(0.0, 1.0).powf(0.7);
            if (last.get() - v).abs() < 0.01 {
                continue;
            }
            last.set(v);
            spring.SetFinalValue(&IReference::from(v))?;
            self.levels.StartAnimation(name, spring)?;
        }
        Ok(())
    }

    /// Forgets the phase so the next session starts its animations afresh.
    pub fn reset(&self) {
        self.phase.set(None);
    }
}
