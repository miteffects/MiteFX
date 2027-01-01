//! The spectral engine: per-frequency gain inside bands' ranges, on an [`Stft`]'s spectra. Shared
//! by the EQ's spectral compressor and, later, Mite Soothe and Mite DeEss (BLUEPRINT §6).
//!
//! **Detection reads the spectrum exactly as the analyzer shows it:** an [`Analyzer`] FFT of
//! [`ANALYZER_SIZE`] over the stage's input, read at the [`SPECTRUM_POINTS`] by the same
//! [`LogSpectrum`] (1/6-octave smoothing, 4.5 dB/oct tilt, dB rounding). Levels and thresholds are
//! therefore on the analyzer's scale, and what the band hears is what the plot draws.
//!
//! **Spectral compressor** (a dynamic band in compressor mode with spectral on): every point
//! has its own level envelope and runs the band's compressor curve, so only the frequencies that
//! get loud move. Its threshold is either a fixed level or **relative**: a number of dB above
//! the point's surroundings (the envelopes averaged in dB over 0.6 octave around it), which
//! catches what sticks out (a resonance, a ringing note) however loud the whole signal is,
//! soothe-style. Smoothing spreads each point's gain to its neighbours.
//!
//! The per-point gains, weighted by the band's region, are read onto the STFT's bins (averaged
//! where a bin spans several points, interpolated where points are sparser) and combine per bin
//! in the L/R basis (2×2 matrices for Mid and Side), so stereo placements work as everywhere
//! else. Allocation-free after [`SpectralBands::new`].
//!
//! **Without delay** ([`SpectralBands::process_live`]): the same gains, from a
//! detector that reads far finer than the analyzer shows ([`FINE_OCT`]: one ringing note, not its
//! neighbours too), but laid on the sound by a row of narrow bells ([`Bells`]) that follow them, so nothing waits for a
//! frame. The bells turn the phase a little where they move, as any EQ without delay does.

use realfft::num_complex::Complex;

use mite_core::Pages;

use crate::analyzer::{
    ANALYZER_SIZE, Analyzer, LogSpectrum, SPECTRUM_POINTS, spectrum_point_freq, spectrum_point_oct,
};
use crate::eq::{
    BandSettings, BandType, CURVE_SMOOTH_MS, Dynamics, FREQ_MAX, FREQ_MIN, Placement,
    RELATIVE_WIDTH_OCT, SMOOTHING_MAX_OCT,
};
use crate::filter::Analog;
use crate::stft::Stft;

/// Lowest level considered, dB (silence would otherwise be −∞).
const FLOOR_DB: f64 = -140.0;
/// Region weights below this (40 dB down) are outside the band; the rest are rescaled so the
/// weight still falls continuously to 0 at that edge.
const WEIGHT_MIN: f64 = 1e-2;
/// Gains below this, dB, have settled to nothing.
const GAIN_EPSILON_DB: f64 = 1e-6;
/// Detection runs every this many STFT frames.
const DETECT_EVERY_FRAMES: usize = 2;

/// The detected level each placement listens to, in `SpectralBands::levels` order.
fn level_index(p: Placement) -> usize {
    match p {
        Placement::Stereo => 0,
        Placement::Left => 1,
        Placement::Right => 2,
        Placement::Mid => 3,
        Placement::Side => 4,
    }
}

/// Per band, per spectrum point: the level envelope, the threshold it is compared with, the
/// gain applied (region-weighted), and the region weights; the points the band works on and the
/// STFT bins they reach; and its curve settings, eased.
struct BandState {
    level: Vec<f64>,
    threshold: Vec<f64>,
    gain: Vec<f64>,
    weight: Vec<f64>,
    weight_key: Option<(BandType, f64, f64)>,
    range: (usize, usize),
    bins: (usize, usize),
    /// Without delay, relative: how far each point stands out while the sound rings out, dB, as
    /// last seen; and for when that is, [`Ringing`].
    out: Vec<f64>,
    ringing: Ringing,
    /// The curve the band runs, eased towards its settings (threshold, relative threshold,
    /// ratio, range), so moving them glides instead of stepping; `None` until it first runs.
    curve: Option<[f64; 4]>,
}

/// How an STFT bin reads the per-point gains: between two points, or the mean of several.
#[derive(Clone, Copy)]
enum BinRead {
    Lerp(usize, f64),
    Mean(usize, usize),
}

/// Per-frequency processing for up to `bands` bands, on an STFT of `size` at `sample_rate`.
pub struct SpectralBands {
    sample_rate: f64,
    /// Seconds between frames, and between detections.
    frame_s: f64,
    detect_s: f64,
    frames: usize,
    /// The detector: the last `ANALYZER_SIZE` input samples per channel (a ring, newest at
    /// `write - 1`), a linear copy to analyse, power spectra, and the map onto the points.
    history: [Pages<f32>; 2],
    write: usize,
    signal: Pages<f32>,
    power: [Pages<f32>; 2],
    analyzer: Analyzer,
    spectrum: LogSpectrum,
    /// Per point and placement: the detected level (analyzer scale, dB), refreshed every
    /// detection for the placements in use.
    levels: [Vec<f32>; 5],
    states: Vec<BandState>,
    /// Nothing was processed yet (so in most instances): the detector's memory is untouched, and
    /// a reset leaves it so.
    unused: bool,
    target: Vec<f64>,
    /// Running sums over the points (of envelopes for relative thresholds, then of targets for
    /// smoothing).
    sum: Vec<f64>,
    /// Per STFT bin: its frequency and how it reads the points.
    freqs: Vec<f64>,
    reads: Vec<BinRead>,
    /// Per bin: the Stereo/Left/Right bands' summed gains per channel (dB), and the Mid/Side
    /// bands' combined 2×2 gain matrix (`[ll, lr, rl, rr]`, L/R basis).
    diag_db: [Vec<f64>; 2],
    matrix: Vec<[f64; 4]>,
    /// For displays: each band's strongest gain this frame (dB, signed), and the sum of every
    /// band's gain per bin (dB, each in its own placement).
    band_peak: Vec<f64>,
    total_db: Vec<f32>,
    /// Without delay: the samples until the next frame, and the bells.
    live: bool,
    live_left: usize,
    bells: Bells,
    /// What the detector reads with then: one note, not what lies around it too.
    fine: LogSpectrum,
}

/// Without delay the detector smooths over this much, octaves.
const FINE_OCT: f64 = 1.0 / 24.0;
/// A hit smears the detector's spectrum for as long as it lies in its window: what rings shows only
/// after it. So that is when it is looked for, and it is remembered for the next hit, which then
/// has it from its first sample.
#[derive(Clone, Copy)]
struct Ringing {
    was_db: f64,
    top_db: f64,
    /// Since the last rise, s.
    since_s: f64,
}

/// A rise, dB from one detection to the next; how much of the detector's window has to be past it;
/// how far down the sound is still one, dB, and how fast a loud moment is forgotten, dB/s.
const RISE_DB: f64 = 1.0;
const PAST: f64 = 0.8;
const DEEP_DB: f64 = 45.0;
const FORGET_DB_S: f64 = 6.0;

impl Default for Ringing {
    fn default() -> Self {
        Self { was_db: FLOOR_DB, top_db: FLOOR_DB, since_s: 0.0 }
    }
}

impl Ringing {
    /// Whether it does, the band at `db` now, `dt` after the last time.
    fn now(&mut self, db: f64, dt: f64, window_s: f64) -> bool {
        self.since_s = if db > self.was_db + RISE_DB { 0.0 } else { self.since_s + dt };
        self.was_db = db;
        self.top_db = (self.top_db - FORGET_DB_S * dt).max(db);
        self.since_s >= PAST * window_s && db > self.top_db - DEEP_DB && db > FLOOR_DB + 20.0
    }
}

/// The bells stand at every this many points (about a thirteenth of an octave apart).
const BELL_STEP: usize = 2;
const BELLS: usize = SPECTRUM_POINTS.div_ceil(BELL_STEP);
const BELL_Q: f64 = 10.0;
/// Their gains move this often, samples, and with this time constant, ms.
const BELL_CHUNK: usize = 32;
const BELL_EASE_MS: f64 = 6.0;
/// How far a bell reaches, in bells, when what its neighbours add is taken into account; and how
/// often that is gone over.
const BELL_REACH: usize = 8;
const BELL_ROUNDS: usize = 12;
/// A bell this far down is at rest, dB.
const BELL_REST_DB: f64 = 1e-3;
/// What the bells work on: left, right, then middle and side.
const LANES: usize = 4;

/// One bell on one lane: its gain now and where it goes, dB, and its filter's memory.
#[derive(Clone, Copy, Default)]
struct BellState {
    now: f64,
    goal: f64,
    ic: [f64; 2],
    /// The filter now (a1, a2, a3, m), and how it moves with every sample of this piece.
    c: [f64; 4],
    step: [f64; 4],
    on: bool,
}

/// A row of bells that draws any curve of gains over frequency, with no delay.
struct Bells {
    /// Each bell's `tan(π f / fs)`; 0 where it would stand too near half the sample rate.
    g: Vec<f64>,
    lanes: [Vec<BellState>; LANES],
    /// The bells that do anything, per lane (from, to).
    at_work: [(usize, usize); LANES],
    /// How much of a bell's gain is left this many bells away.
    share: [f64; BELL_REACH + 1],
    want: Vec<f64>,
    reached: Vec<f64>,
    ease: f64,
}

impl Bells {
    fn new(sample_rate: f64) -> Self {
        let g = (0..BELLS).map(|i| spectrum_point_freq(i * BELL_STEP)).map(|f| if f < 0.45 * sample_rate { (std::f64::consts::PI * f / sample_rate).tan() } else { 0.0 }).collect();
        let step = BELL_STEP as f64 * spectrum_point_oct();
        let share = std::array::from_fn(|d| {
            let x = (d as f64 * step).exp2();
            1.0 / (1.0 + (BELL_Q * (x - 1.0 / x)).powi(2))
        });
        Self {
            g,
            lanes: std::array::from_fn(|_| vec![BellState::default(); BELLS]),
            at_work: [(1, 0); LANES],
            share,
            want: vec![0.0; BELLS],
            reached: vec![0.0; BELLS],
            ease: 1.0 - (-(BELL_CHUNK as f64) * 1000.0 / sample_rate / BELL_EASE_MS).exp(),
        }
    }

    fn reset(&mut self) {
        for lane in &mut self.lanes {
            lane.fill(BellState::default());
        }
        self.at_work = [(1, 0); LANES];
    }

    /// Lane `lane` is to follow `want`: each bell gets what its neighbours do not already add.
    fn follow(&mut self, lane: usize) {
        let most = self.want.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let bells = &mut self.lanes[lane];
        bells.iter_mut().for_each(|b| b.goal = 0.0);
        let (from, to) = self.at_work[lane];
        if most < BELL_REST_DB {
            return;
        }
        let first = self.want.iter().position(|v| *v != 0.0).unwrap_or(0);
        let last = self.want.iter().rposition(|v| *v != 0.0).unwrap_or(0);
        // (The sum of what reaches a bell, if all stand alike: the step that is safe.)
        let step = 1.4 / (1.0 + 2.0 * self.share[1..].iter().sum::<f64>());
        for _ in 0..BELL_ROUNDS {
            for i in first..=last {
                let (a, z) = (i.saturating_sub(BELL_REACH).max(first), (i + BELL_REACH).min(last));
                self.reached[i] = (a..=z).map(|k| bells[k].goal * self.share[i.abs_diff(k)]).sum();
            }
            for i in first..=last {
                bells[i].goal = (bells[i].goal + step * (self.want[i] - self.reached[i])).clamp(-most, most);
            }
        }
        self.at_work[lane] = if from > to { (first, last) } else { (from.min(first), to.max(last)) };
    }

    fn busy(&self, lane: usize) -> bool {
        self.at_work[lane].0 <= self.at_work[lane].1
    }

    /// The next piece of [`BELL_CHUNK`] samples begins: each bell a little further on its way.
    fn steer(&mut self, lane: usize) {
        let (from, to) = self.at_work[lane];
        let (mut first, mut last) = (usize::MAX, 0);
        for (i, b) in self.lanes[lane].iter_mut().enumerate().take((to + 1).max(from)).skip(from) {
            let g = self.g[i];
            b.now += (b.goal - b.now) * self.ease;
            if g == 0.0 || (b.goal == 0.0 && b.now.abs() < BELL_REST_DB) {
                *b = BellState::default();
                continue;
            }
            (first, last) = (first.min(i), i);
            // (A bell as a state variable filter: its gain may move at any time.)
            let a = db_to_lin(0.5 * b.now);
            let k = 1.0 / (BELL_Q * a);
            let a1 = 1.0 / (1.0 + g * (g + k));
            let goes = [a1, g * a1, g * g * a1, k * (a * a - 1.0)];
            if !std::mem::replace(&mut b.on, true) {
                b.c = [goes[0], goes[1], goes[2], 0.0];
            }
            b.step = std::array::from_fn(|i| (goes[i] - b.c[i]) / BELL_CHUNK as f64);
        }
        self.at_work[lane] = if first <= last { (first, last) } else { (1, 0) };
    }

    /// Lane `lane` over `x`, at most the rest of this piece.
    fn run(&mut self, lane: usize, x: &mut [f32]) {
        let (from, to) = self.at_work[lane];
        for b in self.lanes[lane].iter_mut().take((to + 1).max(from)).skip(from).filter(|b| b.on) {
            let (mut c, [mut s1, mut s2]) = (b.c, b.ic);
            for v in x.iter_mut() {
                c.iter_mut().zip(&b.step).for_each(|(c, s)| *c += s);
                let v0 = f64::from(*v);
                let v3 = v0 - s2;
                let v1 = c[0] * s1 + c[1] * v3;
                let v2 = s2 + c[1] * s1 + c[2] * v3;
                s1 = 2.0 * v1 - s1;
                s2 = 2.0 * v2 - s2;
                *v = (v0 + c[3] * v1) as f32;
            }
            b.c = c;
            b.ic = [if s1.abs() < 1e-20 { 0.0 } else { s1 }, if s2.abs() < 1e-20 { 0.0 } else { s2 }];
        }
    }
}

/// Fractional point index of `f`.
fn point_pos(f: f64) -> f64 {
    (f / FREQ_MIN).max(1e-9).ln() / (FREQ_MAX / FREQ_MIN).ln() * (SPECTRUM_POINTS - 1) as f64
}

impl SpectralBands {
    /// Allocates for `bands` bands, `size`-sample STFT frames every `size / 4` samples.
    pub fn new(bands: usize, size: usize, sample_rate: f64) -> Self {
        let bins = size / 2 + 1;
        let points = || vec![0.0; SPECTRUM_POINTS];
        let last = (SPECTRUM_POINTS - 1) as f64;
        let bin_hz = sample_rate / size as f64;
        let freqs: Vec<f64> = (0..bins).map(|k| k as f64 * bin_hz).collect();
        let reads = freqs
            .iter()
            .map(|&f| {
                let (a, b) = (
                    point_pos(f - 0.5 * bin_hz).max(0.0).ceil(),
                    point_pos(f + 0.5 * bin_hz).min(last).floor(),
                );
                if f > 0.0 && b >= a + 1.0 {
                    BinRead::Mean(a as usize, b as usize)
                } else {
                    let pos = point_pos(f).clamp(0.0, last);
                    let p = (pos.floor() as usize).min(SPECTRUM_POINTS - 2);
                    BinRead::Lerp(p, pos - p as f64)
                }
            })
            .collect();
        let frame_s = (size / 4) as f64 / sample_rate;
        Self {
            sample_rate,
            frame_s,
            detect_s: DETECT_EVERY_FRAMES as f64 * frame_s,
            frames: 0,
            history: std::array::from_fn(|_| Pages::zeros(ANALYZER_SIZE)),
            write: 0,
            signal: Pages::zeros(ANALYZER_SIZE),
            power: std::array::from_fn(|_| Pages::zeros(ANALYZER_SIZE / 2 + 1)),
            analyzer: Analyzer::new(ANALYZER_SIZE),
            spectrum: LogSpectrum::new(ANALYZER_SIZE, sample_rate),
            levels: std::array::from_fn(|_| vec![FLOOR_DB as f32; SPECTRUM_POINTS]),
            states: (0..bands)
                .map(|_| BandState {
                    level: vec![FLOOR_DB; SPECTRUM_POINTS],
                    threshold: vec![FLOOR_DB; SPECTRUM_POINTS],
                    gain: points(),
                    weight: points(),
                    weight_key: None,
                    range: (1, 0),
                    bins: (1, 0),
                    out: points(),
                    ringing: Ringing::default(),
                    curve: None,
                })
                .collect(),
            unused: true,
            target: points(),
            sum: vec![0.0; SPECTRUM_POINTS + 1],
            freqs,
            reads,
            diag_db: [vec![0.0; bins], vec![0.0; bins]],
            matrix: vec![[1.0, 0.0, 0.0, 1.0]; bins],
            band_peak: vec![0.0; bands],
            total_db: vec![0.0; bins],
            live: false,
            live_left: 0,
            fine: LogSpectrum::smoothed(ANALYZER_SIZE, sample_rate, FINE_OCT),
            bells: Bells::new(sample_rate),
        }
    }

    /// Clears the detector, envelopes and gains. Allocation-free.
    pub fn reset(&mut self) {
        self.frames = 0;
        if self.unused {
            return;
        }
        for h in &mut self.history {
            h.fill(0.0);
        }
        for l in &mut self.levels {
            l.fill(FLOOR_DB as f32);
        }
        for s in &mut self.states {
            s.level.fill(FLOOR_DB);
            s.gain.fill(0.0);
            s.out.fill(0.0);
            s.ringing = Ringing::default();
            s.curve = None;
        }
        self.band_peak.fill(0.0);
        self.total_db.fill(0.0);
        self.live_left = 0;
        self.bells.reset();
    }

    /// Runs a stereo buffer through `stft` for `bands`: the detector hears each hop just before
    /// the STFT takes it in. Allocation-free.
    pub fn process(
        &mut self,
        stft: &mut Stft,
        left: &mut [f32],
        right: &mut [f32],
        bands: &[BandSettings],
    ) {
        self.unused = false;
        self.live = false;
        let hop = stft.hop();
        for (l, r) in left.chunks_mut(hop).zip(right.chunks_mut(hop)) {
            self.listen(l, r);
            stft.process(l, r, &mut |x, y| self.process_frame(x, y, bands));
        }
    }

    /// The same without delay: what the bands would do per frequency, done by bells. Allocation-free.
    pub fn process_live(&mut self, left: &mut [f32], right: &mut [f32], bands: &[BandSettings]) {
        self.unused = false;
        self.live = true;
        let hop = ((self.frame_s * self.sample_rate).round() as usize).next_multiple_of(BELL_CHUNK);
        let len = left.len().min(right.len());
        let mut at = 0;
        while at < len {
            if self.live_left == 0 {
                self.advance(bands);
                self.follow(bands);
                self.live_left = hop;
            }
            let piece = self.live_left % BELL_CHUNK;
            if piece == 0 {
                (0..LANES).for_each(|lane| self.bells.steer(lane));
            }
            let n = if piece == 0 { BELL_CHUNK } else { piece }.min(len - at);
            let (l, r) = (&mut left[at..at + n], &mut right[at..at + n]);
            self.listen(l, r);
            self.bells.run(0, l);
            self.bells.run(1, r);
            if self.bells.busy(2) || self.bells.busy(3) {
                let (mut m, mut s) = ([0.0f32; BELL_CHUNK], [0.0f32; BELL_CHUNK]);
                for i in 0..n {
                    (m[i], s[i]) = (0.5 * (l[i] + r[i]), 0.5 * (l[i] - r[i]));
                }
                self.bells.run(2, &mut m[..n]);
                self.bells.run(3, &mut s[..n]);
                for i in 0..n {
                    (l[i], r[i]) = (m[i] + s[i], m[i] - s[i]);
                }
            }
            self.live_left -= n;
            at += n;
        }
    }

    /// Where the bells go for the gains the bands have now.
    fn follow(&mut self, bands: &[BandSettings]) {
        for lane in 0..LANES {
            self.bells.want.fill(0.0);
            let mut any = false;
            for (s, state) in bands.iter().zip(&self.states).filter(|(s, _)| s.uses_spectrum()) {
                let on = match s.placement {
                    Placement::Stereo => lane < 2,
                    Placement::Left => lane == 0,
                    Placement::Right => lane == 1,
                    Placement::Mid => lane == 2,
                    Placement::Side => lane == 3,
                };
                if on {
                    any = true;
                    self.bells.want.iter_mut().zip(state.gain.iter().step_by(BELL_STEP)).for_each(|(w, g)| *w += g);
                }
            }
            if any || self.bells.busy(lane) {
                self.bells.follow(lane);
            }
        }
    }

    /// Adds input samples to the detector's history.
    fn listen(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            self.history[0][self.write] = l;
            self.history[1][self.write] = r;
            self.write = (self.write + 1) % ANALYZER_SIZE;
        }
    }

    /// Band `b`'s per-point level envelope and the threshold it is compared with (both on the
    /// analyzer's scale, dB) and the gain it applies per point (dB), for displays. Points are
    /// [`spectrum_point_freq`].
    pub fn band_points(&self, b: usize) -> (&[f64], &[f64], &[f64]) {
        let s = &self.states[b];
        (&s.level, &s.threshold, &s.gain)
    }

    /// The gain band `b` applies at STFT bin `k`, dB.
    pub fn band_bin_gain(&self, b: usize, k: usize) -> f64 {
        read(&self.states[b].gain, self.reads[k])
    }

    /// The frequency of each STFT bin, Hz.
    pub fn freqs(&self) -> &[f64] {
        &self.freqs
    }

    /// Each band's strongest gain in the last frame, dB (signed; 0 for bands not using it).
    pub fn band_peaks(&self) -> &[f64] {
        &self.band_peak
    }

    /// The summed gain per bin in the last frame, dB, and each bin's frequency.
    pub fn total_db(&self) -> (&[f32], &[f64]) {
        (&self.total_db, &self.freqs)
    }

    /// Processes one frame's spectra in place for `bands` (the settings, indexed like the state).
    /// Allocation-free. Runs through [`Self::process`], which feeds the detector.
    ///
    /// Stereo, Left and Right bands are diagonal in L/R and commute, so they add up in dB; Mid
    /// and Side bands combine as matrices, applied after them.
    fn process_frame(
        &mut self,
        left: &mut [Complex<f64>],
        right: &mut [Complex<f64>],
        bands: &[BandSettings],
    ) {
        let matrices = self.advance(bands);
        for (k, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let (dl, dr) = (self.diag_db[0][k], self.diag_db[1][k]);
            let (gl, gr) = (
                if dl == 0.0 { 1.0 } else { db_to_lin(dl) },
                if dr == 0.0 { 1.0 } else { db_to_lin(dr) },
            );
            if matrices {
                let m = self.matrix[k];
                let (a, c) = (*l * gl, *r * gr);
                *l = a * m[0] + c * m[1];
                *r = a * m[2] + c * m[3];
            } else {
                *l *= gl;
                *r *= gr;
            }
        }
    }

    /// One frame further: what each band does per frequency now. Whether there are Mid or Side
    /// bands among them (`matrix` then holds).
    fn advance(&mut self, bands: &[BandSettings]) -> bool {
        let bands = &bands[..bands.len().min(self.states.len())];
        let detect = self.frames % DETECT_EVERY_FRAMES == 0;
        self.frames = self.frames.wrapping_add(1);
        if detect {
            let mut needed = [false; 5];
            for s in bands.iter().filter(|s| s.uses_spectrum()) {
                needed[level_index(s.placement)] = true;
            }
            self.measure(needed);
        }
        for d in &mut self.diag_db {
            d.fill(0.0);
        }
        self.total_db.fill(0.0);
        let mut matrices = false;
        for (b, s) in bands.iter().enumerate() {
            if !s.uses_spectrum() {
                self.band_peak[b] = 0.0;
                let state = &mut self.states[b];
                if state.curve.is_some() {
                    state.out.fill(0.0);
                    state.ringing = Ringing::default();
                    state.gain.fill(0.0);
                    state.level.fill(FLOOR_DB);
                    state.threshold.fill(FLOOR_DB);
                    state.curve = None;
                }
                continue;
            }
            self.update_weights(b, s);
            let d = self.eased_curve(b, &s.dynamics);
            self.compressor_targets(b, level_index(s.placement), &d, detect);
            let state = &mut self.states[b];
            let mut peak = 0.0f64;
            for (g, (&t, &w)) in state
                .gain
                .iter_mut()
                .zip(self.target.iter().zip(&state.weight))
            {
                *g = t * w;
                if g.abs() < GAIN_EPSILON_DB {
                    *g = 0.0;
                } else if g.abs() > peak.abs() {
                    peak = *g;
                }
            }
            self.band_peak[b] = peak;
            if peak == 0.0 {
                continue;
            }
            let (lo, hi) = state.bins;
            for k in lo..=hi {
                let g = read(&state.gain, self.reads[k]);
                if g.abs() < GAIN_EPSILON_DB {
                    continue;
                }
                self.total_db[k] += g as f32;
                match s.placement {
                    Placement::Stereo => {
                        self.diag_db[0][k] += g;
                        self.diag_db[1][k] += g;
                    }
                    Placement::Left => self.diag_db[0][k] += g,
                    Placement::Right => self.diag_db[1][k] += g,
                    Placement::Mid | Placement::Side => {
                        if !matrices {
                            matrices = true;
                            self.matrix.fill([1.0, 0.0, 0.0, 1.0]);
                        }
                        let m = band_matrix(s.placement, db_to_lin(g));
                        let acc = self.matrix[k];
                        self.matrix[k] = [
                            m[0] * acc[0] + m[1] * acc[2],
                            m[0] * acc[1] + m[1] * acc[3],
                            m[2] * acc[0] + m[3] * acc[2],
                            m[2] * acc[1] + m[3] * acc[3],
                        ];
                    }
                }
            }
        }
        matrices
    }

    /// Detected levels per point (the analyzer's reading) for the placements in use: Stereo the
    /// louder of the two channels per bin, Mid and Side their own signals.
    fn measure(&mut self, needed: [bool; 5]) {
        let spectrum = if self.live { &self.fine } else { &self.spectrum };
        let n = ANALYZER_SIZE;
        let (newer, older) = (n - self.write, self.write);
        let analyse = |signal: &mut [f32],
                       history: &[Pages<f32>; 2],
                       f: &dyn Fn(f32, f32) -> f32,
                       out: &mut [f32],
                       analyzer: &mut Analyzer| {
            // Oldest first: the ring from `write` on, then up to it.
            for (i, x) in signal.iter_mut().enumerate() {
                let k = if i < newer { older + i } else { i - newer };
                *x = f(history[0][k], history[1][k]);
            }
            analyzer.analyze_power(signal, out);
        };
        let [pl, pr] = &mut self.power;
        let channels = needed[0] || needed[1] || needed[2];
        if channels {
            analyse(
                &mut self.signal,
                &self.history,
                &|l, _| l,
                pl,
                &mut self.analyzer,
            );
            if needed[1] {
                spectrum.read(pl, &mut self.levels[1]);
            }
            analyse(
                &mut self.signal,
                &self.history,
                &|_, r| r,
                pr,
                &mut self.analyzer,
            );
            if needed[2] {
                spectrum.read(pr, &mut self.levels[2]);
            }
            if needed[0] {
                for (a, &b) in pl.iter_mut().zip(pr.iter()) {
                    *a = a.max(b);
                }
                spectrum.read(pl, &mut self.levels[0]);
            }
        }
        if needed[3] {
            analyse(
                &mut self.signal,
                &self.history,
                &|l, r| 0.5 * (l + r),
                pl,
                &mut self.analyzer,
            );
            spectrum.read(pl, &mut self.levels[3]);
        }
        if needed[4] {
            analyse(
                &mut self.signal,
                &self.history,
                &|l, r| 0.5 * (l - r),
                pl,
                &mut self.analyzer,
            );
            spectrum.read(pl, &mut self.levels[4]);
        }
    }

    /// Recomputes a band's region weights, its points and the bins they reach when its type,
    /// frequency or Q moved.
    fn update_weights(&mut self, b: usize, s: &BandSettings) {
        let key = (s.kind, s.freq, s.q);
        let state = &mut self.states[b];
        if state.weight_key == Some(key) {
            return;
        }
        state.weight_key = Some(key);
        let mut range = (usize::MAX, 0);
        for (i, w) in state.weight.iter_mut().enumerate() {
            *w = weight(s, spectrum_point_freq(i));
            if *w > 0.0 {
                range = (range.0.min(i), range.1.max(i));
            }
        }
        state.range = if range.0 <= range.1 { range } else { (1, 0) };
        let mut bins = (usize::MAX, 0);
        for (k, r) in self.reads.iter().enumerate() {
            let (a, z) = match *r {
                BinRead::Lerp(p, _) => (p, p + 1),
                BinRead::Mean(a, z) => (a, z),
            };
            if z >= range.0 && a <= range.1 {
                bins = (bins.0.min(k), bins.1.max(k));
            }
        }
        state.bins = if bins.0 <= bins.1 { bins } else { (1, 0) };
    }

    /// Band `b`'s dynamics with the curve eased one frame towards `d`'s settings.
    fn eased_curve(&mut self, b: usize, d: &Dynamics) -> Dynamics {
        let goal = [d.threshold_db, d.relative_db, d.ratio, d.range_db];
        let k = 1.0 - (-self.frame_s * 1000.0 / CURVE_SMOOTH_MS).exp();
        let curve = self.states[b].curve.get_or_insert(goal);
        for (c, g) in curve.iter_mut().zip(goal) {
            *c += (g - *c) * k;
            if (g - *c).abs() < 1e-3 {
                *c = g;
            }
        }
        let [threshold_db, relative_db, ratio, range_db] = *curve;
        Dynamics {
            threshold_db,
            relative_db,
            ratio,
            range_db,
            ..*d
        }
    }

    /// Spectral compressor: each point's level envelope (advanced on detection frames) through
    /// the band's compressor curve, its threshold fixed or relative to the point's surroundings,
    /// into `target` (before the region weights).
    fn compressor_targets(&mut self, b: usize, levels: usize, d: &Dynamics, detect: bool) {
        let state = &mut self.states[b];
        if detect {
            let coeff = |ms: f64| 1.0 - (-self.detect_s * 1000.0 / ms.max(0.1)).exp();
            let (attack, release) = (coeff(d.attack_ms), coeff(d.release_ms));
            for (env, &lvl) in state.level.iter_mut().zip(&self.levels[levels]) {
                let lvl = f64::from(lvl).max(FLOOR_DB);
                *env += if lvl > *env { attack } else { release } * (lvl - *env);
            }
        }
        if d.relative {
            // Each point against its surroundings: the envelopes (not the raw levels, so both
            // carry the same attack/release bias) averaged in dB over 0.6 octave around it.
            // The curve then has its threshold at `relative_db` over them.
            prefix(&state.level, &mut self.sum);
            let relative = Dynamics {
                threshold_db: d.relative_db,
                ..*d
            };
            let half = 0.5 * RELATIVE_WIDTH_OCT / spectrum_point_oct();
            if self.live {
                let (from, to) = state.range;
                if detect && from <= to {
                    for (v, l) in self.target.iter_mut().zip(&self.levels[levels]) {
                        *v = f64::from(*l).max(FLOOR_DB);
                    }
                    let mean = self.target[from..=to].iter().sum::<f64>() / (to - from + 1) as f64;
                    if state.ringing.now(mean, self.detect_s, ANALYZER_SIZE as f64 / self.sample_rate) {
                        prefix(&self.target, &mut self.sum);
                        let coeff = |ms: f64| 1.0 - (-self.detect_s * 1000.0 / ms.max(0.1)).exp();
                        let (attack, release) = (coeff(d.attack_ms), coeff(d.release_ms));
                        for i in 0..SPECTRUM_POINTS {
                            let out = (self.target[i] - window_mean(&self.sum, i, half)).max(0.0);
                            state.out[i] += if out > state.out[i] { attack } else { release } * (out - state.out[i]);
                        }
                    }
                    prefix(&state.level, &mut self.sum);
                }
            }
            for i in 0..SPECTRUM_POINTS {
                let around = window_mean(&self.sum, i, half);
                state.threshold[i] = around + d.relative_db;
                self.target[i] = relative.gain_db(if self.live { state.out[i] } else { state.level[i] - around });
            }
        } else {
            for i in 0..SPECTRUM_POINTS {
                state.threshold[i] = d.threshold_db;
                self.target[i] = d.gain_db(state.level[i]);
            }
        }
        // Smoothing: each point's gain becomes the average over a window of up to half an
        // octave around it, so neighbours move together.
        let half = 0.5 * SMOOTHING_MAX_OCT * d.smoothing.clamp(0.0, 1.0) / spectrum_point_oct();
        if half > 1e-6 {
            prefix(&self.target, &mut self.sum);
            for i in 0..SPECTRUM_POINTS {
                self.target[i] = window_mean(&self.sum, i, half);
            }
        }
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }
}

/// `sum[i]` = the sum of `v[..i]`.
fn prefix(v: &[f64], sum: &mut [f64]) {
    sum[0] = 0.0;
    for (i, &x) in v.iter().enumerate() {
        sum[i + 1] = sum[i] + x;
    }
}

/// The mean of the values (given as prefix sums) within `half` points of `i`, the window's two
/// edge points weighted by how far it reaches into them (so a widening window grows smoothly),
/// clipped to the ends.
fn window_mean(sum: &[f64], i: usize, half: f64) -> f64 {
    let n = sum.len() - 1;
    let whole = half.floor() as usize;
    let frac = half - whole as f64;
    let (a, z) = (i.saturating_sub(whole), (i + whole).min(n - 1));
    let mut total = sum[z + 1] - sum[a];
    let mut count = (z + 1 - a) as f64;
    if frac > 0.0 {
        if a > 0 {
            total += frac * (sum[a] - sum[a - 1]);
            count += frac;
        }
        if z + 1 < n {
            total += frac * (sum[z + 2] - sum[z + 1]);
            count += frac;
        }
    }
    total / count
}

/// A bin's gain from the per-point gains.
fn read(gain: &[f64], r: BinRead) -> f64 {
    match r {
        BinRead::Lerp(p, t) => gain[p] + (gain[p + 1] - gain[p]) * t,
        BinRead::Mean(a, z) => gain[a..=z].iter().sum::<f64>() / (z + 1 - a) as f64,
    }
}

fn db_to_lin(db: f64) -> f64 {
    (db * (std::f64::consts::LN_10 / 20.0)).exp()
}

/// One band's real gain matrix for a linear gain `g`.
fn band_matrix(placement: Placement, g: f64) -> [f64; 4] {
    let (sum, diff) = (0.5 * (g + 1.0), 0.5 * (g - 1.0));
    match placement {
        Placement::Stereo => [g, 0.0, 0.0, g],
        Placement::Left => [g, 0.0, 0.0, 1.0],
        Placement::Right => [1.0, 0.0, 0.0, g],
        Placement::Mid => [sum, diff, diff, sum],
        Placement::Side => [sum, -diff, -diff, sum],
    }
}

/// How much of a band's per-frequency gain the engine applies at `f` (0…1): its [`region`], cut
/// off at 40 dB down and rescaled so it still falls continuously to 0 there.
pub fn weight(s: &BandSettings, f: f64) -> f64 {
    ((region(s, f) - WEIGHT_MIN) / (1.0 - WEIGHT_MIN)).max(0.0)
}

/// The shape of a band's range at `f` (0…1). Bells, notches and band passes use a band-pass
/// around their frequency at their Q; shelves a low- or high-pass at their frequency; a tilt the
/// whole spectrum. It is the filter's power, not its amplitude: that is how a bell's own gain
/// spreads over frequency, so the band works where its curve does (an amplitude skirt falls only
/// 6 dB/oct and reached frequencies the bell leaves alone).
pub fn region(s: &BandSettings, f: f64) -> f64 {
    let x = f / s.freq.clamp(FREQ_MIN, FREQ_MAX);
    let q = s.q.clamp(0.025, 40.0);
    let proto = match s.kind {
        BandType::Bell | BandType::Notch | BandType::BandPass => {
            Analog::second(0.0, 1.0 / q, 0.0, 1.0, 1.0 / q, 1.0)
        }
        BandType::LowShelf | BandType::LowCut => {
            Analog::second(0.0, 0.0, 1.0, 1.0, std::f64::consts::SQRT_2, 1.0)
        }
        BandType::HighShelf | BandType::HighCut => {
            Analog::second(1.0, 0.0, 0.0, 1.0, std::f64::consts::SQRT_2, 1.0)
        }
        BandType::TiltShelf | BandType::FlatTilt | BandType::AllPass => return 1.0,
    };
    proto.magnitude_sq(x).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::DynamicsMode;

    const FS: f64 = 48_000.0;
    const SIZE: usize = 1024;

    fn noise(n: usize, seed: u32, amp: f64) -> Vec<f64> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s as f64 / u32::MAX as f64 - 0.5) * 2.0 * amp
            })
            .collect()
    }

    fn tone(n: usize, freq: f64, amp: f64) -> Vec<f64> {
        (0..n)
            .map(|i| amp * (2.0 * std::f64::consts::PI * freq * i as f64 / FS).sin())
            .collect()
    }

    fn mix(parts: &[&[f64]]) -> Vec<f32> {
        (0..parts[0].len())
            .map(|i| parts.iter().map(|p| p[i]).sum::<f64>() as f32)
            .collect()
    }

    /// Runs stereo input through an STFT with `bands`.
    fn run(l: &[f32], r: &[f32], bands: &[BandSettings]) -> (Vec<f32>, Vec<f32>) {
        let mut stft = Stft::new(SIZE);
        let mut engine = SpectralBands::new(bands.len(), SIZE, FS);
        let (mut l, mut r) = (l.to_vec(), r.to_vec());
        for (a, b) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            engine.process(&mut stft, a, b, bands);
        }
        (l, r)
    }

    /// Amplitude of the `freq` component in `x` (the second half, after things settle).
    fn amplitude(x: &[f32], freq: f64) -> f64 {
        let x = &x[x.len() / 2..];
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let p = 2.0 * std::f64::consts::PI * freq * i as f64 / FS;
            re += f64::from(v) * p.cos();
            im += f64::from(v) * p.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    fn rms(x: &[f32]) -> f64 {
        let x = &x[x.len() / 2..];
        (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    /// A relative spectral compressor: cuts what sticks out more than 6 dB over its surroundings
    /// back towards them (ratio 10), by up to 12 dB.
    fn relative_band(freq: f64, q: f64) -> BandSettings {
        let mut band = BandSettings {
            enabled: true,
            kind: BandType::Bell,
            freq,
            q,
            ..Default::default()
        };
        band.dynamics = Dynamics {
            enabled: true,
            spectral: true,
            relative: true,
            relative_db: 6.0,
            ratio: 10.0,
            range_db: -12.0,
            ..Dynamics::default()
        };
        band
    }

    #[test]
    fn relative_mode_cuts_a_tone_that_sticks_out_and_leaves_the_noise() {
        let n = 96_000;
        let (hiss, ring) = (noise(n, 1, 0.05), tone(n, 2_000.0, 0.3));
        let input = mix(&[&hiss, &ring]);
        let band = relative_band(2_000.0, 0.3);
        let (out, _) = run(&input, &input, &[band]);
        let cut = 20.0 * (amplitude(&out, 2_000.0) / amplitude(&input, 2_000.0)).log10();
        assert!(cut < -6.0, "the ringing tone only moved {cut:.2} dB");
        // The noise around it barely changes: measure without the tone.
        let (quiet, _) = run(&mix(&[&hiss]), &mix(&[&hiss]), &[band]);
        let noise_change = 20.0 * (rms(&quiet) / rms(&mix(&[&hiss]))).log10();
        assert!(
            noise_change.abs() < 1.0,
            "plain noise changed by {noise_change:.2} dB"
        );
    }

    #[test]
    fn the_spectral_compressor_moves_only_the_loud_bins() {
        let n = 96_000;
        let (loud, soft) = (tone(n, 1_500.0, 0.5), tone(n, 3_000.0, 0.003));
        let input = mix(&[&loud, &soft]);
        let mut band = BandSettings {
            enabled: true,
            kind: BandType::Bell,
            freq: 2_000.0,
            q: 0.3,
            ..Default::default()
        };
        band.dynamics = Dynamics {
            enabled: true,
            mode: DynamicsMode::Compressor,
            spectral: true,
            threshold_db: -45.0,
            ratio: 4.0,
            range_db: -12.0,
            ..Dynamics::default()
        };
        let (out, _) = run(&input, &input, &[band]);
        let loud_cut = 20.0 * (amplitude(&out, 1_500.0) / amplitude(&input, 1_500.0)).log10();
        let soft_cut = 20.0 * (amplitude(&out, 3_000.0) / amplitude(&input, 3_000.0)).log10();
        assert!(loud_cut < -6.0, "loud tone moved {loud_cut:.2} dB");
        assert!(soft_cut.abs() < 0.5, "quiet tone moved {soft_cut:.2} dB");
    }

    #[test]
    fn moving_the_threshold_glides_the_cut_instead_of_stepping() {
        // A loud steady tone (−17.6 dB on the analyzer's scale) under a compressor; once settled
        // the threshold jumps from far below it to above it. The cut follows over several frames
        // (eased like the band's other parameters), not at once.
        let input = mix(&[&tone(48_000, 1_500.0, 0.5)]);
        let mut band = BandSettings {
            enabled: true,
            kind: BandType::Bell,
            freq: 1_500.0,
            q: 0.5,
            ..Default::default()
        };
        band.dynamics = Dynamics {
            enabled: true,
            mode: DynamicsMode::Compressor,
            spectral: true,
            smoothing: 0.0,
            threshold_db: -60.0,
            ratio: 4.0,
            range_db: -24.0,
            ..Dynamics::default()
        };
        let mut stft = Stft::new(SIZE);
        let mut engine = SpectralBands::new(1, SIZE, FS);
        let (mut l, mut r) = (input.clone(), input);
        let mut peaks = Vec::new();
        for (i, (a, b)) in l.chunks_mut(256).zip(r.chunks_mut(256)).enumerate() {
            if i == 120 {
                band.dynamics.threshold_db = -15.0;
            }
            engine.process(&mut stft, a, b, &[band]);
            peaks.push(engine.band_peaks()[0]);
        }
        let (before, after) = (peaks[119], *peaks.last().unwrap());
        assert!(
            after - before > 10.0,
            "the cut barely changed: {before:.1} → {after:.1} dB"
        );
        let steps: Vec<f64> = peaks[119..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .collect();
        let largest = steps.iter().cloned().fold(0.0, f64::max);
        assert!(
            largest < 0.4 * (after - before),
            "the cut stepped {largest:.1} of {:.1} dB in one frame",
            after - before
        );
    }

    #[test]
    fn relative_mode_leaves_loud_even_material_alone_where_a_fixed_threshold_squashes_it() {
        // Loud broadband noise (−10 dBFS-ish bins well over a −40 dB threshold): the fixed
        // threshold pulls it all down, the relative one finds nothing sticking out.
        let n = 96_000;
        let input = mix(&[&noise(n, 6, 0.8)]);
        let change = |relative: bool| {
            let mut band = relative_band(2_000.0, 0.5);
            // A tilt covers every bin.
            band.kind = BandType::TiltShelf;
            band.dynamics.relative = relative;
            band.dynamics.threshold_db = -40.0;
            let (out, _) = run(&input, &input, &[band]);
            20.0 * (rms(&out) / rms(&input)).log10()
        };
        let (fixed, relative) = (change(false), change(true));
        assert!(fixed < -6.0, "fixed threshold only moved {fixed:.2} dB");
        assert!(
            relative > -1.0,
            "relative moved even noise by {relative:.2} dB"
        );
    }

    #[test]
    fn spectral_smoothing_spreads_the_cut_to_neighbouring_frequencies() {
        // A loud tone and a quiet one a quarter of an octave above it (clear of the loud tone's
        // reading, ±1/12 octave, and between the STFT's faint frame-rate artefacts around it):
        // with no smoothing only the loud one moves; with full smoothing (half an octave) the
        // quiet one is pulled down too.
        let n = 96_000;
        let input = mix(&[
            &tone(n, 1_500.0, 0.5),
            &tone(n, 1_500.0 * 2f64.powf(0.25), 0.0015),
        ]);
        let quiet_cut = |smoothing: f64| {
            let mut band = BandSettings {
                enabled: true,
                kind: BandType::Bell,
                freq: 2_000.0,
                q: 0.3,
                ..Default::default()
            };
            band.dynamics = Dynamics {
                enabled: true,
                mode: DynamicsMode::Compressor,
                spectral: true,
                smoothing,
                threshold_db: -50.0,
                ratio: 4.0,
                range_db: -12.0,
                ..Dynamics::default()
            };
            let (out, _) = run(&input, &input, &[band]);
            let f = 1_500.0 * 2f64.powf(0.25);
            20.0 * (amplitude(&out, f) / amplitude(&input, f)).log10()
        };
        let (alone, spread) = (quiet_cut(0.0), quiet_cut(1.0));
        assert!(
            alone.abs() < 0.5,
            "unsmoothed, the quiet tone moved {alone:.2} dB"
        );
        assert!(
            spread < alone - 1.0,
            "smoothed, the quiet tone only moved {spread:.2} dB"
        );
    }

    #[test]
    fn a_mid_band_leaves_the_side_alone() {
        let n = 96_000;
        let (hiss, ring) = (noise(n, 2, 0.05), tone(n, 2_000.0, 0.3));
        // The tone is in the mid; an opposite-polarity tone at another frequency is the side.
        let side = tone(n, 5_000.0, 0.3);
        let l = mix(&[&hiss, &ring, &side]);
        let r: Vec<f32> = (0..n)
            .map(|i| (hiss[i] + ring[i] - side[i]) as f32)
            .collect();
        let mut band = relative_band(3_000.0, 0.2);
        band.placement = Placement::Mid;
        let (ol, or) = run(&l, &r, &[band]);
        let s_in: Vec<f32> = l.iter().zip(&r).map(|(a, b)| 0.5 * (a - b)).collect();
        let s_out: Vec<f32> = ol.iter().zip(&or).map(|(a, b)| 0.5 * (a - b)).collect();
        let side_change = 20.0 * (amplitude(&s_out, 5_000.0) / amplitude(&s_in, 5_000.0)).log10();
        assert!(side_change.abs() < 0.1, "side moved {side_change:.3} dB");
        let m_out: Vec<f32> = ol.iter().zip(&or).map(|(a, b)| 0.5 * (a + b)).collect();
        let m_in: Vec<f32> = l.iter().zip(&r).map(|(a, b)| 0.5 * (a + b)).collect();
        assert!(20.0 * (amplitude(&m_out, 2_000.0) / amplitude(&m_in, 2_000.0)).log10() < -3.0);
    }

    #[test]
    fn plain_noise_is_left_nearly_alone() {
        // Noise has no resonances: its bins wobble from frame to frame, but relative mode should
        // not chase them. Measured as the mean cut over the band's bins once settled.
        let n = 96_000;
        let input = mix(&[&noise(n, 4, 0.2)]);
        let band = relative_band(2_000.0, 0.5);
        let mut stft = Stft::new(SIZE);
        let mut engine = SpectralBands::new(1, SIZE, FS);
        let (mut l, mut r) = (input.clone(), input.clone());
        let (mut sum, mut count) = (0.0, 0);
        for (i, (a, b)) in l.chunks_mut(256).zip(r.chunks_mut(256)).enumerate() {
            engine.process(&mut stft, a, b, &[band]);
            if i > 100 {
                let (gains, freqs) = engine.total_db();
                for (g, f) in gains.iter().zip(freqs) {
                    if (1_000.0..4_000.0).contains(f) {
                        sum += f64::from(*g);
                        count += 1;
                    }
                }
            }
        }
        let mean = sum / f64::from(count);
        assert!(mean > -0.25, "mean cut in noise {mean:.2} dB");
    }

    #[test]
    fn bands_that_do_not_use_the_spectrum_change_nothing() {
        let n = 20_000;
        let input = mix(&[&noise(n, 3, 0.2)]);
        let plain = BandSettings {
            enabled: true,
            kind: BandType::Bell,
            freq: 1_000.0,
            gain_db: 6.0,
            ..Default::default()
        };
        let (out, _) = run(&input, &input, &[plain]);
        let worst = (2 * SIZE..n)
            .map(|i| (out[i] - input[i - SIZE]).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-6, "{worst}");
    }

    /// A bell over 200 to 400 Hz that moves what stands out of its surroundings by `range_db`.
    fn ring_band(range_db: f64) -> BandSettings {
        BandSettings {
            enabled: true,
            freq: 283.0,
            q: 1.4,
            dynamics: Dynamics { enabled: true, spectral: true, relative: true, relative_db: 3.0, ratio: 20.0, range_db, attack_ms: 5.0, release_ms: 80.0, smoothing: 0.0, ..Dynamics::default() },
            ..BandSettings::default()
        }
    }

    fn live(x: &[f32], bands: &[BandSettings], block: usize) -> (Vec<f32>, SpectralBands) {
        let mut engine = SpectralBands::new(bands.len(), SIZE, FS);
        let (mut l, mut r) = (x.to_vec(), x.to_vec());
        for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
            engine.process_live(l, r, bands);
        }
        assert_eq!(l, r);
        (l, engine)
    }

    fn level_at(x: &[f32], hz: f64) -> f64 {
        let x = &x[x.len() / 2..];
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
            let (s, c) = (std::f64::consts::TAU * hz * i as f64 / FS).sin_cos();
            re += f64::from(*v) * w * c;
            im += f64::from(*v) * w * s;
        }
        20.0 * (4.0 * re.hypot(im) / x.len() as f64).max(1e-9).log10()
    }

    #[test]
    fn without_delay_it_does_what_the_band_asks_for() {
        let n = 96_000;
        let x = mix(&[&noise(n, 7, 0.02), &tone(n, 240.0, 0.2), &tone(n, 330.0, 0.12), &tone(n, 2000.0, 0.1)]);
        for range in [-9.0, 9.0] {
            let bands = [ring_band(range)];
            let (now, engine) = live(&x, &bands, 512);
            for hz in [240.0, 330.0] {
                // (Frames of 1024 are too coarse to do this down here: they get to under half of it.)
                let point = point_pos(hz).round() as usize;
                let (a, b) = (engine.band_points(0).2[point], level_at(&now, hz) - level_at(&x, hz));
                assert!(a.abs() > 3.0 && (a - b).abs() < 1.0, "{range} dB at {hz} Hz: {a:.2} asked for, {b:.2} done");
            }
            assert!((level_at(&now, 2000.0) - level_at(&x, 2000.0)).abs() < 0.1);
            assert!(engine.band_peaks()[0] * range > 0.0);
            // However the host cuts it.
            let (other, _) = live(&x, &bands, 77);
            let worst = now.iter().zip(&other).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-6, "{worst}");
        }
    }

    #[test]
    fn without_delay_and_with_no_range_nothing_is_touched() {
        let x = mix(&[&noise(48_000, 3, 0.3), &tone(48_000, 240.0, 0.4)]);
        assert_eq!(live(&x, &[ring_band(0.0)], 480).0, x);
    }

    #[test]
    fn without_delay_a_moving_range_does_not_click() {
        let n = 96_000;
        let x: Vec<f32> = tone(n, 240.0, 0.3).iter().map(|v| *v as f32).collect();
        let mut engine = SpectralBands::new(1, SIZE, FS);
        let (mut l, mut r) = (x.clone(), x.clone());
        for (i, (l, r)) in l.chunks_mut(64).zip(r.chunks_mut(64)).enumerate() {
            engine.process_live(l, r, &[ring_band(if (i / 200) % 2 == 0 { -12.0 } else { 12.0 })]);
        }
        // A 240 Hz tone is smooth; a step in it is not.
        let bend = |x: &[f32]| x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0f32, f32::max);
        assert!(bend(&l[9600..]) < 5.0 * bend(&x), "{} {}", bend(&l[9600..]), bend(&x));
    }

    /// Hits with a note under them and two that ring: both are found though the hits smear
    /// everything, they are turned from the first moment of the next hit on, and the note is not.
    #[test]
    fn without_delay_it_finds_what_rings_after_hits() {
        let n = 5 * 48_000;
        let hiss = noise(n, 11, 1.0);
        let x: Vec<f32> = (0..n).map(|i| {
            let t = (i % 24_000) as f64 / FS;
            let ring = |hz: f64, a: f64, long: f64| a * (std::f64::consts::TAU * hz * t).sin() * (-t / long).exp();
            (ring(120.0, 0.5, 0.06) + ring(229.0, 0.04, 0.2) + ring(313.0, 0.05, 0.2) + 0.4 * hiss[i] * (-t / 0.01).exp() + 0.0005 * hiss[i]) as f32
        }).collect();
        for range in [-12.0, 12.0] {
            let band = BandSettings { dynamics: Dynamics { relative_db: 1.0, attack_ms: 60.0, release_ms: 1000.0, ..ring_band(range).dynamics }, ..ring_band(range) };
            let (y, _) = live(&x, &[band], 512);
            // The first 80 ms of the last hit, and what follows.
            let last = n - 24_000;
            for (from, to) in [(last, last + 9600), (last + 4800, last + 20_000)] {
                // (`level_at` takes the second half.)
                let by = |hz: f64| level_at(&y[2 * from - to..to], hz) - level_at(&x[2 * from - to..to], hz);
                for hz in [229.0, 313.0] {
                    assert!(by(hz) * range.signum() > 2.5, "{range} at {hz} Hz from {from}: {:.1}", by(hz));
                }
                // (Later the note is gone, and what is left at its place is the skirts of the others.)
                assert!(from > last || by(120.0).abs() < 2.0, "{range}: the note by {:.1}", by(120.0));
            }
        }
    }
}
