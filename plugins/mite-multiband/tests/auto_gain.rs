//! The measured auto gain's promises (`mite_dsp::auto_gain`), per band.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mite_core::HistoryTap;
use mite_dsp::auto_gain::AutoGain;
use mite_dsp::dynamics::{Quadrant, Stage};
use mite_dsp::multiband::{MbSettings, BANDS};
use mite_multiband::dsp::{record, MbEngine};

const FS: f32 = 48_000.0;

/// A note in each of the three bands, coming and going.
fn music(seconds: f32, gain: f32) -> Vec<f32> {
    (0..(seconds * FS) as usize)
        .map(|i| {
            let t = i as f32 / FS;
            let note = |f: f32, rate: f32, a: f32| a * ((t * rate).fract() * -4.0).exp() * (t * f * std::f32::consts::TAU).sin();
            gain * (note(80.0, 2.0, 0.6) + note(900.0, 3.1, 0.3) + note(7000.0, 5.3, 0.06))
        })
        .collect()
}

fn set(threshold_db: f32) -> MbSettings {
    let mut s = MbSettings { auto_gain: true, ..MbSettings::default() };
    (s.crossovers[0], s.crossovers[1]) = (Some(250.0), Some(3000.0));
    for (b, by) in [0.0, -6.0, -20.0].into_iter().enumerate() {
        s.bands[b].stage = Stage { on: true, quadrant: Quadrant::Compress, threshold_db: threshold_db + by, ratio: 5.0, ..Stage::default() };
    }
    s
}

fn play(e: &mut MbEngine, x: &[f32], s: &MbSettings) -> Vec<f32> {
    let h = HistoryTap::<{ record::WIDTH }>::new(64);
    let (mut l, mut r) = (x.to_vec(), x.to_vec());
    for (l, r) in l.chunks_mut(480).zip(r.chunks_mut(480)) {
        e.process(&mut [l, r], None, s, &h, None);
    }
    l
}

fn rms_db(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10()
}

fn engine(auto: &Arc<AutoGain>, s: &MbSettings) -> MbEngine {
    let mut e = MbEngine::new(FS, s);
    e.measure_auto(auto.clone());
    e.set_offline(true);
    e.reset(s);
    e
}

/// Heard `x` at `s`, then a control was moved.
fn moved(auto: &Arc<AutoGain>, x: &[f32], s: &MbSettings) -> MbEngine {
    let mut e = engine(auto, s);
    play(&mut e, x, s);
    auto.touch();
    let t = Instant::now();
    while !auto.exact() || auto.offset_db() == 0.0 {
        assert!(t.elapsed() < Duration::from_secs(10), "no measurement");
        std::thread::sleep(Duration::from_millis(2));
    }
    e
}

/// Every band by itself, with its dynamics against without, wherever the threshold goes. (Plain
/// level here, gated loudness in the plugin: they part by some tenths on notes that die away.)
fn holds(gain: f32, linear_phase: bool) {
    let x = music(4.0, gain);
    let auto = Arc::new(AutoGain::default());
    let mut e = moved(&auto, &x, &MbSettings { linear_phase, ..set(-20.0) });
    for t in [-10.0, -30.0, -45.0] {
        let mut s = MbSettings { linear_phase, ..set(t) };
        for b in 0..3 {
            (0..BANDS).for_each(|k| s.bands[k].solo = k == b);
            let mut plain = s;
            plain.bands[b].stage.on = false;
            play(&mut e, &x[..24_000], &s);
            let y = rms_db(&play(&mut e, &x, &s));
            play(&mut e, &x[..24_000], &plain);
            let off = y - rms_db(&play(&mut e, &x, &plain));
            assert!(off.abs() < 1.0, "gain {gain}, threshold {t}, band {b}: {off:+.2} dB");
        }
    }
}

#[test]
fn every_band_keeps_its_level_in_a_quiet_mix() {
    holds(0.05, false);
}

#[test]
fn every_band_keeps_its_level_in_a_loud_mix() {
    holds(0.9, false);
}

#[test]
fn every_band_keeps_its_level_in_linear_phase() {
    holds(0.3, true);
}

#[test]
fn nothing_moves_unless_a_control_does() {
    let auto = Arc::new(AutoGain::default());
    let s = set(-30.0);
    let mut e = moved(&auto, &music(4.0, 0.3), &s);
    // The move answered in full (another setting and back).
    play(&mut e, &music(0.1, 0.3), &set(-31.0));
    play(&mut e, &music(0.1, 0.3), &s);
    let kept = (auto.offsets_db(), auto.save());
    for x in [music(5.0, 1.0), music(5.0, 0.02), vec![0.0; 96_000]] {
        play(&mut e, &x, &s);
    }
    e.reset(&s);
    play(&mut e, &music(1.0, 0.9), &set(-45.0));
    assert_ne!(auto.offsets_db(), kept.0, "automation follows the saved sound");
    play(&mut e, &music(1.0, 0.9), &s);
    assert_eq!((auto.offsets_db(), auto.save()), kept);
}

#[test]
fn a_reopened_session_plays_the_same() {
    use mite_multiband::params::MbParams;
    use nih_plug::prelude::Params;
    let x = music(4.0, 0.3);
    let (p, q) = (MbParams::default(), MbParams::default());
    let mut a = moved(&p.auto, &x, &set(-30.0));
    play(&mut a, &x[..4800], &set(-29.0));
    play(&mut a, &x[..4800], &set(-30.0));
    a.reset(&set(-30.0));
    q.deserialize_fields(&p.serialize_fields());
    assert!(q.auto.exact());
    let mut b = engine(&q.auto, &set(-30.0));
    for t in [-30.0, -40.0, -12.0] {
        assert!(play(&mut a, &x, &set(t)) == play(&mut b, &x, &set(t)), "threshold {t}");
    }
}
