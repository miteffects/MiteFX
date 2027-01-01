//! The shared editor gates (`mite_ui::testing`) on the Drums page, with a kit that was read.

mod common;

use std::sync::{Arc, OnceLock};

use common::{MICS, Rig};
use mite_kit::editor::{ACCENT, AlignView, memory_host};
use mite_kit::kit::Picture;
use mite_ui::{Modifiers, MouseButton, UiEvent, View};

fn make() -> (AlignView, mite_ui::MemoryParamHost) {
    // (Read once: the gates ask for hundreds of editors.)
    static READ: OnceLock<Vec<(String, Arc<Picture>)>> = OnceLock::new();
    let read = READ.get_or_init(|| Rig::read(12.0).members.iter().map(|m| (m.save(), m.picture())).collect());
    let rig = Rig::new(&MICS.iter().map(|m| m.0).collect::<Vec<_>>());
    for (m, (state, picture)) in rig.members.iter().zip(read) {
        m.load(state);
        m.set_picture(picture.clone());
    }
    // (The kit's list is weak: its mics live as long as the test.)
    let me = rig.members[0].clone();
    std::mem::forget(rig);
    let (mut v, host, mods) = (AlignView::new(me), memory_host(), Modifiers::default());
    v.event(&UiEvent::PointerDown { pos: (258.0, 24.0).into(), button: MouseButton::Left, mods }, &host);
    v.event(&UiEvent::PointerUp { pos: (258.0, 24.0).into(), button: MouseButton::Left, mods }, &host);
    (v, host)
}

mite_ui::ux_tests!(ACCENT, make);
