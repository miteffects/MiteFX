//! ALIGN from end to end: the instances' engines, the recorders, the worker, the places, the sound.

mod common;

use common::{takes, Rig, FS, MICS, Track};
use mite_kit::dsp::{latency, AlignEngine, Transport};
use mite_kit::kit::{Job, Kit, Member, OnMain, Stage};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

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
    y.chunks_mut(333).for_each(|b| e.process(&mut [b], STILL, false, false));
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
    e.process(&mut [&mut x], STILL, false, false);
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
        e.process(&mut [&mut y], STILL, false, false);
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
        e.process(&mut [&mut x], STILL, false, false);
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

/// The made-up kit in a project, each mic trimmed differently: what counts is where it is in the
/// song.
fn project(answers: bool) -> Rig {
    let names: Vec<&str> = MICS.iter().map(|m| m.0).collect();
    Rig::in_project(&names, takes(24.0), FS, 96_000, answers)
}

#[test]
fn the_project_is_read_without_playing_it() {
    let rig = project(true);
    rig.kit.align(&rig.members[3]);
    assert_eq!(rig.kit.progress().stage, Stage::Reading);
    rig.wait();
    for ((name, shift, inverted), m) in MICS.iter().zip(&rig.members) {
        let mic = m.mic();
        assert!((mic.shift_ms - shift).abs() < 0.08 && mic.inverted == *inverted, "{name}: {:.2} ms, flipped {} ({:?})", mic.shift_ms, mic.inverted, rig.kit.progress());
    }
    assert!(!rig.members[0].excerpts().is_empty());
}

#[test]
fn a_mic_that_cannot_be_read_makes_all_of_them_listen() {
    let mut rig = project(true);
    rig.members[1].set_host(None, None);
    rig.kit.align(&rig.members[0]);
    assert_eq!(rig.kit.progress().stage, Stage::Waiting);
    // (The recorders are handed out by the worker.)
    std::thread::sleep(Duration::from_millis(100));
    rig.play(&takes(14.0), 0);
    rig.stop();
    rig.wait();
    assert!((rig.members[1].mic().shift_ms - 2.2).abs() < 0.08);
}

#[test]
fn a_reading_that_is_stopped_or_gets_no_answer_moves_nothing() {
    let rig = project(false);
    rig.kit.align(&rig.members[0]);
    rig.kit.align(&rig.members[0]);
    rig.wait();
    // Off the main thread nothing is read: it listens instead.
    let ran = Arc::new(AtomicBool::new(false));
    let wrong: OnMain = Arc::new({ let ran = ran.clone(); move |job: Job| { ran.store(true, Ordering::Relaxed); job() } });
    let rig2 = project(true);
    let audio = Track { main: std::thread::current().id(), at: 0, audio: vec![0.1; 1000] };
    rig2.members[0].set_host(Some(Arc::new(audio)), Some(wrong));
    rig2.kit.align(&rig2.members[0]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(ran.load(Ordering::Relaxed));
    assert_eq!(rig2.kit.progress().stage, Stage::Waiting);
    rig2.kit.align(&rig2.members[0]);
    rig2.wait();
    assert!(rig.members.iter().chain(&rig2.members).all(|m| m.mic().shift_ms == 0.0));
}

/// A track whose files say their rate, and what it was read at.
struct Filed(Track, u32, Arc<std::sync::Mutex<Vec<u32>>>);

impl mite_kit::kit::Items for Filed {
    fn on_main(&self) -> bool {
        self.0.on_main()
    }
    fn file_rate(&self) -> Option<u32> {
        Some(self.1)
    }
    fn span(&self, rate: u32) -> Option<(f64, f64)> {
        self.0.span(rate)
    }
    fn read(&self, from: i64, rate: u32, n: usize, budget: Duration) -> Option<Vec<f32>> {
        self.2.lock().expect("the list").push(rate);
        self.0.read(from, rate, n, budget)
    }
    fn close(&self) {}
}

#[test]
fn files_are_read_at_their_own_rate() {
    // (files at, the engine at, read at): 96 kHz files would only be more of the same.
    for (file, engine, want) in [(48_000, 44_100.0, 48_000), (44_100, 48_000.0, 44_100), (96_000, 48_000.0, 48_000)] {
        let names: Vec<&str> = MICS.iter().map(|m| m.0).collect();
        let rig = Rig::at(&names, engine);
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let main = std::thread::spawn(move || rx.iter().for_each(|job| job()));
        let on_main: mite_kit::kit::OnMain = Arc::new(move |job| tx.send(job).expect("the main thread"));
        let read = Arc::new(std::sync::Mutex::new(Vec::new()));
        for (m, audio) in rig.members.iter().zip(takes(14.0)) {
            m.set_host(Some(Arc::new(Filed(Track { main: main.thread().id(), at: 0, audio }, file, read.clone()))), Some(on_main.clone()));
        }
        rig.kit.align(&rig.members[0]);
        rig.wait();
        let read = read.lock().expect("the list");
        assert!(!read.is_empty() && read.iter().all(|r| *r == want), "files at {file}: {read:?}");
        if want == FS as u32 {
            // The places are in time, whatever the engine runs at.
            for (m, (name, shift, _)) in rig.members.iter().zip(MICS).take(4) {
                assert!((m.mic().shift_ms - shift).abs() < 0.08, "{name}: {}", m.mic().shift_ms);
            }
        }
    }
}

/// Without latency: later by what was found, turned over, at once, and the phase left alone.
#[test]
fn without_latency_a_mic_is_late_by_its_shift_alone() {
    let (m, _) = lone();
    m.set(|m| (m.shift_ms, m.inverted, m.phase) = (2.513, true, vec![0.7; mite_dsp::align::POINTS]));
    let mut e = AlignEngine::new(48_000.0, m.clone());
    e.set_live(true);
    e.reset();
    assert_eq!(e.latency(), 0);
    let tone = |t: f32| (std::f32::consts::TAU * 1000.0 * t).sin();
    let x: Vec<f32> = (0..9600).map(|i| tone(i as f32 / 48_000.0)).collect();
    let mut y = x.clone();
    y.chunks_mut(333).for_each(|b| e.process(&mut [b], STILL, false, true));
    let worst = (4800..9600).map(|i| (y[i] + tone(i as f32 / 48_000.0 - 2.513e-3)).abs()).fold(0.0, f32::max);
    assert!(worst < 2e-3, "{worst}");
    // What would have to come earlier comes as it is.
    m.set(|m| (m.shift_ms, m.inverted) = (-3.0, false));
    let mut y = x.clone();
    y.chunks_mut(333).for_each(|b| e.process(&mut [b], STILL, false, true));
    assert!((4800..9600).all(|i| (y[i] - x[i]).abs() < 1e-6));
}

/// Switched while it plays the latency changes in silence: no click, and both ways.
#[test]
fn the_latency_changes_behind_a_dip() {
    let (_m, mut e) = lone();
    let full = e.latency();
    let mut y: Vec<f32> = (0..48_000).map(|i| (std::f32::consts::TAU * 200.0 * i as f32 / 48_000.0).sin()).collect();
    for (k, b) in y.chunks_mut(480).enumerate() {
        e.process(&mut [b], STILL, false, (30..60).contains(&k));
        if k == 50 {
            assert_eq!(e.latency(), 0);
        }
    }
    assert_eq!(e.latency(), full);
    let step = y[6000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(step < 0.03, "{step}");
}
