//! Something to play: a bass on the pedals, a slow comp on the lower manual, a line on the upper.
//! (seconds, keyboard, note, down).

use mite_dsp::organ::Part;

pub fn tune() -> Vec<(f64, Part, u8, bool)> {
    let mut t = Vec::new();
    let mut note = |from: f64, to: f64, part: Part, n: u8| t.extend([(from, part, n, true), (to, part, n, false)]);
    for (bar, chord) in [[43u8, 59, 65, 69], [36, 58, 64, 69], [41, 57, 63, 67], [43, 59, 65, 71]].iter().enumerate() {
        let at = bar as f64 * 2.0;
        note(at, at + 0.9, Part::Pedals, chord[0]);
        note(at + 1.0, at + 1.9, Part::Pedals, chord[0] + 7);
        for &n in &chord[1..] {
            note(at, at + 1.7, Part::Lower, n);
        }
        for (k, n) in [74u8, 77, 79, 81, 79, 77].iter().enumerate() {
            let on = at + 0.25 + 0.25 * k as f64;
            note(on, on + 0.2, Part::Upper, *n);
        }
    }
    t.sort_by(|a, b| a.0.total_cmp(&b.0));
    t
}
