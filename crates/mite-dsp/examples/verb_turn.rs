//! What turning each of Mite Verb's dials costs the audio thread (until 2027-01-01 any of them
//! redesigned every line's absorption: 190 % of a core while it moved).
use mite_dsp::reverb::{Reverb, ReverbSettings};
use std::time::Instant;

const FS: f32 = 48_000.0;

/// What turning each dial costs, % of a core (256-sample blocks): the mean and the worst block.
fn turn_cost() {
    let n = FS as usize;
    let x: Vec<f32> = (0..n).map(|i| 0.5 * (i as f32 * 0.03).sin()).collect();
    let mut eq = ReverbSettings::default();
    for (k, b) in eq.bands.iter_mut().enumerate() {
        b.on = true;
        b.freq = 60.0 * 2f32.powi(k as i32);
        b.mult = if k % 2 == 0 { 0.5 } else { 1.5 };
    }
    type Turn = fn(&mut ReverbSettings, f32);
    let turns: [(&str, Turn); 7] = [
        ("nothing", |_, _| {}),
        ("duck depth", |s, t| s.duck_db = 24.0 * t),
        ("width", |s, t| s.width = t),
        ("mod", |s, t| s.mod_depth = t),
        ("decay", |s, t| s.decay_s = 0.5 + 8.0 * t),
        ("size", |s, t| s.size = t),
        ("a decay band", |s, t| {
            s.bands[0].on = true;
            s.bands[0].mult = 0.3 + 2.0 * t;
        }),
    ];
    for (base, what) in [(ReverbSettings::default(), "no bands"), (eq, "8 decay bands")] {
        for (name, turn) in turns {
            let mut r = Reverb::new(FS, &base);
            let (mut l, mut rr) = ([0.0; 256], [0.0; 256]);
            let mut cost = Vec::new();
            for (k, block) in x.chunks_exact(256).enumerate() {
                let mut s = base;
                turn(&mut s, k as f32 * 256.0 / n as f32);
                let t = Instant::now();
                r.process([block, block], [&mut l, &mut rr], true, &s);
                cost.push(t.elapsed().as_secs_f64() * f64::from(FS) / 2.56);
            }
            let mean = cost.iter().sum::<f64>() / cost.len() as f64;
            cost.sort_by(f64::total_cmp);
            println!("{what:14} turning {name:13} mean {mean:6.1} %  p95 {:6.1} %  worst {:6.1} %", cost[cost.len() * 95 / 100], cost[cost.len() - 1]);
        }
    }
}

fn main() {
    turn_cost();
}
