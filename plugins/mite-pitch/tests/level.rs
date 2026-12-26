//! Leveling inside Mite Pitch: off it is exactly the take; on, a quiet and a loud line come to one
//! loudness; tuning never changes the gains, timing carries them along, the level tool stays on
//! top; changes glide; and it reaches REAPER's player, the archive and the saved state.

mod common;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use mite_ara::testing::{Audio, TestHost};
use mite_dsp::leveler::Settings;
use mite_dsp::melody::NoteEdit;
use mite_dsp::melody::voice::{Sung, sing};
use mite_pitch::dsp::{PitchEngine, Transport};
use mite_pitch::level::{self, OFF};
use mite_pitch::session::Session;

const FULL: Settings = Settings { amount: 1.0, ..OFF };

fn line(db: f64) -> Vec<f32> {
    let n = |cents: f64, seconds: f64| Sung { cents, seconds, vibrato_cents: 20.0, vibrato_hz: 5.5, db };
    sing(&[n(5700.0, 0.6), n(5900.0, 0.5), n(6200.0, 0.7)], 0.08, FS).0
}

/// A quiet line, a pause, a loud one: the audio and where each line lies.
fn lines() -> (Vec<f32>, [std::ops::Range<usize>; 2]) {
    let (a, b) = (line(-30.0), line(-12.0));
    let gap = vec![0.0f32; 48_000];
    let at = a.len() + gap.len();
    let r = [0..a.len(), at..at + b.len()];
    ([a, gap.clone(), b, gap].concat(), r)
}

/// The middle of a stretch, dB RMS.
fn rms(x: &[f32]) -> f64 {
    let m = &x[x.len() / 5..x.len() * 4 / 5];
    10.0 * (m.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / m.len() as f64).log10()
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
}

/// What the take plays, from its start (past the 5 ms it fades in over).
fn heard(e: &mut PitchEngine, s: &Session, n: usize) -> Vec<f32> {
    settle(e, s);
    play(e, s, &vec![0.0; n], 0, 512)
}

fn ready(tag: &str) -> (Arc<Session>, PitchEngine, Vec<f32>, [std::ops::Range<usize>; 2]) {
    let (x, at) = lines();
    let s = session(tag);
    let mut e = PitchEngine::new(FS as f32);
    transfer(&mut e, &s, &x, 0);
    (s, e, x, at)
}

#[test]
fn off_is_the_take_exactly_and_on_brings_both_lines_to_one_loudness() {
    let (s, mut e, x, [quiet, loud]) = ready("lev-on");
    assert_eq!(s.level(), OFF);
    assert!(s.gain().is_none());
    assert!(!s.to_json().expect("state").contains("level"), "a state without leveling is as it was");
    let plain = heard(&mut e, &s, x.len());
    assert_eq!(plain[480..], x[480..]);
    assert!((rms(&plain[loud.clone()]) - rms(&plain[quiet.clone()]) - 18.0).abs() < 1.0);
    let made = s.renders_made.load(Ordering::Acquire);
    s.set_level(FULL);
    let out = heard(&mut e, &s, x.len());
    let (q, l) = (rms(&out[quiet.clone()]), rms(&out[loud.clone()]));
    assert!((q - l).abs() < 1.0, "quiet {q:.1}, loud {l:.1}");
    assert_eq!(s.renders_made.load(Ordering::Acquire), made, "leveling renders no note");
    // A target by hand is where they go: 6 dB apart, 6 dB apart.
    let play_at = |e: &mut PitchEngine, db: f32| {
        s.set_level(Settings { target_db: Some(db), ..FULL });
        rms(&heard(e, &s, x.len())[loud.clone()])
    };
    let (a, b) = (play_at(&mut e, -20.0), play_at(&mut e, -26.0));
    assert!((a - b - 6.0).abs() < 0.05, "{a} {b}");
    // Off again: the take, exactly.
    s.set_level(OFF);
    assert_eq!(heard(&mut e, &s, x.len())[480..], x[480..]);
}

#[test]
fn tuning_never_changes_the_gains_and_the_level_tool_stays_on_top() {
    let (s, mut e, x, [_, loud]) = ready("lev-tune");
    s.set_level(FULL);
    let before = heard(&mut e, &s, x.len());
    let gain = s.gain().expect("on");
    let a = s.analysis().expect("notes");
    let i = a.notes.iter().position(|n| n.start >= loud.start).expect("a loud note");
    s.set_edit(i, NoteEdit { shift_cents: 200.0, ..NoteEdit::default() });
    heard(&mut e, &s, x.len());
    assert!(Arc::ptr_eq(&gain, &s.gain().expect("on")), "the same gains");
    // −6 dB by hand is 6 dB down, not leveled away.
    s.set_edit(i, NoteEdit { gain_db: -6.0, ..NoteEdit::default() });
    let after = heard(&mut e, &s, x.len());
    let n = a.notes[i].start..a.notes[i].end;
    let d = rms(&after[n.clone()]) - rms(&before[n]);
    assert!((d + 6.0).abs() < 0.3, "{d}");
}

#[test]
fn a_moved_note_takes_its_gain_along() {
    let (s, mut e, x, [_, loud]) = ready("lev-time");
    s.set_level(FULL);
    heard(&mut e, &s, x.len());
    let before = s.gain().expect("on");
    let a = s.analysis().expect("notes");
    let last = a.notes.iter().rposition(|n| n.start >= loud.start).expect("a loud note");
    let by = 9_600.0;
    s.set_edit(last, NoteEdit { offset: by, ..NoteEdit::default() });
    assert!(s.wait_idle(Duration::from_secs(30)));
    let after = s.gain().expect("on");
    let n = &a.notes[last];
    for k in 0..=10 {
        let p = n.start as f64 + (n.end - n.start) as f64 * f64::from(k) / 10.0;
        assert!((before.at(p) - after.at(p + by)).abs() < 1e-3, "at {p}");
    }
}

#[test]
fn a_change_while_playing_glides() {
    // A steady tone, so any jump is the gain's.
    let x: Vec<f32> = (0..96_000).map(|i| 0.25 * (i as f32 * 220.0 * std::f32::consts::TAU / FS as f32).sin()).collect();
    let s = session("lev-glide");
    let mut e = PitchEngine::new(FS as f32);
    transfer(&mut e, &s, &x, 0);
    settle(&mut e, &s);
    let mut out = play(&mut e, &s, &vec![0.0; 24_000], 0, 480);
    s.set_level(Settings { target_db: Some(-30.0), ..FULL });
    assert!(s.wait_idle(Duration::from_secs(30)));
    let g = s.gain().expect("on").at(30_000.0);
    assert!(g < 0.7, "a real change: {g}");
    let rest = {
        let (mut l, mut r) = (vec![0.0f32; 480], vec![0.0f32; 480]);
        let mut v = Vec::new();
        for k in 0..20 {
            let t = Transport { playing: true, pos: Some(24_000 + k * 480) };
            assert_no_alloc::assert_no_alloc(|| e.process(&mut [&mut l, &mut r], t, false, &s));
            v.extend_from_slice(&l);
        }
        v
    };
    out.extend_from_slice(&rest);
    // The sine's own steepest step, and the glide's (0.25 over 5 ms) on top.
    let own = 0.25 * 220.0 * std::f32::consts::TAU / FS as f32;
    let step = out[1_000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(step < own + 0.25 / 200.0, "{step} against {own}");
    // Then the curve's gain, exactly.
    let at = 24_000 + 5_000;
    assert_eq!(out[at], x[at] * s.gain().expect("on").at(at as f64));
}

#[test]
fn a_saved_take_comes_back_leveled() {
    let (s, mut e, x, _) = ready("lev-save");
    let set = Settings { target_db: Some(-18.5), amount: 0.7, detail: 0.25, breaths_db: -6.0 };
    s.set_level(set);
    let before = heard(&mut e, &s, x.len());
    let json = s.to_json().expect("state");
    let t = session("lev-save-2");
    t.set_dir(s.dir());
    t.load_json(&json);
    let mut e2 = PitchEngine::new(FS as f32);
    let after = heard(&mut e2, &t, x.len());
    assert_eq!(t.level(), set);
    assert!(worst(&before, &after) < 1e-5);
}

/// Plays song time `from`.. bound to ARA.
fn song(e: &mut PitchEngine, s: &Session, from: i64, n: usize) -> Vec<f32> {
    play(e, s, &vec![0.5; n], from, 480)
}

#[test]
fn it_levels_the_whole_track_in_reapers_player_and_comes_back_with_the_project() {
    // The quiet line and the loud one as two clips of a track.
    let (a, b) = (line(-30.0), line(-12.0));
    let (da, db) = (a.len() as f64 / FS, b.len() as f64 / FS);
    let clips = |h: &mut TestHost| {
        let x = h.add_clip(Audio { fs: FS, l: a.clone(), r: a.clone() }, c"src-a", c"mod-a", 0.0, 0.0, da);
        let y = h.add_clip(Audio { fs: FS, l: b.clone(), r: b.clone() }, c"src-b", c"mod-b", 4.0, 0.0, db);
        (x, y)
    };
    let mut host = TestHost::new(mite_ara::factory(&mite_pitch::ara::INFO));
    let ((_, ma, ra), (_, mb, rb)) = clips(&mut host);
    let (editor, player) = (session("lev-ed"), session("lev-pl"));
    let (inst_ed, inst_pl) = unsafe { (mite_ara::bind(host.dc, 7, 6), mite_ara::bind(host.dc, 7, 1)) };
    host.show_track(inst_ed.extension());
    host.render(inst_pl.extension(), ra);
    host.render(inst_pl.extension(), rb);
    let doc = inst_ed.document.clone();
    assert!(doc.wait_reads(Duration::from_secs(10)));
    editor.bind_ara(inst_ed);
    player.bind_ara(inst_pl);
    let idle = |s: &Session| {
        s.sync_ara();
        assert!(s.wait_idle(Duration::from_secs(30)));
    };
    idle(&editor);
    idle(&player);
    let preserving = || doc.snapshot().modifications.values().map(|m| m.preserving).collect::<Vec<_>>();
    assert_eq!(preserving(), [true, true], "untouched, the host may play the files itself");
    let mut e = PitchEngine::new(FS as f32);
    let both = |e: &mut PitchEngine, s: &Session| {
        song(e, s, 0, 480);
        (rms(&song(e, s, 0, a.len())), rms(&song(e, s, 4 * 48_000, b.len())))
    };
    let (q, l) = both(&mut e, &player);
    assert!(l - q > 16.0, "{q} {l}");
    let made = player.renders_made.load(Ordering::Acquire);
    editor.set_level(FULL);
    idle(&editor);
    idle(&player);
    assert_eq!(player.level(), FULL);
    assert_eq!(preserving(), [false, false], "leveled, it must play through us");
    let (q, l) = both(&mut e, &player);
    assert!((q - l).abs() < 1.0, "quiet {q:.1}, loud {l:.1}");
    assert_eq!(player.renders_made.load(Ordering::Acquire), made);
    // The clip beside the current one is drawn with its gains.
    assert!(editor.others()[0].gain.is_some());
    // A note's edit keeps the leveling, in the document too.
    editor.set_edit(1, NoteEdit { shift_cents: 100.0, ..NoteEdit::default() });
    idle(&editor);
    idle(&player);
    assert!(doc.snapshot().modifications.values().all(|m| level::of_state(&m.state) == Some(FULL)));
    let (q, l) = both(&mut e, &player);
    assert!((q - l).abs() < 1.0, "quiet {q:.1}, loud {l:.1}");
    host.notify_model_updates();
    host.edit_cycle();
    assert_eq!(mite_ara::testing::violations(), Vec::<String>::new());
    // The project reopened.
    let archive = host.store(&[ma, mb]);
    let mut host2 = TestHost::new(mite_ara::factory(&mite_pitch::ara::INFO));
    let ((_, _, ra), (_, _, rb)) = clips(&mut host2);
    assert!(host2.restore(&archive));
    let again = session("lev-re");
    let inst = unsafe { mite_ara::bind(host2.dc, 7, 7) };
    host2.give(inst.extension(), ra);
    host2.give(inst.extension(), rb);
    assert!(inst.document.wait_reads(Duration::from_secs(10)));
    again.bind_ara(inst);
    idle(&again);
    assert_eq!(again.level(), FULL);
    let mut e2 = PitchEngine::new(FS as f32);
    let (q2, l2) = both(&mut e2, &again);
    assert!((q2 - q).abs() < 0.01 && (l2 - l).abs() < 0.01, "{q2} {q} {l2} {l}");
    // Off: the clips again.
    editor.set_edit(1, NoteEdit::default());
    editor.set_level(OFF);
    idle(&editor);
    idle(&player);
    assert!(editor.edits().iter().all(NoteEdit::is_neutral), "the edit made just before the leveling changed is kept");
    assert_eq!(preserving(), [true, true]);
    song(&mut e, &player, 0, 480);
    let out = song(&mut e, &player, 4 * 48_000, b.len());
    assert!(worst(&out[480..], &b[480..]) < 1e-6);
}

#[test]
fn a_track_selected_in_the_host_never_takes_over_another_tracks_window() {
    // Two tracks with Mite Pitch in one document; the voice is on the second one.
    let mut host = TestHost::new(mite_ara::factory(&mite_pitch::ara::INFO));
    let (back, vox) = (line(-12.0), line(-30.0));
    host.add_clip(Audio { fs: FS, l: back.clone(), r: back.clone() }, c"src-back", c"mod-back", 0.0, 0.0, back.len() as f64 / FS);
    let first = host.add_track("Back");
    // (`first` holds nothing; the voice's track comes after the backing one, as in the project.)
    let track = host.add_track("Vox");
    let (_, mv, _) = host.add_clip_to(track, Audio { fs: FS, l: vox.clone(), r: vox.clone() }, c"src-vox", c"mod-vox", 0.0, 0.0, vox.len() as f64 / FS);
    let inst = unsafe { mite_ara::bind(host.dc, 7, 6) };
    let ext = inst.extension();
    host.show(ext, track);
    let doc = inst.document.clone();
    assert!(doc.wait_reads(Duration::from_secs(10)));
    let s = session("lev-sel");
    s.bind_ara(inst);
    let idle = || {
        s.sync_ara();
        assert!(s.wait_idle(Duration::from_secs(30)));
    };
    idle();
    let own = format!("ara:{}", mv as usize);
    assert_eq!(s.take().expect("shown").id, own);
    s.set_level(FULL);
    idle();
    for other in [host.seq, first, track] {
        host.select_track(ext, other);
        idle();
        assert_eq!(s.take().expect("shown").id, own, "its own clip");
        assert_eq!(s.level(), FULL, "its own leveling");
        assert!(s.gain().is_some());
        assert!(s.others().is_empty(), "no clip of another track");
    }
    // Only the voice's track was leveled.
    let on: Vec<bool> = doc.snapshot().modifications.values().map(|m| level::of_state(&m.state).is_some()).collect();
    assert_eq!(on.iter().filter(|x| **x).count(), 1);
}
