//! Mite Leveler's engine on a real take (mono f32 file): its phrases and breaths, their loudness
//! and gains, and how even the voice is before and after.
//!
//! `cargo run --profile fasttest -p mite-dsp --example leveler_probe -- <fs> <audio.f32> [detail] [list]`

use mite_dsp::leveler::{Edits, Settings, analyse, loudness_of};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let fs: f64 = a[0].parse().expect("fs");
    let x: Vec<f32> = std::fs::read(&a[1]).expect("audio").chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let detail: f32 = a.get(2).map_or(0.5, |d| d.parse().expect("detail"));
    let t = std::time::Instant::now();
    let an = analyse(&x, None, fs);
    let t_an = t.elapsed();
    let s = Settings { detail, amount: 1.0, ..Settings::default() };
    let target = loudness_of(&[(&an, 0, x.len())]).unwrap_or(-20.0);
    let t = std::time::Instant::now();
    let plan = an.plan(&s, &Edits::default(), target);
    println!("{:.0} s: analysed in {:.0} ms, planned in {:.1} ms", x.len() as f64 / fs, t_an.as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 1e3);
    println!("floor {:.1}  gate {:.1}  loud {:.1}  voice {target:.1} LUFS  words {}  breaths {}", an.floor_db, an.gate_db, an.loud_db, an.words.len(), an.breaths.len());
    let voice: Vec<_> = plan.phrases.iter().filter(|p| !p.breath).collect();
    let spread = |v: Vec<f32>| {
        let m = v.iter().sum::<f32>() / v.len().max(1) as f32;
        (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len().max(1) as f32).sqrt()
    };
    let secs: f64 = voice.iter().map(|p| (p.end - p.start) as f64 / fs).sum();
    println!("{} phrases, {secs:.0} s of voice; spread {:.1} dB before, {:.1} after; gains {:.1} to {:.1}", voice.len(), spread(voice.iter().map(|p| p.level_db).collect()), spread(voice.iter().map(|p| p.level_db + p.gain_db).collect()), voice.iter().map(|p| p.gain_db).fold(99.0, f32::min), voice.iter().map(|p| p.gain_db).fold(-99.0, f32::max));
    if a.get(3).is_some() {
        for p in &plan.phrases {
            println!("{:8.2}–{:8.2} s {:5.2}  {}  {:6.1} LUFS  peak {:6.1}  gain {:+5.1}", p.start as f64 / fs, p.end as f64 / fs, (p.end - p.start) as f64 / fs, if p.breath { "breath" } else { "voice " }, p.level_db, p.peak_db, p.gain_db);
        }
    }
}
