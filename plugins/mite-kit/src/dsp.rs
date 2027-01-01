//! Mite Kit's engine: one FIR a mic (`mite_dsp::align::kernel`: its delay, polarity and phase
//! at once), so the latency is fixed and every change is a crossfade between two kernels. While
//! ALIGN listens it also records what comes in.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use mite_dsp::align::ROTATION_HALF;
use mite_dsp::conv::{Convolver, KernelSet};
use mite_dsp::LinearSmoother;

use crate::cut::SongGain;
use crate::kit::{Member, Recording};

/// A mic moves this far by hand, either way.
pub const MAX_SHIFT_MS: f32 = 8.0;
const FADE_MS: f32 = 20.0;
const BYPASS_MS: f32 = 10.0;
/// From one cut to another, as a dial turns.
const RECUT_MS: f32 = 5.0;
const CHUNK: usize = 64;

/// A delay between samples, as what is read from a line of what came.
#[derive(Clone, Copy, PartialEq)]
struct Tap {
    /// Samples back of the first.
    start: usize,
    taps: [f32; TAPS],
}
const TAPS: usize = 32;

impl Tap {
    /// [`Member::direct`]'s word for `rate`.
    fn new(word: f32, rate: f32) -> Self {
        let late = (word.abs() - 1.0).clamp(0.0, MAX_SHIFT_MS) * 1e-3 * rate;
        let side = if word < 0.0 { -1.0 } else { 1.0 };
        let mut taps = [0.0; TAPS];
        let before = TAPS / 2 - 1;
        if (late as usize) < before || (late - late.round()).abs() < 1e-3 {
            // (Too little time for the samples on both sides: to the nearest.)
            taps[0] = side;
            return Self { start: late.round() as usize, taps };
        }
        let start = late as usize - before;
        let mut sum = 0.0;
        for (k, t) in taps.iter_mut().enumerate() {
            let x = f64::from((start + k) as f32 - late);
            let w = (std::f64::consts::PI * x / (TAPS as f64)).cos().powi(2);
            *t = ((std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) * w) as f32;
            sum += *t;
        }
        taps.iter_mut().for_each(|t| *t *= side / sum);
        Self { start, taps }
    }
}

/// A mic put in its place without latency.
struct Direct {
    line: [Vec<f32>; 2],
    pos: usize,
    word: f32,
    from: Tap,
    to: Tap,
    fade: LinearSmoother,
}

impl Direct {
    fn new() -> Self {
        let none = Tap::new(1.0, 48_000.0);
        Self { line: [Vec::new(), Vec::new()], pos: 0, word: 1.0, from: none, to: none, fade: LinearSmoother::new(1.0) }
    }

    fn prepare(&mut self, rate: f32) {
        let n = ((MAX_SHIFT_MS * 1e-3 * rate) as usize + TAPS + 2).next_power_of_two();
        self.line = [vec![0.0; n], vec![0.0; n]];
        self.fade.set_ramp(rate, FADE_MS);
    }

    fn reset(&mut self, word: f32, rate: f32) {
        self.line.iter_mut().for_each(|l| l.fill(0.0));
        (self.word, self.to) = (word, Tap::new(word, rate));
        self.from = self.to;
        self.fade.reset(1.0);
    }

    fn process(&mut self, x: &mut [[f32; CHUNK]; 2], n: usize, word: f32, rate: f32) {
        if word != self.word && self.fade.current() >= 1.0 {
            self.word = word;
            self.from = std::mem::replace(&mut self.to, Tap::new(word, rate));
            self.fade.reset(0.0);
            self.fade.set_target(1.0);
        }
        let mask = self.line[0].len() - 1;
        for i in 0..n {
            let t = self.fade.next_value();
            for (line, x) in self.line.iter_mut().zip(x.iter_mut()) {
                line[self.pos] = if x[i].is_finite() { x[i] } else { 0.0 };
                let read = |tap: &Tap| tap.taps.iter().enumerate().map(|(k, c)| c * line[self.pos.wrapping_sub(tap.start + k) & mask]).sum::<f32>();
                let new = read(&self.to);
                x[i] = if t >= 1.0 { new } else { let old = read(&self.from); old + t * (new - old) };
            }
            self.pos = (self.pos + 1) & mask;
        }
    }
}

/// The convolver's block: 128 samples at 44.1 and 48 kHz, as long in time above.
pub fn block_len(rate: f32) -> usize {
    ((rate / 48_000.0).round().max(1.0) as usize * 128).next_power_of_two()
}

/// Where in the kernel a mic that does not move has its tap.
pub fn centre(rate: f32) -> usize {
    ((ROTATION_HALF + f64::from(MAX_SHIFT_MS) * 1e-3) * f64::from(rate)).ceil() as usize + 1
}

pub fn kernel_len(rate: f32) -> usize {
    2 * centre(rate) + 1
}

/// The latency reported, samples: what a mic that does not move takes.
pub fn latency(rate: f32) -> usize {
    block_len(rate) + centre(rate)
}

#[derive(Debug, Clone, Copy)]
pub struct Transport {
    pub playing: bool,
    pub pos: Option<i64>,
}

pub struct AlignEngine {
    member: Arc<Member>,
    conv: Convolver,
    /// A kernel that came while another was fading in.
    waiting: Option<Box<KernelSet>>,
    /// Done with, and nowhere to put it yet.
    spent: Option<Box<KernelSet>>,
    /// The tom's gain over the song, one done with, and the way from the last one's.
    gain: Box<Option<SongGain>>,
    spent_gain: Option<Box<Option<SongGain>>>,
    last_gain: f32,
    recut: LinearSmoother,
    recut_from: f32,
    dry: [Vec<f32>; 2],
    dry_pos: usize,
    /// 1: aligned, 0: as recorded.
    wet: LinearSmoother,
    fresh: bool,
    offline: bool,
    direct: Direct,
    /// Without latency: as it plays; it follows what is asked behind a dip.
    live: bool,
    dip: LinearSmoother,
    /// Silent for so many samples more: until the way just switched to is full.
    filling: usize,
    recording: Option<Box<Arc<Recording>>>,
}

impl AlignEngine {
    pub fn new(rate: f32, member: Arc<Member>) -> Self {
        let mut e = Self { member, conv: Convolver::new(128, 1, 1), waiting: None, spent: None, gain: Box::new(None), spent_gain: None, last_gain: 1.0, recut: LinearSmoother::new(1.0), recut_from: 1.0, dry: [Vec::new(), Vec::new()], dry_pos: 0, wet: LinearSmoother::new(1.0), fresh: true, offline: false, direct: Direct::new(), live: false, dip: LinearSmoother::new(1.0), filling: 0, recording: None };
        e.prepare(rate);
        e
    }

    /// Sizes everything for `rate`. Allocates.
    pub fn prepare(&mut self, rate: f32) {
        self.conv = Convolver::new(block_len(rate), kernel_len(rate), (FADE_MS * 1e-3 * rate) as usize);
        self.waiting = None;
        self.spent = None;
        let (kernel, gain) = self.member.prepare(rate);
        self.conv.replace(kernel);
        self.gain = gain;
        self.spent_gain = None;
        self.recut.set_ramp(rate, RECUT_MS);
        self.dry = [vec![0.0; latency(rate)], vec![0.0; latency(rate)]];
        self.wet.set_ramp(rate, BYPASS_MS);
        self.dip.set_ramp(rate, BYPASS_MS);
        self.dip.set_s_curve(true);
        self.direct.prepare(rate);
        self.reset();
    }

    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    /// Before it plays: with or without latency.
    pub fn set_live(&mut self, live: bool) {
        self.live = live;
    }

    /// What it takes as it plays now, samples.
    pub fn latency(&self) -> usize {
        if self.live { 0 } else { latency(self.member.rate.load()) }
    }

    fn silence(&mut self) {
        self.conv.reset();
        self.dry.iter_mut().for_each(|d| d.fill(0.0));
        self.direct.reset(self.member.direct.load(), self.member.rate.load());
    }

    pub fn reset(&mut self) {
        self.silence();
        self.dry_pos = 0;
        self.dip.reset(1.0);
        self.filling = 0;
        // (A cut that has come is the one to begin with, not one to fade to.)
        self.gains();
        self.recut.reset(1.0);
        self.fresh = true;
    }

    /// Gives a kernel back to be freed elsewhere; keeps it while there is no room.
    fn let_go(&mut self, k: Box<KernelSet>) {
        if let Err(k) = self.member.kernel.retire(k) {
            self.spent = Some(k);
        }
    }

    fn kernels(&mut self) {
        if let Some(k) = self.spent.take() {
            self.let_go(k);
        }
        if self.spent.is_none() {
            if let Some(k) = self.conv.retired() {
                self.let_go(k);
            }
        }
        if self.spent.is_none() {
            if let Some(new) = self.member.kernel.take() {
                if let Some(old) = self.waiting.replace(new) {
                    self.let_go(old);
                }
            }
        }
        if let Some(k) = self.waiting.take() {
            self.waiting = self.conv.offer(k).err();
        }
    }

    /// A new cut takes over; the old one goes back to be freed elsewhere.
    fn gains(&mut self) {
        if let Some(g) = self.spent_gain.take() {
            self.spent_gain = self.member.gain.retire(g).err();
        }
        if self.spent_gain.is_none() {
            if let Some(new) = self.member.gain.take() {
                let old = std::mem::replace(&mut self.gain, new);
                self.spent_gain = self.member.gain.retire(old).err();
                self.recut_from = self.last_gain;
                self.recut.reset(0.0);
                self.recut.set_target(1.0);
            }
        }
    }

    /// The gain at song samples `from` on (`None`: the song does not play: nothing is cut).
    fn fill_gain(&mut self, from: Option<i64>, out: &mut [f32]) {
        match (&*self.gain, from) {
            (Some(g), Some(from)) => g.fill(from, out),
            _ => out.fill(1.0),
        }
        for g in out.iter_mut() {
            let t = self.recut.next_value();
            if t < 1.0 {
                *g = self.recut_from + t * (*g - self.recut_from);
            }
        }
        self.last_gain = out.last().copied().unwrap_or(1.0);
    }

    fn record(&mut self, channels: &[&mut [f32]], transport: Transport) {
        if let Some(new) = self.member.recording.take() {
            if let Some(old) = self.recording.replace(new) {
                self.recording_done(old);
            }
        }
        let Some(rec) = &self.recording else { return };
        let (l, r) = (&*channels[0], &*channels[channels.len().min(2) - 1]);
        rec.write(transport.playing, transport.pos, l.len(), |i| 0.5 * (l[i] + r[i]));
        if rec.has_ended() {
            if let Some(rec) = self.recording.take() {
                self.recording_done(rec);
            }
        }
    }

    fn recording_done(&mut self, rec: Box<Arc<Recording>>) {
        if let Err(rec) = self.member.recording.retire(rec) {
            // No room to hand it back: tried again with the next block. (Never freed here.)
            if self.recording.is_none() {
                self.recording = Some(rec);
            } else {
                std::mem::forget(rec);
            }
        }
    }

    /// One block, in place, one or two channels.
    pub fn process(&mut self, channels: &mut [&mut [f32]], transport: Transport, bypass: bool, live: bool) {
        if channels.is_empty() {
            return;
        }
        self.record(channels, transport);
        self.kernels();
        self.gains();
        let song = transport.pos.filter(|_| transport.playing);
        let seconds = song.map_or(f64::NAN, |p| p as f64 / f64::from(self.member.rate.load()));
        self.member.playing_at.store(seconds.to_bits(), Ordering::Relaxed);
        // The kit's compare switch is for listening: a render is always aligned.
        let on = !bypass && (self.offline || !self.member.kit.as_recorded.load(Ordering::Relaxed));
        let target = if on { 1.0 } else { 0.0 };
        if std::mem::take(&mut self.fresh) {
            self.wet.reset(target);
            self.live = live;
        }
        self.wet.set_target(target);
        self.dip.set_target(if live == self.live && self.filling == 0 { 1.0 } else { 0.0 });
        let (word, rate) = (self.member.direct.load(), self.member.rate.load());
        let (first, rest) = channels.split_at_mut(1);
        let left = &mut *first[0];
        let mut right = rest.first_mut();
        for start in (0..left.len()).step_by(CHUNK) {
            let n = CHUNK.min(left.len() - start);
            if live != self.live && self.dip.current() <= 0.0 {
                // (Silent now: the latency changes here.)
                self.live = live;
                self.silence();
                self.filling = if live { self.direct.line[0].len() } else { block_len(rate) + kernel_len(rate) };
            } else if self.filling > 0 {
                self.filling = self.filling.saturating_sub(n);
                if self.filling == 0 && live == self.live {
                    self.dip.set_target(1.0);
                }
            }
            let mut wet = [[0.0f32; CHUNK]; 2];
            wet[0][..n].copy_from_slice(&left[start..start + n]);
            if let Some(r) = &right {
                wet[1][..n].copy_from_slice(&r[start..start + n]);
            }
            // (Before the filter: the gain is on the track's own time.)
            let mut gain = [1.0f32; CHUNK];
            self.fill_gain(song.map(|p| p + start as i64), &mut gain[..n]);
            for w in &mut wet {
                w[..n].iter_mut().zip(&gain).for_each(|(w, g)| *w *= g);
            }
            if self.live {
                self.direct.process(&mut wet, n, word, rate);
            } else {
                let (a, b) = wet.split_at_mut(1);
                self.conv.process(&mut a[0][..n], &mut b[0][..n]);
            }
            for i in 0..n {
                let w = self.wet.next_value();
                let dip = self.dip.next_value();
                let mut one = |c: usize, x: &mut f32| {
                    let v = if x.is_finite() { *x } else { 0.0 };
                    let late = std::mem::replace(&mut self.dry[c][self.dry_pos], v);
                    let dry = if self.live { v } else { late };
                    // (Equal power would swell: the two are nearly the same.)
                    *x = if w >= 1.0 { wet[c][i] } else if w <= 0.0 { dry } else { dry + w * (wet[c][i] - dry) };
                    if dip < 1.0 {
                        *x *= dip;
                    }
                };
                one(0, &mut left[start + i]);
                if let Some(r) = &mut right {
                    one(1, &mut r[start + i]);
                }
                self.dry_pos = (self.dry_pos + 1) % self.dry[0].len();
            }
        }
    }
}
