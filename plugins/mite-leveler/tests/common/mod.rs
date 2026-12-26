//! A made-up vocal take for Mite Leveler's tests, and a host in Rust holding it.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use mite_ara::testing::{Audio, TestHost};
use mite_leveler::dsp::{LevelerEngine, Transport};
use mite_leveler::session::Session;

pub const FS: f32 = 48_000.0;
/// (start s, length s, level): phrases of a steady buzz.
pub const PHRASES: [(f64, f64, f32); 4] = [(1.0, 1.5, 0.25), (3.5, 1.5, 0.06), (6.0, 2.0, 0.5), (9.0, 1.2, 0.12)];
pub const SECONDS: f64 = 11.0;

/// The take at rate `fs`.
pub fn take(fs: f64) -> Vec<f32> {
    let mut noise = 77u32;
    let mut x: Vec<f32> = (0..(SECONDS * fs) as usize)
        .map(|_| {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            2e-4 * (noise as f32 / u32::MAX as f32 * 2.0 - 1.0)
        })
        .collect();
    for (at, len, g) in PHRASES {
        for i in 0..(len * fs) as usize {
            let t = i as f64 / fs;
            let env = (t / 0.03).min((len - t) / 0.05).min(1.0);
            let v: f64 = (1..15).map(|h| (std::f64::consts::TAU * 180.0 * f64::from(h) * t).sin() / f64::from(h)).sum();
            x[(at * fs) as usize + i] += g * (0.5 * env * v) as f32;
        }
    }
    x
}

/// An instance bound to `host` with `roles` (7: all; 6: editor; 1: playback), given `regions`.
pub fn bound(host: &TestHost, roles: i32, regions: &[mite_ara::sys::ARAPlaybackRegionRef]) -> Arc<Session> {
    let s = Session::new();
    s.set_sample_rate(FS);
    // SAFETY: the test host's document controller, made by our factory.
    let inst = unsafe { mite_ara::bind(host.dc, 7, roles) };
    for r in regions {
        host.give(inst.extension(), *r);
    }
    assert!(inst.document.wait_reads(Duration::from_secs(20)));
    s.bind_ara(inst);
    settle(&s);
    s
}

pub fn settle(s: &Session) {
    for _ in 0..2 {
        assert!(s.wait_idle(Duration::from_secs(60)));
        s.sync_ara();
    }
    assert!(s.wait_idle(Duration::from_secs(60)));
}

/// One track "Lead Vox" with the take from song time 0.
pub fn lead() -> (TestHost, mite_ara::sys::ARAPlaybackRegionRef, mite_ara::sys::ARAAudioModificationRef) {
    let x = take(f64::from(FS));
    let mut host = TestHost::new(mite_ara::factory(&mite_leveler::ara::INFO));
    let seq = host.add_track("Lead Vox");
    let (_s, md, rg) = host.add_clip_to(seq, Audio { fs: f64::from(FS), l: x.clone(), r: x }, c"src", c"mod", 0.0, 0.0, SECONDS);
    (host, rg, md)
}

/// Plays song samples `from`..`from + n`, the input full of 0.5 (which ARA ignores).
pub fn play(e: &mut LevelerEngine, s: &Session, from: i64, n: usize, bypass: bool) -> (Vec<f32>, Vec<f32>) {
    let (mut a, mut b) = (Vec::with_capacity(n), Vec::with_capacity(n));
    while a.len() < n {
        let k = 480.min(n - a.len());
        let (mut l, mut r) = (vec![0.5f32; k], vec![0.5f32; k]);
        e.process(&mut [&mut l, &mut r], Transport { playing: true, pos: Some(from + a.len() as i64) }, bypass, s);
        a.extend_from_slice(&l);
        b.extend_from_slice(&r);
    }
    (a, b)
}

/// RMS of phrase `k`'s middle, dB.
pub fn level(x: &[f32], k: usize) -> f32 {
    let (at, len, _) = PHRASES[k];
    let fs = f64::from(FS);
    let w = &x[((at + 0.3) * fs) as usize..((at + len - 0.3) * fs) as usize];
    10.0 * (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).log10()
}
