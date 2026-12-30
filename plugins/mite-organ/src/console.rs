//! What the console adds to the organ: which MIDI channel plays which keyboard, the controllers
//! that move the drawbars, and the preset keys.

use std::ops::Range;

use mite_dsp::organ::{OrganSettings, Part, DRAWBARS, PEDAL_BARS};

/// Every drawbar: the upper manual's nine, the lower's nine, the pedals' two.
pub const ALL_BARS: usize = 2 * DRAWBARS + PEDAL_BARS;
/// The twelve preset keys at the left of each manual begin here (MIDI C1).
pub const FIRST_PRESET: u8 = 24;
pub const PRESET_KEYS: usize = 12;

/// The drawbars of `part`, among all of them.
pub fn bars(part: Part) -> Range<usize> {
    match part {
        Part::Upper => 0..DRAWBARS,
        Part::Lower => DRAWBARS..2 * DRAWBARS,
        Part::Pedals => 2 * DRAWBARS..ALL_BARS,
    }
}

/// The keyboard MIDI channel `channel` (0…15) plays: 2 is the lower manual, 3 the pedals, and
/// every other the upper one.
pub fn part_of(channel: u8) -> Part {
    match channel {
        1 => Part::Lower,
        2 => Part::Pedals,
        _ => Part::Upper,
    }
}

/// The drawbar a controller moves, on any channel: the common layout (Crumar, Logic).
pub fn bar_of_cc(cc: u8) -> Option<usize> {
    match cc {
        12..=29 => Some(usize::from(cc - 12)),
        33 => Some(2 * DRAWBARS),
        35 => Some(2 * DRAWBARS + 1),
        _ => None,
    }
}

/// The preset key `note` is on `part`, 0 (C) to 11 (B). The pedals have none.
pub fn preset_of(part: Part, note: u8) -> Option<usize> {
    let k = usize::from(note.checked_sub(FIRST_PRESET)?);
    (part != Part::Pedals && k < PRESET_KEYS).then_some(k)
}

/// What the preset panel is wired to at the factory, C♯ to A: the upper manual, the lower.
const FACTORY: [[[u8; DRAWBARS]; 9]; 2] = [
    [
        [0, 0, 5, 3, 2, 0, 0, 0, 0],
        [0, 0, 4, 4, 3, 2, 0, 0, 0],
        [0, 0, 8, 7, 4, 0, 0, 0, 0],
        [0, 0, 4, 5, 4, 4, 2, 2, 2],
        [0, 0, 5, 4, 0, 3, 0, 0, 0],
        [0, 0, 4, 6, 7, 5, 3, 0, 0],
        [0, 0, 5, 6, 4, 4, 3, 2, 0],
        [0, 0, 6, 8, 7, 6, 5, 4, 0],
        [3, 2, 7, 6, 4, 5, 2, 2, 2],
    ],
    [
        [0, 0, 4, 5, 4, 5, 4, 4, 0],
        [0, 0, 4, 4, 2, 3, 2, 2, 0],
        [0, 0, 7, 3, 7, 3, 4, 3, 0],
        [0, 0, 4, 5, 4, 4, 2, 2, 0],
        [0, 0, 6, 6, 4, 4, 3, 2, 2],
        [0, 0, 5, 6, 4, 2, 2, 0, 0],
        [0, 0, 6, 8, 4, 5, 4, 3, 3],
        [0, 0, 8, 0, 3, 0, 0, 0, 0],
        [4, 2, 7, 8, 6, 6, 2, 4, 4],
    ],
];

/// What preset key `key` of `part` sets the drawbars to: C lets go of everything (silence),
/// C♯ to A are the factory's. `None` for A♯ and B, which give the manual back to its drawbars.
pub fn registration(part: Part, key: usize) -> Option<[f32; DRAWBARS]> {
    match key {
        0 => Some([0.0; DRAWBARS]),
        1..=9 => Some(FACTORY[usize::from(part == Part::Lower)][key - 1].map(f32::from)),
        _ => None,
    }
}

/// All the drawbars of `s`, in the order of [`bars`].
pub fn drawbars(s: &mut OrganSettings) -> impl Iterator<Item = &mut f32> {
    s.drawbars.iter_mut().chain(&mut s.lower).chain(&mut s.pedals)
}
