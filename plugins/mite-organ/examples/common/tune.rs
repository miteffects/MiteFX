//! Something to play: a slow comp with a line over it. (seconds, note, down).

pub fn tune() -> Vec<(f64, u8, bool)> {
    let mut t = Vec::new();
    let mut note = |from: f64, to: f64, n: u8| t.extend([(from, n, true), (to, n, false)]);
    for (bar, chord) in [[43u8, 59, 65, 69], [36, 58, 64, 69], [41, 57, 63, 67], [43, 59, 65, 71]].iter().enumerate() {
        let at = bar as f64 * 2.0;
        for &n in chord {
            note(at, at + 1.7, n);
        }
        for (k, n) in [74u8, 77, 79, 81, 79, 77].iter().enumerate() {
            let on = at + 0.25 + 0.25 * k as f64;
            note(on, on + 0.2, *n);
        }
    }
    t.sort_by(|a, b| a.0.total_cmp(&b.0));
    t
}
