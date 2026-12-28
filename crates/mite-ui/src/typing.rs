//! Typing a value onto a dial (BLUEPRINT §7.2, "numeric entry on any value"): with the pointer
//! over a dial, the first digit, minus or decimal point opens a small field on it; Enter or a
//! click anywhere sets the value, Esc leaves it as it was.
//!
//! Views need nothing for it. The window offers each key as [`UiEvent::Type`] first, which a view
//! hands to its dials like any event it does not know, with the host and the undo step that go
//! with them. A dial that takes it says so through [`answer`]; without an answer the key goes on
//! as the [`UiEvent::KeyDown`] it always was (names being typed, shortcuts, the host's own keys).

use std::cell::Cell;

use vello::kurbo::Point;

use crate::host::ParamHost;
use crate::view::{Key, Modifiers, UiEvent, View};

thread_local! {
    /// What a dial made of the [`UiEvent::Type`] being dispatched on this (the UI) thread.
    static ANSWER: Cell<Option<bool>> = const { Cell::new(None) };
}

/// A dial took the key: `open` is whether its field is still open.
pub(crate) fn answer(open: bool) {
    ANSWER.set(Some(open));
}

/// Whether `key` starts a value.
pub(crate) fn starts(key: Key) -> bool {
    matches!(key, Key::Character('0'..='9' | '-' | '−' | '.' | ','))
}

/// The window's side: where the open field's dial is. Keys go there until it closes, wherever
/// the pointer moves meanwhile.
#[derive(Debug, Default)]
pub struct Typing {
    at: Option<Point>,
}

impl Typing {
    /// Offers `key` to the dial under `pointer` (or the one being typed on). `true`: it was taken.
    pub fn key(&mut self, view: &mut dyn View, host: &dyn ParamHost, pointer: Point, key: Key, mods: Modifiers) -> bool {
        if mods.ctrl || mods.meta || mods.alt {
            return false;
        }
        let Some(pos) = self.at.or(starts(key).then_some(pointer)) else { return false };
        ANSWER.set(None);
        view.event(&UiEvent::Type { pos, key }, host);
        let answered = ANSWER.take();
        self.at = (answered == Some(true)).then_some(pos);
        answered.is_some()
    }

    /// Before a press or the wheel: what was typed is set, as Enter would.
    pub fn commit(&mut self, view: &mut dyn View, host: &dyn ParamHost) -> bool {
        let Some(pos) = self.at.take() else { return false };
        view.event(&UiEvent::Type { pos, key: Key::Enter }, host);
        ANSWER.set(None);
        true
    }

    pub fn open(&self) -> bool {
        self.at.is_some()
    }
}
