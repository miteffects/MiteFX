//! The measured auto makeup's promises: the level holds when a control is moved, nothing moves by
//! itself, automation follows the saved sound, a reopened session is the same.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mite_comp::auto_gain::AutoGain;
use mite_comp::dsp::{CompEngine, Output};
use mite_core::HistoryTap;
use mite_dsp::dynamics::{CompSettings, Stage};

const FS: f32 = 48_000.0;

/// Notes with gaps, their level going up and down by `swing` dB.
fn phrase(seconds: f32, gain: f32) -> Vec<f32> {
    (0..(seconds * FS) as usize)
        .map(|i| {
            let t = i as f32 / FS;
            let env = ((t * 2.7).fract() * -5.0).exp() * (0.6 + 0.4 * (t * 0.9).sin());
            gain * env * ((t * 220.0 * std::f32::consts::TAU).sin() + 0.4 * (t * 1330.0 * std::f32::consts::TAU).sin())
        })
        .collect()
}

fn set(threshold_db: f32) -> CompSettings {
    let mut s = CompSettings { auto_makeup: true, ..CompSettings::default() };
    s.stages[0] = Stage { on: true, threshold_db, ratio: 6.0, attack_ms: 2.0, release_ms: 80.0, ..Stage::default() };
    s
}

fn play(e: &mut CompEngine, x: &[f32], s: &CompSettings) -> Vec<f32> {
    let h = HistoryTap::new(64);
    let mut y = x.to_vec();
    for b in y.chunks_mut(480) {
        e.process(&mut [b], None, s, &Output::default(), &h);
    }
    y
}

fn rms_db(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10()
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let t = Instant::now();
    while !done() {
        assert!(t.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn engine(auto: &Arc<AutoGain>, s: &CompSettings) -> CompEngine {
    let mut e = CompEngine::new(FS, s);
    e.measure_auto(auto.clone());
    e.set_offline(true);
    e.reset(s, &Output::default());
    e
}

/// Heard `x` at `s`, then a control was moved.
fn moved(auto: &Arc<AutoGain>, x: &[f32], s: &CompSettings) -> CompEngine {
    let mut e = engine(auto, s);
    play(&mut e, x, s);
    let before = auto.offset_db();
    auto.touch();
    wait("no measurement", || auto.exact() && auto.offset_db() != before);
    e
}

#[test]
fn the_level_holds_wherever_the_threshold_goes_and_however_loud_the_track_is() {
    for gain in [0.03, 0.2, 0.9] {
        let x = phrase(4.0, gain);
        let auto = Arc::new(AutoGain::default());
        let mut e = moved(&auto, &x, &set(-20.0));
        for t in [-5.0, -15.0, -25.0, -35.0, -45.0, -55.0] {
            let s = set(t);
            play(&mut e, &x[..4800], &s);
            let y = play(&mut e, &x, &s);
            let off = rms_db(&y) - rms_db(&x);
            assert!(off.abs() < 0.8, "gain {gain}, threshold {t}: {off:+.2} dB");
        }
    }
}

#[test]
fn nothing_moves_unless_a_control_does() {
    let auto = Arc::new(AutoGain::default());
    let s = set(-30.0);
    let mut e = moved(&auto, &phrase(4.0, 0.3), &s);
    let (offset, text) = (auto.offset_db(), auto.save());
    // Much louder, much quieter, silence, a stop: the makeup and the sample stay.
    for x in [phrase(5.0, 1.0), phrase(5.0, 0.02), vec![0.0; 96_000]] {
        play(&mut e, &x, &s);
    }
    e.reset(&s, &Output::default());
    // Automation (no touch) follows the same sound: back at the start it is the same again.
    play(&mut e, &phrase(1.0, 0.9), &set(-45.0));
    let deep = auto.offset_db();
    assert_ne!(deep, offset);
    play(&mut e, &phrase(1.0, 0.9), &s);
    assert_eq!((auto.offset_db(), auto.save()), (offset, text));
}

#[test]
fn before_anything_was_heard_it_is_the_law_and_playing_does_not_change_that() {
    let auto = Arc::new(AutoGain::default());
    let (x, s) = (phrase(5.0, 0.3), set(-30.0));
    let mut e = engine(&auto, &s);
    let mut law = CompEngine::new(FS, &s);
    law.reset(&s, &Output::default());
    // Touched with nothing heard.
    auto.touch();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(play(&mut e, &x, &s), play(&mut law, &x, &s));
    assert!(!auto.exact());
}

#[test]
fn a_reopened_session_plays_the_same_and_so_does_its_automation() {
    let x = phrase(4.0, 0.3);
    let auto = Arc::new(AutoGain::default());
    let mut a = moved(&auto, &x, &set(-30.0));
    a.reset(&set(-30.0), &Output::default());
    let again = Arc::new(AutoGain::default());
    again.load(auto.save().as_deref());
    let mut b = engine(&again, &set(-30.0));
    for t in [-30.0, -40.0, -12.0] {
        assert!(play(&mut a, &x, &set(t)) == play(&mut b, &x, &set(t)), "threshold {t}");
    }
}

#[test]
fn the_state_carries_the_sound() {
    use mite_comp::params::{CompParams, AUTO_GAIN_KEY};
    use nih_plug::prelude::Params;
    let (p, q) = (CompParams::default(), CompParams::default());
    assert!(!p.serialize_fields().contains_key(AUTO_GAIN_KEY));
    drop(moved(&p.auto, &phrase(4.0, 0.3), &set(-30.0)));
    q.deserialize_fields(&p.serialize_fields());
    assert!(q.auto.exact());
    assert_eq!(q.auto.save(), p.auto.save());
    q.deserialize_fields(&Default::default());
    assert!(!q.auto.exact() && q.auto.offset_db() == 0.0);
}
