//! A reset plays as a fresh start (2026-12-19 sweep): whatever an engine heard before, after
//! `reset` the same input gives the same output, sample for sample, as a new engine. A host resets
//! on a transport jump; an engine that kept something (a random walk, an LFO's phase) made a render
//! after a jump differ from one made fresh, by 2.4 dB in Mite Delay's Tape mode.

use mite_dsp::delay::{DelayLine, DelaySettings, Mode as DelayMode};
use mite_dsp::modulation::{Mod, ModSettings, Mode, Transport};
use mite_dsp::reverb::{Reverb, ReverbKind, ReverbSettings};

const FS: f32 = 48_000.0;
const NO_TRANSPORT: Transport = Transport { tempo: None, beats: None, playing: false };

fn music(n: usize, seed: u32, gain: f32) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let t = i as f32 / FS;
            let env = (-((i % 12_000) as f32) / 2400.0).exp();
            gain * env * (0.5 * (s as f32 / u32::MAX as f32 - 0.5) + 0.6 * (std::f32::consts::TAU * 220.0 * t).sin())
        })
        .collect()
}

/// `run(engine, input) → output` on a fresh engine, and on one that heard something loud first
/// and was reset: they must agree.
fn check<E>(what: &str, mut fresh: E, mut used: E, run: impl Fn(&mut E, &[f32]) -> Vec<f32>, reset: impl Fn(&mut E)) {
    let x = music(96_000, 7, 0.3);
    let a = run(&mut fresh, &x);
    let _ = run(&mut used, &music(144_000, 11, 0.9));
    reset(&mut used);
    let b = run(&mut used, &x);
    let worst = a.iter().zip(&b).fold(0.0f32, |m, (p, q)| m.max((p - q).abs()));
    assert!(worst < 1e-6, "{what}: a reset left {worst} behind");
}

#[test]
fn delay_resets_to_a_fresh_start() {
    for mode in [DelayMode::Digital, DelayMode::Tape, DelayMode::Bbd] {
        let mut s = DelaySettings { mode, mod_depth: 0.5, diffusion: 0.4, drive: 0.4, ..DelaySettings::default() };
        s.taps[0].on = true;
        s.taps[0].feedback = 0.6;
        // The loop EQ kept its filters' state through a reset until 2026-12-28.
        s.eq[0].enabled = true;
        s.eq[0].gain_db = 6.0;
        let run = |d: &mut DelayLine, x: &[f32]| {
            let (mut l, mut r) = (vec![0.0f32; x.len()], vec![0.0f32; x.len()]);
            for ((a, b), c) in l.chunks_mut(512).zip(r.chunks_mut(512)).zip(x.chunks(512)) {
                d.process([c, c], [a, b], true, &s);
            }
            l.extend_from_slice(&r);
            l
        };
        check(&format!("Delay {mode:?}"), DelayLine::new(FS, &s), DelayLine::new(FS, &s), run, |d| d.reset(&s));
    }
}

#[test]
fn reverb_resets_to_a_fresh_start() {
    for kind in [ReverbKind::Room, ReverbKind::Hall, ReverbKind::Plate, ReverbKind::Shimmer] {
        let s = ReverbSettings { kind, size: 0.8, decay_s: 4.0, mod_depth: 0.6, shimmer: 0.5, ..ReverbSettings::default() };
        let run = |v: &mut Reverb, x: &[f32]| {
            let (mut l, mut r) = (vec![0.0f32; x.len()], vec![0.0f32; x.len()]);
            for ((a, b), c) in l.chunks_mut(512).zip(r.chunks_mut(512)).zip(x.chunks(512)) {
                v.process([c, c], [a, b], true, &s);
            }
            l.extend_from_slice(&r);
            l
        };
        check(&format!("Verb {kind:?}"), Reverb::new(FS, &s), Reverb::new(FS, &s), run, |v| v.reset(&s));
    }
}

#[test]
fn mod_resets_to_a_fresh_start() {
    for mode in [Mode::Chorus, Mode::Ensemble, Mode::Flanger, Mode::Phaser, Mode::Vibrato, Mode::Rotary, Mode::Micro] {
        let s = ModSettings { mode, depth: 0.7, ..ModSettings::default() };
        let run = |m: &mut Mod, x: &[f32]| {
            let (mut l, mut r) = (vec![0.0f32; x.len()], vec![0.0f32; x.len()]);
            for ((a, b), c) in l.chunks_mut(512).zip(r.chunks_mut(512)).zip(x.chunks(512)) {
                m.process([c, c], [a, b], false, &s, &NO_TRANSPORT);
            }
            l.extend_from_slice(&r);
            l
        };
        check(&format!("Mod {mode:?}"), Mod::new(FS, &s), Mod::new(FS, &s), run, |m| m.reset(&s));
    }
}
