//! The organ's tube amplifier and rotating speaker (docs/design/organ-brief.md §1).
//!
//! - **Amplifier** ([`Amp`]): a single-ended preamp stage, whose bend is lopsided (sums and
//!   doubles of the notes), into a push-pull power stage (odd harmonics, the growl), 4× oversampled.
//! - **Horn:** what is above 800 Hz, through a real horn's response at the angle it has to the
//!   microphone just now (`speaker_data`), with the Doppler shift of its mouth coming and going.
//! - **Drum:** what is below, from a woofer into a turning drum: mostly loudness, a little pitch.
//! - **Cabinet:** two microphones either side, and three reflections off the box, each of which
//!   sees the rotors from another side.
//!
//! Mono in, stereo out. The latency ([`latency`]) is the oversampler's.

use std::f64::consts::TAU;

use crate::filter::{matched, Analog, Coeffs, Tdf2};
use crate::min_phase::min_phase_fir;
use crate::modulation::{rotor_target_hz, rotor_time_s, Rotor};
use crate::oversample::{Filter, Oversampler};
use crate::speaker_data::{ANGLES, HZ, RESPONSE_DB, SHAPES, WEIGHTS};
use crate::LinearSmoother;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Speaker {
    /// The amplifier's output straight, in mono.
    Direct,
    /// The rotors come to rest.
    Stop,
    #[default]
    Slow,
    Fast,
}

impl Speaker {
    pub const ALL: [Self; 4] = [Self::Direct, Self::Stop, Self::Slow, Self::Fast];

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i.min(3)]
    }

    fn rotor(self) -> Rotor {
        match self {
            Self::Fast => Rotor::Fast,
            Self::Slow => Rotor::Slow,
            Self::Direct | Self::Stop => Rotor::Brake,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeakerSettings {
    pub speaker: Speaker,
    /// 0…1: how hard the tubes are driven.
    pub drive: f32,
}

impl Default for SpeakerSettings {
    fn default() -> Self {
        Self { speaker: Speaker::Slow, drive: 0.5 }
    }
}

const OVERSAMPLE: usize = 4;
const CHUNK: usize = 64;
/// The rotors' geometry is worked out this many times a second, and glides between.
const CONTROL_HZ: f64 = 3000.0;
/// What each microphone hears: the rotors themselves, then the walls.
const WAYS: usize = 1 + WALLS.len();

/// The amplifier's gain at drive 0 and 100 % (dB).
const DRIVE_DB: (f32, f32) = (-14.0, 30.0);
/// A level that comes out as loud at any drive (a full chord's peak or so).
const LEVEL_AT: f32 = 0.2;
/// The preamp stage's bias: how lopsided it bends.
const BIAS: f32 = 0.42;
/// How much of the drive bends the preamp stage rather than the power stage.
const PRE_SHARE: f32 = 0.55;

const CROSSOVER_HZ: f64 = 800.0;
/// The speaker against the amplifier straight, so switching it on is no jump in loudness.
const ROOM_GAIN: f32 = 0.6;
/// The horn against the woofer, as in recordings of a real one (tones above the crossover lead).
const HORN_GAIN: f32 = 11.0;
/// The horn's mouth and the drum's opening from the axis, the microphones from it (m).
const HORN_R: f64 = 0.18;
const DRUM_R: f64 = 0.12;
const MIC_M: f64 = 0.45;
const SOUND_M_S: f64 = 343.0;
/// The microphones' places round the cabinet, in turns.
const MICS: [f64; 2] = [-0.17, 0.17];
/// The cabinet's reflections: extra way (m), from which side (turns off the microphone), gain.
const WALLS: [(f64, f64, f32); 3] = [(0.38, 0.21, 0.34), (0.61, 0.47, 0.28), (0.97, -0.29, 0.18)];
/// What the drum's opening is worth: louder at the microphone and quieter behind, above 250 Hz.
const DRUM_BEAM: f32 = 0.45;
const DRUM_SPLIT_HZ: f64 = 250.0;
/// How long the horn's impulse responses are kept (s).
const HORN_S: f64 = 0.004;

/// The delay from in to out, in samples (the oversampler's).
pub fn latency() -> usize {
    Oversampler::latency_of(OVERSAMPLE, Filter::MinimumPhase)
}

/// One lopsided stage at unity for small signals.
#[inline]
fn triode(v: f32, bias: f32, rest: f32) -> f32 {
    ((v + bias).tanh() - rest) / (1.0 - rest * rest)
}

/// The tubes: gain in, two bends, and the loudness put back.
struct Amp {
    over: Oversampler,
    buf: [f32; CHUNK * OVERSAMPLE],
    drive: LinearSmoother,
    /// The coupling capacitor between the stages: input, output.
    couple: (f32, f32),
    pole: f32,
    fresh: bool,
}

impl Amp {
    fn new(fs: f32) -> Self {
        let mut over = Oversampler::new(OVERSAMPLE);
        over.set_filter(Filter::MinimumPhase);
        let mut drive = LinearSmoother::new_s_curve(0.0);
        drive.set_ramp(fs, 30.0);
        Self { over, buf: [0.0; CHUNK * OVERSAMPLE], drive, couple: (0.0, 0.0), pole: (-TAU as f32 * 20.0 / (fs * OVERSAMPLE as f32)).exp(), fresh: true }
    }

    fn reset(&mut self) {
        self.over.reset();
        self.couple = (0.0, 0.0);
        self.fresh = true;
    }

    fn process(&mut self, x: &mut [f32], drive: f32) {
        let drive = if drive.is_finite() { drive.clamp(0.0, 1.0) } else { 0.0 };
        if std::mem::take(&mut self.fresh) {
            self.drive.reset(drive);
        }
        self.drive.set_target(drive);
        let rest = BIAS.tanh();
        let n = x.len();
        self.over.up(0, x, &mut self.buf[..n * OVERSAMPLE]);
        for part in self.buf[..n * OVERSAMPLE].chunks_exact_mut(OVERSAMPLE) {
            let gain = crate::db_to_gain(DRIVE_DB.0 + (DRIVE_DB.1 - DRIVE_DB.0) * self.drive.next_value());
            let (pre, power) = (gain * PRE_SHARE, 1.0 / PRE_SHARE);
            // What a level like a chord's comes out at goes back to where it went in.
            let back = LEVEL_AT / (LEVEL_AT * gain).tanh();
            for v in part {
                let a = triode(*v * pre, BIAS, rest);
                self.couple.1 = self.pole * (self.couple.1 + a - self.couple.0) + 1e-20;
                self.couple.0 = a;
                *v = (self.couple.1 * power).tanh() * back;
            }
        }
        self.over.down(0, &self.buf[..n * OVERSAMPLE], x);
    }
}

/// A delay line read between samples.
struct Tap<const K: usize> {
    ring: Vec<[f32; K]>,
    at: usize,
}

impl<const K: usize> Tap<K> {
    fn new(samples: usize) -> Self {
        Self { ring: vec![[0.0; K]; (samples + 8).next_power_of_two()], at: 0 }
    }

    #[inline]
    fn push(&mut self, x: [f32; K]) {
        self.at = (self.at + 1) & (self.ring.len() - 1);
        self.ring[self.at] = x;
    }

    /// `delay` ≥ 1 samples back, third-order Lagrange, each part weighted.
    #[inline]
    fn read(&self, delay: f32, w: &[f32; K]) -> f32 {
        let whole = delay as usize;
        let f = delay - whole as f32;
        let mask = self.ring.len() - 1;
        let c = [-f * (f - 1.0) * (f - 2.0) / 6.0, (f + 1.0) * (f - 1.0) * (f - 2.0) / 2.0, -(f + 1.0) * f * (f - 2.0) / 2.0, (f + 1.0) * f * (f - 1.0) / 6.0];
        let mut y = 0.0;
        for (j, c) in c.into_iter().enumerate() {
            let p = &self.ring[(self.at + self.ring.len() + 1 - whole - j) & mask];
            y += c * p.iter().zip(w).map(|(p, w)| p * w).sum::<f32>();
        }
        y
    }
}

/// The five shapes the horn's response is made of, as filters.
struct Horn {
    taps: usize,
    shapes: [Vec<f32>; SHAPES],
    /// The input twice over, so the newest `taps` always lie in one piece.
    past: Vec<f32>,
    at: usize,
}

impl Horn {
    fn new(fs: f64) -> Self {
        let taps = ((HORN_S * fs) as usize).next_multiple_of(8);
        let n = (taps * 16).next_power_of_two();
        let mut shapes: [Vec<f64>; SHAPES] = std::array::from_fn(|_| vec![0.0; taps]);
        for (angle, weights) in RESPONSE_DB.iter().zip(&WEIGHTS) {
            let log_mag: Vec<f64> = (0..=n / 2).map(|k| response(angle, k as f64 * fs / n as f64) * std::f64::consts::LN_10 / 20.0).collect();
            let h = min_phase_fir(&log_mag, taps);
            for (s, w) in shapes.iter_mut().zip(weights) {
                s.iter_mut().zip(&h).for_each(|(s, h)| *s += w * h);
            }
        }
        // Newest sample last, as `past` holds them.
        Self { taps, shapes: shapes.map(|s| s.into_iter().rev().map(|v| v as f32).collect()), past: vec![0.0; 2 * taps], at: 0 }
    }

    #[inline]
    fn next(&mut self, x: f32) -> [f32; SHAPES] {
        self.past[self.at] = x;
        self.past[self.at + self.taps] = x;
        self.at = (self.at + 1) % self.taps;
        let past = &self.past[self.at..self.at + self.taps];
        std::array::from_fn(|k| {
            let mut sum = [0.0f32; 8];
            for (p, h) in past.chunks_exact(8).zip(self.shapes[k].chunks_exact(8)) {
                for j in 0..8 {
                    sum[j] += p[j] * h[j];
                }
            }
            sum.iter().sum()
        })
    }
}

/// One angle's response at `hz` (dB), falling on past both ends of what was measured.
fn response(db: &[f64; 35], hz: f64) -> f64 {
    let hz = hz.max(20.0);
    let last = HZ.len() - 1;
    if hz <= HZ[0] {
        return db[0] + 24.0 * (hz / HZ[0]).log2();
    }
    if hz >= HZ[last] {
        return db[last] - 18.0 * (hz / HZ[last]).log2();
    }
    let i = HZ.partition_point(|f| *f <= hz).min(last);
    let t = (hz / HZ[i - 1]).ln() / (HZ[i] / HZ[i - 1]).ln();
    db[i - 1] + (db[i] - db[i - 1]) * t
}

/// The shapes' weights for the horn `turn` away from the microphone.
#[inline]
fn weights(turn: f64) -> [f32; SHAPES] {
    let a = (turn - turn.round()).abs() * 24.0;
    let i = (a as usize).min(ANGLES - 2);
    let t = (a - i as f64) as f32;
    // Even about both ends, so the slope is level there and nothing kinks.
    let row = |k: i32| -> &[f64; SHAPES] {
        let last = ANGLES as i32 - 1;
        let k = k.abs();
        &WEIGHTS[if k > last { 2 * last - k } else { k } as usize]
    };
    let (p, a, b, c) = (row(i as i32 - 1), row(i as i32), row(i as i32 + 1), row(i as i32 + 2));
    std::array::from_fn(|s| {
        let (p, a, b, c) = (p[s] as f32, a[s] as f32, b[s] as f32, c[s] as f32);
        a + 0.5 * t * (b - p + t * (2.0 * p - 5.0 * a + 4.0 * b - c + t * (3.0 * (a - b) + c - p)))
    })
}

/// How far a source `r` off the axis, `turn` away from a microphone `MIC_M` off it, is behind the
/// nearest it can be (s).
#[inline]
fn way(turn: f64, r: f64) -> f64 {
    ((MIC_M * MIC_M + r * r - 2.0 * MIC_M * r * (TAU * turn).cos()).sqrt() - (MIC_M - r)) / SOUND_M_S
}

#[derive(Clone, Copy)]
struct Section {
    c: Coeffs,
    z: Tdf2,
}

impl Section {
    fn new(p: Analog, hz: f64, fs: f64) -> Self {
        Self { c: matched(&p, TAU * hz.min(0.45 * fs) / fs), z: Tdf2::default() }
    }

    #[inline]
    fn next(&mut self, x: f64) -> f64 {
        self.z.process(&self.c, x)
    }
}

/// One way from the rotors to a microphone: delays in samples, the horn's shapes, the drum.
#[derive(Clone, Copy, Default)]
struct Way {
    horn: f32,
    drum: f32,
    shapes: [f32; SHAPES],
    beam: f32,
}

impl Way {
    /// `(self - from) / n`: what to add a sample.
    fn slope(&self, from: &Self, n: f32) -> Self {
        Self { horn: (self.horn - from.horn) / n, drum: (self.drum - from.drum) / n, shapes: std::array::from_fn(|k| (self.shapes[k] - from.shapes[k]) / n), beam: (self.beam - from.beam) / n }
    }

    #[inline]
    fn add(&mut self, d: &Self) {
        self.horn += d.horn;
        self.drum += d.drum;
        self.shapes.iter_mut().zip(&d.shapes).for_each(|(s, d)| *s += d);
        self.beam += d.beam;
    }
}

pub struct RotarySpeaker {
    fs: f64,
    amp: Amp,
    high: Section,
    /// The crossover's low half, the woofer in its box, and its own top.
    low: [Section; 5],
    split: Section,
    horn: Horn,
    horn_line: Tap<SHAPES>,
    drum_line: Tap<2>,
    /// Horn and drum: turns, and turns a second.
    angle: [f64; 2],
    speed: [f64; 2],
    /// The ways now, and what they move by a sample; samples a control step, and into it.
    ways: [[Way; WAYS]; 2],
    slopes: [[Way; WAYS]; 2],
    step: usize,
    pos: usize,
    /// 1: the speaker, 0: the amplifier straight.
    wet: LinearSmoother,
    fresh: bool,
}

impl RotarySpeaker {
    pub fn new(sample_rate: f32) -> Self {
        let fs = f64::from(sample_rate.max(8_000.0));
        let q = std::f64::consts::SQRT_2;
        let furthest = WALLS.iter().fold(0.0f64, |m, w| m.max(w.0)) / SOUND_M_S + way(0.5, HORN_R);
        let samples = (furthest * fs) as usize + 4;
        let mut wet = LinearSmoother::new_s_curve(1.0);
        wet.set_ramp(sample_rate, 40.0);
        Self {
            fs,
            amp: Amp::new(sample_rate),
            high: Section::new(Analog::second(1.0, 0.0, 0.0, 1.0, q, 1.0), CROSSOVER_HZ, fs),
            low: [
                Section::new(Analog::second(0.0, 0.0, 1.0, 1.0, q, 1.0), CROSSOVER_HZ, fs),
                // The box: gone under 60 Hz, full round 160.
                Section::new(Analog::second(1.0, 0.0, 0.0, 1.0, 1.1, 1.0), 60.0, fs),
                Section::new(Analog::second(1.0, 1.0, 1.0, 1.0, 0.8, 1.0), 160.0, fs),
                // Between the box and the horn there is a hollow.
                Section::new(Analog::second(1.0, 0.5, 1.0, 1.0, 1.3, 1.0), 430.0, fs),
                Section::new(Analog::second(0.0, 0.0, 1.0, 1.0, 1.0, 1.0), 2200.0, fs),
            ],
            split: Section::new(Analog::first(0.0, 1.0, 1.0, 1.0), DRUM_SPLIT_HZ, fs),
            horn: Horn::new(fs),
            horn_line: Tap::new(samples),
            drum_line: Tap::new(samples),
            angle: [0.0, 0.31],
            speed: [0.0; 2],
            ways: Default::default(),
            slopes: Default::default(),
            step: ((fs / CONTROL_HZ).round() as usize).max(1),
            pos: 0,
            wet,
            fresh: true,
        }
    }

    pub fn reset(&mut self) {
        self.amp.reset();
        self.high.z.reset();
        self.low.iter_mut().for_each(|s| s.z.reset());
        self.split.z.reset();
        self.horn.past.fill(0.0);
        self.horn_line.ring.fill([0.0; SHAPES]);
        self.drum_line.ring.fill([0.0; 2]);
        self.angle = [0.0, 0.31];
        self.pos = 0;
        self.fresh = true;
    }

    /// The ways from the rotors as they stand.
    fn geometry(&self) -> [[Way; WAYS]; 2] {
        MICS.map(|mic| {
            std::array::from_fn(|k| {
                // The walls are mirrored for the other microphone.
                let (extra, side) = if k == 0 { (0.0, 0.0) } else { (WALLS[k - 1].0 / SOUND_M_S, WALLS[k - 1].1 * mic.signum()) };
                let (horn, drum) = (self.angle[0] - mic - side, self.angle[1] - mic - side);
                let at = |r: f64, t: f64| (1.0 + (way(t, r) + extra) * self.fs) as f32;
                Way { horn: at(HORN_R, horn), drum: at(DRUM_R, drum), shapes: weights(horn), beam: 1.0 + DRUM_BEAM * (TAU * drum).cos() as f32 }
            })
        })
    }

    /// The rotors' places (turns), horn then drum.
    pub fn angles(&self) -> [f64; 2] {
        self.angle
    }

    /// Their speeds (turns a second).
    pub fn speeds(&self) -> [f64; 2] {
        self.speed
    }

    /// `x` (mono) into `left` and `right`; `x` is used up.
    pub fn process(&mut self, x: &mut [f32], left: &mut [f32], right: &mut [f32], s: &SpeakerSettings) {
        for ((x, l), r) in x.chunks_mut(CHUNK).zip(left.chunks_mut(CHUNK)).zip(right.chunks_mut(CHUNK)) {
            self.chunk(x, l, r, s);
        }
    }

    fn chunk(&mut self, x: &mut [f32], left: &mut [f32], right: &mut [f32], s: &SpeakerSettings) {
        self.amp.process(x, s.drive);
        let wet = if s.speaker == Speaker::Direct { 0.0 } else { 1.0 };
        let target: [f64; 2] = std::array::from_fn(|k| f64::from(rotor_target_hz(s.speaker.rotor(), k)));
        if std::mem::take(&mut self.fresh) {
            self.wet.reset(wet);
            self.speed = target;
            self.ways = self.geometry();
        }
        self.wet.set_target(wet);
        for (i, x) in x.iter().enumerate() {
            if self.pos == 0 {
                let dt = self.step as f64 / self.fs;
                for k in 0..2 {
                    self.speed[k] += (target[k] - self.speed[k]) * (1.0 - (-dt / f64::from(rotor_time_s(k, target[k] > self.speed[k], 0.5))).exp());
                    // The drum turns the other way.
                    self.angle[k] = (self.angle[k] + self.speed[k] * dt * [1.0, -1.0][k]).rem_euclid(1.0);
                }
                let next = self.geometry();
                for (m, ways) in next.iter().enumerate() {
                    for (k, w) in ways.iter().enumerate() {
                        self.slopes[m][k] = w.slope(&self.ways[m][k], self.step as f32);
                    }
                }
            }
            self.pos = (self.pos + 1) % self.step;
            let input = f64::from(*x) + 1e-20;
            let high = self.high.next(input) as f32 * HORN_GAIN;
            let mut low = input;
            for s in &mut self.low {
                low = s.next(low);
            }
            let deep = self.split.next(low);
            let shaped = self.horn.next(high);
            self.horn_line.push(shaped);
            self.drum_line.push([deep as f32, (low - deep) as f32]);
            let mut out = [0.0f32; 2];
            for ((out, ways), slopes) in out.iter_mut().zip(&mut self.ways).zip(&self.slopes) {
                for (k, (w, d)) in ways.iter_mut().zip(slopes).enumerate() {
                    w.add(d);
                    let gain = if k == 0 { 1.0 } else { WALLS[k - 1].2 };
                    // The low half is turned over, as the crossover's halves are half a turn apart.
                    *out += gain * (self.horn_line.read(w.horn.max(1.0), &w.shapes) - self.drum_line.read(w.drum.max(1.0), &[1.0, w.beam]));
                }
            }
            let g = self.wet.next_value();
            left[i] = x + (out[0] * ROOM_GAIN - x) * g;
            right[i] = x + (out[1] * ROOM_GAIN - x) * g;
        }
    }
}
