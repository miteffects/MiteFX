//! Mite Comp's Characters: `mite_dsp`'s six, Custom, and the two Comp added from FabFilter Pro-C
//! 3's styles (2026-12-09, docs/compare/pro-c-3.md). The index is saved state (`character`):
//! Custom stays at 6 and new ones are appended after it, so every older index keeps its meaning
//! (a host that embeds it may store the plain index); the menu shows them in [`MENU`] order instead.
//!
//! A Character is six values ([`Style`]): attack and release scale and detector drive (what the
//! knobs could do too), and the three that knobs cannot: the slow tail, program dependence and
//! the ratio bend. A new one earns its place only where those three put it somewhere no other
//! Character is:
//!
//! - **Smooth** (Pro-C 3: "designed to stay smooth at all times, especially suitable for gluing
//!   with low ratio and longer times"): the heaviest slow tail and no program dependence, so the
//!   gain never darts back off a transient (Opto and Bus do, through their fast lane): the
//!   steadiest gain of all, with the curve exactly Clean's (no bend, no drive).
//! - **Mastering** ("as transparent as possible, introducing as little harmonic distortion as
//!   possible, while still being able to catch those fast transients"): a slow tail that
//!   smooths the gain between peaks (less ripple on low notes: less distortion) and an attack
//!   quick enough that the tail's second pole costs nothing, so a transient is caught as fast as
//!   Clean catches it. No program dependence, bend or drive.
//!
//! Pro-C 3's other styles are left out, each for a reason (docs/compare/pro-c-3.md): Versatile
//! (its behaviour depends on the attack time), Pumping (a release shape), Classic (feedback
//! detection: the Topology switch already is that), Op-El (tube saturation, which Comp's
//! Character has none of yet), Upward (the stages' upward quadrants) and TTM (multiband).

use mite_dsp::dynamics::{Style, STYLES};

/// Character names by saved index; Custom (the six values set by hand) is [`CUSTOM`].
pub const NAMES: [&str; 9] = ["Clean", "Punch", "FET", "Opto", "Bus", "Vari-Mu", "Custom", "Smooth", "Mastering"];
pub const CUSTOM: usize = mite_dsp::dynamics::CUSTOM;
pub const SMOOTH_INDEX: usize = 7;
pub const MASTERING_INDEX: usize = 8;
/// The menu's order: the transparent ones after Clean, the coloured ones, Custom last.
pub const MENU: [usize; 9] = [0, MASTERING_INDEX, SMOOTH_INDEX, 1, 2, 3, 4, 5, CUSTOM];

pub const SMOOTH: Style = Style { attack: 1.6, release: 1.8, drive_db: 0.0, slow_tail: 0.6, program: 0.0, ratio_bend: 0.0 };
pub const MASTERING: Style = Style { attack: 0.55, release: 1.5, drive_db: 0.0, slow_tail: 0.4, program: 0.0, ratio_bend: 0.0 };

/// A saved index, clamped to the Characters there are.
pub fn clamp(index: usize) -> usize {
    index.min(NAMES.len() - 1)
}

/// A built-in Character's six values (`None` for Custom).
pub fn built_in(index: usize) -> Option<Style> {
    match clamp(index) {
        i if i < CUSTOM => Some(STYLES[i]),
        SMOOTH_INDEX => Some(SMOOTH),
        MASTERING_INDEX => Some(MASTERING),
        _ => None,
    }
}

/// The Character at `index`: a built-in one, or Custom's values from `custom`.
pub fn style(index: usize, custom: impl FnOnce() -> Style) -> Style {
    built_in(index).unwrap_or_else(custom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mite_dsp::dynamics::{CompSettings, Compressor, Detector, Quadrant, Stage};

    const FS: f32 = 48_000.0;

    /// One stage, 4:1 from −30 dBFS, hard knee, peak detector.
    fn settings(style: Style, attack_ms: f32, release_ms: f32) -> CompSettings {
        let mut s = CompSettings { style, ..CompSettings::default() };
        s.stages[0] = Stage { on: true, quadrant: Quadrant::Compress, threshold_db: -30.0, ratio: 4.0, knee_db: 0.0, attack_ms, release_ms, detector: Detector::Peak, ..Stage::default() };
        s
    }

    fn run(s: &CompSettings, x: &[f32]) -> Vec<f32> {
        let mut c = Compressor::new(FS);
        c.prepare(FS, s);
        let mut y = x.to_vec();
        for block in y.chunks_mut(64) {
            c.process(&mut [block], None, s);
        }
        y
    }

    /// The gain (dB, per sample) on a level that steps from −60 to −10.5 dBFS at 0.5 s and back at
    /// 2 s (attack 10 ms, release 120 ms).
    fn step_gain(style: Style) -> Vec<f32> {
        let x: Vec<f32> = (0..(FS * 3.0) as usize).map(|i| if (FS as usize / 2..2 * FS as usize).contains(&i) { 0.3 } else { 0.001 }).collect();
        run(&settings(style, 10.0, 120.0), &x).iter().zip(&x).map(|(y, x)| 20.0 * (y / x).abs().log10()).collect()
    }

    /// (Gain 1 ms after the step, settled gain), dB.
    fn catch_and_settled(style: Style) -> (f32, f32) {
        let g = step_gain(style);
        (g[FS as usize / 2 + 48], g[2 * FS as usize - 10])
    }

    /// Harmonics 2–11 against the fundamental, dB, of a 50 Hz tone 24 dB over the threshold under
    /// a fast stage (attack 1 ms, release 30 ms): the gain ripple a compressor writes on low notes.
    fn distortion(style: Style) -> f64 {
        let n = FS as usize * 2;
        let f = 50.0f64;
        let x: Vec<f32> = (0..n).map(|i| (0.5 * (std::f64::consts::TAU * f * i as f64 / f64::from(FS)).sin()) as f32).collect();
        let y = run(&settings(style, 1.0, 30.0), &x);
        let tail = &y[n / 2..];
        let power = |fr: f64| {
            let (re, im) = tail.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
                let w = std::f64::consts::TAU * fr * i as f64 / f64::from(FS);
                (re + f64::from(*v) * w.cos(), im + f64::from(*v) * w.sin())
            });
            re * re + im * im
        };
        10.0 * ((2..12).map(|k| power(f * f64::from(k))).sum::<f64>() / power(f)).log10()
    }

    /// The spread (standard deviation, dB) of the gain reduction over drum-like hits (a 30 ms
    /// decaying burst every 250 ms over a quiet floor), after the first second.
    fn gain_spread(style: Style) -> f32 {
        let s = settings(style, 10.0, 120.0);
        let period = (FS * 0.25) as usize;
        let mut seed = 1u32;
        let mut x: Vec<f32> = (0..FS as usize * 4)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                noise * (0.02 + 1.2 * (-((i % period) as f32 / FS) / 0.03).exp())
            })
            .collect();
        let mut c = Compressor::new(FS);
        c.prepare(FS, &s);
        let mut gr = Vec::new();
        for block in x.chunks_mut(48) {
            gr.push(c.process(&mut [block], None, &s).cut_db[0]);
        }
        let tail = &gr[gr.len() / 4..];
        let mean = tail.iter().sum::<f32>() / tail.len() as f32;
        (tail.iter().map(|g| (g - mean).powi(2)).sum::<f32>() / tail.len() as f32).sqrt()
    }

    #[test]
    fn older_indices_keep_their_characters() {
        assert_eq!(&NAMES[..7], &mite_dsp::dynamics::CHARACTERS[..]);
        assert_eq!(CUSTOM, 6);
        for (i, style) in STYLES.iter().enumerate() {
            assert_eq!(built_in(i), Some(*style));
        }
        assert_eq!(built_in(CUSTOM), None);
        assert_eq!(built_in(99), Some(MASTERING), "an index past the end is the last Character");
        let mut menu = MENU.to_vec();
        menu.sort_unstable();
        assert_eq!(menu, (0..NAMES.len()).collect::<Vec<_>>(), "the menu offers every Character once");
        assert_eq!(MENU[0], 0);
        assert_eq!(MENU[NAMES.len() - 1], CUSTOM);
    }

    #[test]
    fn the_new_characters_keep_cleans_curve() {
        // No drive and no bend: a Character changes how the stages move, never where they settle.
        let (_, clean) = catch_and_settled(STYLES[0]);
        for style in [SMOOTH, MASTERING] {
            let (_, settled) = catch_and_settled(style);
            assert!((settled - clean).abs() < 0.05, "{style:?}: {settled} against Clean's {clean}");
        }
    }

    #[test]
    fn smooth_holds_the_steadiest_gain() {
        // Over drum hits the gain moves least of all: its tail is the heaviest and, unlike Opto
        // and Bus (the gluing neighbours), it has no fast lane to dart back off a hit.
        let smooth = gain_spread(SMOOTH);
        for i in (0..NAMES.len()).filter(|&i| i != SMOOTH_INDEX) {
            let Some(other) = built_in(i) else { continue };
            let spread = gain_spread(other);
            assert!(smooth < spread * 0.8, "Smooth {smooth:.2} dB against {} {spread:.2} dB", NAMES[i]);
        }
        // And it writes less on low notes than Clean.
        let (s, c) = (distortion(SMOOTH), distortion(STYLES[0]));
        assert!(s < c - 10.0, "Smooth {s:.1} dB against Clean {c:.1} dB");
    }

    #[test]
    fn mastering_catches_transients_as_clean_does_with_less_distortion() {
        let (catch, _) = catch_and_settled(MASTERING);
        let (clean_catch, _) = catch_and_settled(STYLES[0]);
        let (smooth_catch, _) = catch_and_settled(SMOOTH);
        // 1 ms into a step at least as deep as Clean (and far deeper than Smooth).
        assert!(catch <= clean_catch + 0.02, "Mastering {catch:.2} dB against Clean {clean_catch:.2} dB");
        assert!(catch < smooth_catch * 2.0, "Mastering {catch:.2} dB against Smooth {smooth_catch:.2} dB");
        // Its harmonics at least 6 dB under Clean's, and under every Character that catches as fast.
        let d = distortion(MASTERING);
        let clean = distortion(STYLES[0]);
        assert!(d < clean - 6.0, "Mastering {d:.1} dB against Clean {clean:.1} dB");
        for i in (0..NAMES.len()).filter(|&i| i != MASTERING_INDEX) {
            let Some(other) = built_in(i) else { continue };
            if catch_and_settled(other).0 <= catch {
                let o = distortion(other);
                assert!(d < o - 6.0, "Mastering {d:.1} dB against {} {o:.1} dB", NAMES[i]);
            }
        }
        // Less gain movement over drum hits than Clean, more than Smooth.
        let (m, c, s) = (gain_spread(MASTERING), gain_spread(STYLES[0]), gain_spread(SMOOTH));
        assert!(s < m && m < c, "spreads: Smooth {s:.2}, Mastering {m:.2}, Clean {c:.2}");
    }
}
