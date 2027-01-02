//! Bass, guitars, keys and voices: from bare tracks to a built band, and its dials.

mod common;

use common::{Fake, FS, FULL};
use mite_mix::desk::{Desk, NOTHING};
use mite_mix::macros::KINDS;
use mite_mix::measure::{measure, Sound};
use mite_plugin::session::{Effect, Handle};
use mite_session::{plan, recognise, Plan, Track};
use nih_plug::prelude::Params;
use std::sync::Arc;

const NAMES: [&str; 9] = ["Bass DI", "Bass Amp", "GTR L", "GTR R", "Lead Gtr", "Acoustic Gtr", "Hammond", "Lead Vox", "BGV 1"];

/// Notes of `hz` with all their overtones, each ringing out, over a little hiss.
fn notes(hz: f32, gap: f32, level: f32) -> Vec<f32> {
    let mut noise = 1u32;
    (0..(14.0 * FS) as usize)
        .map(|i| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hiss = noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
            let since = i as f32 / FS % gap;
            let wave: f32 = (1..=24).map(|k| (std::f32::consts::TAU * hz * k as f32 * since).sin() / k as f32).sum();
            level * ((1.0 - (-since / 0.004).exp()) * (-since / 0.8).exp() * (0.5 * wave + 0.05 * hiss))
        })
        .collect()
}

fn sounds(level: f32) -> Vec<Vec<f32>> {
    [(55.0, 0.5), (55.0, 0.5), (165.0, 0.6), (165.0, 0.6), (440.0, 0.7), (220.0, 0.4), (262.0, 1.0), (196.0, 0.8), (294.0, 0.8)].map(|(hz, gap)| notes(hz, gap, level)).to_vec()
}

type SetFor = (Plan, mite_mix::measure::Measured);

/// (Measuring says the same every time: once for each level is enough.)
fn set_for(level: f32) -> SetFor {
    static DONE: std::sync::Mutex<Vec<(f32, std::sync::Arc<std::sync::OnceLock<SetFor>>)>> = std::sync::Mutex::new(Vec::new());
    let once = {
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        match done.iter().find(|d| d.0 == level) {
            Some(d) => d.1.clone(),
            None => { done.push((level, Default::default())); done[done.len() - 1].1.clone() }
        }
    };
    once.get_or_init(|| measured(level)).clone()
}

fn measured(level: f32) -> SetFor {
    let tracks: Vec<Track> = NAMES.iter().map(|n| Track { name: (*n).into(), folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false, is: recognise(n, &[]) }).collect();
    let plan = plan(&tracks);
    let sounds: Vec<_> = sounds(level).into_iter().map(|x| Some(Sound { rate: FS, sides: [x.clone(), x] })).collect();
    let set = measure(&tracks, &plan, &sounds);
    (plan, set)
}

fn value(e: &[Effect], effect: &str, name: &str) -> f64 {
    e.iter().find(|e| e.name == effect).and_then(|e| e.set.iter().find(|s| s.0 == name)).unwrap_or_else(|| panic!("no {effect} {name}")).1
}

fn built(desk: &Desk) {
    let start = std::time::Instant::now();
    while desk.listening().is_some() {
        assert!(start.elapsed().as_secs() < 60, "it listens for ever");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Built, with the undo step closed.
fn mixed() -> (Arc<Desk>, Arc<Fake>) {
    let (desk, project) = common::playing(&NAMES, sounds(0.3));
    desk.build(desk.picture());
    built(&desk);
    closed(&project, 1);
    desk.look();
    (desk, project)
}

fn closed(project: &Fake, times: u32) {
    let start = std::time::Instant::now();
    while project.2.load(std::sync::atomic::Ordering::Acquire) < times {
        assert!(start.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn kind(name: &str) -> usize {
    KINDS.iter().position(|k| k.name == name).expect("kind")
}

fn dial(kind: usize, id: &str) -> usize {
    KINDS[kind].dials.iter().position(|d| d.id == id).expect("dial")
}

/// A hand turns a dial, and has been off it for a while.
fn turn(desk: &Arc<Desk>, kind: usize, id: &str, to: f32) {
    let i = (kind, dial(kind, id));
    desk.take(i, desk.stands(i).expect("there"));
    desk.turn(i, to);
    desk.let_go(i);
    std::thread::sleep(std::time::Duration::from_millis(450));
    desk.look();
}

/// Recorded 6 dB softer: 6 dB lower thresholds, and the same place in the mix.
#[test]
fn a_softer_band_is_set_to_sound_the_same() {
    let ((plan, loud), (_, soft)) = (set_for(0.3), set_for(0.15));
    assert!(loud.usual.is_empty() && soft.usual.is_empty());
    for (i, n) in plan.new.iter().enumerate().filter(|(_, n)| n.chain.is_bus()) {
        let (a, b) = (loud.effects[i].as_ref().expect("set"), soft.effects[i].as_ref().expect("set"));
        let threshold = |e| value(e, "Mite Comp", "Stage 1 Threshold") * 60.0;
        assert!((threshold(a) - threshold(b) - 6.0).abs() < 0.8, "{}: {} {}", n.name, threshold(a), threshold(b));
        let eq = |e: &[Effect]| e.iter().find(|e| e.name == "Mite EQ").expect("EQ").set.clone();
        assert!(eq(a).iter().zip(eq(b)).all(|(a, b)| (a.1 - b.1).abs() < 0.01), "{}: how loud it was recorded is no tone", n.name);
        let makeup = |e| { let m = mite_comp_core::params::MAKEUP; f64::from(m.max - m.min) * value(e, "Mite Comp", "Makeup") };
        let level = |m: &mite_mix::measure::Measured, e| f64::from(m.faders.iter().find(|f| f.0 == i).expect("fader").1) + makeup(e);
        assert!((level(&soft, b) - level(&loud, a) - 6.0).abs() < 1.0, "{}: {} {}", n.name, level(&loud, a), level(&soft, b));
    }
}

/// Every setting exists in its effect, nothing delays the sound, and what is in the chain is slow.
#[test]
fn what_is_set_is_there_and_delays_nothing() {
    use mite_comp_core::params::S_ATTACK;
    let (plan, set) = set_for(0.3);
    let names = |p: &dyn Params| -> Vec<String> { p.param_map().iter().map(|(_, p, _)| unsafe { p.name() }.to_owned()).collect() };
    let known = [
        ("Mite Comp", names(&mite_comp_core::params::CompParams::default())),
        ("Mite EQ", names(&mite_eq_core::params::EqParams::default())),
        ("Mite Sat", names(&mite_sat_core::params::SatParams::default())),
        ("Mite Verb", names(&mite_verb_core::params::VerbParams::default())),
        ("Mite Delay", names(&mite_delay_core::params::DelayParams::default())),
        ("Mite Double", names(&mite_double_core::params::DoubleParams::default())),
    ];
    let golden = include_str!("../../../tests/golden/mite_deess.params.txt");
    assert!(["threshold | dB | -60 | 0 |", "range | dB | 0 | 24 |", "lookahead_ms | ms | 0 |"].iter().all(|l| golden.contains(l)));
    for (n, e) in plan.new.iter().zip(&set.effects) {
        let e = e.as_ref().unwrap_or_else(|| panic!("{} is not set", n.name));
        assert_eq!(e.iter().map(|e| e.name).collect::<Vec<_>>(), n.chain.effects(), "{}", n.name);
        for e in e {
            assert!(e.on && e.set.iter().all(|s| (0.0..=1.0).contains(&s.1)), "{}: {e:?}", n.name);
            if let Some((_, known)) = known.iter().find(|k| k.0 == e.name) {
                assert!(e.set.iter().all(|s| known.iter().any(|k| k == s.0)), "{}: {e:?}", n.name);
            }
        }
        for e in e.iter().filter(|e| e.name == "Mite DeEss") {
            assert!(e.set.contains(&("Lookahead", 0.0)));
        }
        for e in e.iter().filter(|e| e.name == "Mite Sat") {
            assert!(e.set.contains(&("Oversampling", 0.0)));
        }
        if e.iter().any(|e| e.name == "Mite Comp") {
            let ms = mite_plugin::log_value(S_ATTACK.min, S_ATTACK.max, value(e, "Mite Comp", "Stage 1 Attack"));
            assert!(if n.chain.is_bus() { ms >= 15.0 } else { ms <= 1.0 }, "{}: {ms} ms", n.name);
        }
    }
}

/// A guitar behind an amp plugin plays something else than what was recorded: it is set for what
/// amps usually give, switched on, and the window says so.
#[test]
fn what_cannot_be_heard_is_set_for_a_usual_level() {
    let (desk, project) = common::playing(&NAMES, sounds(0.3));
    {
        let mut p = project.0.lock().unwrap();
        p.0 += 1;
        p.1.iter_mut().filter(|t| t.name.starts_with("GTR")).for_each(|t| t.changed = true);
    }
    desk.look();
    desk.build(desk.picture());
    built(&desk);
    assert!(desk.note().contains("GTR could not be heard, set for a usual level") && !desk.note().contains("not set"), "{}", desk.note());
    let change = project.1.lock().unwrap().last().cloned().expect("built");
    let gtr = change.add.iter().find(|a| a.name == "GTR").expect("bus");
    assert!(gtr.effects.iter().all(|e| e.on) && gtr.gain < 1.0);
    let threshold = value(&gtr.effects, "Mite Comp", "Stage 1 Threshold") * 60.0 - 60.0;
    assert!((-35.0..-8.0).contains(&threshold), "{threshold}");
}

/// Everything has its page, its dials show what Build did, and at 0 nothing is done.
#[test]
fn every_instrument_has_macros_of_its_own() {
    let (desk, project) = mixed();
    let boards = desk.boards();
    assert_eq!(boards.iter().map(|b| KINDS[b.kind].name).collect::<Vec<_>>(), ["Bass", "Gtr", "Lead", "Ac gtr", "Keys", "Vox", "BV"]);
    for b in boards.iter() {
        let n = KINDS[b.kind].dials.len();
        assert!(b.stands[..n].iter().all(Option::is_some), "{}: {:?}", KINDS[b.kind].name, b.stands);
    }
    let vox = kind("Vox");
    turn(&desk, vox, "ess", 12.0);
    turn(&desk, vox, "smash", 120.0);
    assert_eq!(*project.4 .1.lock().unwrap(), ["Mite Mix: Vox Ess", "Mite Mix: Vox Fat"]);
    let id = project.0.lock().unwrap().1.iter().find(|t| t.name == "VOX").expect("bus").id.clone();
    let now = |effect, name| project.4 .0.lock().unwrap()[&Handle::Param { track: id.clone(), effect, name }];
    assert!((now("Mite DeEss", "Range") - 0.5).abs() < 1e-6);
    for d in KINDS[vox].dials {
        turn(&desk, vox, d.id, d.default);
    }
    for band in ["Band 2 Gain", "Band 3 Gain", "Band 4 Gain", "Band 5 Gain", "Band 6 Gain", "Band 6 Dynamic Range"] {
        assert!((now("Mite EQ", band) - 0.5).abs() < 1e-9, "{band}");
    }
    assert_eq!((now("Mite DeEss", "Range"), now("Mite Comp", "Stage 1 Ratio")), (0.0, 0.0));
    let sends: Vec<f64> = project.4 .0.lock().unwrap().iter().filter(|(h, _)| matches!(h, Handle::Send(a, _) if *a == id)).map(|(_, v)| *v).collect();
    assert_eq!(sends, [0.0; 4]);
    // And nobody else has moved.
    let after = desk.boards();
    assert!(boards.iter().zip(after.iter()).all(|(a, b)| a.kind == vox || a.stands == b.stands));
}

/// A bass set by hand keeps its own return, and the guitars' and voices' are still set anew.
#[test]
fn rebuild_leaves_only_the_family_a_hand_was_on() {
    let (desk, project) = mixed();
    turn(&desk, kind("Bass"), "box", -8.3);
    desk.rebuild(desk.picture(), false);
    built(&desk);
    let change = project.1.lock().unwrap().last().cloned().expect("rebuilt");
    let names: Vec<&str> = change.again.iter().map(|a| change.seen[a.track].name.as_str()).collect();
    assert_eq!(names.len(), 13, "{names:?}");
    assert!(!names.contains(&"BASS") && !names.contains(&"BASS FAT") && names.contains(&"VOX FAT"));
    assert!(change.again.iter().all(|a| a.gain.is_none()), "faders are the user's");
    assert!(desk.note().contains("BASS kept as you set it"), "{}", desk.note());
    assert_ne!(desk.note(), NOTHING);
}

/// Voices are recorded last: what was built before them stays, and a kept sound has all of it.
#[test]
fn what_comes_later_is_added_and_all_of_it_is_kept() {
    let dir = std::env::temp_dir().join(format!("mite-mix-band-{}", std::process::id()));
    let (desk, project) = mixed();
    desk.keep_sounds_in(dir.clone());
    turn(&desk, kind("Lead"), "snap", 5.5);
    desk.keep("Band");
    assert_eq!(desk.note(), "Band is kept");
    turn(&desk, kind("Lead"), "snap", -3.0);
    desk.load(desk.picture(), "Band");
    built(&desk);
    closed(&project, 2);
    desk.look();
    assert!((desk.stands((kind("Lead"), dial(kind("Lead"), "snap"))).expect("there") - 5.5).abs() < 1e-3);
    std::fs::remove_dir_all(dir).expect("ours");

    let (late, project) = common::playing(&NAMES, sounds(0.3));
    (7..9).for_each(|i| late.say(i, None));
    late.build(late.picture());
    built(&late);
    closed(&project, 1);
    late.look();
    let at = |n: &str| late.picture().seen.iter().position(|t| t.name == n).expect("there");
    assert!(late.picture().plan.is_empty());
    let first = late.boards().iter().map(|b| b.stands).collect::<Vec<_>>();
    late.say(at("Lead Vox"), Some(mite_session::Part::Vocal));
    assert_eq!(late.picture().plan.new.iter().map(|n| n.name).collect::<Vec<_>>(), ["VOX", "VOX FAT", "VOX DOUBLE", "VOX VERB", "VOX DELAY"]);
    late.build(late.picture());
    built(&late);
    closed(&project, 2);
    late.look();
    assert_eq!(late.boards().len(), first.len() + 1);
    assert!(late.boards().iter().zip(&first).all(|(b, f)| b.stands == *f));
}

/// The whole band at once.
#[test]
fn a_whole_band_is_planned() {
    let (desk, _) = common::desk(&FULL);
    let names: Vec<&str> = desk.picture().plan.new.iter().map(|n| n.name).collect();
    assert_eq!(names.len(), 23, "{names:?}");
    assert_eq!(names[..2], ["DRUMS", "KICK"]);
}

/// With every dial at 0 an instrument comes out as it went in, but for the low cut.
#[test]
fn at_0_an_instrument_is_untouched() {
    let (plan, set) = set_for(0.3);
    for (i, n) in plan.new.iter().enumerate().filter(|(_, n)| n.chain.is_bus()) {
        let e = set.effects[i].as_ref().expect("set");
        let x = notes(196.0, 0.6, 0.3)[..(5.0 * FS) as usize].to_vec();
        let x = Sound { rate: FS, sides: [x.clone(), x] };
        let y = mite_mix::measure::through_bus(&x, |effect, name| match name {
            "Band 1 On" => Some(0.0),
            _ if name.ends_with(" Gain") && name.starts_with("Band") => Some(0.5),
            "Band 6 Dynamic Range" | "Band 1 Tone" | "Band 1 Punch" => Some(0.5),
            "Stage 1 Ratio" | "Band 1 Drive" => Some(0.0),
            _ => e.iter().find(|e| e.name == effect).and_then(|e| e.set.iter().find(|s| s.0 == name)).map(|s| s.1),
        });
        let off = x.sides[0].iter().zip(&y.sides[0]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(off < 1e-4, "{}: off by {off}", n.name);
    }
}
