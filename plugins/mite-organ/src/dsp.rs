//! Mite Organ's engine: the tonewheel organ (`mite_dsp::organ`), who holds which key (the host's
//! notes, the sustain pedal, the pointer), the swell, the tubes and the rotating speaker
//! (`mite_dsp::speaker`), and the output gain. The latency is the speaker's.

use std::ops::Range;
use std::sync::atomic::Ordering;

use mite_dsp::organ::{Organ, OrganSettings, FIRST_NOTE, KEYS, LAST_NOTE, WHEELS};
use mite_dsp::speaker::{RotarySpeaker, Speaker, SpeakerSettings};
use mite_dsp::{db_to_gain, gain_to_db, LinearSmoother, MINUS_INFINITY_DB};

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

pub struct OrganEngine {
    organ: Organ,
    speaker: RotarySpeaker,
    /// What the organ gives, then the speaker's two sides.
    scratch: [[f32; CHUNK]; 3],
    /// Keys the host holds, and those only the sustain pedal still does.
    held: u128,
    sustained: u128,
    sustain: bool,
    /// The expression pedal (CC 11), 0…1.
    pedal: f32,
    /// The modulation wheel (CC 1) is up: the speaker's other speed.
    wheel: bool,
    /// The note the pointer holds (0: none).
    pointer: u8,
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
            held: 0,
            sustained: 0,
            sustain: false,
            pedal: 1.0,
            wheel: false,
            pointer: 0,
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

    /// Every key up. The pedals stay where the player's feet are.
    pub fn reset(&mut self) {
        self.organ.reset();
        self.speaker.reset();
        self.held = 0;
        self.sustained = 0;
        self.pointer = 0;
        self.fresh = true;
        self.slice_pos = 0;
        self.peak = 0.0;
    }

    pub fn note_on(&mut self, note: u8, velocity: f32) {
        self.held |= bit(note);
        self.sustained &= !bit(note);
        self.organ.note_on(note, velocity);
    }

    pub fn note_off(&mut self, note: u8) {
        if self.sustain && self.held & bit(note) != 0 {
            self.sustained |= bit(note);
        }
        self.held &= !bit(note);
        self.let_go(note);
    }

    /// Lets `note` go whatever holds it.
    pub fn choke(&mut self, note: u8) {
        self.held &= !bit(note);
        self.sustained &= !bit(note);
        self.let_go(note);
    }

    /// The key comes up unless something still holds it.
    fn let_go(&mut self, note: u8) {
        if (self.held | self.sustained) & bit(note) == 0 && self.pointer != note {
            self.organ.note_off(note);
        }
    }

    /// `value` 0…1.
    pub fn control_change(&mut self, cc: u8, value: f32) {
        match cc {
            1 => self.wheel = value >= 0.5,
            11 => self.pedal = if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 },
            64 => {
                self.sustain = value >= 0.5;
                if !self.sustain {
                    let was = std::mem::take(&mut self.sustained);
                    (FIRST_NOTE..=LAST_NOTE).filter(|n| was & bit(*n) != 0).for_each(|n| self.let_go(n));
                }
            }
            // All sound off, all notes off.
            120 | 123 => {
                self.held = 0;
                self.sustained = 0;
                (FIRST_NOTE..=LAST_NOTE).for_each(|n| self.let_go(n));
            }
            _ => {}
        }
    }

    /// Plays the key the pointer holds on the drawn manual. Once a block.
    pub fn follow_pointer(&mut self, shared: &OrganShared) {
        let now = shared.pointer_key.load(Ordering::Relaxed).min(127) as u8;
        if now != self.pointer {
            let was = std::mem::replace(&mut self.pointer, now);
            if was != 0 {
                self.let_go(was);
            }
            if now != 0 {
                self.organ.note_on(now, 0.8);
            }
        }
    }

    pub fn process(&mut self, channels: &mut [&mut [f32]], range: Range<usize>, s: &OrganSettings, speaker: &SpeakerSettings, out: &Output, shared: &OrganShared) {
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
        let keys = (0..KEYS).filter(|&k| self.organ.is_down(k)).fold(0u64, |m, k| m | 1 << k);
        shared.keys.store(keys, Ordering::Relaxed);
        shared.pedal.store(self.pedal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        shared.keys.load(Ordering::Relaxed)
    }

    #[test]
    fn the_sustain_pedal_holds_what_is_let_go() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        e.note_on(36, 0.8);
        e.control_change(64, 1.0);
        e.note_off(36);
        e.note_on(40, 0.8);
        assert!(run(&mut e, &shared, 9600) > 0.01);
        assert_eq!(keys(&shared), 0b10001);
        // Up: only the key still pressed stays.
        e.control_change(64, 0.0);
        run(&mut e, &shared, 9600);
        assert_eq!(keys(&shared), 0b10000);
        e.control_change(123, 0.0);
        run(&mut e, &shared, 9600);
        assert_eq!(keys(&shared), 0);
        assert!(run(&mut e, &shared, 9600) < 1e-6);
    }

    #[test]
    fn the_pointer_plays_a_key_and_lets_the_hosts_note_be() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        shared.pointer_key.store(60, Ordering::Relaxed);
        assert!(run(&mut e, &shared, 9600) > 0.01);
        e.note_on(60, 0.8);
        shared.pointer_key.store(0, Ordering::Relaxed);
        run(&mut e, &shared, 960);
        assert_eq!(keys(&shared), 1 << 24, "the host still holds it");
        e.note_off(60);
        run(&mut e, &shared, 960);
        assert_eq!(keys(&shared), 0);
    }

    #[test]
    fn the_expression_pedal_scales_the_swell() {
        let (mut e, shared) = (OrganEngine::new(48_000.0), OrganShared::new());
        e.note_on(60, 0.8);
        let full = run(&mut e, &shared, 96_000);
        e.control_change(11, 0.0);
        let back = run(&mut e, &shared, 96_000);
        assert!((20.0 * (back / full).log10() - SWELL_DB).abs() < 0.5);
    }
}
