//! The gain-reduction gauge every plugin with dynamics shares: its own scale, set by the user and
//! by nothing else, the dB beside the bar, and the figure under it.
//!
//! **Why its own scale (user, 2026-12-26):** reduction used to be drawn at the levels' scale, and
//! that followed the threshold and the music, so 3 dB of compression shrank to a few pixels as soon
//! as the threshold was low. Now a picked range stays as picked, and Auto fits only the reduction
//! itself.

use std::sync::Arc;

use mite_core::AtomicF32;
use vello::kurbo::{Affine, Line, Point, Rect, Stroke};

use crate::text::{Align, TextStyle};
use crate::view::{DrawCx, UiEvent};
use crate::widgets::{ease_range, Help, RangePicker};

/// The scales on offer, dB of reduction from end to end.
pub const GR_RANGES: &[f32] = &[6.0, 12.0, 24.0, 48.0];
const GR_LABELS: &[&str] = &["Auto", "6 dB", "12 dB", "24 dB", "48 dB"];
/// How long a readout holds its peak, s.
const READOUT_HOLD_S: f32 = 1.5;
/// A level readout under this reads as silence (a dash).
pub const READOUT_FLOOR_DB: f32 = -99.95;

/// The gauge's scale and the pill that picks it.
pub struct GrGauge {
    pub picker: RangePicker,
    shown: f32,
    target: f32,
}

impl GrGauge {
    /// `rect`: the pill; `wheel`: where the wheel steps the scale; `area`: the list's bounds.
    pub fn new(rect: Rect, wheel: Rect, store: Arc<AtomicF32>, area: (f64, f64)) -> Self {
        let picker = RangePicker::new(rect, wheel, GR_RANGES, GR_LABELS, store, area).with_prefix("−").for_reduction();
        let target = picker.target(0.0);
        Self { picker, shown: target, target }
    }

    /// Moves the pill and its wheel area (a layout that changes).
    pub fn place(&mut self, rect: Rect, wheel: Rect) {
        self.picker.rect = rect;
        self.picker.wheel_area = wheel;
    }

    /// The scale as drawn, dB from end to end.
    pub fn range(&self) -> f32 {
        self.shown
    }

    /// The scale it is heading to.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Follows the pick; on Auto, `deepest`: the most reduction (or lift) in view, dB, positive.
    /// Nothing else moves it. Returns whether the drawn scale moved.
    pub fn update(&mut self, deepest: f32, dt: f32) -> bool {
        self.target = self.picker.target(deepest);
        ease_range(&mut self.shown, self.target, dt)
    }

    pub fn settle(&mut self) {
        self.shown = self.target;
    }

    /// Pixels `db` (its size) takes of a gauge `span` px long, never past its end.
    pub fn px(&self, db: f32, span: f64) -> f64 {
        (f64::from(db.abs()) / f64::from(self.shown)).min(1.0) * span
    }

    pub fn event(&mut self, event: &UiEvent) -> bool {
        self.picker.event(event, self.shown)
    }

    pub fn draw(&self, cx: &mut DrawCx<'_>) {
        self.picker.draw(cx, self.shown);
    }

    pub fn draw_menu(&self, cx: &mut DrawCx<'_>) {
        self.picker.draw_menu(cx);
    }

    /// The help strip's words while the pointer is on the pill.
    pub fn help(&self) -> Option<Help> {
        self.picker.hovered().then(|| {
            let how = if self.picker.manual().is_some() { "stays as picked" } else { "Auto: fits the reduction in view" };
            Help::default().text("Reduction scale ").slot(format!("{:.0} dB", self.target), "48 dB").text(format!(" · {how} — click to pick, wheel over the reduction meter steps, double-click for Auto"))
        })
    }

    /// The dB beside a gauge that hangs from `top`, `span` px long: numbers ending (or starting) at
    /// `x`, and ticks from `ticks.0` to `ticks.1` at every number (finer ones, half as long, between).
    /// `up`: a lift, counted from the foot in the lift's colour, as its bar grows.
    pub fn draw_scale(&self, cx: &mut DrawCx<'_>, top: f64, span: f64, up: bool, numbers: Option<(f64, Align)>, ticks: (f64, f64)) {
        let color = if up { cx.theme.gain_up } else { cx.theme.gain_reduction };
        let per_db = span / f64::from(self.shown);
        let (step, fine) = steps(self.target, span / f64::from(self.target));
        let count = (self.target / fine).round() as usize;
        for k in 1..=count {
            let db = fine * k as f32;
            let d = f64::from(db) * per_db;
            if d > span + 0.5 {
                break;
            }
            let y = if up { top + span - d } else { top + d };
            let whole = (db / step).fract().abs() < 1e-3;
            let x1 = if whole { ticks.1 } else { 0.5 * (ticks.0 + ticks.1) };
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, color.multiply_alpha(if whole { 0.7 } else { 0.4 }), None, &Line::new((ticks.0, y), (x1, y)));
            // (Not under the pill, where a lift's scale ends.)
            let free = |x: f64| !self.picker.rect.inflate(4.0, 8.0).contains(Point::new(x, y));
            if let (true, Some((x, align))) = (whole, numbers.filter(|n| free(n.0))) {
                cx.text.draw(cx.scene, &format!("{db:.0}"), x, (y - 6.0).min(top + span - 10.0), TextStyle { tabular: true, ..TextStyle::BODY.sized(9.5).weighted(700.0) }, color, align);
            }
        }
    }
}

/// The dB between numbers and between ticks for a gauge `range` dB long at `per_db` px a dB: at
/// most a dozen numbers, 20 px or more apart, and ticks 4 px or more apart.
fn steps(range: f32, per_db: f64) -> (f32, f32) {
    let all = [1.0f32, 3.0, 6.0, 12.0, 24.0];
    let step = all.iter().copied().find(|&s| range / s <= 12.0 && f64::from(s) * per_db >= 20.0).unwrap_or(24.0);
    let fine = all.iter().copied().find(|&s| f64::from(s) * per_db >= 4.0).unwrap_or(step).min(step);
    (step, fine)
}

/// A number under a meter: the meter's peak, held for [`READOUT_HOLD_S`], then following the
/// meter (so it reads what the bar showed at its highest, never an estimate of its own). Its text
/// is written only when the tenth shown changes, into a string that keeps its capacity.
pub struct Readout {
    /// The value shown, dB.
    held: f32,
    /// Time since the hold was last renewed, s.
    since: f32,
    /// The tenths the text shows (`i32::MIN` for the dash).
    tenths: i32,
    pub text: String,
    /// The text changed since the last frame asked.
    pub changed: bool,
    /// Under this the readout shows a dash (levels: [`READOUT_FLOOR_DB`]; GR: never).
    floor: f32,
}

/// The figures under an IN and an OUT meter.
pub struct InOut([Readout; 2]);

impl Default for InOut {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Readout::new(-150.0, READOUT_FLOOR_DB)))
    }
}

impl InOut {
    /// Follows what the two meters show (the louder channel of each). `true`: a figure changed.
    pub fn follow(&mut self, input: f32, output: f32, dt: f32) -> bool {
        let mut changed = false;
        for (r, v) in self.0.iter_mut().zip([input, output]) {
            r.follow(v, dt, Readout::level);
            changed |= std::mem::take(&mut r.changed);
        }
        changed
    }

    /// Centred under the meters at `x`, the names' line at `y`.
    pub fn draw(&self, cx: &mut DrawCx<'_>, x: [f64; 2], y: f64) {
        for ((r, x), name) in self.0.iter().zip(x).zip(["IN", "OUT"]) {
            cx.text.draw(cx.scene, name, x, y, TextStyle::LABEL.sized(9.0), cx.theme.text_lo, Align::Center);
            r.draw(cx, x, y + 14.0, 9.0, cx.theme.text_hi);
        }
    }
}

impl Readout {
    pub fn new(value: f32, floor: f32) -> Self {
        let mut r = Self { held: value, since: 0.0, tenths: i32::MAX, text: String::with_capacity(16), changed: false, floor };
        r.write(value, value < floor);
        r
    }

    /// A level, dBFS: higher is the peak (silence reads as a dash).
    pub fn level(new: f32, held: f32) -> bool {
        new >= held
    }

    /// Follows meter value `v` (`higher`: whether `v` beats the held value).
    pub fn follow(&mut self, v: f32, dt: f32, higher: fn(f32, f32) -> bool) {
        self.since += dt;
        if higher(v, self.held) || self.since >= READOUT_HOLD_S {
            if higher(v, self.held) {
                self.since = 0.0;
            }
            self.held = v;
        }
        self.write(self.held, self.held < self.floor);
    }

    /// The GR readout: the deeper of the cut (negative) and the lift (positive), signed.
    pub fn follow_gain(&mut self, cut: f32, lift: f32, dt: f32) {
        let v = if lift > -cut { lift } else { cut };
        self.follow(v, dt, |new, held| new.abs() >= held.abs());
    }

    /// Lets the hold go: the meter's value now.
    pub fn release(&mut self) {
        self.since = READOUT_HOLD_S;
    }

    fn write(&mut self, v: f32, silent: bool) {
        use std::fmt::Write;
        let tenths = if silent { i32::MIN } else { (v * 10.0).round() as i32 };
        if tenths == self.tenths {
            return;
        }
        self.tenths = tenths;
        self.changed = true;
        self.text.clear();
        if silent {
            self.text.push('—');
        } else {
            let sign = if tenths < 0 { "−" } else if tenths > 0 { "+" } else { "" };
            let a = tenths.unsigned_abs();
            let _ = write!(self.text, "{sign}{}.{}", a / 10, a % 10);
        }
    }

    /// The value shown, dB (silence: −∞).
    pub fn value(&self) -> f32 {
        if self.tenths == i32::MIN { f32::NEG_INFINITY } else { self.held }
    }

    /// Draws it centred on `x`, its top at `y`, in `ink` (a dash is dim).
    pub fn draw(&self, cx: &mut DrawCx<'_>, x: f64, y: f64, size: f32, ink: vello::peniko::Color) {
        let style = TextStyle { tabular: true, ..TextStyle::BODY.sized(size).weighted(700.0) };
        cx.text.draw(cx.scene, &self.text, x, y, style, if self.tenths == i32::MIN { cx.theme.text_lo } else { ink }, Align::Center);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gauge(v: f32) -> (GrGauge, Arc<AtomicF32>) {
        let store = Arc::new(AtomicF32::new(v));
        (GrGauge::new(Rect::ZERO, Rect::ZERO, store.clone(), (0.0, 400.0)), store)
    }

    #[test]
    fn a_picked_scale_stays_whatever_is_compressed() {
        let (mut g, _) = gauge(24.0);
        for deepest in [0.0, 3.0, 23.0, 40.0] {
            assert!(!g.update(deepest, 0.1));
            assert_eq!(g.range(), 24.0);
        }
        assert_eq!(g.px(-12.0, 100.0), 50.0);
        assert_eq!(g.px(-90.0, 100.0), 100.0);
    }

    #[test]
    fn auto_fits_the_reduction() {
        let (mut g, _) = gauge(0.0);
        for (deepest, range) in [(2.0, 6.0), (8.0, 12.0), (20.0, 24.0), (70.0, 48.0)] {
            g.update(deepest, 0.1);
            assert_eq!(g.target(), range);
        }
    }

    #[test]
    fn numbers_stay_apart_and_fine_ticks_show() {
        for range in GR_RANGES {
            for span in [60.0, 88.0, 160.0, 560.0] {
                let per = span / f64::from(*range);
                let (step, fine) = steps(*range, per);
                assert!(f64::from(step) * per >= 19.9 || step == 24.0, "{range} over {span}: {step}");
                assert!(fine <= step);
            }
        }
        // Multiband's 12 dB over a card: every 3 dB named, every dB ticked.
        assert_eq!(steps(12.0, 160.0 / 12.0), (3.0, 1.0));
    }
}
