//! What an EQ's plot shows under a resting pointer (Mite EQ, Mite Verb's two EQs): the band a
//! click would make, as a ghost, and where the pointer is.

use mite_dsp::eq::BandType;
use vello::kurbo::{Affine, BezPath, Circle, Line, Point, Rect, RoundedRect, Stroke};
use vello::peniko::{Color, Fill};

use crate::{Align, DrawCx, TextStyle};

/// The shape a new band takes at `freq` (auto shape): cuts at the extremes, shelves in the
/// low and high ends, a Bell between.
pub fn auto_kind(freq: f64) -> BandType {
    if freq < 30.0 {
        BandType::LowCut
    } else if freq < 70.0 {
        BandType::LowShelf
    } else if freq > 15_000.0 {
        BandType::HighCut
    } else if freq > 9_000.0 {
        BandType::HighShelf
    } else {
        BandType::Bell
    }
}

/// The nearest note and how far off it `freq` is: "A4 +0 ct".
pub fn note_name(freq: f64) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let midi = 69.0 + 12.0 * (freq / 440.0).log2();
    let n = midi.round();
    let cents = ((midi - n) * 100.0).round() as i32;
    let idx = (n as i32).rem_euclid(12) as usize;
    let octave = (n as i32).div_euclid(12) - 1;
    format!("{}{} {}{} ct", NAMES[idx], octave, if cents < 0 { "−" } else { "+" }, cents.abs())
}

/// The band a click would make: its `curve` dashed, the area between it and what is there now
/// (`fill`, closed) faint, its node.
pub fn draw_ghost(cx: &mut DrawCx<'_>, curve: &BezPath, fill: &BezPath, node: Point, color: Color) {
    let display = cx.theme.display;
    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, color.multiply_alpha(0.08), None, fill);
    cx.scene.stroke(&Stroke::new(1.5).with_dashes(0.0, [5.0, 4.0]), Affine::IDENTITY, color.multiply_alpha(0.75), None, curve);
    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, display.multiply_alpha(0.6), None, &Circle::new(node, 6.0));
    cx.scene.stroke(&Stroke::new(1.4), Affine::IDENTITY, color.multiply_alpha(0.8), None, &Circle::new(node, 6.0));
}

/// Where the pointer `p` is on `plot` (as Pro-Q shows it): a faint hairline, `freq` (Hz as the
/// plugin writes it, and its note) in a pill whose top is `freq_y`, and `value` in a pill at the
/// plot's right edge.
pub fn draw_cursor(cx: &mut DrawCx<'_>, plot: Rect, p: Point, freq: &str, hz: f64, freq_y: f64, value: &str) {
    let theme = cx.theme;
    let x = p.x.round() + 0.5;
    cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.text_lo.multiply_alpha(0.35), None, &Line::new((x, plot.y0), (x, plot.y1)));
    let pill = |cx: &mut DrawCx<'_>, text: &str, x: f64, y: f64, align: Align| {
        let style = TextStyle::READOUT.sized(11.0);
        let w = f64::from(cx.text.measure(text, style)) + 16.0;
        let x0 = match align {
            Align::Left => x,
            Align::Right => x - w,
            Align::Center => x - 0.5 * w,
        }
        .clamp(plot.x0 + 2.0, plot.x1 - w - 2.0);
        let r = RoundedRect::new(x0, y, x0 + w, y + 20.0, 10.0);
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.panel_control, None, &r);
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.accent.multiply_alpha(0.8), None, &r);
        cx.text.draw(cx.scene, text, x0 + 0.5 * w, y + 4.0, style, theme.text_hi, Align::Center);
    };
    let note = note_name(hz);
    let note = note.split(' ').next().unwrap_or_default();
    pill(cx, &format!("{freq}  {note}"), p.x, freq_y, Align::Center);
    pill(cx, value, plot.x1 - 6.0, p.y - 10.0, Align::Right);
}
