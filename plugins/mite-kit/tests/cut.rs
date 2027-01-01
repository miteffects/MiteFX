//! The toms cut to their own hits: where in the song, by hand, by the dials, and saved.

mod common;

use common::{FS, MICS, Rig, takes};
use mite_kit::cut::Cut;
use mite_kit::dsp::{Transport, latency};
use mite_kit::editor::{AlignView, memory_host};
use mite_kit::kit::{Member, PEAK_S, Picture};
use mite_ui::kurbo::Point;
use mite_ui::{Modifiers, MouseButton, UiEvent, View};

/// RACK 1 in the made-up kit; its hits: 1.35 s and every 2 s on, the song's start 2 s before.
const TOM: usize = 3;
const START: i64 = 96_000;
/// Its lane on the page: after the kick's and the snare's.
const TOM_LANE: usize = 2;

fn tom(rig: &Rig) -> &std::sync::Arc<Member> {
    &rig.members[TOM]
}

fn kept(m: &Member) -> usize {
    let cut = m.mic().cut;
    cut.hits.iter().filter(|h| cut.kept(h)).count()
}

/// The tom's engine over its take from song sample `from`; the latency taken off.
fn play(rig: &mut Rig, x: &[f32], from: i64, playing: bool, block: usize) -> Vec<f32> {
    let late = latency(FS);
    let mut out = x.to_vec();
    out.resize(x.len() + late, 0.0);
    let e = &mut rig.engines[TOM];
    e.reset();
    let mut at = 0;
    for b in out.chunks_mut(block) {
        let n = b.len();
        e.process(&mut [b], Transport { playing, pos: Some(from + at) }, false, false);
        at += n as i64;
    }
    out.split_off(late)
}

fn level(x: &[f32], from: f64, to: f64) -> f32 {
    let x = &x[(from * f64::from(FS)) as usize..(to * f64::from(FS)) as usize];
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn a_tom_plays_its_own_hits_and_only_there() {
    let mut rig = Rig::read(24.0);
    let cut = tom(&rig).mic().cut;
    assert_eq!(kept(tom(&rig)), 12, "{:?}", cut.hits);
    for (k, h) in cut.hits.iter().filter(|h| cut.kept(h)).enumerate() {
        assert!((h.at - (2.0 + 1.35 + 2.0 * k as f64)).abs() < 0.012, "{k}: {}", h.at);
    }
    // The kick's and the snare's hits are known; their mics sound as they did until asked.
    for (m, (name, ..)) in rig.members.iter().zip(MICS) {
        let (cut, drum) = (m.mic().cut, matches!(name, "KICK IN" | "KICK SUB" | "SNARE TOP"));
        assert_eq!((drum, cut.hits.is_empty()), (drum, !drum && name != "RACK 1"), "{name}");
        assert!(name == "RACK 1" || cut.gain(FS).is_none(), "{name}");
    }
    // (As recorded, in its place but not cut: what it is measured against.)
    let x = takes(24.0).swap_remove(TOM);
    let wet = play(&mut rig, &x, START, true, 512);
    tom(&rig).set(|m| m.cut.on = false);
    let whole = play(&mut rig, &x, START, true, 512);
    let shift = f64::from(tom(&rig).mic().shift_ms) * 1e-3;
    for k in 1..11 {
        let hit = 1.35 + 2.0 * f64::from(k) + shift;
        let (a, b) = (level(&wet, hit, hit + 0.06), level(&whole, hit, hit + 0.06));
        assert!((a / b - 1.0).abs() < 0.01, "hit {k}: {a} of {b}");
        // The kick at .1 and the snare at .6 before it.
        assert!(level(&wet, hit - 0.8, hit - 0.02) < 0.01 * level(&whole, hit - 0.8, hit - 0.02), "bleed before hit {k}");
    }
}

#[test]
fn the_cut_is_the_same_in_any_blocks_and_only_while_the_song_plays() {
    let mut rig = Rig::read(12.0);
    let x = takes(12.0).swap_remove(TOM);
    let a = play(&mut rig, &x, START, true, 512);
    let b = play(&mut rig, &x, START, true, 37);
    assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6));
    // Stopped (playing the drum live), and where the song was never read, it passes.
    let whole = { tom(&rig).set(|m| m.cut.on = false); play(&mut rig, &x, START, true, 512) };
    tom(&rig).set(|m| m.cut.on = true);
    for (from, playing) in [(START, false), (START + 10 * x.len() as i64, true)] {
        let passed = play(&mut rig, &x, from, playing, 512);
        // (Past the first moments: the change from one cut to the next.)
        assert!(passed.iter().zip(&whole).skip(48_000).all(|(a, b)| (a - b).abs() < 1e-6), "from {from}, playing {playing}");
    }
}

#[test]
fn keep_lets_the_hits_go_one_by_one() {
    let rig = Rig::read(24.0);
    let m = tom(&rig);
    let mut last: Option<Vec<bool>> = None;
    for k in -24..=24 {
        m.set(|m| m.cut.keep = k as f32);
        let cut = m.mic().cut;
        let now: Vec<bool> = cut.hits.iter().map(|h| cut.kept(h)).collect();
        if let Some(last) = &last {
            assert!(last.iter().zip(&now).all(|(a, b)| *b || !*a), "at {k} dB a hit goes as KEEP rises");
        }
        last = Some(now);
    }
}

fn click(v: &mut AlignView, p: Point) {
    let (host, mods) = (memory_host(), Modifiers::default());
    v.event(&UiEvent::PointerDown { pos: p, button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerUp { pos: p, button: MouseButton::Left, mods }, &host);
}

#[test]
fn a_click_turns_a_hit_over_a_dial_turns_and_undo_takes_them_back() {
    let rig = Rig::read(24.0);
    let mut v = AlignView::new(rig.members[0].clone());
    // The Drums page.
    click(&mut v, Point::new(258.0, 24.0));
    let was = tom(&rig).mic();
    let first = (0..was.cut.hits.len()).find(|k| was.cut.kept(&was.cut.hits[*k])).expect("a hit");
    let mark = v.drums.mark_point(TOM_LANE, first);
    click(&mut v, mark);
    assert_eq!((kept(tom(&rig)), tom(&rig).mic().cut.hits[first].hand), (11, Some(false)));
    click(&mut v, mark);
    assert_eq!(tom(&rig).mic(), was, "back as it was: nothing said by hand");
    let [switch, _, length, ..] = v.drums.control_points(TOM_LANE)[..] else { panic!("its controls") };
    let (host, mods) = (memory_host(), Modifiers::default());
    v.event(&UiEvent::PointerDown { pos: length, button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerMove { pos: (length.x, length.y - 40.0).into(), mods }, &host);
    v.event(&UiEvent::PointerUp { pos: length, button: MouseButton::Left, mods }, &host);
    assert!(tom(&rig).mic().cut.length > 1.2);
    click(&mut v, switch);
    assert!(!tom(&rig).mic().cut.on);
    (0..2).for_each(|_| rig.kit.undo(&rig.members[0], false));
    assert_eq!(tom(&rig).mic(), was);
    // The wheel zooms around the pointer; a drag moves along.
    let (a, b) = v.drums.span();
    let over = Point::new(600.0, 200.0);
    v.event(&UiEvent::Wheel { pos: over, lines: 3.0, mods }, &host);
    let (c, d) = v.drums.span();
    assert!(c > a && d < b);
    v.event(&UiEvent::PointerDown { pos: over, button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerMove { pos: (over.x - 40.0, over.y).into(), mods }, &host);
    v.event(&UiEvent::PointerUp { pos: over, button: MouseButton::Left, mods }, &host);
    assert!(v.drums.span().0 > c);
    assert_eq!(tom(&rig).mic(), was, "moving along changes nothing");
}

#[test]
fn what_is_said_by_hand_survives_the_next_align() {
    let rig = Rig::read(24.0);
    let m = tom(&rig);
    let k = { let c = m.mic().cut; (0..c.hits.len()).find(|k| c.kept(&c.hits[*k])).expect("a hit") };
    m.set(|m| { m.cut.hits[k].hand = Some(false); m.cut.length = 2.0; });
    let at = m.mic().cut.hits[k].at;
    rig.kit.align(&rig.members[0]);
    rig.wait();
    let cut = m.mic().cut;
    assert_eq!(cut.length, 2.0);
    assert!(cut.hits.iter().any(|h| (h.at - at).abs() < 0.01 && h.hand == Some(false)));
}

#[test]
fn a_cut_is_saved_whole_and_a_broken_one_is_harmless() {
    let rig = Rig::read(24.0);
    let other = Rig::new(&["RACK 1"]);
    other.members[0].load(&tom(&rig).save());
    assert_eq!(other.members[0].mic(), tom(&rig).mic());
    // A state from before there was a cut: nothing is cut.
    other.members[0].load(r#"{"role":"Snare","shift_ms":2.5}"#);
    assert_eq!(other.members[0].mic().cut, Cut::default());
    assert!(other.members[0].mic().cut.gain(FS).is_none());
    for broken in [r#"{"cut":{"keep":1e30,"length":-5,"from":-1e300,"to":1e300,"hits":[{"at":-5},{"at":1e18},{"at":2,"hold":1e30,"fade":-1}],"under":[{"at":1,"db":[1e30,-1e30]}]}}"#, r#"{"cut":{"from":5,"to":1,"hits":[{"at":3,"hand":true},{"at":3,"hand":true}]}}"#, r#"{"cut":7}"#] {
        other.members[0].load(broken);
        if let Some(g) = other.members[0].mic().cut.gain(FS) {
            let mut out = vec![0.0; 300_000];
            for from in [0, -100, i64::MAX - 10, i64::MIN] {
                g.fill(from, &mut out);
                assert!(out.iter().all(|v| (0.0..=1.0).contains(v)), "{broken}");
            }
        }
    }
}

#[test]
fn the_picture_keeps_the_songs_time_at_any_rate() {
    for rate in [44_100.0f32, 48_000.0, 88_200.0, 96_000.0] {
        let mut x = vec![0.0; (200.0 * rate) as usize];
        x[(190.0 * rate) as usize + 5] = 1.0;
        let p = Picture::new(&x, (2.0 * rate) as i64, rate);
        let at = p.peaks.iter().position(|v| *v == 1.0).expect("the click");
        assert!((p.from + at as f64 * PEAK_S - 192.0).abs() < 0.002, "at {rate} Hz: {}", p.from + at as f64 * PEAK_S);
    }
}

#[test]
fn a_kick_is_cut_as_one_drum_with_some_bleed_left() {
    let mut rig = Rig::read(24.0);
    let mut v = AlignView::new(rig.members[0].clone());
    click(&mut v, Point::new(258.0, 24.0));
    let controls = v.drums.control_points(0);
    assert_eq!((controls.len(), v.drums.control_points(TOM_LANE).len()), (4, 5), "DIPS is for toms");
    click(&mut v, controls[0]);
    // Both its mics, and with every hit of theirs.
    for m in &rig.members[..2] {
        let cut = m.mic().cut;
        assert!(cut.on && cut.gain(FS).is_some());
        assert!((23..=24).contains(&kept(m)), "{}", kept(m));
    }
    assert!(!rig.members[2].mic().cut.on, "the snare is another drum");
    let x = takes(24.0).swap_remove(0);
    let late = latency(FS);
    let mut play_kick = |rig: &mut Rig| {
        let mut out = x.clone();
        out.resize(x.len() + late, 0.0);
        rig.engines[0].reset();
        for (k, b) in out.chunks_mut(512).enumerate() {
            rig.engines[0].process(&mut [b], Transport { playing: true, pos: Some(START + 512 * k as i64) }, false, false);
        }
        out.split_off(late)
    };
    let wet = play_kick(&mut rig);
    rig.members[0].set(|m| m.cut.on = false);
    let whole = play_kick(&mut rig);
    let shift = f64::from(rig.members[0].mic().shift_ms) * 1e-3;
    for k in 2..20 {
        // The kick at .1, the snare's bleed at .6: 10 dB down, not gone.
        let (hit, bleed) = (f64::from(k) + 0.1 + shift, f64::from(k) + 0.6);
        assert!((level(&wet, hit, hit + 0.05) / level(&whole, hit, hit + 0.05) - 1.0).abs() < 0.01, "kick {k}");
        let down = 20.0 * (level(&wet, bleed, bleed + 0.1) / level(&whole, bleed, bleed + 0.1)).log10();
        assert!((down + 10.0).abs() < 0.3, "bleed at {k}: {down} dB");
    }
}
