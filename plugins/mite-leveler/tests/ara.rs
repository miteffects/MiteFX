//! Mite Leveler bound to an ARA document (a host in Rust plays REAPER's part): the phrases play
//! level, pauses are not raised, stereo stays stereo, split items stay one performance, settings
//! and edits come back with the project, and the audio thread never allocates.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use mite_ara::testing::{Audio, TestHost};
use mite_dsp::leveler::Settings;
use mite_leveler::dsp::{LevelerEngine, Transport};
use mite_leveler::session::{Edit, Session, Status};

fn full(s: &Session, target: Option<f32>) {
    let q = s.tracks()[0].sequence;
    s.set_settings(q, Settings { amount: 1.0, target_db: target, ..Settings::default() });
    settle(s);
}

#[test]
fn every_phrase_plays_equally_loud_and_no_pause_is_raised() {
    let (host, rg, _) = lead();
    let s = bound(&host, 7, &[rg]);
    assert_eq!(s.status(), Status::Ready);
    full(&s, None);
    let t = s.tracks()[0].clone();
    assert_eq!((t.name.as_str(), t.clips[0].plan.phrases.len()), ("Lead Vox", PHRASES.len()));
    let mut e = LevelerEngine::new(FS);
    let n = (SECONDS * f64::from(FS)) as usize;
    let (l, r) = play(&mut e, &s, 0, n, false);
    assert_eq!(l, r);
    let levels: Vec<f32> = (0..PHRASES.len()).map(|k| level(&l, k)).collect();
    println!("{levels:?}");
    assert!(levels.iter().all(|v| (v - levels[0]).abs() < 0.3), "{levels:?}");
    let x = take(f64::from(FS));
    // Long pauses: before, between, after.
    for t in [0.5, 3.0, 5.5, 8.5, 10.7] {
        let at = (t * f64::from(FS)) as usize;
        assert!((at..at + 480).all(|i| l[i].abs() <= x[i].abs() * 1.0001), "the room at {t} s raised");
    }
    // Bypass: the take, exactly; Amount 0 too.
    let (dry, _) = play(&mut e, &s, 0, n, true);
    assert!(dry[4800..].iter().zip(&x[4800..]).all(|(a, b)| (a - b).abs() < 1e-6));
    let q = t.sequence;
    s.set_settings(q, Settings { amount: 0.0, ..Settings::default() });
    settle(&s);
    let mut e = LevelerEngine::new(FS);
    s.sync_ara();
    settle(&s);
    let (same, _) = play(&mut e, &s, 0, n, false);
    assert_eq!(same, x, "amount 0 changes nothing");
    assert_eq!(mite_ara::testing::violations(), Vec::<String>::new(), "ARA's threading rules");
}

#[test]
fn a_stereo_take_stays_stereo_at_any_rate() {
    for fs in [44_100.0, 48_000.0] {
        let x = take(fs);
        let r: Vec<f32> = x.iter().map(|v| 0.25 * v).collect();
        let mut host = TestHost::new(mite_ara::factory(&mite_leveler::ara::INFO));
        let seq = host.add_track("Vox");
        let (_s, _m, rg) = host.add_clip_to(seq, Audio { fs, l: x, r }, c"st-src", c"st-mod", 0.0, 0.0, SECONDS);
        let s = bound(&host, 7, &[rg]);
        full(&s, None);
        let mut e = LevelerEngine::new(FS);
        let (l, r) = play(&mut e, &s, 0, (SECONDS * f64::from(FS)) as usize, false);
        for k in 0..PHRASES.len() {
            assert!((level(&l, k) - level(&r, k) - 12.04).abs() < 0.02, "at {fs}, phrase {k}");
            assert!((level(&l, k) - level(&l, 0)).abs() < 0.3, "at {fs}, phrase {k}");
        }
    }
}

#[test]
fn an_item_split_in_the_host_is_still_one_performance() {
    // The take cut in two items in the middle of phrase 2 (6–8 s), and once more, moved, as a
    // copy: the same take elsewhere is another performance.
    let x = take(f64::from(FS));
    let mut host = TestHost::new(mite_ara::factory(&mite_leveler::ara::INFO));
    let seq = host.add_track("Vox");
    let audio = || Audio { fs: f64::from(FS), l: x.clone(), r: x.clone() };
    let (_a, _m, r1) = host.add_clip_to(seq, audio(), c"sp-src", c"sp-1", 0.0, 0.0, 7.0);
    let (_a, _m, r2) = host.add_clip_to(seq, audio(), c"sp-src", c"sp-2", 7.0, 7.0, 4.0);
    let (_a, _m, r3) = host.add_clip_to(seq, audio(), c"sp-src", c"sp-3", 20.0, 0.0, 11.0);
    let s = bound(&host, 7, &[r1, r2, r3]);
    full(&s, None);
    let mut e = LevelerEngine::new(FS);
    let whole = play(&mut e, &s, 0, 11 * 48_000, false).0;
    let at = 7 * 48_000;
    let step = (at - 200..at + 200).map(|i| (whole[i + 1] - whole[i]).abs()).fold(0.0f32, f32::max);
    let other = (at - 9_600..at - 8_000).map(|i| (whole[i + 1] - whole[i]).abs()).fold(0.0f32, f32::max);
    assert!(step <= 1.05 * other, "a step at the cut: {step} against {other}");
}

#[test]
fn overlapping_items_add_up() {
    let x = take(f64::from(FS));
    let mut host = TestHost::new(mite_ara::factory(&mite_leveler::ara::INFO));
    let seq = host.add_track("Vox");
    let audio = || Audio { fs: f64::from(FS), l: x.clone(), r: x.clone() };
    let (_a, _m, r1) = host.add_clip_to(seq, audio(), c"ov-1", c"ov-m1", 0.0, 0.0, 11.0);
    let (_a, _m, r2) = host.add_clip_to(seq, audio(), c"ov-2", c"ov-m2", 0.0, 0.0, 11.0);
    let s = bound(&host, 7, &[r1, r2]);
    let q = s.tracks()[0].sequence;
    s.set_settings(q, Settings { amount: 0.0, ..Settings::default() });
    settle(&s);
    let mut e = LevelerEngine::new(FS);
    let y = play(&mut e, &s, 0, x.len(), false).0;
    assert!(y.iter().zip(&x).all(|(a, b)| (a - 2.0 * b).abs() < 1e-6));
}

#[test]
fn settings_and_edits_come_back_with_the_project_and_undo() {
    let (host, rg, md) = lead();
    let s = bound(&host, 7, &[rg]);
    let t = s.tracks()[0].clone();
    let m = t.clips[0].modification;
    let p = t.clips[0].plan.phrases[1];
    s.mark();
    s.set_settings(t.sequence, Settings { target_db: Some(-19.0), amount: 0.7, detail: 0.3, breaths_db: -6.0 });
    s.mark();
    for db in [1.0, 2.5, 4.0] {
        s.edit(m, Edit::Trim { from: p.start, to: p.end, db });
    }
    settle(&s);
    let edited = s.tracks()[0].clone();
    assert_eq!(edited.clips[0].plan.phrases[1].trim_db, 4.0);
    // Through the host's archive into a fresh document.
    host.notify_model_updates();
    let archive = host.store(&[md]);
    let (again, rg2, _) = lead();
    assert!(again.restore(&archive));
    let s2 = bound(&again, 7, &[rg2]);
    let back = s2.tracks()[0].clone();
    assert_eq!(back.settings, edited.settings);
    assert_eq!(back.clips[0].plan.phrases, edited.clips[0].plan.phrases);
    // Undo: the whole drag, then the settings; redo both.
    s.undo();
    settle(&s);
    let u = s.tracks()[0].clone();
    assert_eq!((u.clips[0].plan.phrases[1].trim_db, u.settings.target_db), (0.0, Some(-19.0)));
    s.undo();
    settle(&s);
    assert_eq!(s.tracks()[0].settings, Settings::default());
    s.redo();
    s.redo();
    settle(&s);
    assert_eq!(s.tracks()[0].clips[0].plan.phrases, edited.clips[0].plan.phrases);
}

#[test]
fn joins_splits_and_kinds_reach_the_gains() {
    let (host, rg, _) = lead();
    let s = bound(&host, 7, &[rg]);
    let c = s.tracks()[0].clips[0].clone();
    let (a, b) = (c.plan.phrases[0], c.plan.phrases[1]);
    let count = || s.tracks()[0].clips[0].plan.phrases.iter().filter(|p| !p.breath).count();
    s.edit(c.modification, Edit::Join { from: a.start, end: a.end, start: b.start, to: b.end });
    settle(&s);
    assert_eq!(count(), PHRASES.len() - 1);
    s.edit(c.modification, Edit::Split { at: (a.end + b.start) / 2 });
    settle(&s);
    assert_eq!(count(), PHRASES.len());
    s.edit(c.modification, Edit::Kind { from: a.start, to: a.end, breath: true });
    settle(&s);
    assert_eq!(count(), PHRASES.len() - 1);
    s.edit(c.modification, Edit::Reset { from: a.start, to: a.end });
    settle(&s);
    assert_eq!(count(), PHRASES.len());
}

#[test]
fn an_editor_passes_the_player_shares_its_reading_and_never_allocates() {
    let (host, rg, _) = lead();
    let ed = bound(&host, 6, &[rg]);
    let pl = bound(&host, 1, &[rg]);
    assert_eq!(ed.takes_read.load(Ordering::Acquire) + pl.takes_read.load(Ordering::Acquire), 1, "read once");
    assert_eq!(ed.own_track(), Some(ed.tracks()[0].sequence));
    let mut e = LevelerEngine::new(FS);
    assert!(play(&mut e, &ed, 0, 48_000, false).0.iter().all(|v| *v == 0.5), "the editor instance passes its input");
    // A turn in the editor reaches the player's gains.
    let q = ed.tracks()[0].sequence;
    ed.set_settings(q, Settings { target_db: Some(-30.0), amount: 1.0, ..Settings::default() });
    settle(&ed);
    settle(&pl);
    assert_eq!(pl.tracks()[0].settings.target_db, Some(-30.0));
    let mut e = LevelerEngine::new(FS);
    let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
    for k in 0..400i64 {
        let n = if k % 3 == 0 { 512 } else { 77 };
        let t = Transport { playing: true, pos: Some(k * 512) };
        assert_no_alloc::assert_no_alloc(|| e.process(&mut [&mut l[..n], &mut r[..n]], t, k % 50 < 10, &pl));
        if k == 200 {
            pl.set_settings(q, Settings { target_db: Some(-12.0), ..Settings::default() });
            assert!(pl.wait_idle(Duration::from_secs(60)));
        }
    }
    let stopped = Transport { playing: false, pos: Some(0) };
    assert_no_alloc::assert_no_alloc(|| e.process(&mut [&mut l[..64], &mut r[..64]], stopped, false, &pl));
    assert!(l[..64].iter().all(|v| *v == 0.0));
}

#[test]
fn an_offline_render_waits_for_the_first_gains() {
    let (host, rg, _) = lead();
    let s = Session::new();
    s.set_sample_rate(FS);
    // SAFETY: the test host's document controller, made by our factory.
    let inst = unsafe { mite_ara::bind(host.dc, 7, 1) };
    host.give(inst.extension(), rg);
    s.bind_ara(inst);
    // At once, nothing waited for.
    let mut e = LevelerEngine::new(FS);
    e.set_offline(true);
    let y = play(&mut e, &s, 0, 2 * 48_000, false).0;
    assert!(y[(1.1 * 48_000.0) as usize..].iter().any(|v| v.abs() > 0.01), "the render starts silent");
}
