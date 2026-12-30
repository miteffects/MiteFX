//! Mite Organ's engine: the tonewheel organ (`mite_dsp::organ`), who holds which key (the host's
//! notes, the sustain pedal, the pointer), what moved each drawbar last, the swell, the tubes and the rotating speaker
//! (`mite_dsp::speaker`), and the output gain. The latency is the speaker's.

use std::ops::Range;
use std::sync::atomic::Ordering;

use mite_dsp::organ::{Organ, OrganSettings, Part, FIRST_NOTE, LAST_NOTE, WHEELS};
use mite_dsp::speaker::{RotarySpeaker, Speaker, SpeakerSettings};
use mite_dsp::{db_to_gain, gain_to_db, LinearSmoother, MINUS_INFINITY_DB};

use crate::console::{bar_of_cc, bars, drawbars, preset_of, registration, ALL_BARS};
use crate::OrganShared;

/// One level reading per this long.
pub const LEVEL_SLICE_MS: f32 = 5.0;
/// The swell pedal all the way back (dB).
pub const SWELL_DB: f32 = -36.0;
const CHUNK: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Output {
    /// 0…1.
    pub swell: f32,
    pub gain_db: f32,
}

impl Default for Output {
    fn default() -> Self {
        Self { swell: 1.0, gain_db: 0.0 }
    }
}

/// Who holds the keys of one keyboard.
#[derive(Clone, Copy, Default)]
struct Hands {
    /// Keys the host holds, and those only the sustain pedal still does.
    held: u128,
    sustained: u128,
    sustain: bool,
}

pub struct OrganEngine {
    organ: Organ,
    speaker: RotarySpeaker,
    /// What the organ gives, then the speaker's two sides.
    scratch: [[f32; CHUNK]; 3],
    hands: [Hands; 3],
    /// Where a controller or a preset key put each drawbar, and what its parameter last said.
    moved: [Option<f32>; ALL_BARS],
    seen: [f32; ALL_BARS],
    /// The expression pedal (CC 11), 0…1.
    pedal: f32,
    /// The modulation wheel (CC 1) is up: the speaker's other speed.
    wheel: bool,
    /// The key the pointer holds.
    pointer: Option<(Part, u8)>,
    /// Before the tubes, and after the speaker.
    swell: LinearSmoother,
    gain: LinearSmoother,
    fresh: bool,
    slice_len: usize,
    slice_pos: usize,
    peak: f32,
}

fn bit(note: u8) -> u128 {
    1u128 << (note & 127)
}

impl OrganEngine {
    pub fn new(sample_rate: f32) -> Self {
        let mut e = Self {
            organ: Organ::new(sample_rate),
            speaker: RotarySpeaker::new(sample_rate),
            scratch: [[0.0; CHUNK]; 3],
            hands: [Hands::default(); 3],
            moved: [None; ALL_BARS],
            seen: [f32::NAN; ALL_BARS],
            pedal: 1.0,
            wheel: false,
            pointer: None,
            swell: LinearSmoother::new_s_curve(1.0),
            gain: LinearSmoother::new_s_curve(1.0),
            fresh: true,
            slice_len: 1,
            slice_pos: 0,
            peak: 0.0,
        };
        e.prepare(sample_rate);
        e
    }

    pub fn prepare(&mut self, sample_rate: f32) {
        if self.organ.sample_rate() != sample_rate {
            self.organ = Organ::new(sample_rate);
            self.speaker = RotarySpeaker::new(sample_rate);
        }
        self.swell.set_ramp(sample_rate, 20.0);
        self.gain.set_ramp(sample_rate, 20.0);
        self.slice_len = ((LEVEL_SLICE_MS * 0.001 * sample_rate).round() as usize).max(1);
        self.reset();
    }

    /// Every key up. The pedals stay where the player's feet are, and the drawbars where they
    /// were pulled.
    pub fn reset(&mut self) {
        self.organ.reset();
        self.speaker.reset();
        for h in &mut self.hands {
            (h.held, h.sustained) = (0, 0);
        }
        self.pointer = None;
        self.fresh = true;
        self.slice_pos = 0;
        self.peak = 0.0;
    }

    /// A key goes down, or a preset key: that sets the manual's drawbars, and sounds nothing.
    pub fn note_on(&mut self, part: Part, note: u8, velocity: f32) {
        if let Some(key) = preset_of(part, note) {
            let set = registration(part, key);
            for (k, i) in bars(part).enumerate() {
                self.moved[i] = set.map(|r| r[k]);
            }
            return;
        }
        let h = &mut self.hands[part as usize];
        h.held |= bit(note);
        h.sustained &= !bit(note);
        self.organ.note_on(part, note, velocity);
    }

    pub fn note_off(&mut self, part: Part, note: u8) {
        let h = &mut self.hands[part as usize];
        if h.sustain && h.held & bit(note) != 0 {
            h.sustained |= bit(note);
        }
        h.held &= !bit(note);
        self.let_go(part, note);
    }

    /// Lets `note` go whatever holds it.
    pub fn choke(&mut self, part: Part, note: u8) {
        let h = &mut self.hands[part as usize];
        h.held &= !bit(note);
        h.sustained &= !bit(note);
        self.let_go(part, note);
    }

    /// The key comes up unless something still holds it.
    fn let_go(&mut self, part: Part, note: u8) {
        let h = &self.hands[part as usize];
        if (h.held | h.sustained) & bit(note) == 0 && self.pointer != Some((part, note)) {
            self.organ.note_off(part, note);
        }
    }

    /// `value` 0…1. The sustain pedal and "notes off" are for the keyboard of their channel, the
    /// rest for the whole organ.
    pub fn control_change(&mut self, part: Part, cc: u8, value: f32) {
        let value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 };
        if let Some(i) = bar_of_cc(cc) {
            self.moved[i] = Some(8.0 * value);
            return;
        }
        match cc {
            1 => self.wheel = value >= 0.5,
            11 => self.pedal = value,
            64 => {
                let h = &mut self.hands[part as usize];
                h.sustain = value >= 0.5;
                if !h.sustain {
                    let was = std::mem::take(&mut h.sustained);
                    (FIRST_NOTE..=LAST_NOTE).filter(|n| was & bit(*n) != 0).for_each(|n| self.let_go(part, n));
                }
            }
            // All sound off, all notes off.
            120 | 123 => {
                let h = &mut self.hands[part as usize];
                (h.held, h.sustained) = (0, 0);
                (FIRST_NOTE..=LAST_NOTE).for_each(|n| self.let_go(part, n));
            }
            _ => {}
        }
    }

    /// Plays the key the pointer holds on the drawn console. Once a block.
    pub fn follow_pointer(&mut self, shared: &OrganShared) {
        let now = shared.pointer_key.load(Ordering::Relaxed);
        let now = (now != 0).then(|| (Part::ALL[(now as usize / 128).min(2)], (now % 128) as u8));
        if now != self.pointer {
            if let Some((part, note)) = std::mem::replace(&mut self.pointer, now) {
                self.let_go(part, note);
            }
            if let Some((part, note)) = now {
                self.organ.note_on(part, note, 0.8);
            }
        }
    }

    /// Where the drawbars stand: what moved one last has it, its parameter or a controller.
    fn drawn(&mut self, s: &OrganSettings, shared: &OrganShared) -> OrganSettings {
        let released = shared.released.swap(0, Ordering::Relaxed);
        let mut s = *s;
        for (i, v) in drawbars(&mut s).enumerate() {
            // (The first look at a parameter is not a move: NaN.)
            if released >> i & 1 == 1 || (*v != self.seen[i] && !self.seen[i].is_nan()) {
                self.moved[i] = None;
            }
            self.seen[i] = *v;
            *v = self.moved[i].unwrap_or(*v);
        }
        s
    }

    pub fn process(&mut self, channels: &mut [&mut [f32]], range: Range<usize>, s: &OrganSettings, speaker: &SpeakerSettings, out: &Output, shared: &OrganShared) {
        let s = &self.drawn(s, shared);
        let swell = (out.swell * self.pedal).clamp(0.0, 1.0);
        let swell = db_to_gain(SWELL_DB * (1.0 - swell));
        let gain = db_to_gain(out.gain_db);
        let speaker = SpeakerSettings {
            speaker: match (speaker.speaker, self.wheel) {
                (Speaker::Fast, true) => Speaker::Slow,
                (Speaker::Slow | Speaker::Stop, true) => Speaker::Fast,
                (as_set, _) => as_set,
            },
            ..*speaker
        };
        if std::mem::take(&mut self.fresh) {
            self.swell.reset(swell);
            self.gain.reset(gain);
        }
        self.swell.set_target(swell);
        self.gain.set_target(gain);
        let mut at = range.start;
        while at < range.end {
            let n = (range.end - at).min(CHUNK).min(self.slice_len - self.slice_pos);
            let [dry, left, right] = &mut self.scratch;
            let (dry, left, right) = (&mut dry[..n], &mut left[..n], &mut right[..n]);
            self.organ.process(dry, s);
            for v in dry.iter_mut() {
                *v *= self.swell.next_value();
            }
            self.speaker.process(dry, left, right, &speaker);
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let g = self.gain.next_value();
                (*l, *r) = (*l * g, *r * g);
                self.peak = self.peak.max(l.abs()).max(r.abs());
            }
            match channels {
                [one] => one[at..at + n].iter_mut().zip(left.iter().zip(right.iter())).for_each(|(o, (l, r))| *o = 0.5 * (l + r)),
                [l, r, ..] => {
                    l[at..at + n].copy_from_slice(left);
                    r[at..at + n].copy_from_slice(right);
                }
                [] => {}
            }
            at += n;
            self.slice_pos += n;
            if self.slice_pos >= self.slice_len {
                shared.level.push(&[if self.peak > 0.0 { gain_to_db(self.peak) } else { MINUS_INFINITY_DB }]);
                self.peak = 0.0;
                self.slice_pos = 0;
            }
        }
    }

    /// What the editor draws, once a block.
    pub fn publish(&self, shared: &OrganShared) {
        for w in 0..WHEELS {
            shared.wheels[w].store(self.organ.wheel_level(w));
        }
        for part in Part::ALL {
            let keys = (0..part.keys()).filter(|&k| self.organ.is_down(part, k)).fold(0u64, |m, k| m | 1 << k);
            shared.keys[part as usize].store(keys, Ordering::Relaxed);
        }
        for (shown, moved) in shared.bars.iter().zip(self.moved) {
            shown.store(moved.unwrap_or(f32::NAN));
        }
        shared.pedal.store(self.pedal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::part_of;

    fn run(e: &mut OrganEngine, shared: &OrganShared, n: usize) -> f32 {
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        e.follow_pointer(shared);
        e.process(&mut [&mut l, &mut r], 0..n, &OrganSettings::default(), &SpeakerSettings { speaker: Speaker::Direct, drive: 0.0 }, &Output::default(), shared);
        e.publish(shared);
        assert_eq!(l, r);
        let tail = &l[n / 2..];
        (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
    }

    fn keys(shared: &OrganShared) -> u64 {
        shared.keys[0].load(Ordering::Relaxed)
    }

    #[test]
    fn the_sustain_pedal_holds_what_is_let_go() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        e.note_on(Part::Upper, 36, 0.8);
        e.control_change(Part::Upper, 64, 1.0);
        e.note_off(Part::Upper, 36);
        e.note_on(Part::Upper, 40, 0.8);
        assert!(run(&mut e, &shared, 9600) > 0.01);
        assert_eq!(keys(&shared), 0b10001);
        // Up: only the key still pressed stays.
        e.control_change(Part::Upper, 64, 0.0);
        run(&mut e, &shared, 9600);
        assert_eq!(keys(&shared), 0b10000);
        e.control_change(Part::Upper, 123, 0.0);
        run(&mut e, &shared, 9600);
        assert_eq!(keys(&shared), 0);
        assert!(run(&mut e, &shared, 9600) < 1e-6);
    }

    #[test]
    fn the_pointer_plays_a_key_and_lets_the_hosts_note_be() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        shared.pointer_key.store(60, Ordering::Relaxed);
        assert!(run(&mut e, &shared, 9600) > 0.01);
        e.note_on(Part::Upper, 60, 0.8);
        shared.pointer_key.store(0, Ordering::Relaxed);
        run(&mut e, &shared, 960);
        assert_eq!(keys(&shared), 1 << 24, "the host still holds it");
        e.note_off(Part::Upper, 60);
        run(&mut e, &shared, 960);
        assert_eq!(keys(&shared), 0);
    }

    #[test]
    fn the_expression_pedal_scales_the_swell() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        e.note_on(Part::Upper, 60, 0.8);
        let full = run(&mut e, &shared, 96_000);
        e.control_change(Part::Upper, 11, 0.0);
        let back = run(&mut e, &shared, 96_000);
        assert!((20.0 * (back / full).log10() - SWELL_DB).abs() < 0.5);
    }

    #[test]
    fn each_channel_has_its_keyboard_and_its_sustain_pedal() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        let down = |s: &OrganShared| [0, 1, 2].map(|p| s.keys[p].load(Ordering::Relaxed));
        for ch in 0..3 {
            e.note_on(part_of(ch), 36 + ch, 0.8);
        }
        e.control_change(Part::Lower, 64, 1.0);
        run(&mut e, &shared, 960);
        assert_eq!(down(&shared), [1, 2, 4]);
        for ch in 0..3 {
            e.note_off(part_of(ch), 36 + ch);
        }
        run(&mut e, &shared, 960);
        assert_eq!(down(&shared), [0, 2, 0], "the pedal holds its own manual only");
        e.control_change(Part::Lower, 123, 0.0);
        shared.pointer_key.store(2 * 128 + 40, Ordering::Relaxed);
        run(&mut e, &shared, 960);
        assert_eq!(down(&shared), [0, 0, 1 << 4]);
    }

    #[test]
    fn what_moved_a_drawbar_last_has_it() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        let mut s = OrganSettings::default();
        let stand = |e: &mut OrganEngine, s: &OrganSettings| e.drawn(s, &shared);
        // A controller before anything was played counts.
        e.control_change(Part::Upper, 15, 0.5);
        assert_eq!(stand(&mut e, &s).drawbars[3], 4.0);
        e.control_change(Part::Upper, 21, 0.0);
        e.control_change(Part::Upper, 35, 1.0);
        let now = stand(&mut e, &s);
        assert_eq!((now.lower[0], now.pedals), (0.0, [6.0, 8.0]));
        // Its parameter moves: that is last. The others stay.
        s.drawbars[3] = 1.0;
        let now = stand(&mut e, &s);
        assert_eq!((now.drawbars[3], now.pedals[1]), (1.0, 8.0));
        // Taken back without the parameter moving.
        shared.released.store(1 << 19, Ordering::Relaxed);
        assert_eq!(stand(&mut e, &s).pedals[1], 4.0);
        // A reset (the transport) is not a move.
        e.reset();
        assert_eq!(stand(&mut e, &s).lower[0], 0.0);
    }

    #[test]
    fn a_preset_key_sets_its_manual_silently_and_b_gives_it_back() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        let s = OrganSettings::default();
        e.note_on(Part::Lower, 33, 0.8);
        let now = e.drawn(&s, &shared);
        assert_eq!(now.lower, [4.0, 2.0, 7.0, 8.0, 6.0, 6.0, 2.0, 4.0, 4.0]);
        assert_eq!(now.drawbars, s.drawbars);
        assert!(run(&mut e, &shared, 4800) < 1e-9);
        assert_eq!(shared.bars[9].load(), 4.0);
        assert!(shared.bars[0].load().is_nan());
        // C cancels: held keys fall silent.
        e.note_on(Part::Upper, 60, 0.8);
        assert!(run(&mut e, &shared, 9600) > 0.01);
        e.note_on(Part::Upper, 24, 0.8);
        assert!(run(&mut e, &shared, 9600) < 1e-6);
        e.note_on(Part::Upper, 35, 0.8);
        e.note_on(Part::Lower, 34, 0.8);
        assert_eq!(e.drawn(&s, &shared), s);
    }
}
