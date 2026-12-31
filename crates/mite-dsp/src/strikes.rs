//! Mite Kit's ears: which drum each hit of a whole recorded kit was, and each tom's track cut to
//! its own hits (docs/design/kit-brief.md). Offline, off the audio thread; allocates freely,
//! except [`Curve::fill`], which the player calls.
//!
//! A tom's mic hears the snare as loudly as a soft tom, so one track cannot tell them apart. All
//! of them together can: a drum lands in every mic with proportions of its own, however hard it
//! is struck.
//!
//! - **Events:** a hit is one moment in all the mics (a rise of log band power in the kit).
//! - **What an event is made of:** the band power it adds in every mic, in its attack and in its
//!   ring (which ends where the next event begins).
//! - **Fingerprints:** each drum's, learned from the hits where its own mic stands furthest above
//!   the others, then from the hits as loud that it clearly owns (softer ones would let it drift
//!   onto a neighbour that makes it ring). A few free ones take the cymbals. A drum that never
//!   stands out was not struck.
//! - **A drum of several sounds** (a snare: full, ghosted, a sidestick): hits its own mics stand
//!   out in that are alike among themselves and unlike its loud ones get a fingerprint of their
//!   own, and are loud or soft among their own kind.
//! - **The verdict:** every event is fitted as a sum of fingerprints (beta-divergence, 0.5). A
//!   drum was struck where its own part of its mic is louder than all the rest there, and not far
//!   under its loud hits (a tom that merely rings along lies 15 dB and more under them); the
//!   clearer, the softer it may be.
//! - **The cut:** a track opens just before each kept hit, holds until the drum has decayed
//!   [`HOLD_DB`], then fades. Another drum landing in the ring is turned down to the ring's level.
//!
//! Tuned on hand-cut toms of three songs, two kits (crates/mite-dsp/examples/strikes_probe.rs).

use std::sync::atomic::{AtomicUsize, Ordering};
use realfft::RealFftPlanner;

const BANDS: usize = 24;
/// An event's features of one mic: its attack's bands, then its ring's.
const FEATURES: usize = 2 * BANDS;
const LOW_HZ: f64 = 45.0;
const HIGH_HZ: f64 = 14_000.0;
/// Free fingerprints, for what is no drum with a mic.
const EXTRAS: usize = 4;
/// One this alike to a drum's (1: the same) is that drum, and goes.
const ALIKE: f32 = 0.85;
/// A seed scores at least this share of the drum's best; the best at least this much, or the drum
/// was not struck.
const SEED_SHARE: f32 = 0.5;
const STRUCK: f32 = 3.0;
/// A fingerprint is refined on hits it owns this much of, no softer than this under the loudest.
const OWNED: f32 = 0.8;
const NEAR: f32 = 0.15;
/// A drum's further sounds, at most: hits this loud at least (of its loudest, power), this much
/// louder in its mic than any other drum in its own, whose mic stands out at least this share as
/// much as in its loud hits, with less than this of the attack in the bands from [`HIGH_BAND`]
/// (5 kHz) up; and so many alike this much.
const SOUNDS: usize = 4;
const SAME_SOUND: f32 = 0.93;
const SOUND_LEVEL: f32 = 0.0012;
const SOUND_OVER: f32 = 5.0;
const SOUND_SHARE: f32 = 0.05;
const SOUND_HIGHS: f32 = 0.5;
const SOUND_HITS: usize = 6;
const HIGH_BAND: usize = 20;
/// A hit's score is its level under the drum's loud ones, dB, plus this much for every dB it is
/// more (or less) clearly the drum's than [`CLEAR_DB`], within these: a soft hit nothing else
/// explains is one, a louder one half explained by the snare is not.
const CLEAR_DB: f32 = 12.0;
const CLEAR_WEIGHT: f32 = 0.5;
const CLEAR_RANGE_DB: (f32, f32) = (-6.0, 8.0);
/// The kept hits' lowest score: the widest gap in the scores whose middle lies in this range,
/// else the default.
const CUT_RANGE_DB: (f32, f32) = (-20.0, -8.0);
const CUT_DB: f32 = -16.0;
const GAP_DB: f32 = 5.0;
/// This near either line, dB, a verdict is not sure.
const UNSURE_DB: f32 = 3.0;
/// Two hits of one drum closer than this are one, s.
const ONE_HIT_S: f32 = 0.08;
/// But a clear, softer one before the loud one is a flam's first stroke, if it begins this much
/// earlier, s.
const SAME_S: f32 = 0.015;
/// A tom's track opens this long before its hit, over this long, s.
const EARLY_S: f32 = 0.004;
const OPEN_S: f32 = 0.003;
/// It holds until the drum has decayed this far, dB, or this long, s; the fade takes as long
/// again and a bit, within these.
pub const HOLD_DB: f32 = 12.0;
const HOLD_MAX_S: f32 = 0.6;
const FADE_S: (f32, f32) = (0.15, 0.45);
/// Another drum in the ring: this much louder than the ring it is turned down, at most this far,
/// for at most this long, s.
const DIP_FROM: f32 = 1.6;
const DIP_MOST: f32 = 0.1;
const DIP_MAX_S: f32 = 0.2;
const DIP_STEP_S: f32 = 0.005;

/// One mic: what it recorded (the same rate, sample 0 the same moment in every one) and which
/// drum it is on. `None`: an overhead, which only helps to tell.
#[derive(Clone, Copy)]
pub struct Mic<'a> {
    pub audio: &'a [f32],
    pub drum: Option<usize>,
}

/// One hit of one drum.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strike {
    /// Where it begins, samples.
    pub at: usize,
    pub drum: usize,
    /// Under the drum's loud hits, dB.
    pub level_db: f32,
    /// The drum's own part of its mic over everything else there, dB.
    pub own_db: f32,
    /// Both together, dB.
    pub score_db: f32,
    /// How far it is over the line, dB: over 0 it is kept. One number, so a dial that moves the
    /// line lets hits go one by one, always the least likely first.
    pub over_db: f32,
    pub kept: bool,
    pub sure: bool,
}

/// What was heard in a kit.
#[derive(Clone, Debug, Default)]
pub struct Heard {
    /// Every hit of a drum, kept or not, in order.
    pub strikes: Vec<Strike>,
    /// Every event, samples, in order.
    pub events: Vec<usize>,
    /// Each drum's level over time in each of its mics' own bands (per hop), for the ends.
    decay: Vec<Vec<f32>>,
    hop: usize,
    window: usize,
    fs: f32,
}

struct Frames {
    /// `frames × BANDS` powers.
    power: Vec<f32>,
    n: usize,
}

fn frame_sizes(fs: f32) -> (usize, usize) {
    let n = 2048 * ((fs / 48_000.0).round().max(1.0) as usize).next_power_of_two();
    (n, n / 16)
}

fn frames(x: &[f32], fs: f32) -> Frames {
    let (n, hop) = frame_sizes(fs);
    if x.len() < n {
        return Frames { power: Vec::new(), n: 0 };
    }
    let count = (x.len() - n) / hop;
    let window: Vec<f32> = (0..n).map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (n - 1) as f64).cos()) as f32).collect();
    let hz = f64::from(fs) / n as f64;
    let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / BANDS as f64);
    let bank: Vec<(usize, Vec<f32>)> = (0..BANDS).map(|b| {
        let c = LOW_HZ * ratio.powf(b as f64 + 0.5);
        let half = (c * (ratio - 1.0)).max(1.2 * hz);
        let (from, to) = (((c - half) / hz).ceil().max(0.0) as usize, ((c + half) / hz).floor() as usize);
        let w: Vec<f64> = (from..=to.min(n / 2)).map(|k| (1.0 - (k as f64 * hz - c).abs() / half).max(0.0)).collect();
        let sum = w.iter().sum::<f64>().max(1e-9);
        (from, w.iter().map(|v| (v / sum) as f32).collect())
    }).collect();
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(n);
    let (mut input, mut out, mut scratch) = (fft.make_input_vec(), fft.make_output_vec(), fft.make_scratch_vec());
    let mut power = Vec::with_capacity(count * BANDS);
    for f in 0..count {
        for ((i, v), w) in input.iter_mut().zip(&x[f * hop..]).zip(&window) {
            *i = if v.is_finite() { v * w } else { 0.0 };
        }
        // (The lengths are the plan's own.)
        let _ = fft.process_with_scratch(&mut input, &mut out, &mut scratch);
        power.extend(bank.iter().map(|(from, w)| w.iter().zip(&out[*from..]).map(|(w, c)| w * c.norm_sqr()).sum::<f32>()));
    }
    Frames { power, n: count }
}

/// The `p` share of `v` from below, between its neighbours. Reorders `v`.
fn percentile(v: &mut [f32], p: f64) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let at = p * (v.len() - 1) as f64;
    let i = at as usize;
    let (_, a, rest) = v.select_nth_unstable_by(i, f32::total_cmp);
    let a = *a;
    let b = rest.iter().copied().min_by(f32::total_cmp).unwrap_or(a);
    a + (b - a) * (at - i as f64) as f32
}

fn median(rows: &[&[f32]], k: usize) -> f32 {
    percentile(&mut rows.iter().map(|r| r[k]).collect::<Vec<_>>(), 0.5)
}

/// Peaks of `f` over its moving mean.
fn peaks(f: &[f32], margin: f32, out: &mut Vec<usize>) {
    const REACH: usize = 7;
    const MEAN: usize = 32;
    let mut sum = vec![0.0f64; f.len() + 1];
    for (i, v) in f.iter().enumerate() {
        sum[i + 1] = sum[i] + f64::from(*v);
    }
    for n in REACH + 1..f.len().saturating_sub(REACH + 1) {
        let mean = (sum[(n + MEAN + 1).min(f.len())] - sum[n.saturating_sub(MEAN)]) as f32 / (2 * MEAN + 1) as f32;
        if f[n] > 1.4 * mean + margin && f[n - REACH..=n + REACH].iter().all(|v| *v <= f[n]) {
            out.push(n);
        }
    }
}

/// Every event's frame, in order.
fn events(mics: &[Mic<'_>], frames: &[Frames]) -> Vec<usize> {
    const RISE: usize = 4;
    let count = frames.iter().map(|f| f.n).min().unwrap_or(0);
    if count < 64 {
        return Vec::new();
    }
    let flux: Vec<Vec<f32>> = in_parallel(frames, |f| {
        let loud: Vec<f32> = (0..BANDS).map(|b| percentile(&mut f.power.iter().skip(b).step_by(BANDS).copied().collect::<Vec<_>>(), 0.999).max(1e-20)).collect();
        let log: Vec<f32> = f.power.chunks_exact(BANDS).flat_map(|p| p.iter().zip(&loud).map(|(p, l)| (p / l + 1e-4).log10())).collect();
        (0..count - RISE).map(|n| (0..BANDS).map(|b| (log[(n + RISE) * BANDS + b] - log[n * BANDS + b]).max(0.0)).sum::<f32>() / BANDS as f32).collect()
    });
    let mut at = Vec::new();
    let all: Vec<f32> = (0..count - RISE).map(|n| flux.iter().map(|f| f[n]).sum::<f32>() / flux.len() as f32).collect();
    peaks(&all, 0.03, &mut at);
    for (f, _) in flux.iter().zip(mics).filter(|(_, m)| m.drum.is_some()) {
        peaks(f, 0.08, &mut at);
    }
    at.sort_unstable();
    let mut out: Vec<usize> = Vec::new();
    for n in at {
        if out.last().is_none_or(|l| n > l + RISE + 3) {
            out.push(n);
        }
    }
    out.iter_mut().for_each(|n| *n += RISE);
    out
}

/// `f` of every item, on a few threads: whichever is free takes the next.
pub(crate) fn in_parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 6)).min(items.len());
    if threads < 2 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
        let work = || std::iter::from_fn(|| { let i = next.fetch_add(1, Ordering::Relaxed); items.get(i).map(|x| (i, f(x))) }).collect::<Vec<_>>();
        let parts: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    done.sort_unstable_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// What each event adds in one mic, [`FEATURES`] each.
fn added(f: &Frames, events: &[usize], hop_s: f32) -> Vec<f32> {
    let frames = |s: f32| (s / hop_s) as usize;
    let mean = |from: usize, to: usize, out: &mut [f32; BANDS]| {
        let (from, to) = (from.min(f.n - 1), to.clamp(1, f.n));
        let to = to.max(from + 1);
        *out = [0.0; BANDS];
        for p in f.power[from * BANDS..to * BANDS].chunks_exact(BANDS) {
            out.iter_mut().zip(p).for_each(|(o, p)| *o += p);
        }
        out.iter_mut().for_each(|o| *o /= (to - from) as f32);
    };
    let mut out = Vec::with_capacity(events.len() * FEATURES);
    for (i, &e) in events.iter().enumerate() {
        let next = events.get(i + 1).copied().unwrap_or(f.n);
        let (mut before, mut attack, mut ring) = ([0.0; BANDS], [0.0; BANDS], [0.0; BANDS]);
        mean(e.saturating_sub(frames(0.05)), e.saturating_sub(frames(0.015)), &mut before);
        mean(e, e + frames(0.03), &mut attack);
        let end = (e + frames(0.15)).min(next.saturating_sub(8));
        let start = (e + frames(0.05)).min(end.saturating_sub(6).max(e));
        mean(start, end, &mut ring);
        for part in [attack, ring] {
            out.extend(part.iter().zip(&before).map(|(p, b)| (p - b).max(0.0)));
        }
    }
    out
}

/// How much of each fingerprint (`w`) every event (`y`) holds: multiplicative updates for the
/// beta-divergence at 0.5 (between Itakura-Saito's ear for soft parts and Kullback-Leibler's).
fn fit(y: &[f32], w: &[Vec<f32>], floor: &[f32], rounds: usize) -> Vec<Vec<f32>> {
    let d = floor.len();
    let rows: Vec<&[f32]> = y.chunks_exact(d).collect();
    in_parallel(&rows, |y| {
        let mut h = vec![y.iter().sum::<f32>() / w.len() as f32 + 1e-7; w.len()];
        let (mut r, mut a, mut b) = (vec![0.0f32; d], vec![0.0f32; d], vec![0.0f32; d]);
        for _ in 0..rounds {
            model(&h, w, floor, &mut r);
            for k in 0..d {
                b[k] = 1.0 / r[k].sqrt();
                a[k] = (y[k] + floor[k]) * b[k] / r[k];
            }
            for (h, w) in h.iter_mut().zip(w) {
                let (mut up, mut down) = (0.0f32, 1e-30f32);
                for k in 0..d {
                    up += a[k] * w[k];
                    down += b[k] * w[k];
                }
                *h *= up / down;
            }
        }
        h
    })
}

fn model(h: &[f32], w: &[Vec<f32>], floor: &[f32], out: &mut [f32]) {
    out.copy_from_slice(floor);
    for (h, w) in h.iter().zip(w) {
        out.iter_mut().zip(w).for_each(|(o, w)| *o += h * w);
    }
}

fn normalized(v: &[f32]) -> Vec<f32> {
    let sum = v.iter().sum::<f32>().max(1e-20);
    v.iter().map(|x| x / sum).collect()
}

/// How alike two events or fingerprints are, 0…1, however loud.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    let sum = |v: &[f32]| v.iter().sum::<f32>().max(1e-20);
    a.iter().zip(b).map(|(a, b)| (a * b).sqrt()).sum::<f32>() / (sum(a) * sum(b)).sqrt()
}

/// Drops the free fingerprints that have become one of the first `known`.
fn no_doubles(prints: &mut Vec<Vec<f32>>, known: usize) {
    let (drums, free) = prints.split_at(known);
    let free: Vec<Vec<f32>> = free.iter().filter(|x| drums.iter().all(|d| alike(d, x) < ALIKE)).cloned().collect();
    prints.truncate(known);
    prints.extend(free);
}

/// The largest first.
fn ranked(v: &[f32]) -> Vec<usize> {
    let mut i: Vec<usize> = (0..v.len()).collect();
    i.sort_by(|a, b| v[*b].total_cmp(&v[*a]));
    i
}

fn top_mean(v: &[f32], n: usize) -> f32 {
    let r = ranked(v);
    let n = n.min(r.len()).max(1);
    r.iter().take(n).map(|i| v[*i]).sum::<f32>() / n as f32
}

/// Listens to a whole kit. `drums`: how many there are (`Mic::drum` counts them from 0).
/// `varied`: the drums that may have several sounds, a snare; a tom's ring along with the kick
/// would pass for one. `stop` ends it early, with nothing heard.
pub fn listen(mics: &[Mic<'_>], drums: usize, varied: &[usize], fs: f32, stop: &(dyn Fn() -> bool + Sync)) -> Heard {
    let (window, hop) = frame_sizes(fs);
    let nothing = Heard { decay: vec![Vec::new(); drums], hop, window, fs, ..Heard::default() };
    let frames = in_parallel(mics, |m| if stop() { Frames { power: Vec::new(), n: 0 } } else { frames(m.audio, fs) });
    let at = events(mics, &frames);
    let own: Vec<Vec<usize>> = (0..drums).map(|d| (0..mics.len()).filter(|m| mics[*m].drum == Some(d)).collect()).collect();
    if at.len() < 8 || stop() {
        return nothing;
    }
    // Events × (mics × features), every mic on its own scale of loud.
    let per: Vec<Vec<f32>> = in_parallel(&frames, |f| added(f, &at, hop as f32 / fs));
    let total = |m: usize, e: usize| per[m][e * FEATURES..(e + 1) * FEATURES].iter().sum::<f32>();
    let scale: Vec<f32> = (0..mics.len()).map(|m| 1.0 / percentile(&mut (0..at.len()).map(|e| total(m, e)).collect::<Vec<_>>(), 0.99).max(1e-20)).collect();
    let width = mics.len() * FEATURES;
    let mut y = Vec::with_capacity(at.len() * width);
    for e in 0..at.len() {
        for (p, s) in per.iter().zip(&scale) {
            y.extend(p[e * FEATURES..(e + 1) * FEATURES].iter().map(|v| v * s));
        }
    }
    let row = |e: usize| &y[e * width..(e + 1) * width];
    // Each drum's mics at each event, 1: as loud as it gets.
    let mut loud = vec![0.0f32; drums];
    let level: Vec<Vec<f32>> = own.iter().zip(&mut loud).map(|(ms, loud)| {
        let v: Vec<f32> = (0..at.len()).map(|e| ms.iter().map(|m| total(*m, e)).sum()).collect();
        *loud = top_mean(&v, 4).max(1e-20);
        v.iter().map(|v| v / *loud).collect()
    }).collect();
    let mean_print = |events: &[usize]| {
        let rows: Vec<Vec<f32>> = events.iter().map(|e| normalized(row(*e))).collect();
        let rows: Vec<&[f32]> = rows.iter().map(Vec::as_slice).collect();
        (0..width).map(|k| median(&rows, k)).collect::<Vec<f32>>()
    };
    // The drums that were struck: while some do not stand out, the quietest of those goes. (One
    // nobody plays hears only the others, as loud as it hears anything, and hides them so.)
    let mut struck: Vec<usize> = (0..drums).filter(|d| !own[*d].is_empty()).collect();
    let scores = loop {
        let scores: Vec<Vec<f32>> = struck.iter().map(|&d| (0..at.len()).map(|e| {
            let others = struck.iter().filter(|k| **k != d).map(|k| level[*k][e]).fold(0.0, f32::max);
            level[d][e] / (others + 0.05) * (4.0 * level[d][e]).min(1.0)
        }).collect()).collect();
        let hidden = (0..struck.len()).filter(|i| scores[*i].iter().all(|s| *s < STRUCK)).min_by(|a, b| loud[struck[*a]].total_cmp(&loud[struck[*b]]));
        match hidden {
            Some(i) => struck.remove(i),
            None => break scores,
        };
    };
    // Each one's fingerprint.
    let mut prints: Vec<Vec<f32>> = scores.iter().map(|score| {
        let best = ranked(score);
        mean_print(&best.iter().take(4).copied().filter(|e| score[*e] >= SEED_SHARE * score[best[0]]).collect::<Vec<_>>())
    }).collect();
    if struck.is_empty() {
        return nothing;
    }
    // The other sounds a drum has (a sidestick, a snare with the wires off, a rimshot): hits that
    // its own mics stand out in, as they do in its loud ones, but that sound unlike those.
    let mut of: Vec<usize> = (0..struck.len()).collect();
    let mic_sum = |v: &[f32], m: usize| v[m * FEATURES..(m + 1) * FEATURES].iter().sum::<f32>();
    for (j, &d) in struck.iter().enumerate().filter(|(_, d)| varied.contains(d)) {
        let stands_out = |v: &[f32]| {
            let its: f32 = own[d].iter().map(|m| mic_sum(v, *m)).sum();
            its / (v.iter().sum::<f32>() - its).max(1e-20)
        };
        // (Cymbals reach a close mic too, all highs.)
        let high = |v: &[f32]| {
            let (mut top, mut all) = (0.0, 1e-20);
            for m in &own[d] {
                let attack = &v[m * FEATURES..m * FEATURES + BANDS];
                top += attack[HIGH_BAND..].iter().sum::<f32>();
                all += attack.iter().sum::<f32>();
            }
            top / all
        };
        let usual = stands_out(&prints[j]);
        let mut left: Vec<(usize, Vec<f32>)> = (0..at.len()).filter(|&e| {
            let others = struck.iter().filter(|k| **k != d).map(|k| level[*k][e]).fold(0.0, f32::max);
            level[d][e] > SOUND_LEVEL && level[d][e] > SOUND_OVER * others && stands_out(row(e)) > SOUND_SHARE * usual && high(row(e)) < SOUND_HIGHS
        }).map(|e| (e, normalized(row(e)))).collect();
        for _ in 0..SOUNDS {
            left.retain(|(_, v)| of.iter().zip(&prints).all(|(o, p)| *o != j || alike(v, p) < SAME_SOUND));
            let near = in_parallel(&left, |(_, v)| left.iter().filter(|(_, o)| alike(v, o) > SAME_SOUND).count());
            let Some((i, n)) = near.iter().copied().enumerate().max_by_key(|(_, n)| *n) else { break };
            if n < SOUND_HITS {
                break;
            }
            let like: Vec<usize> = left.iter().filter(|(_, v)| alike(v, &left[i].1) > SAME_SOUND).map(|(e, _)| *e).collect();
            prints.push(mean_print(&like));
            of.push(j);
        }
    }
    let floor: Vec<f32> = (0..width).map(|k| 0.3 * percentile(&mut (0..at.len()).map(|e| row(e)[k]).collect::<Vec<_>>(), 0.1) + 1e-6).collect();
    let quiet: Vec<f32> = (0..at.len()).map(|e| if level.iter().all(|l| l[e] < 0.08) { row(e).iter().sum() } else { 0.0 }).collect();
    let mut order = ranked(&quiet);
    order.retain(|e| quiet[*e] > 0.0);
    let from = order.len().min(200);
    let known = of.len();
    if from >= EXTRAS {
        prints.extend((0..EXTRAS).map(|k| normalized(row(order[(2 * k + 1) * from / (2 * EXTRAS)])).iter().map(|v| v + 1e-6).collect()));
    }
    for _ in 0..6 {
        if stop() {
            return nothing;
        }
        no_doubles(&mut prints, known);
        let extras = prints.len() - known;
        let h = fit(&y, &prints, &floor, 60);
        let (mut up, mut down) = (vec![vec![0.0f32; width]; extras], vec![vec![1e-30f32; width]; extras]);
        let mut r = vec![0.0; width];
        for (e, h) in h.iter().enumerate() {
            model(h, &prints, &floor, &mut r);
            for x in 0..extras {
                for k in 0..width {
                    let b = h[known + x] / r[k].sqrt();
                    up[x][k] += b * (row(e)[k] + floor[k]) / r[k];
                    down[x][k] += b;
                }
            }
        }
        for x in 0..extras {
            let new: Vec<f32> = (0..width).map(|k| prints[known + x][k] * up[x][k] / down[x][k]).collect();
            prints[known + x] = normalized(&new);
        }
        for (j, print) in prints.iter_mut().take(known).enumerate() {
            let owned: Vec<f32> = h.iter().map(|h| if h[j] > OWNED * h.iter().sum::<f32>() { h[j] } else { 0.0 }).collect();
            let best = ranked(&owned);
            let good: Vec<usize> = best.iter().take(30).copied().filter(|e| owned[*e] > 0.0 && owned[*e] >= NEAR * owned[best[0]]).collect();
            if good.len() >= 4 {
                print.iter_mut().zip(mean_print(&good)).for_each(|(p, n)| *p = 0.5 * (*p + n));
            }
        }
    }
    no_doubles(&mut prints, known);
    let h = fit(&y, &prints, &floor, 150);
    let at_sample = |e: usize| at[e] * hop + window / 2;
    let mut out = Heard { events: (0..at.len()).map(at_sample).collect(), ..nothing };
    let hz = |v: f32| (v * fs) as usize;
    for (j, &d) in struck.iter().enumerate() {
        // What the drum's mics really held, shared out as the fit has it: a crash the overheads are
        // full of cannot make a tom that its own mic did not hear.
        let mut r = vec![0.0; width];
        let (mut mine, mut rest) = (Vec::with_capacity(at.len()), Vec::with_capacity(at.len()));
        for (e, h) in h.iter().enumerate() {
            model(h, &prints, &floor, &mut r);
            let (mut a, mut b) = (0.0f32, 0.0f32);
            for k in own[d].iter().flat_map(|m| m * FEATURES..(m + 1) * FEATURES) {
                let its = of.iter().zip(&prints).zip(h).filter(|((o, _), _)| **o == j).map(|((_, p), h)| h * p[k]).sum::<f32>() / r[k];
                a += row(e)[k] * its;
                b += row(e)[k] * (1.0 - its);
            }
            mine.push(a);
            rest.push(b);
        }
        // Loud for its kind: a sidestick is no soft hit.
        let sound: Vec<usize> = h.iter().map(|h| (0..known).filter(|p| of[*p] == j).max_by(|a, b| h[*a].total_cmp(&h[*b])).unwrap_or(j)).collect();
        let loud = top_mean(&mine, 4).max(1e-20);
        let loud: Vec<f32> = (0..known).map(|p| {
            let its: Vec<f32> = (0..at.len()).filter(|e| sound[*e] == p && mine[*e] > rest[*e]).map(|e| mine[e]).collect();
            if p == j || its.len() < SOUND_HITS { loud } else { top_mean(&its, 4).max(loud * SOUND_LEVEL) }
        }).collect();
        let db = |v: f32| 10.0 * v.max(1e-12).log10();
        let mut found: Vec<Strike> = (0..at.len()).map(|e| {
            let (level_db, own_db) = (db(mine[e] / loud[sound[e]]), db((mine[e] + 1e-7) / (rest[e] + 1e-7)));
            let clear = ((own_db - CLEAR_DB) * CLEAR_WEIGHT).clamp(CLEAR_RANGE_DB.0, CLEAR_RANGE_DB.1);
            Strike { at: at_sample(e), drum: d, level_db, own_db, score_db: level_db + clear, over_db: 0.0, kept: false, sure: true }
        }).filter(|s| s.own_db > -UNSURE_DB && s.level_db > -30.0).collect();
        // One hit is the loudest event of a cluster.
        let copy = found.clone();
        let louder = |s: &Strike| copy.iter().any(|o| o.at != s.at && o.at.abs_diff(s.at) < hz(ONE_HIT_S) && (o.own_db > 0.0) >= (s.own_db > 0.0) && o.level_db > s.level_db);
        found.retain(|s| !louder(s));
        let line = cut_level(&found.iter().filter(|s| s.own_db > 0.0).map(|s| s.score_db).collect::<Vec<_>>());
        // (A flam's soft first stroke is no echo of the loud one: it came before.)
        let first = |s: &&Strike| s.own_db >= CLEAR_DB && s.score_db > line && louder(s) && !copy.iter().any(|o| o.at < s.at && s.at - o.at < hz(ONE_HIT_S) && o.level_db > s.level_db);
        found.extend(copy.iter().filter(first));
        found.sort_unstable_by_key(|s| s.at);
        for s in &mut found {
            s.over_db = s.own_db.min(s.score_db - line);
            s.kept = s.over_db > 0.0;
            // (Near a line, on either side.)
            let near = (s.score_db - line).abs() < UNSURE_DB && s.own_db > -UNSURE_DB || s.own_db.abs() < UNSURE_DB && s.score_db > line;
            s.sure = !near;
        }
        // Where it begins in its own mic.
        for s in &mut found {
            s.at = own[d].iter().map(|m| onset(mics[*m].audio, s.at, fs)).min().unwrap_or(s.at);
        }
        // (What seemed a first stroke and begins where the loud one does is the loud one.)
        let copy = found.clone();
        found.retain(|s| !copy.iter().any(|o| o.at.abs_diff(s.at) < hz(SAME_S) && o.level_db > s.level_db));
        // Its own bands, over time, for the ends.
        let m = own[d][0];
        let tone = &prints[j][m * FEATURES + BANDS..(m + 1) * FEATURES];
        out.decay[d] = frames[m].power.chunks_exact(BANDS).map(|p| p.iter().zip(tone).map(|(p, t)| p * t).sum()).collect();
        out.strikes.extend(found);
    }
    out.strikes.sort_by_key(|s| (s.at, s.drum));
    out
}

/// The score under which a drum's hits are not kept.
fn cut_level(levels: &[f32]) -> f32 {
    let mut v = levels.to_vec();
    v.sort_by(f32::total_cmp);
    v.windows(2).filter(|w| w[1] - w[0] >= GAP_DB && (CUT_RANGE_DB.0..=CUT_RANGE_DB.1).contains(&(0.5 * (w[0] + w[1])))).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0]))).map_or(CUT_DB, |w| 0.5 * (w[0] + w[1]))
}

/// Where the hit heard around `near` begins in `x`: back from its loudest ms to where it was
/// still as quiet as before.
fn onset(x: &[f32], near: usize, fs: f32) -> usize {
    let block = (fs * 1e-3) as usize;
    let first = near.saturating_sub(30 * block);
    let e: Vec<f32> = (0..65).map(|b| x.get(first + b * block..first + (b + 1) * block).map_or(0.0, |s| s.iter().map(|v| v * v).sum::<f32>())).collect();
    let top = (5..e.len()).max_by(|a, b| e[*a].total_cmp(&e[*b])).unwrap_or(30);
    let quiet = e[top.saturating_sub(25)..=top].iter().copied().fold(f32::MAX, f32::min);
    let line = (4.0 * quiet).max(e[top] * 0.003).min(0.5 * e[top]);
    let mut b = top;
    while b > 0 && e[b] > line {
        b -= 1;
    }
    first + (b + 1).min(top) * block
}

/// How long one hit sounds, samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stretch {
    pub at: usize,
    /// It begins to fade, and is closed.
    pub until: usize,
    pub closed: usize,
}

/// Something landing at `at`, turned down to what rang before it: the gain, dB, every
/// [`DIP_STEP_S`].
#[derive(Clone, Debug, PartialEq)]
pub struct Dip {
    pub at: usize,
    pub db: Vec<f32>,
}

/// The gain that leaves a track its own hits, on the song's own samples. Read without allocating.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    /// (opens, open, begins to fade, closed), samples, in order, apart.
    pub open: Vec<[usize; 4]>,
    /// Turned down in between: (sample, gain), 1 at both ends of every dip.
    pub dips: Vec<(usize, f32)>,
}

impl Heard {
    /// How long `drum`, struck at `at`, sounds.
    pub fn stretch(&self, drum: usize, at: usize) -> Stretch {
        let s = |v: f32| (v * self.fs) as usize;
        let decay = self.decay.get(drum).map_or(&[][..], Vec::as_slice);
        let hop = self.hop.max(1);
        let first = at.saturating_sub(self.window / 2).div_ceil(hop);
        let most = s(HOLD_MAX_S) / hop;
        let part = &decay[first.min(decay.len())..(first + most).min(decay.len())];
        let top = (0..part.len().min(s(0.06) / hop)).max_by(|i, k| part[*i].total_cmp(&part[*k])).unwrap_or(0);
        let end = part.get(top).map(|t| t * 10f32.powf(-HOLD_DB / 10.0));
        let held = end.map_or(s(0.2), |end| part[top..].iter().position(|p| *p <= end).map_or(most, |i| i + top) * hop);
        let fade = (1.3 * held as f32).clamp(FADE_S.0 * self.fs, FADE_S.1 * self.fs) as usize;
        Stretch { at, until: at + held, closed: at + held + fade }
    }

    /// Everything that lands in `x` within `open` (from, to), turned down to what rang before it.
    /// (The drum's own hits too, for when one is not wanted: [`Curve::new`] leaves the wanted.)
    pub fn dips(&self, x: &[f32], open: &[(usize, usize)]) -> Vec<Dip> {
        let s = |v: f32| (v * self.fs) as usize;
        let rms = |from: usize, n: usize| x.get(from..(from + n).min(x.len())).filter(|p| !p.is_empty()).map_or(0.0, |p| (p.iter().map(|v| v * v).sum::<f32>() / p.len() as f32).sqrt());
        let step = s(DIP_STEP_S).max(1);
        let mut out: Vec<Dip> = Vec::new();
        for &e in &self.events {
            if !open.iter().any(|(from, to)| *from < e && e < *to) {
                continue;
            }
            let at = onset(x, e, self.fs);
            let ring = rms(at.saturating_sub(s(0.013)), s(0.011));
            if out.last().is_some_and(|d| at < d.at + s(0.02)) || ring <= 0.0 || rms(at, 2 * step).max(rms(at + step, 2 * step)) < DIP_FROM * ring {
                continue;
            }
            let mut db = Vec::new();
            let mut up = 0;
            for k in 0..s(DIP_MAX_S) / step {
                let g = (ring / rms((at + k * step).saturating_sub(step / 2), 2 * step).max(1e-9)).clamp(DIP_MOST, 1.0);
                up = if g > 0.9 { up + 1 } else { 0 };
                db.push(20.0 * g.log10());
                if up == 3 {
                    break;
                }
            }
            out.push(Dip { at, db });
        }
        out
    }

    /// The gain for `x`, a mic on `drum`, with its hits at `hits` (samples, in order).
    pub fn curve(&self, x: &[f32], drum: usize, hits: &[usize]) -> Curve {
        let hits: Vec<Stretch> = hits.iter().map(|at| self.stretch(drum, *at)).collect();
        let dips = self.dips(x, &hits.iter().map(|h| (h.at, h.closed)).collect::<Vec<_>>());
        Curve::new(&hits, &dips, 1.0, self.fs)
    }
}

impl Curve {
    /// `hits` (in order) sound; what else lands in them is turned down by `depth` times its dips.
    pub fn new(hits: &[Stretch], dips: &[Dip], depth: f32, fs: f32) -> Self {
        let s = |v: f32| (v * fs) as usize;
        let mut c = Self::default();
        for h in hits {
            let from = h.at.saturating_sub(s(EARLY_S));
            let (until, closed) = (h.until.max(from + s(OPEN_S)), h.closed.max(h.until + 1).max(from + s(OPEN_S) + 1));
            match c.open.last_mut() {
                // (Still open, or as good as.)
                Some(l) if from <= l[3] => {
                    l[2] = l[2].max(until);
                    l[3] = l[3].max(closed).max(l[2] + 1);
                }
                _ => c.open.push([from, from + s(OPEN_S).max(1), until.max(from + s(OPEN_S).max(1)), closed.max(from + s(OPEN_S).max(1) + 1)]),
            }
        }
        if depth <= 0.0 {
            return c;
        }
        let step = s(DIP_STEP_S).max(1);
        for d in dips {
            // A wanted hit's own first moments are never turned down.
            let k = hits.partition_point(|h| h.at <= d.at + s(0.012));
            if k > 0 && d.at < hits[k - 1].at + s(0.03) || !c.open.iter().any(|o| o[0] <= d.at && d.at < o[3]) {
                continue;
            }
            let next = hits.get(k).map_or(usize::MAX, |h| h.at.saturating_sub(s(EARLY_S)));
            let from = d.at.saturating_sub(s(0.003));
            if d.at + 2 * step > next {
                continue;
            }
            // (One dip in another's way: it goes on from where that one is.)
            let mut first = 1.0;
            while c.dips.last().is_some_and(|p| p.0 >= from) {
                first = c.dips.pop().map_or(1.0, |p| p.1).min(first);
            }
            let first = if c.dips.last().is_none_or(|p| p.1 >= 1.0) && first >= 1.0 { 1.0 } else { first };
            c.dips.push((from, first));
            let mut n = d.at;
            for db in &d.db {
                if n + 2 * step > next {
                    break;
                }
                c.dips.push((n, 10f32.powf(db * depth / 20.0)));
                n += step;
            }
            c.dips.push(((n + 2 * step).min(next).max(n), 1.0));
        }
        c
    }

    /// The gain at song samples `from..from + out.len()`. Allocation-free.
    pub fn fill(&self, from: i64, out: &mut [f32]) {
        let first = usize::try_from(from).unwrap_or(0);
        let mut i = self.open.partition_point(|s| s[3] <= first);
        let mut d = self.dips.partition_point(|p| p.0 <= first);
        for (k, g) in out.iter_mut().enumerate() {
            let Ok(n) = usize::try_from(from + k as i64) else {
                *g = 0.0;
                continue;
            };
            while self.open.get(i).is_some_and(|s| s[3] <= n) {
                i += 1;
            }
            while self.dips.get(d).is_some_and(|p| p.0 <= n) {
                d += 1;
            }
            let open = self.open.get(i).map_or(0.0, |s| shape(s, n));
            let dip = match (d.checked_sub(1).and_then(|p| self.dips.get(p)), self.dips.get(d)) {
                (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (n - a.0) as f32 / (b.0 - a.0) as f32,
                _ => 1.0,
            };
            *g = open * dip;
        }
    }
}

fn shape(s: &[usize; 4], n: usize) -> f32 {
    let ease = |t: f32| (t * std::f32::consts::FRAC_PI_2).sin().powi(2);
    if n < s[0] {
        0.0
    } else if n < s[1] {
        ease((n - s[0]) as f32 / (s[1] - s[0]) as f32)
    } else if n < s[2] {
        1.0
    } else {
        ease(1.0 - (n - s[2]) as f32 / (s[3] - s[2]) as f32)
    }
}
