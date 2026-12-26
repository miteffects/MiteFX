//! A session bound to a small document: a made-up voice, or the take in
//! `MITE_LEVELER_SNAP_FILE` (mono f32, 48 kHz).

use std::sync::Arc;
use std::time::Duration;

use mite_ara::testing::{Audio, TestHost};
use mite_leveler::session::Session;

/// Phrases of a buzzing voice at different levels, 48 kHz.
fn voice(seconds: f64) -> Vec<f32> {
    let fs = 48_000.0;
    let mut x: Vec<f32> = (0..(seconds * fs) as usize).map(|i| 2e-4 * ((i * 7919 % 1000) as f32 / 500.0 - 1.0)).collect();
    let mut t0 = 0.5;
    for k in 0.. {
        let len = 1.2 + 0.4 * f64::from(k % 4);
        if t0 + len > seconds {
            break;
        }
        let g = [0.3, 0.08, 0.5, 0.15, 0.03, 0.25][k as usize % 6];
        for i in 0..(len * fs) as usize {
            let t = i as f64 / fs;
            let env = (t / 0.04).min((len - t) / 0.08).min(1.0) * (0.7 + 0.3 * (9.0 * t).sin());
            let v: f64 = (1..12).map(|h| (std::f64::consts::TAU * 170.0 * f64::from(h) * t).sin() / f64::from(h)).sum();
            x[(t0 * fs) as usize + i] += (g * env * v * 0.6) as f32;
        }
        t0 += len + 0.6;
    }
    x
}

pub fn bound() -> (TestHost, Arc<Session>) {
    let x: Vec<f32> = match std::env::var_os("MITE_LEVELER_SNAP_FILE") {
        Some(f) => std::fs::read(f).expect("the take").chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
        None => voice(24.0),
    };
    let fs = 48_000.0;
    let mut host = TestHost::new(mite_ara::factory(&mite_leveler::ara::INFO));
    let seq = host.add_track("Lead Vox");
    let dur = x.len() as f64 / fs;
    let (_s, _m, rg) = host.add_clip_to(seq, Audio { fs, l: x.clone(), r: x }, c"src", c"mod", 0.0, 0.0, dur);
    let session = Session::new();
    session.set_sample_rate(fs as f32);
    // SAFETY: the test host's document controller, made by our factory.
    let inst = unsafe { mite_ara::bind(host.dc, 7, 7) };
    host.give(inst.extension(), rg);
    inst.document.wait_reads(Duration::from_secs(20));
    session.bind_ara(inst);
    session.wait_idle(Duration::from_secs(60));
    (host, session)
}
