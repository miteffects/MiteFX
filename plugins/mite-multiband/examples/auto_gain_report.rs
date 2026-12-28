//! The measured auto gain on real mixes and tracks, through the whole engine: 8 s play, a control
//! is moved, and the 10 s after it are compared with their input (K-weighted, gated).
//!
//! `cargo run --profile fasttest -p mite_multiband --example auto_gain_report -- <folder of stereo 44.1 kHz .f32> <folder of mono ones> [cases]`

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mite_core::HistoryTap;
use mite_dsp::auto_gain::AutoGain;
use mite_dsp::dynamics::{Detector, Quadrant, Stage};
use mite_dsp::loudness::KWeighting;
use mite_dsp::multiband::MbSettings;
use mite_multiband::dsp::{record, MbEngine};

const FS: f32 = 44_100.0;
type Stereo = [Vec<f32>; 2];

struct Rng(u32);
impl Rng {
    fn r(&mut self, a: f32, b: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        a + (b - a) * (self.0 as f32 / u32::MAX as f32)
    }
}

fn read(dir: &str, channels: usize) -> Vec<(String, Stereo)> {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "f32")).collect();
    files.sort();
    files.iter().map(|p| {
        let x: Vec<f32> = std::fs::read(p).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        (p.file_stem().unwrap().to_string_lossy().into_owned(), std::array::from_fn(|c| x.iter().skip(c % channels).step_by(channels).copied().collect()))
    }).collect()
}

fn blocks(x: &[&[f32]; 2]) -> Vec<f64> {
    let mut out = vec![0.0; x[0].len() / 4410];
    for ch in x {
        let mut k = KWeighting::new(f64::from(FS));
        for (o, b) in out.iter_mut().zip(ch.chunks_exact(4410)) {
            *o += b.iter().map(|v| k.run(*v).powi(2)).sum::<f64>() / 4410.0;
        }
    }
    out
}

fn change(x: &[&[f32]; 2], y: &Stereo) -> f64 {
    let (i, o) = (blocks(x), blocks(&[&y[0], &y[1]]));
    let mean = i.iter().sum::<f64>() / i.len() as f64;
    let sum = |v: &[f64]| (0..i.len()).filter(|&k| i[k] > (mean * 0.1).max(1e-7)).map(|k| v[k]).sum::<f64>();
    10.0 * (sum(&o) / sum(&i)).log10()
}

fn run(e: &mut MbEngine, x: &[&[f32]; 2], s: &MbSettings) -> Stereo {
    let h = HistoryTap::<{ record::WIDTH }>::new(64);
    let mut y = [x[0].to_vec(), x[1].to_vec()];
    let [a, b] = &mut y;
    for (a, b) in a.chunks_mut(512).zip(b.chunks_mut(512)) {
        e.process(&mut [a, b], None, s, &h, None);
    }
    y
}

fn stat(name: &str, v: impl Iterator<Item = f64>) {
    let mut v: Vec<f64> = v.map(f64::abs).collect();
    v.sort_by(f64::total_cmp);
    if let Some(worst) = v.last() {
        println!("  {name:<34} avg {:5.2}  95 % under {:5.2}  worst {worst:5.2}  ({})", v.iter().sum::<f64>() / v.len() as f64, v[(v.len() - 1) * 95 / 100], v.len());
    }
}

struct Case { mix: bool, law: f64, same: f64, next: f64, ms: f64, bytes: usize, exact: bool, about: String }

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (mixes, tracks) = (read(&args[1], 2), read(&args[2], 1));
    let cases: usize = args.get(3).map_or(120, |v| v.parse().unwrap());
    let (next, all) = (AtomicUsize::new(0), Mutex::new(Vec::<Case>::new()));
    let sec = FS as usize;
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                if k >= cases { return; }
                let mix = k % 2 == 0;
                let from = if mix { &mixes } else { &tracks };
                let (name, x) = &from[k / 2 % from.len()];
                let mut g = Rng(0x9e37 + 7919 * k as u32);
                (0..5).for_each(|_| { g.r(0.0, 1.0); });
                let gain = 10f32.powf(g.r(-14.0, 0.0) / 20.0);
                let level = |at: usize, n: usize| 10.0 * (x[0][at..at + n].iter().map(|v| v * v * gain * gain).sum::<f32>() / n as f32 + 1e-12).log10();
                let (mut at, mut db) = (0, -99.0);
                for _ in 0..50 {
                    at = g.r(0.0, (x[0].len() - 18 * sec) as f32) as usize;
                    db = level(at + 4 * sec, 4 * sec);
                    if db > -55.0 && level(at + 8 * sec, 10 * sec) > -55.0 { break; }
                }
                let x: Stereo = std::array::from_fn(|c| x[c][at..at + 18 * sec].iter().map(|v| v * gain).collect());
                let mut s = MbSettings { auto_gain: true, ..MbSettings::default() };
                for (c, (lo, hi)) in s.crossovers.iter_mut().zip([(80.0, 200.0), (350.0, 800.0), (1500.0, 3500.0), (5000.0, 9000.0)]) {
                    *c = Some(g.r(lo, hi));
                }
                for (b, tilt) in s.bands.iter_mut().zip([-3.0, -4.0, -8.0, -14.0, -20.0]) {
                    b.stage = Stage { on: g.r(0.0, 1.0) < 0.85, quadrant: Quadrant::Compress, threshold_db: (db + tilt + g.r(-12.0, 10.0)).clamp(-60.0, 0.0), ratio: g.r(1.3, 8.0), knee_db: g.r(0.0, 18.0), attack_ms: g.r(1.0, 60.0), release_ms: g.r(20.0, 400.0), detector: Detector::from_index(k % 3), ..Stage::default() };
                }
                let cut = 8 * sec;
                let (heard, after, last4) = ([&x[0][..cut], &x[1][..cut]], [&x[0][cut..], &x[1][cut..]], [&x[0][cut / 2..cut], &x[1][cut / 2..cut]]);
                let mut plain = MbEngine::new(FS, &s);
                let law = change(&after, &run(&mut plain, &after, &s));
                let auto = Arc::new(AutoGain::default());
                let mut e = MbEngine::new(FS, &s);
                e.measure_auto(auto.clone());
                e.set_offline(true);
                e.reset(&s);
                run(&mut e, &heard, &s);
                let before = auto.offsets_db();
                let t0 = Instant::now();
                auto.touch();
                while (auto.offsets_db() == before || !auto.exact()) && t0.elapsed() < Duration::from_millis(3000) { std::thread::sleep(Duration::from_millis(1)); }
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                e.reset(&s);
                let same = change(&last4, &run(&mut e, &heard, &s).map(|c| c[cut / 2..].to_vec()));
                e.reset(&s);
                let nxt = change(&after, &run(&mut e, &after, &s));
                all.lock().unwrap().push(Case { mix, law, same, next: nxt, ms, bytes: auto.save().map_or(0, |t| t.len()), exact: auto.exact(), about: format!("{name} at {:.0} s, {db:.0} dB", at as f32 / FS) });
            });
        }
    });
    let mut all = all.into_inner().unwrap();
    println!("out against in, dB");
    for (what, mix) in [("mixes", true), ("tracks", false)] {
        stat(&format!("{what}: law, next 10 s"), all.iter().filter(|c| c.mix == mix).map(|c| c.law));
        stat(&format!("{what}: measured, same 4 s"), all.iter().filter(|c| c.mix == mix).map(|c| c.same));
        stat(&format!("{what}: measured, next 10 s"), all.iter().filter(|c| c.mix == mix).map(|c| c.next));
    }
    println!("too little sound heard before the move (the law stands): {} of {}", all.iter().filter(|c| !c.exact).count(), all.len());
    all.retain(|c| c.exact);
    println!("where it was measured:");
    stat("same 4 s", all.iter().map(|c| c.same));
    stat("next 10 s", all.iter().map(|c| c.next));
    println!("answer: average {:.0} ms, worst {:.0}; saved text at most {} kB", all.iter().map(|c| c.ms).sum::<f64>() / all.len() as f64, all.iter().map(|c| c.ms).fold(0.0, f64::max), all.iter().map(|c| c.bytes).max().unwrap_or(0) / 1000);
    all.sort_by(|a, b| b.same.abs().total_cmp(&a.same.abs()));
    all.iter().take(5).for_each(|c| println!("  {:+.1} (next {:+.1}, law {:+.1}) {}", c.same, c.next, c.law, c.about));
}
