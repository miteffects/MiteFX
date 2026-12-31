//! The mics of a kit as one: what one press, one pick or one undo does to all of them.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FS, MICS, Rig, takes};
use mite_kit::editor::{AlignView, memory_host};
use mite_kit::kit::Member;
use mite_kit::roles::{ROLES, Role};
use mite_ui::kurbo::Point;
use mite_ui::{Modifiers, MouseButton, UiEvent, View};

fn names() -> Vec<&'static str> {
    MICS.iter().map(|m| m.0).collect()
}

fn click(v: &mut AlignView, p: Point) {
    let (host, mods) = (memory_host(), Modifiers::default());
    v.event(&UiEvent::PointerDown { pos: p, button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerUp { pos: p, button: MouseButton::Left, mods }, &host);
}

fn align(rig: &Rig) {
    rig.kit.align(&rig.members[0]);
    rig.wait();
}

/// A dial turned before the first ALIGN does not switch a snare's cut on.
#[test]
fn a_snare_is_cut_only_when_asked() {
    let rig = Rig::in_project(&names(), takes(24.0), FS, 96_000, true);
    rig.members[2].set(|m| m.cut.keep = 3.0);
    align(&rig);
    let cut = rig.members[2].mic().cut;
    assert!(cut.ready() && !cut.on, "on: {}", cut.on);
    assert_eq!((cut.keep, cut.bleed), (3.0, mite_kit::cut::OFTEN_DB));
}

/// What the lane says is true of every mic of the drum, one that came later too.
#[test]
fn a_mic_that_joins_a_drum_is_cut_like_it() {
    let rig = Rig::read(24.0);
    // KICK SUB as it is when Mite Kit is put on it now.
    rig.members[1].load("{}");
    let first = rig.members[0].mic().cut.hits[4].at;
    rig.members[0].set(|m| {
        (m.cut.on, m.cut.length, m.cut.bleed) = (true, 2.0, -20.0);
        m.cut.hits[4].hand = Some(false);
    });
    align(&rig);
    let (a, b) = (rig.members[0].mic().cut, rig.members[1].mic().cut);
    assert_eq!((b.on, b.keep, b.length, b.dips, b.bleed), (a.on, a.keep, a.length, a.dips, a.bleed));
    assert_eq!((a.on, a.length), (true, 2.0));
    assert!(b.hits.iter().any(|h| (h.at - first).abs() < 0.01 && h.hand == Some(false)));
}

fn pick(v: &mut AlignView, rig: &Rig, m: &Arc<Member>, role: Role) {
    let i = rig.kit.mics(&rig.members[0]).iter().position(|(x, _)| Arc::ptr_eq(x, m)).expect("its row");
    click(v, v.row_points(i)[1]);
    let k = ROLES.iter().position(|r| *r == role).expect("a role");
    let host = memory_host();
    v.event(&UiEvent::PointerMove { pos: v.menu_point(k).expect("the list"), mods: Modifiers::default() }, &host);
    let p = v.menu_point(k).expect("the list");
    click(v, p);
    assert_eq!(m.mic().role, role);
}

/// A mic said to be something else is not cut to the drum it was taken for: no lane would show it.
#[test]
fn a_mic_that_is_no_longer_the_drum_is_not_cut_to_it() {
    let rig = Rig::read(24.0);
    let tom = rig.members[3].clone();
    assert!(tom.mic().cut.gain(FS).is_some());
    let was = tom.mic();
    let mut v = AlignView::new(rig.members[0].clone());
    pick(&mut v, &rig, &tom, Role::Tom1);
    assert!(tom.mic().cut.gain(FS).is_some(), "still the same drum");
    pick(&mut v, &rig, &tom, Role::Leave);
    assert!(tom.mic().cut.gain(FS).is_none());
    rig.kit.undo(&rig.members[0], false);
    rig.kit.undo(&rig.members[0], false);
    assert_eq!(tom.mic(), was);
}

/// A drum whose first mic has nothing on its track still has its lane.
#[test]
fn an_empty_track_does_not_hide_its_drum() {
    let mut x = takes(24.0);
    x[0].clear();
    x[0].resize(4000, 0.0);
    let rig = Rig::in_project(&names(), x, FS, 96_000, true);
    rig.members[0].set_host(Some(Arc::new(Empty)), None);
    let host = rig.members[4].clone();
    rig.kit.align(&host);
    rig.wait();
    assert!(rig.members[1].mic().cut.ready(), "{:?}", rig.kit.progress());
    let mut v = AlignView::new(rig.members[4].clone());
    click(&mut v, Point::new(220.0, 24.0));
    let switch = v.drums.control_points(0)[0];
    click(&mut v, switch);
    assert!(rig.members[1].mic().cut.acts());
}

struct Empty;
impl mite_kit::kit::Items for Empty {
    fn on_main(&self) -> bool {
        true
    }
    fn span(&self, _: u32) -> Option<(f64, f64)> {
        None
    }
    fn read(&self, _: i64, _: u32, _: usize, _: std::time::Duration) -> Option<Vec<f32>> {
        None
    }
    fn close(&self) {}
}

/// Two mics of "Other" are two sources, not two mics on one.
#[test]
fn every_other_mic_has_its_own_hits() {
    let mut rig = Rig::in_project(&["KICK IN", "KICK SUB", "SHAKER", "TRIANGLE", "OH C", "OH L", "Room"], takes(24.0), FS, 96_000, true);
    for k in [2, 3] {
        rig.members[k].set(|m| m.role = Role::Other);
    }
    align(&rig);
    let hits: Vec<usize> = [2, 3].iter().map(|k| rig.members[*k].mic().found.expect("found").hits).collect();
    // Struck every second, and every other.
    assert!(hits[0] > 18 && (8..15).contains(&hits[1]), "{hits:?}");
    rig.stop();
}

/// A click that changed nothing is no step.
#[test]
fn undo_skips_what_changed_nothing() {
    let rig = Rig::read(24.0);
    let was = rig.members[0].mic();
    rig.kit.mark(&rig.members[0]);
    rig.members[0].set(|m| m.shift_ms = 1.0);
    rig.kit.mark(&rig.members[0]);
    rig.kit.mark(&rig.members[0]);
    rig.kit.undo(&rig.members[0], false);
    assert_eq!(rig.members[0].mic(), was);
    rig.kit.undo(&rig.members[0], true);
    assert_eq!(rig.members[0].mic().shift_ms, 1.0);
}

/// A track that knows its project, and counts what it is told to save.
struct InProject(usize, Arc<AtomicUsize>);
impl mite_kit::kit::Items for InProject {
    fn on_main(&self) -> bool {
        true
    }
    fn project(&self) -> usize {
        self.0
    }
    fn changed(&self) {
        self.1.fetch_add(1, Ordering::Relaxed);
    }
    fn span(&self, _: u32) -> Option<(f64, f64)> {
        None
    }
    fn read(&self, _: i64, _: u32, _: usize, _: std::time::Duration) -> Option<Vec<f32>> {
        None
    }
    fn close(&self) {}
}

/// Two songs open in two tabs: neither's kit knows the other's, nor undoes it.
#[test]
fn two_open_projects_are_two_kits() {
    let rig = Rig::new(&["KICK", "OH", "KICK", "OH"]);
    let told = Arc::new(AtomicUsize::new(0));
    for (k, m) in rig.members.iter().enumerate() {
        m.set_host(Some(Arc::new(InProject(1 + k / 2, told.clone()))), Some(Arc::new(|job: mite_kit::kit::Job| job())));
    }
    let with = |k: usize| rig.kit.mics(&rig.members[k]).iter().map(|(m, _)| rig.members.iter().position(|x| Arc::ptr_eq(x, m)).expect("one of them")).collect::<Vec<_>>();
    assert_eq!((with(0), with(3)), (vec![1, 0], vec![3, 2]));
    for k in [0, 2] {
        rig.kit.mark(&rig.members[k]);
        rig.members[k].set(|m| m.shift_ms = 1.0);
    }
    rig.kit.undo(&rig.members[1], false);
    assert_eq!([0, 2].map(|k| rig.members[k].mic().shift_ms), [0.0, 1.0]);
    // The host was told of every change, and of none when a project loads.
    assert_eq!(told.load(Ordering::Relaxed), 3);
    rig.members[0].load(r#"{"shift_ms":2.0}"#);
    assert_eq!(told.load(Ordering::Relaxed), 3);
}
