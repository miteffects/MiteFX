//! Mite Kit's engine: how far each microphone of a kit (or of anything recorded with several)
//! must move, and whether it must be flipped, to add up with the reference (docs/design/kit-brief.md).
//! Offline: allocates freely, never on the audio thread.
//!
//! - **Its own hits:** a drum is judged only where its own mic is louder, against its usual level,
//!   than every other drum's; bleed would answer for another drum's distance.
//! - **The shift:** over those hits, per half octave from 50 Hz to 6.4 kHz, the normalised cross
//!   spectrum with the reference; the shift and polarity whose mean over the bands is largest. A
//!   plain correlation peak is not enough: in the lows its neighbours are as high.
//! - **Several mics on one drum** are placed together: each against the reference and each other.
//! - **What a shift leaves** ([`Placement::rotation`]): the phase between a mic and what it is to
//!   add up with, a third of an octave wide, corrected where the two are coherent, to 1.5 kHz.
//! - **Sure or not:** the odd and the even hits are asked separately and must agree.

use crate::strikes::in_parallel;
use std::f64::consts::{PI, TAU};

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

type C = Complex<f64>;

/// The furthest a mic is taken to be from the reference, s (2 m of air).
pub const MAX_SHIFT: f64 = 6.0e-3;
/// Half the rotation's length, s.
pub const ROTATION_HALF: f64 = 0.025;
/// The two halves of the hits agree within this, s.
const AGREE: f64 = 0.3e-3;
const MIN_HITS: usize = 6;
const MAX_HITS: usize = 160;
const BANDS: usize = 14;
const LOWEST: f64 = 50.0;
/// The window on a hit, s: before it, after it, and its two fades.
const PRE: f64 = 0.016;
const POST: f64 = 0.059;
const FADE_IN: f64 = 0.007;
const FADE_OUT: f64 = 0.022;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// What the others line up with; it stays.
    Reference,
    /// A close mic of drum `.0`: mics with one number are on one drum.
    Close(usize),
    /// Left alone and not asked: a room, a side (figure-8) mic.
    Stay,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    /// How much later the mic must play, s.
    pub shift: f64,
    pub inverted: bool,
    /// How well it adds up with the reference there, 0…1.
    pub match_: f64,
    pub hits: usize,
    /// Both halves of the hits say so.
    pub sure: bool,
    /// The phase left after the shift: radians at [`point_hz`], [`POINTS`] of them.
    pub phase: Vec<f32>,
    /// Where its drum is struck hardest, in samples.
    pub strongest: Option<usize>,
}

/// The rotation's phase is kept at this many points, a twelfth of an octave apart and closer.
pub const POINTS: usize = 97;
const LOW_HZ: f64 = 30.0;
const HIGH_HZ: f64 = 3000.0;

/// Point `i`'s frequency.
pub fn point_hz(i: usize) -> f64 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f64 / (POINTS - 1) as f64)
}

/// The turn at `hz` of a phase kept at the points; none outside them.
fn turn_at(phase: &[f32], hz: f64) -> C {
    let one = C::new(1.0, 0.0);
    if phase.len() != POINTS || !(LOW_HZ..HIGH_HZ).contains(&hz) {
        return one;
    }
    let at = (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln() * (POINTS - 1) as f64;
    let i = (at as usize).min(POINTS - 2);
    let (a, b) = (C::from_polar(1.0, f64::from(phase[i])), C::from_polar(1.0, f64::from(phase[i + 1])));
    let v = a + (b - a) * (at - i as f64);
    if v.norm() < 1e-6 { one } else { v / v.norm() }
}

/// What a mic goes through, as one FIR of `len` samples: `shift` s later than `centre` samples
/// (earlier when negative), flipped if `inverted`, its phase turned by `phase` (empty: not at
/// all). Allocates.
pub fn kernel(phase: &[f32], shift: f64, inverted: bool, fs: f64, centre: usize, len: usize) -> Vec<f64> {
    let half = (ROTATION_HALF * fs) as usize;
    let n = (4 * half).next_power_of_two();
    let late = shift * fs;
    // (A whole number of samples stays one: the rest is dust.)
    let whole = if (late - late.round()).abs() < 1e-6 { late.round() } else { late.floor() };
    let part = if late == whole || (late - late.round()).abs() < 1e-6 { 0.0 } else { late - whole };
    let sign = if inverted { -1.0 } else { 1.0 };
    let at = centre as i64 + whole as i64;
    let mut out = vec![0.0; len];
    if phase.is_empty() && part == 0.0 {
        if let Some(o) = usize::try_from(at).ok().and_then(|i| out.get_mut(i)) {
            *o = sign;
        }
        return out;
    }
    let inverse = RealFftPlanner::<f64>::new().plan_fft_inverse(n);
    let mut spec: Vec<C> = (0..=n / 2).map(|k| turn_at(phase, k as f64 * fs / n as f64) * C::from_polar(sign / n as f64, -TAU * k as f64 * part / n as f64)).collect();
    spec[0].im = 0.0;
    spec[n / 2].im = 0.0;
    let mut h = inverse.make_output_vec();
    inverse.process(&mut spec, &mut h).expect("sizes from the plan");
    let half = half as i64;
    for i in -half..=half {
        let w = 0.5 + 0.5 * (PI * ((i as f64 - part) / (half + 1) as f64).clamp(-1.0, 1.0)).cos();
        if let Some(o) = usize::try_from(at + i).ok().and_then(|k| out.get_mut(k)) {
            *o = h[i.rem_euclid(n as i64) as usize] * w;
        }
    }
    out
}

impl Placement {
    fn stay() -> Self {
        Self { shift: 0.0, inverted: false, match_: 1.0, hits: 0, sure: true, phase: vec![0.0; POINTS], strongest: None }
    }
}

/// `x`'s power, a 1 ms mean, its largest in each 10 ms.
struct Power {
    fine: Vec<f64>,
    blocks: Vec<f64>,
    usual: f64,
}

fn power(x: &[f32], fs: f64) -> Power {
    let (w, hop) = (((0.001 * fs) as usize).max(1), ((0.01 * fs) as usize).max(1));
    let mut sum = 0.0;
    let mut fine = vec![0.0; x.len()];
    for i in 0..x.len() + w / 2 {
        sum += x.get(i).map_or(0.0, |v| f64::from(*v).powi(2));
        if i >= w {
            sum -= f64::from(x[i - w]).powi(2);
        }
        if i >= w / 2 {
            fine[i - w / 2] = sum.max(0.0) / w as f64;
        }
    }
    let blocks: Vec<f64> = fine.chunks_exact(hop).map(|c| c.iter().copied().fold(0.0, f64::max)).collect();
    // The level only its loudest thousandth passes.
    let mut sorted: Vec<f64> = fine.iter().step_by(97).copied().collect();
    sorted.sort_by(f64::total_cmp);
    let usual = sorted.get((sorted.len().saturating_sub(1)) * 999 / 1000).copied().unwrap_or(0.0).max(1e-20);
    Power { fine, blocks, usual }
}

/// Where drum `own` was struck, loudest first in the choosing, returned in time order.
fn hits(own: &Power, others: &[&Power], fs: f64) -> Vec<usize> {
    let hop = ((0.01 * fs) as usize).max(1);
    let top = own.blocks.iter().copied().fold(0.0, f64::max);
    let mut score: Vec<f64> = own.blocks.iter().enumerate().map(|(i, &p)| {
        let rest = others.iter().map(|o| o.blocks.get(i).copied().unwrap_or(0.0) / o.usual).fold(0.0, f64::max);
        if p / own.usual > 1.5 * rest && p > 0.1 * top { p } else { 0.0 }
    }).collect();
    let mut out = Vec::new();
    while out.len() < MAX_HITS {
        let Some((i, _)) = score.iter().enumerate().filter(|(_, v)| **v > 0.0).max_by(|a, b| a.1.total_cmp(b.1)) else { break };
        let from = (i * hop).saturating_sub(hop);
        let seg = &own.fine[from..(from + 3 * hop).min(own.fine.len())];
        let peak = seg.iter().copied().fold(0.0, f64::max);
        out.push(from + seg.iter().position(|v| *v > 0.1 * peak).unwrap_or(0));
        let last = (i + 25).min(score.len());
        score[i.saturating_sub(25)..last].fill(0.0);
    }
    out.sort_unstable();
    out
}

/// Spectra of windows on hits.
struct Look {
    fs: f64,
    n: usize,
    fft: Arc<dyn RealToComplex<f64>>,
    window: Vec<f64>,
    pre: usize,
}

impl Look {
    fn new(fs: f64) -> Self {
        let (pre, post) = ((PRE * fs) as usize, (POST * fs) as usize);
        let (a, b, len) = ((FADE_IN * fs) as usize, (FADE_OUT * fs) as usize, pre + post);
        let fade = |i: usize, n: usize| 0.5 - 0.5 * (PI * i as f64 / n as f64).cos();
        let window = (0..len).map(|i| if i < a { fade(i, a) } else if len - i < b { fade(len - i, b) } else { 1.0 }).collect();
        let n = (2 * len).next_power_of_two();
        Self { fs, n, fft: RealFftPlanner::new().plan_fft_forward(n), window, pre }
    }

    fn hz(&self, k: usize) -> f64 {
        k as f64 * self.fs / self.n as f64
    }

    /// Each hit's spectrum (hits too near an end give an empty one).
    fn spectra(&self, x: &[f32], hits: &[usize]) -> Vec<Vec<C>> {
        hits.iter().map(|&t| {
            let Some(seg) = t.checked_sub(self.pre).and_then(|from| x.get(from..from + self.window.len())) else { return Vec::new() };
            let mut buf = vec![0.0; self.n];
            buf.iter_mut().zip(seg).zip(&self.window).for_each(|((b, v), w)| *b = f64::from(*v) * w);
            let mut out = self.fft.make_output_vec();
            self.fft.process(&mut buf, &mut out).expect("sizes from the plan");
            out
        }).collect()
    }
}

fn energy(x: &[C]) -> f64 {
    x.iter().map(C::norm_sqr).sum()
}

/// For shifts of half a sample each from `from` s: how well `a`, that much later, adds up with
/// `b`, −1…1, the mean over the bands. `pick` chooses the hits.
fn curve(look: &Look, a: &[Vec<C>], b: &[Vec<C>], from: f64, steps: usize, pick: impl Fn(usize) -> bool) -> Vec<f64> {
    let bins = a.iter().map(Vec::len).max().unwrap_or(0);
    let (mut cross, mut pa, mut pb) = (vec![C::default(); bins], vec![0.0; bins], vec![0.0; bins]);
    for (_, (x, y)) in a.iter().zip(b).enumerate().filter(|(i, (x, y))| pick(*i) && !x.is_empty() && !y.is_empty()) {
        let (ea, eb) = (energy(x).max(1e-30), energy(y).max(1e-30));
        let g = 1.0 / (ea * eb).sqrt();
        for k in 0..bins {
            cross[k] += y[k] * x[k].conj() * g;
            pa[k] += x[k].norm_sqr() / ea;
            pb[k] += y[k].norm_sqr() / eb;
        }
    }
    let mut out = vec![0.0; steps];
    let step = 0.5 / look.fs;
    for band in 0..BANDS {
        let edge = |i: usize| ((LOWEST * 2f64.powf(i as f64 / 2.0) * look.n as f64 / look.fs).ceil() as usize).min(bins);
        let (lo, hi) = (edge(band), edge(band + 1));
        let norm = (pa[lo..hi].iter().sum::<f64>() * pb[lo..hi].iter().sum::<f64>()).sqrt();
        if norm <= 0.0 {
            continue;
        }
        for (k, c) in cross.iter().enumerate().take(hi).skip(lo) {
            let w = TAU * look.hz(k);
            let (mut v, turn) = (c * C::from_polar(1.0, w * from), C::from_polar(1.0, w * step));
            for o in &mut out {
                *o += v.re / norm / BANDS as f64;
                v *= turn;
            }
        }
    }
    out
}

fn sign(v: f64) -> f64 {
    if v < 0.0 { -1.0 } else { 1.0 }
}

/// One drum's mics: each one's curve with the reference and every pair's with each other.
struct Drum {
    steps: usize,
    with_reference: Vec<Vec<f64>>,
    pairs: Vec<Vec<Vec<f64>>>,
}

impl Drum {
    fn new(look: &Look, mics: &[Vec<Vec<C>>], refs: &[Vec<Vec<C>>], pick: impl Fn(usize) -> bool + Copy) -> Self {
        let steps = (MAX_SHIFT * look.fs * 2.0) as usize + 1;
        let with_reference = mics.iter().map(|m| {
            let mut sum = vec![0.0; steps];
            for r in refs {
                sum.iter_mut().zip(curve(look, m, r, 0.0, steps, pick)).for_each(|(s, v)| *s += v / refs.len() as f64);
            }
            sum
        }).collect();
        let back = -(steps as f64 - 1.0) * 0.5 / look.fs;
        let pairs = (0..mics.len()).map(|i| (0..mics.len()).map(|j| if j > i { curve(look, &mics[i], &mics[j], back, 2 * steps - 1, pick) } else { Vec::new() }).collect()).collect();
        Self { steps, with_reference, pairs }
    }

    /// How well mics `i` at `a` and `j` at `b` (steps) add up.
    fn pair(&self, i: usize, a: usize, j: usize, b: usize) -> f64 {
        if i < j { self.pairs[i][j][a + self.steps - 1 - b] } else { self.pairs[j][i][b + self.steps - 1 - a] }
    }

    /// Each mic's (step, polarity): the best sum of every match.
    fn place(&self) -> Vec<(usize, f64)> {
        let n = self.with_reference.len();
        let alone = |i: usize| -> (usize, f64) {
            let (at, v) = self.with_reference[i].iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).expect("a step");
            (at, sign(*v))
        };
        let mut out: Vec<(usize, f64)> = (0..n).map(alone).collect();
        if n < 2 {
            return out;
        }
        // The two that hold the reference best, over every pair of places.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|a, b| self.with_reference[*b][out[*b].0].abs().total_cmp(&self.with_reference[*a][out[*a].0].abs()));
        let (i, j) = (order[0], order[1]);
        let mut best = f64::MIN;
        for a in 0..self.steps {
            for b in 0..self.steps {
                let (x, y, p) = (self.with_reference[i][a], self.with_reference[j][b], self.pair(i, a, j, b));
                for (sa, sb) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                    let v = sa * x + sb * y + sa * sb * p;
                    if v > best {
                        best = v;
                        (out[i], out[j]) = ((a, sa), (b, sb));
                    }
                }
            }
        }
        // The rest one by one against what is placed.
        for (k, &m) in order.iter().enumerate().skip(2) {
            let score = |a: usize| self.with_reference[m][a] + order[..k].iter().map(|&o| out[o].1 * self.pair(m, a, o, out[o].0)).sum::<f64>();
            let at = (0..self.steps).max_by(|a, b| score(*a).abs().total_cmp(&score(*b).abs())).expect("a step");
            let s = sign(score(at));
            out[m] = (at, s);
        }
        out
    }
}

/// A third of an octave's mean around every bin.
fn smoothed(x: &[C]) -> Vec<C> {
    let mut sums = vec![C::default(); x.len() + 1];
    for (i, v) in x.iter().enumerate() {
        sums[i + 1] = sums[i] + v;
    }
    let half = 2f64.powf(1.0 / 6.0);
    (0..x.len()).map(|i| {
        let (lo, hi) = ((i as f64 / half) as usize, ((i as f64 * half) as usize + 2).min(x.len()));
        (sums[hi] - sums[lo]) / (hi - lo) as f64
    }).collect()
}

/// The phase that turns `mic` onto `target` (hit by hit), 1 where the two have little in common,
/// under 30 Hz and from 3 kHz.
fn turning(look: &Look, mic: &[Vec<C>], target: &[Vec<C>]) -> Vec<C> {
    let bins = look.n / 2 + 1;
    let (mut c, mut pa, mut pb) = (vec![C::default(); bins], vec![C::default(); bins], vec![C::default(); bins]);
    for (x, t) in mic.iter().zip(target).filter(|(x, t)| !x.is_empty() && !t.is_empty()) {
        let g = 1.0 / (energy(x) * energy(t)).sqrt().max(1e-30);
        for k in 0..bins {
            c[k] += t[k] * x[k].conj() * g;
            pa[k] += x[k].norm_sqr() * g;
            pb[k] += t[k].norm_sqr() * g;
        }
    }
    let (c, pa, pb) = (smoothed(&c), smoothed(&pa), smoothed(&pb));
    (0..bins).map(|k| {
        let hz = look.hz(k).max(1.0);
        let coherence = c[k].norm() / (pa[k].re * pb[k].re).sqrt().max(1e-30);
        let much = ((coherence - 0.15) / 0.25).clamp(0.0, 1.0) * (3000.0 / hz).log2().clamp(0.0, 1.0) * (hz / 30.0).log2().clamp(0.0, 1.0);
        let v = c[k] / c[k].norm().max(1e-30) * much + (1.0 - much);
        // Opposite and halfway, the two cancel: no turn there.
        if v.norm() < 1e-6 { C::new(1.0, 0.0) } else { v / v.norm() }
    }).collect()
}

/// What `turn` does, bin by bin, once it is an FIR of ±`half` samples.
fn as_fir(look: &Look, turn: &[C], half: usize) -> Vec<C> {
    let mut planner = RealFftPlanner::<f64>::new();
    let inverse = planner.plan_fft_inverse(look.n);
    let mut spec = turn.to_vec();
    spec[0].im = 0.0;
    spec[look.n / 2].im = 0.0;
    let mut h = inverse.make_output_vec();
    inverse.process(&mut spec, &mut h).expect("sizes from the plan");
    let taps: Vec<f64> = (0..=2 * half).map(|i| {
        let w = 0.5 - 0.5 * (PI * (i + 1) as f64 / (half + 1) as f64).cos();
        h[(i + look.n - half) % look.n] / look.n as f64 * w
    }).collect();
    let mut buf = vec![0.0; look.n];
    taps.iter().enumerate().for_each(|(i, v)| buf[(i + look.n - half) % look.n] = *v);
    let mut done = look.fft.make_output_vec();
    look.fft.process(&mut buf, &mut done).expect("sizes from the plan");
    done
}

/// Where each track belongs: whole takes, aligned as recorded, all at `fs`. Nothing moves without
/// a reference.
pub fn solve(tracks: &[(&[f32], Role)], fs: f64) -> Vec<Placement> {
    let look = Look::new(fs);
    let half = (ROTATION_HALF * fs) as usize;
    let mut out = vec![Placement::stay(); tracks.len()];
    let refs: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].1 == Role::Reference).collect();
    let powers: Vec<Option<Power>> = in_parallel(tracks, |(x, r)| matches!(r, Role::Close(_)).then(|| power(x, fs)));
    let drum = |i: usize| if let Role::Close(d) = tracks[i].1 { Some(d) } else { None };
    let mut drums: Vec<usize> = (0..tracks.len()).filter_map(drum).collect();
    drums.sort_unstable();
    drums.dedup();
    if refs.is_empty() {
        return out;
    }
    // (The drums do not depend on each other.)
    let placed = in_parallel(&drums, |&d| {
        let mut out: Vec<(usize, Placement)> = Vec::new();
        let mics: Vec<usize> = (0..tracks.len()).filter(|&i| drum(i) == Some(d)).collect();
        out.extend(mics.iter().map(|i| (*i, Placement::stay())));
        let others: Vec<&Power> = (0..tracks.len()).filter(|&i| drum(i).is_some_and(|o| o != d)).filter_map(|i| powers[i].as_ref()).collect();
        // Struck where its first mic says so.
        let Some(own) = powers[mics[0]].as_ref() else { return out };
        let at = hits(own, &others, fs);
        let spectra = |i: &usize| look.spectra(tracks[*i].0, &at);
        let (m, r): (Vec<_>, Vec<_>) = (mics.iter().map(spectra).collect(), refs.iter().map(spectra).collect());
        let all = Drum::new(&look, &m, &r, |_| true);
        let placed = all.place();
        let halves = [Drum::new(&look, &m, &r, |i| i % 2 == 0).place(), Drum::new(&look, &m, &r, |i| i % 2 == 1).place()];
        for (k, (_, out)) in out.iter_mut().enumerate() {
            let ((step, s), near) = (placed[k], (AGREE * fs * 2.0) as usize);
            out.shift = step as f64 * 0.5 / fs;
            out.inverted = s < 0.0;
            out.match_ = (s * all.with_reference[k][step]).max(0.0);
            out.hits = at.len();
            out.strongest = at.iter().copied().max_by(|a, b| {
                let loud = |t: usize| own.blocks[(t / ((0.01 * fs) as usize).max(1)).min(own.blocks.len() - 1)..].iter().take(3).copied().fold(0.0, f64::max);
                loud(*a).total_cmp(&loud(*b))
            });
            out.sure = at.len() >= MIN_HITS && halves.iter().all(|h| h[k].1 == s && h[k].0.abs_diff(step) <= near);
        }
        // The phase a shift leaves: each mic against the reference and its drum's other mics, in
        // turn, a few times over (each moves the others' target).
        let moved: Vec<Vec<Vec<C>>> = m.iter().zip(&placed).map(|(spec, (step, s))| {
            spec.iter().map(|x| x.iter().enumerate().map(|(k, v)| v * C::from_polar(*s, -TAU * look.hz(k) * *step as f64 * 0.5 / fs)).collect()).collect()
        }).collect();
        // As loud as the reference on these hits, so that no one's fader decides.
        let level: Vec<f64> = (0..mics.len()).map(|k| (r.iter().flatten().map(|x| energy(x)).sum::<f64>() / moved[k].iter().map(|x| energy(x)).sum::<f64>().max(1e-30)).sqrt()).collect();
        let mut turned = moved.clone();
        for _ in 0..3 {
            for k in 0..mics.len() {
                let target: Vec<Vec<C>> = (0..at.len()).map(|h| {
                    let mut sum = vec![C::default(); moved[k][h].len()];
                    r.iter().for_each(|x| sum.iter_mut().zip(&x[h]).for_each(|(s, v)| *s += v));
                    (0..mics.len()).filter(|o| *o != k).for_each(|o| sum.iter_mut().zip(&turned[o][h]).for_each(|(s, v)| *s += v * level[o]));
                    sum
                }).collect();
                let turn = turning(&look, &moved[k], &target);
                let does = as_fir(&look, &turn, half);
                out[k].1.phase = (0..POINTS).map(|i| {
                    let at = point_hz(i) * look.n as f64 / fs;
                    let bin = (at as usize).min(turn.len() - 2);
                    let v = turn[bin] + (turn[bin + 1] - turn[bin]) * (at - bin as f64);
                    v.im.atan2(v.re) as f32
                }).collect();
                turned[k] = moved[k].iter().map(|x| x.iter().zip(&does).map(|(v, t)| v * t).collect()).collect();
            }
        }
        out
    });
    for (i, p) in placed.into_iter().flatten() {
        out[i] = p;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f64 = 44_100.0;

    /// Struck drums: (pitch, every, phase of the pattern) each, dying away, with a click.
    fn drum(hz: f64, every: f64, at: f64, seconds: f64) -> Vec<f32> {
        let mut noise = 12345u32;
        (0..(seconds * FS) as usize).map(|i| {
            let t = i as f64 / FS - at;
            let t = if t < 0.0 { return 0.0 } else { t % every };
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let click = (f64::from(noise >> 8) / 8_388_608.0 - 1.0) * (-t * 400.0).exp();
            ((-t * 18.0).exp() * (TAU * hz * t).sin() + 0.7 * (-t * 30.0).exp() * (TAU * hz * 2.7 * t).sin() + 0.5 * click) as f32
        }).collect()
    }

    fn add(to: &mut [f32], x: &[f32], late: f64, gain: f32) {
        let d = (late * FS).round() as usize;
        to.iter_mut().skip(d).zip(x).for_each(|(o, v)| *o += v * gain);
    }

    /// Kick (two mics), snare (two), tom; an overhead that hears each from its own distance, and
    /// bleed in every close mic.
    fn kit() -> (Vec<Vec<f32>>, Vec<Role>, [(f64, bool); 5]) {
        let (kick, snare, tom) = (drum(55.0, 1.0, 0.1, 20.0), drum(190.0, 1.0, 0.6, 20.0), drum(110.0, 2.0, 1.35, 20.0));
        let n = kick.len();
        // Kick out hears it 1.2 ms after kick in; the bottom snare the other way round.
        let mics = [(&kick, 0.0, 1.0f32), (&kick, 0.0012, 0.8), (&snare, 0.0, 1.0), (&snare, 0.0003, -0.7), (&tom, 0.0, -1.0)];
        let mut out: Vec<Vec<f32>> = mics.iter().map(|(x, late, g)| { let mut v = vec![0.0; n]; add(&mut v, x, *late, *g); v }).collect();
        for (k, v) in out.iter_mut().enumerate() {
            for (j, other) in [&kick, &snare, &tom].into_iter().enumerate() {
                if j != [0, 0, 1, 1, 2][k] {
                    add(v, other, 0.0019, 0.08);
                }
            }
        }
        let mut over = vec![0.0; n];
        for (x, late) in [(&kick, 0.0034), (&snare, 0.0028), (&tom, 0.0022)] {
            add(&mut over, x, late, 0.4);
        }
        out.push(over);
        let roles = vec![Role::Close(0), Role::Close(0), Role::Close(1), Role::Close(1), Role::Close(2), Role::Reference];
        (out, roles, [(0.0034, false), (0.0022, false), (0.0028, false), (0.0025, true), (0.0022, true)])
    }

    #[test]
    fn a_kit_is_placed_where_it_was_recorded() {
        let (x, roles, want) = kit();
        let tracks: Vec<(&[f32], Role)> = x.iter().zip(&roles).map(|(x, r)| (x.as_slice(), *r)).collect();
        let p = solve(&tracks, FS);
        for (k, (shift, inverted)) in want.iter().enumerate() {
            assert!((p[k].shift - shift).abs() < 0.06e-3 && p[k].inverted == *inverted && p[k].sure, "mic {k}: {:.2} ms {} sure {} ({} hits)", p[k].shift * 1e3, p[k].inverted, p[k].sure, p[k].hits);
        }
        assert_eq!((p[5].shift, p[5].inverted), (0.0, false), "the reference stays");
    }

    #[test]
    fn nothing_moves_without_a_reference_or_hits() {
        let (x, _, _) = kit();
        let p = solve(&[(&x[0], Role::Close(0)), (&x[2], Role::Stay)], FS);
        assert!(p.iter().all(|p| p.shift == 0.0 && !p.inverted));
        let silent = vec![0.0f32; 44_100];
        let p = solve(&[(&silent, Role::Close(0)), (&x[5], Role::Reference)], FS);
        assert!(!p[0].sure && p[0].hits == 0 && p[0].phase.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn a_kernel_is_a_delay_and_a_flip() {
        assert_eq!(kernel(&[], 0.0, false, 48_000.0, 10, 21).iter().position(|v| *v == 1.0), Some(10));
        assert_eq!(kernel(&[], 0.001, true, 48_000.0, 10, 80)[58], -1.0);
        // Half a sample late: its phase at 5 kHz says so.
        let h = kernel(&[], -10.5 / FS, false, FS, 1200, 2400);
        let v: C = h.iter().enumerate().map(|(i, v)| C::from_polar(*v, -TAU * 5000.0 * (i as f64 - 1189.5) / FS)).sum();
        assert!((v - C::new(1.0, 0.0)).norm() < 1e-3, "{v}");
    }

    /// The rotation undoes an allpass the shift cannot.
    #[test]
    fn a_turned_phase_is_turned_back() {
        let x = drum(80.0, 0.7, 0.2, 16.0);
        // A first-order allpass at 150 Hz.
        let t = (PI * 150.0 / FS).tan();
        let c = ((t - 1.0) / (t + 1.0)) as f32;
        let (mut x1, mut y1) = (0.0, 0.0);
        let over: Vec<f32> = x.iter().map(|&v| { let y = c * v + x1 - c * y1; (x1, y1) = (v, y); y }).collect();
        let p = &solve(&[(&x, Role::Close(0)), (&over, Role::Reference)], FS)[0];
        let half = (ROTATION_HALF * FS) as usize;
        let fir = kernel(&p.phase, 0.0, false, FS, half, 2 * half + 1);
        let d = (p.shift * FS).round() as usize;
        let s = if p.inverted { -1.0 } else { 1.0 };
        let shifted: Vec<f32> = (0..x.len()).map(|i| if i >= d { s * x[i - d] } else { 0.0 }).collect();
        let turned: Vec<f32> = (half..x.len() - half).map(|i| fir.iter().enumerate().map(|(k, h)| *h as f32 * shifted[i + half - k]).sum()).collect();
        let alike = |a: &[f32], b: &[f32]| { let s = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| f64::from(x * y)).sum::<f64>(); s(a, b) / (s(a, a) * s(b, b)).sqrt() };
        let (before, after) = (alike(&shifted[half..x.len() - half], &over[half..x.len() - half]), alike(&turned, &over[half..x.len() - half]));
        // Not all of it: the turning ends by 3 kHz, the click does not.
        assert!(after > 0.9 && after > before + 0.5, "{before:.3} → {after:.3}");
    }
}
