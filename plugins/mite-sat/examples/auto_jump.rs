//! How long auto gain takes to answer a sudden move of the drive, and how far off the level is
//! meanwhile: real time, an f32 stereo file. `cargo run --profile fasttest -p mite_sat --example auto_jump -- <audio.f32> <from dB> <to dB> <model index> <factor> <input dB> <bands>`
use std::sync::Arc;
use std::time::{Duration, Instant};
use mite_core::HistoryTap;
use mite_dsp::{auto_gain::AutoGain, loudness::KWeighting, sat::{Model, SatSettings}};
use mite_sat::dsp::{Output, SatEngine};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (gain, bands): (f32, usize) = (10f32.powf(a[5].parse::<f32>().expect("input dB") / 20.0), a[6].parse().expect("bands"));
    let bytes = std::fs::read(&a[0]).expect("audio");
    let x: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4")) * gain).collect();
    let (from, to, model, factor): (f32, f32, usize, usize) = (a[1].parse().expect("from"), a[2].parse().expect("to"), a[3].parse().expect("model"), a[4].parse().expect("factor"));
    let fs = 44_100.0;
    let mut s = SatSettings { auto_gain: true, ..SatSettings::default() };
    for k in 0..bands {
        (s.bands[k].model, s.bands[k].drive_db) = (Model::from_index(model), from);
        if k + 1 < bands { s.crossovers[k] = Some(120.0 * 2.5f32.powi(k as i32)); }
    }
    let auto = Arc::new(AutoGain::default());
    let mut e = SatEngine::new(fs, factor, &s);
    e.measure_auto(auto.clone());
    let out = Output::default();
    e.prepare(fs, factor, &s, &out, false);
    let history = HistoryTap::new(6000);
    let mut k: [KWeighting; 4] = std::array::from_fn(|_| KWeighting::new(f64::from(fs)));
    let (block, mut acc, mut t0) = (441usize, (0.0f64, 0.0f64), Instant::now());
    let mut last = auto.offsets_db()[0];
    let jump = 350; // blocks of 10 ms
    for (i, c) in x.chunks_exact(2 * block).enumerate().take(jump + 150) {
        if i == jump { s.bands[..bands].iter_mut().for_each(|b| b.drive_db = to); auto.touch(); t0 = Instant::now(); }
        let mut l: Vec<f32> = c.iter().step_by(2).copied().collect();
        let mut r: Vec<f32> = c.iter().skip(1).step_by(2).copied().collect();
        let p = |k: &mut [KWeighting], l: &[f32], r: &[f32]| l.iter().map(|v| k[0].run(*v).powi(2)).sum::<f64>() + r.iter().map(|v| k[1].run(*v).powi(2)).sum::<f64>();
        acc.0 += p(&mut k[..2], &l, &r);
        e.follow_auto(&mut [&mut l, &mut r], &s);
        e.process(&mut [&mut l, &mut r], &s, factor, false, &out, &history, None);
        acc.1 += p(&mut k[2..], &l, &r);
        let now = auto.offsets_db()[0];
        if now != last { println!("   correction {last:+.2} -> {now:+.2} dB, {:.0} ms after the move", t0.elapsed().as_secs_f64() * 1e3); last = now; }
        if i % 10 == 9 { if i > jump - 30 { print!("{:+.1} ", 10.0 * (acc.1 / acc.0).log10()); } acc = (0.0, 0.0); if i + 1 == jump { print!(" | "); } }
        std::thread::sleep(Duration::from_millis(10).saturating_sub(Duration::from_micros(300)));
    }
    println!();
}
