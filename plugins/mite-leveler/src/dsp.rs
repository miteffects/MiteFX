//! Mite Leveler's audio thread: bound to ARA as a playback renderer, its regions play their
//! clips, each sample at its clip's gain ([`mite_dsp::leveler::Curve`]), where they sit on the
//! song (overlapping regions add up, as crossfaded items do) and silence elsewhere; an
//! editor-only instance passes its input. New gains (other settings, an edit) crossfade in over
//! [`XFADE_MS`]; Bypass glides over the same. Never allocates, never locks: renders come and go
//! through a `Handover`.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use mite_dsp::leveler::Curve;
use mite_dsp::resample::SincTable;

use crate::session::Session;

/// New gains and Bypass glide in over this, ms.
pub const XFADE_MS: f32 = 10.0;

const STALE: usize = 4;
/// Samples worked on at once.
const CHUNK: usize = 64;
/// An offline render waits this long for its first gains (a live one never waits).
const OFFLINE_WAIT_S: u64 = 5;

/// The transport as the plugin needs it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Transport {
    pub playing: bool,
    /// The timeline sample at the block's start.
    pub pos: Option<i64>,
}

/// What the audio thread plays.
#[derive(Default)]
pub struct Rendered {
    pub segments: Vec<Segment>,
    /// A playback renderer: the regions replace the input (silence elsewhere).
    pub ara: bool,
}

/// A region on the host's timeline: from timeline sample `start`, `len` timeline samples,
/// reading its clip from sample `offset`, `rate` of its samples per timeline sample (through
/// `sinc` when that is not 1).
pub struct Segment {
    pub start: i64,
    pub offset: usize,
    pub len: usize,
    /// The channels' mean, and half their difference (`None`: mono).
    pub mid: Arc<Vec<f32>>,
    pub side: Option<Arc<Vec<f32>>>,
    pub rate: f64,
    pub sinc: Option<Arc<SincTable>>,
    pub curve: Arc<Curve>,
}

impl Segment {
    fn read(&self, x: &[f32], pos: f64) -> f32 {
        match &self.sinc {
            Some(t) => t.read(x, pos),
            None => x.get(pos as usize).copied().unwrap_or(0.0),
        }
    }
}

impl Rendered {
    /// Adds what plays at timeline samples `at`.. to `l` and `r`, each sample weighted by `w`,
    /// its gain taken toward 1 by `bypass`.
    fn add(&self, at: i64, l: &mut [f32], r: &mut [f32], w: impl Fn(usize) -> f32, bypass: &[f32]) {
        let end = at + l.len() as i64;
        for g in self.segments.iter().filter(|g| g.start < end && g.start + g.len as i64 > at) {
            let from = (g.start - at).max(0) as usize;
            let to = (g.start + g.len as i64 - at).min(l.len() as i64) as usize;
            for i in from..to {
                let pos = g.offset as f64 + (at + i as i64 - g.start) as f64 * g.rate;
                let gain = g.curve.at(pos);
                let k = w(i) * (gain + (1.0 - gain) * bypass[i]);
                let m = g.read(&g.mid, pos);
                let s = g.side.as_ref().map_or(0.0, |s| g.read(s, pos));
                l[i] += k * (m + s);
                r[i] += k * (m - s);
            }
        }
    }
}

pub struct LevelerEngine {
    current: Option<Box<Rendered>>,
    /// The render fading out, and how far the new one has come in (0–1).
    old: Option<Box<Rendered>>,
    xfade: f32,
    /// Retired renders the handover was too full to take (given back next block).
    stale: [Option<Box<Rendered>>; STALE],
    /// Bypass as it glides (0–1).
    bypass: f32,
    step: f32,
    offline: bool,
}

impl LevelerEngine {
    pub fn new(sample_rate: f32) -> Self {
        let mut e = Self { current: None, old: None, xfade: 1.0, stale: Default::default(), bypass: 0.0, step: 1.0, offline: false };
        e.prepare(sample_rate);
        e
    }

    pub fn prepare(&mut self, sample_rate: f32) {
        self.step = 1.0 / (XFADE_MS * 0.001 * sample_rate).max(1.0);
    }

    /// Whether the host renders offline: then the first block waits until the gains are there
    /// (else a render would start silent while the take is still being read).
    pub fn set_offline(&mut self, on: bool) {
        self.offline = on;
    }

    pub fn reset(&mut self) {
        self.xfade = 1.0;
        if let Some(o) = self.old.take() {
            self.keep(o);
        }
    }

    /// Holds a retired render until the handover takes it (never freed here).
    fn keep(&mut self, r: Box<Rendered>) {
        match self.stale.iter_mut().find(|s| s.is_none()) {
            Some(slot) => *slot = Some(r),
            // (A worker sends a render per change, not per block: four waiting does not happen.
            // Were it to, leaking one beats freeing on the audio thread.)
            None => std::mem::forget(r),
        }
    }

    fn retire(&mut self, s: &Session, r: Box<Rendered>) {
        if let Err(back) = s.renders.retire(r) {
            self.keep(back);
        }
    }

    /// `channels`: one or two, processed in place.
    pub fn process(&mut self, channels: &mut [&mut [f32]], t: Transport, bypass: bool, s: &Session) {
        let n_ch = channels.len().min(2);
        let len = channels.iter().take(n_ch).map(|c| c.len()).min().unwrap_or(0);
        if n_ch == 0 {
            return;
        }
        if self.offline && t.playing && s.pending.load(Ordering::Acquire) {
            let t0 = std::time::Instant::now();
            while s.pending.load(Ordering::Acquire) && t0.elapsed().as_secs() < OFFLINE_WAIT_S {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            self.offline = false; // (once: a host that never delivers must not stall each block)
        }
        for i in 0..STALE {
            if let Some(r) = self.stale[i].take() {
                self.retire(s, r);
            }
        }
        if let Some(r) = s.renders.take() {
            // The one fading out is replaced at once (a render faster than the fade).
            if let Some(o) = self.old.take() {
                self.retire(s, o);
            }
            self.old = self.current.replace(r);
            self.xfade = if self.old.is_some() { 0.0 } else { 1.0 };
        }
        s.playing.store(t.playing, Ordering::Relaxed);
        if let Some(p) = t.pos {
            s.playhead.store(p, Ordering::Relaxed);
        }
        let Some(cur) = &self.current else { return };
        if !cur.ara {
            return; // an editor-only instance: the input passes
        }
        let Some(pos) = t.pos.filter(|_| t.playing) else {
            for ch in channels.iter_mut().take(n_ch) {
                ch[..len].fill(0.0);
            }
            return;
        };
        let want = if bypass { 1.0 } else { 0.0 };
        let mut done = 0;
        while done < len {
            let n = CHUNK.min(len - done);
            let (mut l, mut r) = ([0.0f32; CHUNK], [0.0f32; CHUNK]);
            let (mut by, mut xf) = ([0.0f32; CHUNK], [1.0f32; CHUNK]);
            for i in 0..n {
                self.xfade = (self.xfade + self.step).min(1.0);
                self.bypass += (want - self.bypass).clamp(-self.step, self.step);
                (by[i], xf[i]) = (self.bypass, self.xfade);
            }
            let at = pos + done as i64;
            cur.add(at, &mut l[..n], &mut r[..n], |i| xf[i], &by);
            if xf[0] < 1.0 {
                if let Some(o) = &self.old {
                    o.add(at, &mut l[..n], &mut r[..n], |i| 1.0 - xf[i], &by);
                }
            }
            if n_ch == 1 {
                for i in 0..n {
                    channels[0][done + i] = 0.5 * (l[i] + r[i]);
                }
            } else {
                channels[0][done..done + n].copy_from_slice(&l[..n]);
                channels[1][done..done + n].copy_from_slice(&r[..n]);
            }
            done += n;
        }
        if self.xfade >= 1.0 {
            if let Some(o) = self.old.take() {
                self.retire(s, o);
            }
        }
    }
}
