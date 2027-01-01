//! What the settings are measured to do, on made-up drums.

mod common;

use common::{drum, FS};
use mite_mix::measure::{measure, Sound};
use mite_plugin::session::Effect;
use mite_session::{plan, recognise, Plan, Track};
use nih_plug::prelude::Params;

const NAMES: [&str; 5] = ["Kick In", "SN Top", "Floor Tom", "HH", "OH"];

fn kit(level: f32) -> Vec<Vec<f32>> {
    let parts = [drum(60.0, 0.5, 0.08, level), drum(190.0, 1.0, 0.1, level), drum(90.0, 2.0, 0.25, level), drum(6000.0, 0.25, 0.03, 0.2 * level)];
    let over = (0..parts[0].len()).map(|i| parts.iter().map(|p| 0.4 * p[i]).sum()).collect();
    parts.into_iter().chain([over]).collect()
}

fn set_for(level: f32) -> (Plan, Vec<Option<Vec<Effect>>>) {
    let tracks: Vec<Track> = NAMES.iter().map(|n| Track { name: (*n).into(), folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false, is: recognise(n, &[]) }).collect();
    let plan = plan(&tracks);
    let sounds: Vec<_> = kit(level).into_iter().map(|x| Some(Sound { rate: FS, sides: [x.clone(), x] })).collect();
    let set = measure(&tracks, &plan, &sounds).effects;
    (plan, set)
}

fn value(set: &[Option<Vec<Effect>>], track: usize, effect: &str, name: &str) -> f64 {
    let e = set[track].as_ref().and_then(|e| e.iter().find(|e| e.name == effect)).unwrap_or_else(|| panic!("no {effect}"));
    e.set.iter().find(|s| s.0 == name).unwrap_or_else(|| panic!("no {name}")).1
}

/// Recorded 6 dB softer, the compressors act 6 dB lower, and what has no level stays.
#[test]
fn a_softer_recording_gets_lower_thresholds_and_nothing_else() {
    let ((plan, loud), (_, soft)) = (set_for(0.8), set_for(0.4));
    for (i, n) in plan.new.iter().enumerate().filter(|(_, n)| !["DRUM SHORT", "DRUM LONG"].contains(&n.name)) {
        let threshold = |s: &[Option<Vec<Effect>>]| value(s, i, "Mite Comp", "Stage 1 Threshold") * 60.0 - 60.0;
        let (a, b) = (threshold(&loud), threshold(&soft));
        assert!((a - b - 6.0).abs() < 0.8, "{}: {a} {b}", n.name);
        assert!(a < -3.0 && b > -57.0, "{}: {a} {b}", n.name);
    }
    for name in ["KICK", "SNARE", "TOMS", "OH"] {
        let i = plan.new.iter().position(|n| n.name == name).expect("bus");
        for p in ["Band 1 Attack", "Band 1 Sustain"] {
            assert!((value(&loud, i, "Mite Shape", p) - value(&soft, i, "Mite Shape", p)).abs() < 0.006, "{name} {p}");
        }
    }
}

/// The mix is set up while the band still records: nothing that has to delay the sound.
/// (Each engine's own delay is asserted as it is tried.)
#[test]
fn nothing_delays_the_sound() {
    let (_, set) = set_for(0.8);
    for e in set.iter().flatten().flatten() {
        assert_ne!(e.name, "Mite Limit");
        assert!(!e.set.iter().any(|(n, v)| n.contains("Lookahead") && *v > 0.0), "{e:?}");
        assert!(e.name != "Mite Sat" || !e.on || e.set.contains(&("Oversampling", 0.0)), "{e:?}");
    }
}

/// A name that is not there would be passed over in silence.
#[test]
fn every_setting_has_its_parameter() {
    let (_, set) = set_for(0.8);
    let names = |p: &dyn Params| -> Vec<String> { p.param_map().iter().map(|(_, p, _)| unsafe { p.name() }.to_owned()).collect() };
    let (comp, eq, sat, verb) = (names(&mite_comp_core::params::CompParams::default()), names(&mite_eq_core::params::EqParams::default()), names(&mite_sat_core::params::SatParams::default()), names(&mite_verb_core::params::VerbParams::default()));
    let mut seen = 0;
    for e in set.iter().flatten().flatten() {
        let there = match e.name { "Mite Comp" => &comp, "Mite EQ" => &eq, "Mite Sat" => &sat, "Mite Verb" => &verb, _ => continue };
        for (n, v) in &e.set {
            assert!(there.iter().any(|t| t == n), "{} has no {n}", e.name);
            assert!((0.0..=1.0).contains(v), "{} {n} {v}", e.name);
            seen += 1;
        }
    }
    assert!(seen > 30);
}

/// Loud overheads get headroom; those that have it keep their level.
#[test]
fn the_overheads_stay_under_full_scale() {
    let out = |level: f32| {
        let (plan, set) = set_for(level);
        let i = plan.new.iter().position(|n| n.name == "OH").expect("bus");
        value(&set, i, "Mite Sat", "Output") * 48.0 - 24.0
    };
    assert!(out(3.0) < out(0.2) - 2.0, "{} {}", out(3.0), out(0.2));
    assert!((out(0.2) - out(0.1)).abs() < 0.3);
}

#[test]
fn what_says_nothing_stays_unset() {
    let tracks: Vec<Track> = NAMES.iter().map(|n| Track { name: (*n).into(), folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false, is: recognise(n, &[]) }).collect();
    let p = plan(&tracks);
    assert!(measure(&tracks, &p, &vec![None; NAMES.len()]).effects.iter().all(Option::is_none));
    assert!(measure(&tracks, &p, &vec![Some(Sound::silent(FS, 48_000)); NAMES.len()]).effects.iter().all(Option::is_none));
}

/// A close microphone needs more than a touch: every drum has its own EQ of several moves.
#[test]
fn every_drum_gets_a_fair_amount_of_eq() {
    let (plan, set) = set_for(0.8);
    let gains = |name: &str| {
        let i = plan.new.iter().position(|n| n.name == name).expect("track");
        let e = set[i].as_ref().expect("set").iter().find(|e| e.name == "Mite EQ").expect("an EQ");
        assert!(e.on);
        e.set.iter().filter(|s| s.0.starts_with("Band") && s.0.ends_with(" Gain")).map(|s| (s.1 * 60.0 - 30.0).abs()).collect::<Vec<_>>()
    };
    for name in ["KICK", "SNARE", "TOMS", "OH"] {
        let g = gains(name);
        assert!(g.len() >= 4 && g.iter().filter(|v| **v >= 2.5).count() >= 2 && g.iter().all(|v| *v <= 9.05), "{name}: {g:?}");
    }
    let (_, soft) = set_for(0.4);
    for (a, b) in set.iter().zip(&soft).take(4) {
        let eq = |s: &Option<Vec<Effect>>| s.iter().flatten().find(|e| e.name == "Mite EQ").expect("EQ").set.clone();
        assert!(eq(a).iter().zip(eq(b)).all(|(a, b)| (a.1 - b.1).abs() < 0.01), "how loud it was recorded is no tone");
    }
}

/// Mite Kit goes on every microphone first, without latency, and one of them lines up all.
#[test]
fn mite_kit_goes_on_the_mics() {
    let (desk, project) = common::playing(&["Click", "Kick In", "SN Top", "Tom 1", "OH", "Bass"], Vec::new());
    desk.build(desk.picture());
    while desk.listening().is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let change = project.1.lock().unwrap().last().cloned().expect("built");
    let mut on: Vec<usize> = change.first.iter().map(|f| f.0).collect();
    on.sort_unstable();
    assert_eq!(on, [1, 2, 3, 4]);
    assert!(change.first.iter().all(|f| f.1.name == "Mite Kit" && f.1.set.contains(&("Zero Latency", 1.0))));
    let starts: Vec<usize> = change.first.iter().filter(|f| f.1.set.contains(&("Align", 1.0))).map(|f| f.0).collect();
    assert_eq!((starts.len(), change.first.last().map(|f| f.0)), (1, starts.first().copied()), "the last one in starts it");
    let golden = include_str!("../../../tests/golden/mite_kit.params.txt");
    assert!(golden.contains("zero_latency |") && golden.contains("align |"));
    assert!(desk.note().contains("Mite Kit lines up 4 mics"), "{}", desk.note());
    assert!(desk.picture().plan.is_empty());
}

/// The kick's input recorded onto an overhead track as well: no kick through the cymbals' chain.
#[test]
fn a_recording_that_is_there_twice_is_left_out() {
    let names = ["OH Side", "Kick In", "SN Top", "SN Bot", "OH L"];
    let k = kit(0.8);
    let sounds = || vec![k[0].clone(), k[0].clone(), k[1].clone(), k[1].clone(), k[4].clone()];
    let build = |said: bool| {
        let (desk, project) = common::playing(&names, sounds());
        if said {
            desk.say(0, Some(mite_session::Part::Overhead));
        }
        desk.build(desk.picture());
        while desk.listening().is_some() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let tracks = project.0.lock().unwrap().1.clone();
        let of = |n: &str| tracks.iter().find(|t| t.name == n).and_then(|t| t.folder).map(|f| tracks[f].name.clone());
        (of("OH Side"), of("SN Bot"), of("OH L"), desk.note())
    };
    let (side, bot, over, note) = build(false);
    assert_eq!((side, bot.as_deref(), over.as_deref()), (None, Some("SNARE"), Some("OH")), "twice on the same drum is somebody's layering");
    assert!(note.contains("OH Side is Kick In again, left out"), "{note}");
    assert_eq!(build(true).0.as_deref(), Some("OH"), "the user said what it is");
}

/// All the way: the tracks are built with what was measured on them.
#[test]
fn a_build_sets_what_it_heard() {
    let (desk, project) = common::playing(&NAMES, kit(0.8));
    desk.build(desk.picture());
    while desk.listening().is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let change = project.1.lock().unwrap().last().cloned().expect("built");
    // Headroom: what goes to the master comes down together, what is inside DRUMS stays.
    let fader = |n: &str| change.add.iter().find(|a| a.name == n).expect("track").gain;
    assert!(fader("DRUMS") < 1.0 && fader("KICK") == 1.0);
    assert!(["OH", "DRUM FAT", "DRUM SHORT", "DRUM LONG"].iter().all(|n| fader(n) == fader("DRUMS")));
    assert!(change.add.iter().all(|a| a.effects.iter().all(|e| e.on)), "nothing is there switched off: {:?}", change.add);
    for a in &change.add {
        for e in a.effects.iter().filter(|e| e.name == "Mite Comp") {
            assert!(e.set.contains(&("Stage 1 Detector", 0.0)), "{} listens to peaks", a.name);
        }
        for e in a.effects.iter().filter(|e| e.name == "Mite Verb") {
            assert!(e.set.contains(&("Tone Band 1 On", 1.0)), "{} has its EQ", a.name);
        }
    }
    assert!(desk.note().contains("added and set"), "{}", desk.note());
}

/// A snare's EQ has a spectral band where snares ring, without delay, turned as the user had it; every effect of a drum has its auto gain on, and the sound to measure it on.
#[test]
fn a_snare_has_a_spectral_band_and_every_effect_its_auto_gain() {
    let (plan, set) = set_for(0.8);
    let i = plan.new.iter().position(|n| n.name == "SNARE").expect("bus");
    for (name, v) in [("Spectral Zero Latency", 1.0), ("Band 6 On", 1.0), ("Band 6 Dynamic", 1.0), ("Band 6 Spectral", 1.0), ("Band 6 Spectral Relative", 1.0), ("Band 6 Dynamic Range", 0.5 - 3.8 / 60.0), ("Band 6 Gain", 0.5)] {
        assert!((value(&set, i, "Mite EQ", name) - v).abs() < 1e-6, "{name}");
    }
    for e in set.iter().flatten().flatten().filter(|e| e.name != "Mite Verb") {
        let auto = if e.name == "Mite Comp" { "Auto Makeup" } else { "Auto Gain" };
        assert!(e.set.contains(&(auto, 1.0)), "{}", e.name);
        let gain = mite_dsp::auto_gain::AutoGain::default();
        gain.load(e.heard.as_deref());
        assert!(gain.exact(), "{} cannot read what it is handed", e.name);
    }
}

/// What is in the chain lets the hit through; the fast one is beside it.
#[test]
fn only_the_parallel_compressor_is_fast() {
    use mite_comp_core::params::S_ATTACK;
    let (plan, set) = set_for(0.8);
    for (i, n) in plan.new.iter().enumerate().filter(|(_, n)| !["DRUM SHORT", "DRUM LONG"].contains(&n.name)) {
        let ms = mite_plugin::log_value(S_ATTACK.min, S_ATTACK.max, value(&set, i, "Mite Comp", "Stage 1 Attack"));
        assert!(if n.name == "DRUM FAT" { ms <= 1.0 } else { ms >= 20.0 }, "{}: {ms} ms", n.name);
    }
}

/// Tape on the drums, tube on the crushed copy beside them.
#[test]
fn tape_in_the_chains_and_tube_beside_them() {
    let (plan, set) = set_for(0.8);
    for (i, n) in plan.new.iter().enumerate().filter(|(_, n)| ["KICK", "SNARE", "TOMS", "OH", "DRUMS", "DRUM FAT"].contains(&n.name)) {
        let model = mite_dsp::sat::Model::from_index((value(&set, i, "Mite Sat", "Band 1 Model") * 8.0).round() as usize);
        assert_eq!(model.name(), if n.name == "DRUM FAT" { "Tube" } else { "Tape" }, "{}", n.name);
        let drive = value(&set, i, "Mite Sat", "Band 1 Drive") * 60.0;
        assert!(drive > 1.0 && drive < 35.5, "{}: {drive} dB", n.name);
    }
}

/// The crushed copy has no lows and no hiss: a gentle cut under 150 Hz, a steeper one over 10 kHz.
#[test]
fn the_parallel_track_is_cut_at_both_ends() {
    use mite_eq_core::params::{FREQ, SLOPE};
    let (plan, set) = set_for(0.8);
    let i = plan.new.iter().position(|n| n.name == "DRUM FAT").expect("parallel");
    for (on, freq, slope, hz, place) in [("Band 1 On", "Band 1 Frequency", "Band 1 Slope", 150.0, 1.0), ("Band 5 On", "Band 5 Frequency", "Band 5 Slope", 10_000.0, 2.0)] {
        assert_eq!(value(&set, i, "Mite EQ", on), 1.0);
        let is = mite_plugin::log_value(FREQ.min, FREQ.max, value(&set, i, "Mite EQ", freq));
        assert!((is / hz - 1.0).abs() < 0.01, "{freq}: {is}");
        assert!((value(&set, i, "Mite EQ", slope) * (SLOPE.choices.len() - 1) as f64 - place).abs() < 1e-6, "{slope}");
    }
}

/// Width turns the sides and nothing else: what is the same left and right stays as it is, and so
/// do the lows.
#[test]
fn width_is_the_sides_over_the_lows() {
    use mite_mix::measure::{through_bus, EQ_NAMES};
    let (plan, set) = set_for(0.8);
    let i = plan.new.iter().position(|n| n.name == "OH").expect("bus");
    let eq = set[i].as_ref().expect("set").iter().find(|e| e.name == "Mite EQ").expect("EQ").set.clone();
    // All of it at nothing, but the sides up by 6 dB and their top by 2.4. (The low cut is out.)
    let now = |e: &str, n: &str| match n {
        "Band 1 On" => Some(0.0),
        "Band 6 Dynamic Range" => Some(0.5),
        "Band 7 Gain" => Some(0.6),
        "Band 8 Gain" => Some(0.54),
        _ if e == "Mite EQ" && EQ_NAMES.iter().any(|b| b[3] == n) => Some(0.5),
        _ if e == "Mite EQ" => eq.iter().find(|s| s.0 == n).map(|s| s.1),
        _ => Some(if n.starts_with("Band 1 ") && e == "Mite Shape" { 0.5 } else { 0.0 }),
    };
    let wave = |hz: f32| (0..4 * FS as usize).map(|k| 0.2 * (std::f32::consts::TAU * hz * k as f32 / FS).sin()).collect::<Vec<_>>();
    let flip = |x: &[f32]| x.iter().map(|v| -v).collect::<Vec<_>>();
    let level = |x: &Sound, side: f32| { let n = x.len(); (x.sides[0][n / 2..].iter().zip(&x.sides[1][n / 2..]).map(|(l, r)| (l + side * r).powi(2)).sum::<f32>() / (n / 2) as f32).sqrt() };
    for (hz, more) in [(60.0, 1.0), (2000.0, 2.0)] {
        let (mid, side) = (wave(hz), wave(hz * 1.1));
        // Both at once: whatever the auto gain does, it does to both.
        let x = Sound { rate: FS, sides: [mid.iter().zip(&side).map(|(m, s)| m + s).collect(), mid.iter().zip(flip(&side)).map(|(m, s)| m + s).collect()] };
        let y = through_bus(&x, now);
        let wider = (level(&y, -1.0) / level(&y, 1.0)) / (level(&x, -1.0) / level(&x, 1.0));
        assert!((wider / more - 1.0).abs() < 0.12, "{hz} Hz: {wider}");
    }
}

/// Overheads all in the middle are said to be: Width would turn without a sound.
#[test]
fn overheads_in_the_middle_are_noticed() {
    let names = ["Kick In", "SN Top", "OH L", "OH R"];
    let tracks: Vec<Track> = names.iter().map(|n| Track { name: (*n).into(), folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false, is: recognise(n, &[]) }).collect();
    let k = kit(0.8);
    let of = |pan: f32| {
        let side = |x: &[f32], l: f32, r: f32| Some(Sound { rate: FS, sides: [x.iter().map(|v| v * l).collect(), x.iter().map(|v| v * r).collect()] });
        let sounds = [side(&k[0], 1.0, 1.0), side(&k[1], 1.0, 1.0), side(&k[4], 1.0, 1.0 - pan), side(&k[4], 1.0 - pan, 0.8)];
        measure(&tracks, &plan(&tracks), &sounds).mono
    };
    assert!(!of(1.0));
    let centred = { let side = |x: &[f32]| Some(Sound { rate: FS, sides: [x.to_vec(), x.to_vec()] }); measure(&tracks, &plan(&tracks), &[side(&k[0]), side(&k[1]), side(&k[4]), side(&k[4])]).mono };
    assert!(centred);
}
