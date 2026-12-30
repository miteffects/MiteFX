//! ALIGN from end to end: the instances' engines, the recorders, the worker, the places, the sound.

mod common;

use common::{takes, Rig, FS, MICS};
use mite_align::dsp::{latency, AlignEngine, Transport};
use mite_align::kit::{Kit, Member};
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[test]
fn one_press_puts_every_mic_in_its_place() {
    let mut rig = Rig::aligned(14.0);
    for ((name, shift, inverted), m) in MICS.iter().zip(&rig.members) {
        let mic = m.mic();
        assert!((mic.shift_ms - shift).abs() < 0.08 && mic.inverted == *inverted, "{name}: {:.2} ms, flipped {} ({:?})", mic.shift_ms, mic.inverted, rig.kit.progress());
    }
    // And it is heard: the close mics and the overhead add up better than as recorded.
    let x = takes(6.0);
    let sum = |t: &[Vec<f32>], d: usize| -> Vec<f32> { (24_000..t[0].len() - 6000).map(|i| (0..5).map(|k| t[k][i + d]).sum()).collect() };
    let level = |v: &[f32]| 10.0 * (v.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>()).log10();
    rig.play(&x, 0);
    let after = level(&sum(&rig.play(&x, 0), latency(FS)));
    let before = level(&sum(&x, 0));
    assert!(after > before + 1.5, "{before:.1} → {after:.1} dB");
    // Undone in one step, for all of them.
    rig.kit.undo(&rig.members[2], false);
    assert!(rig.members.iter().all(|m| m.mic().shift_ms == 0.0 && !m.mic().inverted));
    rig.kit.undo(&rig.members[1], true);
    assert!((rig.members[0].mic().shift_ms - 3.4).abs() < 0.08);
}

#[test]
fn no_reference_says_so_and_records_nothing() {
    let rig = Rig::new(&["KICK", "SNARE"]);
    rig.kit.align(&rig.members[0]);
    assert!(!rig.kit.running() && rig.kit.progress().said.contains("reference"));
}

#[test]
fn a_run_nobody_plays_for_ends_on_the_second_press() {
    let rig = Rig::new(&["KICK", "OH"]);
    rig.kit.align(&rig.members[0]);
    assert!(rig.kit.running());
    rig.kit.align(&rig.members[1]);
    rig.wait();
    assert!(rig.kit.progress().said.contains("Nothing played"));
}

fn lone() -> (Arc<Member>, AlignEngine) {
    let kit: &'static Kit = Box::leak(Box::default());
    let m = Arc::new(Member::new(kit));
    (m.clone(), AlignEngine::new(FS, m))
}

const STILL: Transport = Transport { playing: false, pos: None };

#[test]
fn a_mic_that_does_not_move_is_only_late() {
    let (_, mut e) = lone();
    let x: Vec<f32> = (0..20_000).map(|i| ((i * 7919 % 1000) as f32 / 500.0) - 1.0).collect();
    let mut y = x.clone();
    y.chunks_mut(333).for_each(|b| e.process(&mut [b], STILL, false));
    let worst = (latency(FS)..x.len()).map(|i| (y[i] - x[i - latency(FS)]).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-7, "{worst}");
}

#[test]
fn a_moved_mic_is_late_by_its_shift_and_moving_it_does_not_click() {
    let (m, mut e) = lone();
    m.set(|mic| mic.shift_ms = 2.0);
    let _ = m.kernel.take();
    e.prepare(FS);
    let mut x = vec![0.0f32; 8000];
    x[100] = 1.0;
    e.process(&mut [&mut x], STILL, false);
    let at = x.iter().position(|v| *v > 0.5).expect("the impulse");
    assert_eq!(at, 100 + latency(FS) + 96);
    // A steady tone while it is dragged about: no step beyond the tone's own.
    let mut last = 0.0f32;
    let mut worst = 0.0f32;
    for b in 0..200 {
        if b > 40 && b % 3 == 0 {
            m.set(|mic| mic.shift_ms = ((b as f32) * 0.37).sin() * 8.0);
        }
        let mut y: Vec<f32> = (0..256).map(|i| (std::f32::consts::TAU * 200.0 * (b * 256 + i) as f32 / FS).sin()).collect();
        e.process(&mut [&mut y], STILL, false);
        for v in y {
            if b > 20 { worst = worst.max((v - last).abs()) }
            last = v;
        }
    }
    let own = std::f32::consts::TAU * 200.0 / FS;
    assert!(worst < 2.5 * own, "{worst} against {own}");
}

#[test]
fn the_compare_switch_is_never_rendered() {
    let (m, mut e) = lone();
    m.set(|mic| mic.inverted = true);
    e.prepare(FS);
    m.kit.as_recorded.store(true, Ordering::Relaxed);
    let mut run = |offline: bool| {
        e.set_offline(offline);
        e.reset();
        let mut x = vec![0.5f32; 8000];
        e.process(&mut [&mut x], STILL, false);
        x[7999]
    };
    assert!((run(false) - 0.5).abs() < 1e-6 && (run(true) + 0.5).abs() < 1e-6);
}

#[test]
fn a_mic_is_saved_and_a_broken_one_is_harmless() {
    let rig = Rig::aligned(14.0);
    let (other, _) = lone();
    other.load(&rig.members[1].save());
    assert_eq!(other.mic(), rig.members[1].mic());
    for broken in ["", "{}", "[1]", r#"{"shift_ms":1e30,"phase":[1,2]}"#, r#"{"role":"Trumpet"}"#] {
        other.load(broken);
        let mic = other.mic();
        assert!(mic.shift_ms.abs() <= 8.0 && mic.phase.is_empty(), "{broken}: {mic:?}");
    }
}
