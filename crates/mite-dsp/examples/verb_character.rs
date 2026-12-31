//! What `verb_quality` (the late tail) does not see: how the energy arrives (per 5 ms against the
//! decay's own line), the colour of the early field and of the whole response (third octaves), how
//! far a held note is detuned by the modulation, what a mono sum loses, and the cost, per type.
//!
//!     cargo run --release -p mite-dsp --example verb_character

use mite_dsp::reverb::{Reverb, ReverbKind, ReverbSettings};
use std::time::Instant;

const FS: f32 = 48_000.0;

fn play(s: &ReverbSettings, l: &[f32], r: &[f32]) -> [Vec<f32>; 2] {
    let mut v = Reverb::new(FS, s);
    let (mut a, mut b) = (vec![0.0f32; l.len()], vec![0.0f32; l.len()]);
    for (((x, y), a), b) in l.chunks(512).zip(r.chunks(512)).zip(a.chunks_mut(512)).zip(b.chunks_mut(512)) {
        v.process([x, y], [a, b], true, s);
    }
    [a, b]
}

fn power(x: &[f32], f: f64) -> f64 {
    let w = std::f64::consts::TAU * f / f64::from(FS);
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let (s, c) = (w * i as f64).sin_cos();
        re += f64::from(v) * c;
        im += f64::from(v) * s;
    }
    re * re + im * im
}

/// Third-octave levels (12 frequencies averaged in each), dB about their mean.
fn colour(x: &[f32]) -> Vec<f64> {
    let mut v: Vec<f64> = (0..20)
        .map(|b| {
            let fc = 125.0 * 2f64.powf(f64::from(b) / 3.0);
            let p: f64 = (0..12).map(|k| power(x, fc * 2f64.powf((f64::from(k) - 5.5) / 36.0))).sum();
            10.0 * (p / 12.0).max(1e-30).log10()
        })
        .collect();
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    v.iter_mut().for_each(|d| *d -= mean);
    v
}

/// The detune (cents, RMS and peak) of a held tone, from its phase over 21 ms windows; and how
/// far its level swings (dB, standard deviation).
fn wobble(x: &[f32], f: f64) -> (f64, f64, f64) {
    let n = 1024;
    let mut last: Option<f64> = None;
    let (mut c, mut lv) = (Vec::new(), Vec::new());
    for (k, w) in x.chunks_exact(n).enumerate() {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in w.iter().enumerate() {
            let h = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
            let (s, co) = (std::f64::consts::TAU * f * (k * n + i) as f64 / f64::from(FS)).sin_cos();
            re += h * f64::from(v) * co;
            im -= h * f64::from(v) * s;
        }
        let p = im.atan2(re);
        if let Some(q) = last {
            let d = (p - q + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            c.push(1200.0 * (1.0 + d / (std::f64::consts::TAU * n as f64 / f64::from(FS)) / f).log2());
        }
        lv.push(10.0 * (re * re + im * im).max(1e-30).log10());
        last = Some(p);
    }
    let rms = (c.iter().map(|v| v * v).sum::<f64>() / c.len() as f64).sqrt();
    let m = lv.iter().sum::<f64>() / lv.len() as f64;
    let sd = (lv.iter().map(|v| (v - m).powi(2)).sum::<f64>() / lv.len() as f64).sqrt();
    (rms, c.iter().fold(0.0, |a: f64, v| a.max(v.abs())), sd)
}

fn main() {
    let d = ReverbSettings::default();
    let mut cases = vec![];
    for k in 0..6 {
        let kind = ReverbKind::from_index(k);
        cases.push((ReverbKind::NAMES[k].to_owned(), ReverbSettings { kind, ..d }));
    }
    cases.push(("Room size 0, 0.6 s".into(), ReverbSettings { size: 0.0, decay_s: 0.6, ..d }));
    cases.push(("Hall size 100, 5 s".into(), ReverbSettings { kind: ReverbKind::Hall, size: 1.0, decay_s: 5.0, ..d }));
    let n = FS as usize * 2;
    let mut click = vec![0.0f32; n];
    click[0] = 1.0;
    let silent = vec![0.0f32; n];
    for (name, s) in cases {
        println!("== {name}");
        let [l, r] = play(&s, &click, &click);
        let step = (FS * 0.005) as usize;
        let e: Vec<f64> = l.chunks_exact(step).zip(r.chunks_exact(step)).map(|(a, b)| a.iter().chain(b).map(|v| f64::from(v * v)).sum::<f64>()).collect();
        let top = e.iter().fold(0.0f64, |a, &b| a.max(b));
        println!("  build-up, dB per 5 ms: {}", e[..30].iter().map(|v| format!("{:.0}", 10.0 * (v / top).max(1e-9).log10())).collect::<Vec<_>>().join(" "));
        let show = |c: Vec<f64>| {
            let sd = (c.iter().map(|v| v * v).sum::<f64>() / c.len() as f64).sqrt();
            format!("sd {sd:.1} dB: {}", c.iter().map(|v| format!("{v:+.0}")).collect::<Vec<_>>().join(" "))
        };
        println!("  colour, first 45 ms:  {}", show(colour(&l[..(FS * 0.045) as usize])));
        println!("  colour, whole:        {}", show(colour(&l[..FS as usize])));
        let sum: f64 = l.iter().zip(&r).map(|(a, b)| f64::from(0.5 * (a + b)).powi(2)).sum();
        let each: f64 = l.iter().chain(&r).map(|v| 0.5 * f64::from(v * v)).sum();
        println!("  mono sum: {:+.1} dB (uncorrelated: -3)", 10.0 * (sum / each).log10());
        let [a, b] = play(&s, &click, &silent);
        let p = |x: &[f32], t0: f32, t1: f32| x[(t0 * FS) as usize..(t1 * FS) as usize].iter().map(|v| f64::from(v * v)).sum::<f64>();
        println!("  a left source, L over R: first 45 ms {:+.1} dB, 45-150 ms {:+.1} dB, later {:+.1} dB", 10.0 * (p(&a, 0.0, 0.045) / p(&b, 0.0, 0.045).max(1e-12)).log10(), 10.0 * (p(&a, 0.045, 0.15) / p(&b, 0.045, 0.15)).log10(), 10.0 * (p(&a, 0.15, 1.0) / p(&b, 0.15, 1.0)).log10());
        for f in [440.0f64, 2000.0] {
            let tone: Vec<f32> = (0..4 * n).map(|i| 0.25 * (std::f64::consts::TAU * f * i as f64 / f64::from(FS)).sin() as f32).collect();
            let [l, _] = play(&s, &tone, &tone);
            let (rms, peak, sd) = wobble(&l[n..], f);
            println!("  held {f:.0} Hz: detune {rms:.1} cents rms, {peak:.0} peak; level swings {sd:.1} dB");
        }
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..n).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 8) as f32 / (1 << 24) as f32 - 0.5 }).collect();
        let t = (0..3).map(|_| { let t = Instant::now(); std::hint::black_box(play(&s, &noise, &noise)); t.elapsed().as_secs_f64() }).fold(f64::MAX, f64::min);
        println!("  cost: {:.2} % of a core", t / 2.0 * 100.0);
    }
}
