//! The shared editor gates (`mite_ui::testing`), on a kit of several mics, and this editor's own.

mod common;

use common::{Rig, MICS};
use mite_align::editor::{memory_host, AlignView, ACCENT};
use mite_ui::{Modifiers, MouseButton, UiEvent, View};

fn make() -> (AlignView, mite_ui::MemoryParamHost) {
    let names: Vec<&str> = MICS.iter().map(|m| m.0).collect();
    let rig = Rig::new(&names);
    // (The kit's list is weak: its mics live as long as the test.)
    let me = rig.members[0].clone();
    std::mem::forget(rig);
    (AlignView::new(me), memory_host())
}

mite_ui::ux_tests!(ACCENT, make);

#[test]
fn a_lane_drags_a_button_flips_and_undo_takes_it_back() {
    let rig = Rig::aligned(12.0);
    let host = memory_host();
    let mut v = AlignView::new(rig.members[2].clone());
    let mods = Modifiers::default();
    // The kick's lanes come after the reference's.
    let kit = rig.kit.mics(&rig.members[0]);
    let [lane, _, polarity] = v.row_points(1);
    let mic = || kit[1].0.mic();
    let was = mic();
    v.event(&UiEvent::PointerDown { pos: lane, button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerMove { pos: (lane.x + 33.0, lane.y).into(), mods }, &host);
    v.event(&UiEvent::PointerUp { pos: lane, button: MouseButton::Left, mods }, &host);
    assert!((mic().shift_ms - was.shift_ms - 1.0).abs() < 0.01, "{} → {}", was.shift_ms, mic().shift_ms);
    v.event(&UiEvent::PointerDown { pos: polarity, button: MouseButton::Left, mods }, &host);
    assert_ne!(mic().inverted, was.inverted);
    rig.kit.undo(&rig.members[0], false);
    rig.kit.undo(&rig.members[0], false);
    assert_eq!(mic(), was);
    // A double-click brings a moved mic back where it belongs.
    kit[1].0.set(|m| m.shift_ms = -3.0);
    v.event(&UiEvent::DoubleClick { pos: lane, mods }, &host);
    assert_eq!(mic().shift_ms, was.shift_ms);
}

#[test]
fn a_removed_mic_leaves_the_open_editor() {
    let mut rig = Rig::new(&["KICK", "OH C", "OH SIDE"]);
    let host = memory_host();
    let mut v = AlignView::new(rig.members[0].clone());
    rig.engines.pop();
    let side = rig.members.pop().expect("the side");
    side.leave();
    let held = side;
    let side = std::sync::Arc::downgrade(&held);
    drop(held);
    assert_eq!(side.strong_count(), 1, "the editor's row");
    v.tick(&host);
    v.event(&UiEvent::PointerLeft, &host);
    assert_eq!(side.strong_count(), 0);
    assert_eq!(rig.kit.mics(&rig.members[0]).len(), 2);
}
