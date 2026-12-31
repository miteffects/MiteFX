//! How the energy arrives: the level per 5 ms (L and R together, averaged over the block and its
//! neighbours) against the straight line the decay draws back from the settled tail. A room falls
//! from its first reflections on; a hole that refills is heard as a slap and a late second attack.
//! Per case: the deepest dip under a later level (what refills), and the levels.
//!
//!     cargo run --release -p mite-dsp --example verb_onset

use mite_dsp::reverb::{Reverb, ReverbKind, ReverbSettings};

fn main() {
    let fs = 48_000.0f32;
    let n = fs as usize;
    for kind in [ReverbKind::Room, ReverbKind::Hall, ReverbKind::Chamber, ReverbKind::Plate] {
        for (early, size, decay_s) in [(0.0, 0.0, 0.6), (0.0, 0.5, 2.0), (0.0, 1.0, 4.0), (0.5, 0.0, 0.6), (0.5, 0.5, 2.0), (0.5, 1.0, 4.0)] {
            let s = ReverbSettings { kind, early, size, decay_s, predelay_ms: 0.0, ..ReverbSettings::default() };
            // A few unrelated clicks' worth: the mean over four places in the modulation.
            let mut e = vec![0.0f64; 60];
            for start in [0usize, 9_000, 21_000, 40_000] {
                let mut v = Reverb::new(fs, &s);
                let len = start + n / 3;
                let mut x = vec![0.0f32; len];
                x[start] = 1.0;
                let (mut a, mut b) = (vec![0.0f32; len], vec![0.0f32; len]);
                v.process([&x, &x], [&mut a, &mut b], true, &s);
                for (k, e) in e.iter_mut().enumerate() {
                    let at = start + k * 240;
                    *e += a[at..at + 240].iter().chain(&b[at..at + 240]).map(|v| f64::from(v * v)).sum::<f64>();
                }
            }
            let db: Vec<f64> = (0..58).map(|k| 10.0 * ((e[k] + e[k + 1]) / 2.0).max(1e-12).log10()).collect();
            let from = db.iter().position(|&d| d > db.iter().fold(-200.0, |a: f64, &b| a.max(b)) - 6.0).unwrap_or(0);
            let hole = (from..58).map(|k| db[k..].iter().fold(-200.0, |a: f64, &b| a.max(b)) - db[k]).fold(0.0, f64::max);
            println!("{kind:?} early {early} size {size} {decay_s} s: refills {hole:.1} dB | {}", db[..36].iter().map(|d| format!("{d:.0}")).collect::<Vec<_>>().join(" "));
        }
    }
}
