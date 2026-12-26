//! Automatic clip gain for vocals (Mite Leveler): a whole take read at once, one steady gain a
//! phrase, as an engineer sets it by hand before the compressor.
//!
//! - **Analysis** ([`analyse`], no settings in it): 10 ms frames of K-weighted energy and of
//!   periodicity; the take's own noise floor and loud level; what is sung or spoken as *words*
//!   (voiced sound with the consonants that belong to it), the *breaths* between them, and
//!   for each pair of neighbouring words how much of a pause lies between them.
//! - **Plan** ([`Analysis::plan`], cheap): words closer together than [`Settings::min_pause_ms`]
//!   are one phrase; a phrase's loudness is the gated mean of its frames, so its consonants and
//!   tails do not count; its gain takes it toward the target by `amount`. More detail only
//!   ever splits phrases, it never moves a border.
//! - **Gain** ([`Curve`]): steady over a phrase, moving only in the pauses. Pauses and breaths
//!   are never raised (a phrase turned up does not turn its room up after it).
//! - **Edits**: phrases trimmed, split, joined, breaths and voice told apart by hand. An edit
//!   sits at its place in the audio, so it outlives every change of the settings.
//!
//! The same audio, settings and edits always give the same gains.

use std::sync::Arc;

use crate::loudness::KWeighting;

/// The frame, s.
const HOP_S: f64 = 0.01;
/// Automatic gain goes no further than this, dB (a trim by hand comes on top).
pub const MAX_BOOST_DB: f32 = 18.0;
pub const MAX_CUT_DB: f32 = 24.0;
/// A trim by hand, dB either way.
pub const MAX_TRIM_DB: f32 = 24.0;
/// The pause that splits phrases: at Detail 0 and at Detail 1, ms.
const PAUSE_MS: (f32, f32) = (1000.0, 40.0);
/// BS.1770's offset.
const OFFSET: f32 = -0.691;
/// What silence reads, LUFS.
pub const SILENCE: f32 = -120.0;

/// Under this nothing is a voice, LUFS (BS.1770's absolute gate).
const ABSOLUTE_GATE: f32 = -70.0;

/// Periodicity from here up is voice.
const VOICED: f32 = 0.6;
/// Consonants belong to a word up to this far from its voiced sound, s.
const LEAD_S: f64 = 0.25;
const TAIL_S: f64 = 0.35;
/// A pause at least this long comes back to rest in its middle, s, moving over [`RAMP_S`].
const REST_S: f64 = 0.4;
const RAMP_S: f64 = 0.12;
/// A gain never moves faster than over this, s (neighbours without a pause between them).
const MIN_RAMP_S: f64 = 0.03;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Where phrases go, LUFS; `None`: the loudness the track already has.
    pub target_db: Option<f32>,
    /// How much of the way there (0–1; 0 leaves every phrase as it is).
    pub amount: f32,
    /// 0: long phrases, 1: single words.
    pub detail: f32,
    /// The breaths, dB from as recorded.
    pub breaths_db: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { target_db: None, amount: 0.8, detail: 0.5, breaths_db: 0.0 }
    }
}

impl Settings {
    /// Words with at least this much of a pause between them are phrases of their own, ms.
    pub fn min_pause_ms(&self) -> f32 {
        PAUSE_MS.0 * (PAUSE_MS.1 / PAUSE_MS.0).powf(self.detail.clamp(0.0, 1.0))
    }
}

/// What the user changed by hand, in samples of the audio.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Edits {
    /// (from, to, dB): everything in there this much louder than its automatic gain. Its
    /// borders are phrase borders at every Detail.
    pub trims: Vec<(usize, usize, f32)>,
    pub splits: Vec<usize>,
    pub joins: Vec<usize>,
    /// (from, to, is a breath).
    pub kinds: Vec<(usize, usize, bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    /// How much of a pause lies before it, ms (0 for the first).
    pub pause_ms: f32,
}

/// A phrase or a breath with its gain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phrase {
    pub start: usize,
    pub end: usize,
    pub breath: bool,
    /// Its loudness as recorded, LUFS.
    pub level_db: f32,
    /// Its peak as recorded, dBFS.
    pub peak_db: f32,
    /// What it is turned by altogether, dB, and how much of that is by hand.
    pub gain_db: f32,
    pub trim_db: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// In order. Breaths may lie inside a phrase.
    pub phrases: Vec<Phrase>,
    /// (Shared with the audio thread as it is.)
    pub curve: Arc<Curve>,
}

/// A gain for every sample, kept every [`Curve::HOP`] samples.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Curve {
    gain: Vec<f32>,
}

impl Curve {
    pub const HOP: usize = 32;

    /// The gain at sample `pos` (linear; 1 for an empty curve). Never allocates.
    #[inline]
    pub fn at(&self, pos: f64) -> f32 {
        let Some(last) = self.gain.len().checked_sub(1) else { return 1.0 };
        let p = (pos / Self::HOP as f64).clamp(0.0, last as f64);
        let i = p as usize;
        let (a, b) = (self.gain[i], self.gain[(i + 1).min(last)]);
        a + (b - a) * (p - i as f64) as f32
    }

    /// The curve on another time: `len` samples, each at the gain of sample `from(sample)` here.
    pub fn warped(&self, len: usize, from: impl Fn(f64) -> f64) -> Self {
        Self { gain: (0..len / Self::HOP + 2).map(|i| self.at(from((i * Self::HOP) as f64))).collect() }
    }

    /// Through `knots` (sample, dB), easing from each to the next.
    fn new(knots: &[(f64, f32)], len: usize) -> Self {
        let mut k = 0;
        let gain = (0..len / Self::HOP + 2)
            .map(|i| {
                let at = (i * Self::HOP) as f64;
                while k + 1 < knots.len() && knots[k + 1].0 <= at {
                    k += 1;
                }
                let Some(&(t0, a)) = knots.get(k) else { return 1.0 };
                let db = match knots.get(k + 1) {
                    Some(&(t1, b)) if at > t0 && t1 > t0 => {
                        let f = (at - t0) / (t1 - t0);
                        a + (b - a) * (0.5 - 0.5 * (std::f64::consts::PI * f).cos()) as f32
                    }
                    _ => a,
                };
                if db == 0.0 { 1.0 } else { 10f32.powf(db / 20.0) }
            })
            .collect();
        Self { gain }
    }
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub fs: f64,
    pub len: usize,
    /// Samples a frame.
    pub hop: usize,
    /// Each frame's K-weighted mean square, both channels summed.
    pub energy: Vec<f32>,
    /// Each frame's sample peak.
    pub peak: Vec<f32>,
    /// Each frame's periodicity (0–1; 0 where nothing sounds).
    pub voiced: Vec<f32>,
    /// The take's noise floor, its loud level and the level that counts as sound, dB.
    pub floor_db: f32,
    pub loud_db: f32,
    pub gate_db: f32,
    pub words: Vec<Word>,
    pub breaths: Vec<(usize, usize)>,
}

fn db(energy: f32) -> f32 {
    if energy <= 1e-12 { SILENCE } else { OFFSET + 10.0 * energy.log10() }
}

/// The gated mean of frame energies: those within 10 dB of the mean (BS.1770's relative gate).
fn gated(frames: impl Iterator<Item = f32> + Clone) -> f32 {
    let mean = |g: f32| {
        let (s, n) = frames.clone().filter(|e| *e > g).fold((0.0f64, 0usize), |(s, n), e| (s + f64::from(e), n + 1));
        if n == 0 { 0.0 } else { (s / n as f64) as f32 }
    };
    let all = mean(1e-12);
    db(mean(all * 0.1))
}

/// The loudness of the voice in parts of several takes together, LUFS: each `(take, from, to)`.
/// `None` where nobody sings.
pub fn loudness_of(parts: &[(&Analysis, usize, usize)]) -> Option<f32> {
    let mut frames: Vec<f32> = Vec::new();
    for (a, from, to) in parts {
        for w in a.words.iter().filter(|w| w.end > *from && w.start < *to) {
            frames.extend_from_slice(a.frames(w.start.max(*from), w.end.min(*to)));
        }
    }
    let l = gated(frames.iter().copied());
    (l > SILENCE).then_some(l)
}

/// Periodicity of `x` (at about 8 kHz) from `at`: the highest normalised autocorrelation over
/// the voice's periods.
fn periodicity(x: &[f32], at: usize, lags: std::ops::Range<usize>, window: usize) -> f32 {
    let Some(a) = x.get(at..at + window) else { return 0.0 };
    let ea: f32 = a.iter().map(|v| v * v).sum();
    if ea <= 1e-12 {
        return 0.0;
    }
    let mut best = 0.0f32;
    for lag in lags {
        let Some(b) = x.get(at + lag..at + lag + window) else { break };
        let (mut c, mut eb) = (0.0f32, 0.0f32);
        for (p, q) in a.iter().zip(b) {
            c += p * q;
            eb += q * q;
        }
        if c > 0.0 {
            best = best.max(c / (ea * eb).sqrt().max(1e-12));
        }
    }
    best.min(1.0)
}

/// Runs of `true`, as (from, to).
fn runs(v: impl Iterator<Item = bool>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut open = false;
    for (i, on) in v.enumerate() {
        match (on, open) {
            (true, true) => out.last_mut().expect("open").1 = i + 1,
            (true, false) => out.push((i, i + 1)),
            _ => {}
        }
        open = on;
    }
    out
}

/// Reads a take: `mid` its channels' mean, `side` half their difference (`None`: mono).
pub fn analyse(mid: &[f32], side: Option<&[f32]>, fs: f64) -> Analysis {
    let len = mid.len();
    let hop = ((fs * HOP_S).round() as usize).max(1);
    let n = len.div_ceil(hop);
    let side = side.filter(|s| s.len() == len);
    let mut energy = vec![0.0f32; n];
    let mut peak = vec![0.0f32; n];
    for x in std::iter::once(mid).chain(side) {
        let mut k = KWeighting::new(fs);
        for (e, c) in energy.iter_mut().zip(x.chunks(hop)) {
            // (Mid and side, squared and doubled, are left and right squared.)
            *e += (c.iter().map(|v| k.run(*v).powi(2)).sum::<f64>() * 2.0 / c.len() as f64) as f32;
        }
    }
    for (i, p) in peak.iter_mut().enumerate() {
        let r = i * hop..((i + 1) * hop).min(len);
        *p = match side {
            Some(s) => mid[r.clone()].iter().zip(&s[r]).fold(0.0, |m, (a, b)| f32::max(m, a.abs() + b.abs())),
            None => mid[r].iter().fold(0.0, |m, a| f32::max(m, a.abs())),
        };
    }
    // The level over 30 ms.
    let level: Vec<f32> = (0..n).map(|i| {
        let w = &energy[i.saturating_sub(1)..(i + 2).min(n)];
        db(w.iter().sum::<f32>() / w.len() as f32)
    }).collect();
    // The take's loud level and its floor (digital silence says nothing about it).
    let mut sorted: Vec<f32> = level.iter().copied().filter(|l| *l > -90.0).collect();
    sorted.sort_unstable_by(f32::total_cmp);
    let pct = |v: &[f32], p: f64| v.get(((v.len().max(1) - 1) as f64 * p) as usize).copied().unwrap_or(SILENCE);
    // Of what sounds at all: a take that is mostly pauses is as loud as its voice.
    let top = pct(&sorted, 1.0);
    let loud: Vec<f32> = sorted.iter().copied().filter(|l| *l > top - 30.0).collect();
    let loud_db = pct(&loud, 0.8);
    let floor_db = pct(&sorted, 0.1).min(loud_db - 40.0);
    let gate_db = (floor_db + 8.0).max(loud_db - 36.0).max(ABSOLUTE_GATE);
    // Periodicity, at about 8 kHz.
    let d = ((fs / 8000.0).round() as usize).max(1);
    let low: Vec<f32> = mid.chunks(d).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    // (Rumble is periodic at every lag: a high pass at 80 Hz.)
    let r = (-std::f64::consts::TAU * 80.0 / (fs / d as f64)).exp() as f32;
    let (mut px, mut py) = (0.0f32, 0.0f32);
    let low: Vec<f32> = low.iter().map(|&x| {
        py = r * (py + x - px);
        px = x;
        py
    }).collect();
    let fd = fs / d as f64;
    let lags = (fd / 600.0) as usize..(fd / 70.0) as usize + 1;
    let window = (0.03 * fd) as usize;
    let voiced: Vec<f32> = (0..n)
        .map(|i| {
            if level[i] < gate_db {
                return 0.0;
            }
            let centre = (i * hop + hop / 2) / d;
            periodicity(&low, centre.saturating_sub((window + lags.end) / 2), lags.clone(), window)
        })
        .collect();
    let mut a = Analysis { fs, len, hop, energy, peak, voiced, floor_db, loud_db, gate_db, words: Vec::new(), breaths: Vec::new() };
    a.find_words(&level);
    a
}

impl Analysis {
    fn frames(&self, from: usize, to: usize) -> &[f32] {
        let n = self.energy.len();
        let a = (from / self.hop).min(n);
        &self.energy[a..to.div_ceil(self.hop).clamp(a, n)]
    }

    /// The loudness of samples `from`..`to`, LUFS, gated.
    pub fn level(&self, from: usize, to: usize) -> f32 {
        gated(self.frames(from, to).iter().copied())
    }

    fn peak_db(&self, from: usize, to: usize) -> f32 {
        let n = self.peak.len();
        let a = (from / self.hop).min(n);
        let p = self.peak[a..to.div_ceil(self.hop).clamp(a, n)].iter().fold(0.0f32, |m, v| m.max(*v));
        if p <= 1e-6 { SILENCE } else { 20.0 * p.log10() }
    }

    fn find_words(&mut self, level: &[f32]) {
        let per_s = self.fs / self.hop as f64;
        let f = |s: f64| (s * per_s).round() as usize;
        let n = level.len();
        let sounds = |i: usize| level[i] >= self.gate_db;
        // Voiced runs, holes of one or two frames closed; shorter than 40 ms they are clicks.
        let mut v = runs((0..n).map(|i| sounds(i) && self.voiced[i] >= VOICED));
        v.dedup_by(|b, a| {
            let close = b.0 - a.1 <= 2 && (a.1..b.0).all(sounds);
            if close {
                a.1 = b.1;
            }
            close
        });
        v.retain(|r| r.1 - r.0 >= f(0.04));
        // The voiced sound's own level: what is far under its surroundings is the headphones'
        // spill or a creak in a breath, not a word.
        let mean = |a: usize, b: usize| db(self.energy[a..b].iter().sum::<f32>() / (b - a).max(1) as f32);
        // What lies between voiced runs: the consonants of the one before, a breath, a pause,
        // the consonants of the one after.
        let mut words: Vec<(usize, usize)> = v.clone();
        let mut breaths: Vec<(usize, usize)> = Vec::new();
        // Loud sound without a pitch that no voiced sound owns: screams, whispers.
        let mut hoarse: Vec<(usize, usize)> = Vec::new();
        for i in 0..=v.len() {
            let from = if i == 0 { 0 } else { v[i - 1].1 };
            let to = v.get(i).map_or(n, |r| r.0);
            // The voice on either side.
            let near = [i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|k| v.get(k)).map(|r| mean(r.0, r.1)).fold(SILENCE, f32::max);
            for (a, b) in runs((from..to).map(sounds)).into_iter().map(|(a, b)| (a + from, b + from)) {
                let (mut a, mut b) = (a, b);
                // Consonants run right up to the voice; loud unvoiced sound near it is one too
                // (an "s" on its own before a closure).
                let touches_before = i > 0 && a <= from + 1;
                let touches_after = i < v.len() && b + 1 >= to;
                let quiet = mean(a, b) < near - 9.0;
                // A breath: long, quiet, no pitch. Held against the word that follows it runs
                // into its first consonant, so its end is where the level turns up.
                if b - a >= f(0.12) && quiet {
                    if touches_before {
                        // The word's tail ends where the level first bottoms out.
                        let k = a + (level[a..b.min(a + f(TAIL_S))].iter().enumerate().min_by(|x, y| x.1.total_cmp(y.1)).map_or(0, |m| m.0));
                        words[i - 1].1 = words[i - 1].1.max(k);
                        a = k;
                    }
                    if touches_after {
                        let s = b.saturating_sub(f(LEAD_S)).max(a);
                        let k = s + level[s..b].iter().enumerate().min_by(|x, y| x.1.total_cmp(y.1)).map_or(0, |m| m.0);
                        if words[i].0 > k {
                            words[i].0 = k;
                        }
                        b = k;
                    }
                    if b.saturating_sub(a) >= f(0.1) {
                        breaths.push((a, b));
                    }
                    continue;
                }
                if !quiet && b - a >= f(TAIL_S) && !touches_before && !touches_after {
                    hoarse.push((a, b));
                } else if i > 0 && a < from + f(TAIL_S) && (touches_before || !quiet) {
                    if touches_after {
                        // Consonants between two words: they part where it is quietest.
                        let k = a + level[a..b].iter().enumerate().min_by(|x, y| x.1.total_cmp(y.1)).map_or(0, |m| m.0);
                        words[i - 1].1 = words[i - 1].1.max(k);
                        words[i].0 = words[i].0.min(k);
                    } else {
                        words[i - 1].1 = words[i - 1].1.max(if quiet { b.min(from + f(TAIL_S)) } else { b });
                    }
                } else if i < v.len() && b + f(LEAD_S) > to && (touches_after || !quiet) {
                    words[i].0 = words[i].0.min(if quiet { a.max(to.saturating_sub(f(LEAD_S))) } else { a });
                }
            }
        }
        words.extend(hoarse);
        words.sort_unstable();
        // Scraps: a short island far under the voice is a creak, a click or the headphones'
        // spill. Turned up as a phrase of its own it would only be louder dirt.
        let mut kept: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let mut j = i + 1;
            while j < words.len() && words[j].0.saturating_sub(words[j - 1].1) < f(0.3) {
                j += 1;
            }
            let own: Vec<f32> = words[i..j].iter().flat_map(|w| self.energy[w.0..w.1].iter().copied()).collect();
            let under = if own.len() < f(0.3) { 16.0 } else { 22.0 };
            if own.len() >= f(0.6) || gated(own.iter().copied()) > self.loud_db - under {
                kept.extend_from_slice(&words[i..j]);
            }
            i = j;
        }
        let mut words = kept;
        // Tails ring on under the gate: a word reaches on while it only gets quieter, down to
        // the floor (and starts as early as it rises).
        let low = self.floor_db + 6.0;
        for i in 0..words.len() {
            let next = words.get(i + 1).map_or(n, |w| w.0);
            let next = breaths.iter().map(|b| b.0).filter(|b| *b >= words[i].1).min().map_or(next, |b| b.min(next));
            let (mut k, mut least) = (words[i].1, 0.0f32);
            while k + 1 < next && k < words[i].1 + f(TAIL_S) && level[k] > low && level[k] < least + 2.0 {
                least = least.min(level[k]);
                k += 1;
            }
            words[i].1 = k;
            let before = if i == 0 { 0 } else { words[i - 1].1 };
            let before = breaths.iter().map(|b| b.1).filter(|b| *b <= words[i].0).max().map_or(before, |b| b.max(before));
            let (mut k, mut least) = (words[i].0, 0.0f32);
            while k > before + 1 && k + f(0.1) > words[i].0 && level[k - 1] > low && level[k - 1] < least + 2.0 {
                least = least.min(level[k - 1]);
                k -= 1;
            }
            words[i].0 = k;
        }
        // Long unbroken singing still has its syllables: a word is split where the level dips
        // and comes back, scored by the dip, always under a real pause's.
        let smooth: Vec<f32> = (0..n).map(|i| {
            let w = &self.energy[i.saturating_sub(2)..(i + 3).min(n)];
            db(w.iter().sum::<f32>() / w.len() as f32)
        }).collect();
        let mut out: Vec<Word> = Vec::new();
        for (i, &(a, b)) in words.iter().enumerate() {
            let pause = if i == 0 { 0.0 } else { (a.saturating_sub(words[i - 1].1)) as f32 / per_s as f32 * 1000.0 };
            let mut pieces = vec![(a, pause)];
            let mut k = a + f(0.1);
            while k + f(0.1) < b {
                let around = &smooth[k - f(0.06)..k + f(0.06)];
                if around.iter().all(|l| *l >= smooth[k]) {
                    let side = |s: &[f32]| s.iter().copied().fold(SILENCE, f32::max);
                    let since = pieces.last().map_or(a, |p| p.0);
                    let dip = side(&smooth[since.max(k.saturating_sub(f(0.4)))..k]).min(side(&smooth[k..b.min(k + f(0.4))])) - smooth[k];
                    if dip >= 8.0 {
                        pieces.push((k, (30.0 + 4.0 * (dip - 8.0)).min(120.0)));
                        k += f(0.1);
                        continue;
                    }
                }
                k += 1;
            }
            for (j, &(s, p)) in pieces.iter().enumerate() {
                let e = pieces.get(j + 1).map_or(b, |x| x.0);
                out.push(Word { start: s * self.hop, end: (e * self.hop).min(self.len), pause_ms: if j == 0 { p.max(30.0) } else { p } });
            }
        }
        if let Some(w) = out.first_mut() {
            w.pause_ms = 0.0;
        }
        self.words = out;
        self.breaths = breaths.into_iter().map(|(a, b)| (a * self.hop, (b * self.hop).min(self.len))).collect();
    }

    /// The gains for `settings` and `edits`, phrases going toward `target_db` LUFS.
    pub fn plan(&self, settings: &Settings, edits: &Edits, target_db: f32) -> Plan {
        let s = |t: f64| (t * self.fs) as usize;
        // The pieces: words (cut where split by hand) and breaths, told apart by hand first.
        #[derive(Clone, Copy)]
        struct Piece {
            start: usize,
            end: usize,
            breath: bool,
            /// Starts a phrase of its own.
            starts: bool,
        }
        let mut pieces: Vec<Piece> = Vec::new();
        let min_pause = settings.min_pause_ms();
        for w in &self.words {
            let mut at = w.start;
            let mut starts = w.pause_ms >= min_pause;
            let mut cuts: Vec<usize> = edits.splits.iter().copied().filter(|c| *c > w.start && *c < w.end).collect();
            cuts.sort_unstable();
            for c in cuts {
                pieces.push(Piece { start: at, end: c, breath: false, starts });
                at = c;
                starts = true;
            }
            pieces.push(Piece { start: at, end: w.end, breath: false, starts });
        }
        pieces.extend(self.breaths.iter().map(|b| Piece { start: b.0, end: b.1, breath: true, starts: false }));
        pieces.sort_by_key(|p| p.start);
        for p in &mut pieces {
            let mid = (p.start + p.end) / 2;
            if let Some(k) = edits.kinds.iter().rev().find(|k| mid >= k.0 && mid < k.1) {
                if p.breath != k.2 {
                    p.breath = k.2;
                    p.starts = true;
                }
            }
        }
        let trim_at = |p: &Piece| {
            let mid = (p.start + p.end) / 2;
            edits.trims.iter().position(|t| mid >= t.0 && mid < t.1)
        };
        // A split in a pause, a join, a trim's borders.
        let mut before: Option<Piece> = None;
        for p in pieces.iter_mut().filter(|p| !p.breath) {
            if let Some(b) = before {
                let within = |at: usize| at + s(0.03) >= b.end && at <= p.start + s(0.03);
                if edits.splits.iter().any(|a| within(*a)) {
                    p.starts = true;
                } else if edits.joins.iter().any(|a| within(*a)) {
                    p.starts = false;
                }
                if trim_at(p) != trim_at(&b) {
                    p.starts = true;
                }
            }
            before = Some(*p);
        }
        // The phrases, and which one each piece is in.
        let mut phrases: Vec<Phrase> = Vec::new();
        let mut of: Vec<usize> = Vec::with_capacity(pieces.len());
        let mut open: Option<usize> = None;
        for p in &pieces {
            let trim_db = trim_at(p).map_or(0.0, |t| edits.trims[t].2);
            match open {
                Some(k) if !p.breath && !p.starts => {
                    phrases[k].end = p.end;
                    of.push(k);
                }
                _ => {
                    phrases.push(Phrase { start: p.start, end: p.end, breath: p.breath, level_db: SILENCE, peak_db: SILENCE, gain_db: 0.0, trim_db });
                    of.push(phrases.len() - 1);
                    if !p.breath {
                        open = Some(phrases.len() - 1);
                    }
                }
            }
        }
        for (k, ph) in phrases.iter_mut().enumerate() {
            let own = || pieces.iter().zip(&of).filter(move |(_, o)| **o == k).map(|(p, _)| *p);
            let frames: Vec<f32> = own().flat_map(|p| self.frames(p.start, p.end).iter().copied()).collect();
            ph.level_db = gated(frames.iter().copied());
            ph.peak_db = own().map(|p| self.peak_db(p.start, p.end)).fold(SILENCE, f32::max);
            if !ph.breath {
                ph.gain_db = (settings.amount.clamp(0.0, 1.0) * (target_db - ph.level_db)).clamp(-MAX_CUT_DB, MAX_BOOST_DB) + ph.trim_db;
            }
        }
        // Where nobody sings the gain rests: never up, and down only between phrases that both
        // are (the same recording, as loud as its surroundings were made).
        let voice = |mut it: Box<dyn Iterator<Item = usize> + '_>| it.find(|&i| !pieces[i].breath).map(|i| phrases[of[i]].gain_db);
        let rests: Vec<f32> = (0..=pieces.len())
            .map(|i| {
                let (a, b) = (voice(Box::new((0..i).rev())), voice(Box::new(i..pieces.len())));
                a.into_iter().chain(b).fold(None, |m: Option<f32>, g| Some(m.map_or(g, |m| m.max(g)))).unwrap_or(0.0).min(0.0)
            })
            .collect();
        for (i, p) in pieces.iter().enumerate().filter(|(_, p)| p.breath) {
            let ph = &mut phrases[of[i]];
            debug_assert_eq!(ph.start, p.start);
            ph.gain_db = rests[i] + settings.breaths_db + ph.trim_db;
        }
        // The gain: each piece's over it, moving in between.
        let (ramp, min_ramp) = (RAMP_S * self.fs, MIN_RAMP_S * self.fs);
        let mut knots: Vec<(f64, f32)> = Vec::with_capacity(4 * pieces.len() + 2);
        for (i, p) in pieces.iter().enumerate() {
            let g = phrases[of[i]].gain_db;
            let (start, end) = (p.start as f64, p.end as f64);
            match i.checked_sub(1).map(|j| (pieces[j].end as f64, phrases[of[j]].gain_db, of[j])) {
                None => {
                    knots.push(((start - ramp).max(0.0), if start > ramp { rests[0] } else { g }));
                    knots.push((start, g));
                }
                Some((e, before, _)) if start - e >= REST_S * self.fs => {
                    knots.extend([(e, before), (e + ramp, rests[i]), (start - ramp, rests[i]), (start, g)]);
                }
                // The same phrase goes on.
                Some((_, _, o)) if o == of[i] => {}
                Some((e, before, _)) => {
                    // At least the shortest ramp, around the middle of what pause there is.
                    let mid = 0.5 * (e + start);
                    let half = (0.5 * (start - e)).max(0.5 * min_ramp).min(0.5 * ramp);
                    knots.extend([(mid - half, before), (mid + half, g)]);
                }
            }
            if i + 1 == pieces.len() {
                knots.extend([(end, g), (end + ramp, rests[i + 1])]);
            }
        }
        // (Ramps of very short neighbours can cross: they follow one another.)
        for k in 1..knots.len() {
            knots[k].0 = knots[k].0.max(knots[k - 1].0);
        }
        Plan { phrases, curve: Arc::new(Curve::new(&knots, self.len)) }
    }

    /// The quietest place within 80 ms of `at` (where a split by hand goes).
    pub fn quietest_near(&self, at: usize) -> usize {
        let n = self.energy.len();
        let (c, r) = (at / self.hop, (0.08 * self.fs / self.hop as f64) as usize);
        (c.saturating_sub(r)..(c + r + 1).min(n)).min_by(|a, b| self.energy[*a].total_cmp(&self.energy[*b])).map_or(at, |k| k * self.hop)
    }
}
