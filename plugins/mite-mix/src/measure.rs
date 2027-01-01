//! Settings measured from the recording: each new track's effects are tried on what will go
//! through them, with the plugins' own engines, until they do what is wanted of them.
//!
//! Two rules. Nothing here delays the sound (user: these mixes are made while the band still
//! records), so no limiter, no lookahead, no oversampling. And an effect leaves the level as it
//! was: switching it off and on tells its character, not its loudness.

use std::array::from_fn;

use mite_comp_core::params as comp;
use mite_core::{ParamScale, ParamSpec};
use mite_dsp::align::Role;
use mite_dsp::dynamics::{CompSettings, Compressor, Detector};
use mite_dsp::eq::{BandSettings, BandType, DEFAULT_SLOPE};
use mite_dsp::loudness::KWeighting;
use mite_dsp::reverb::{Reverb, ReverbKind, ReverbSettings};
use mite_dsp::sat::{SatSettings, Saturator};
use mite_dsp::shape::{ShapeSettings, Shaper};
use mite_plugin::{log_position, log_value};
use mite_plugin::session::Effect;
use mite_session::{Chain, Part, Place, Plan, Track};

const CHUNK: usize = 64;
/// What is tried out is this long, s: the stretch with the most hits.
const STRETCH_S: f64 = 12.0;
/// Fewer hits than this say nothing.
const FEWEST: usize = 4;
/// A hit is no softer than this under the loud ones, dB. (The rest is bleed and ghost notes.)
const SOFTEST_DB: f32 = 12.0;

/// What goes through a track, left and right.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sound {
    pub rate: f32,
    pub sides: [Vec<f32>; 2],
}

impl Sound {
    pub fn silent(rate: f32, len: usize) -> Self {
        Self { rate, sides: from_fn(|_| vec![0.0; len]) }
    }

    pub fn len(&self) -> usize {
        self.sides[0].len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn add(&mut self, other: &Sound, gain: f32) {
        for (a, b) in self.sides.iter_mut().zip(&other.sides) {
            a.iter_mut().zip(b).for_each(|(a, b)| *a += gain * b);
        }
    }

    fn part(&self, from: usize, len: usize) -> Self {
        let from = from.min(self.len());
        let to = (from + len).min(self.len());
        Self { rate: self.rate, sides: from_fn(|c| self.sides[c][from..to].to_vec()) }
    }

    fn ms(&self, ms: f32) -> usize {
        (ms * 0.001 * self.rate) as usize
    }

    /// The highest peak of a stretch, dB.
    fn peak(&self, from: usize, len: usize) -> f32 {
        let to = (from + len).min(self.len());
        db(self.sides.iter().flat_map(|s| &s[from.min(to)..to]).fold(0.0f32, |m, x| m.max(x.abs())))
    }

    /// The mean level of a stretch, dB (the two sides' mean).
    fn level(&self, from: usize, len: usize) -> f32 {
        let to = (from + len).min(self.len());
        let from = from.min(to);
        let sum: f64 = self.sides.iter().flat_map(|s| &s[from..to]).map(|x| f64::from(*x).powi(2)).sum();
        db((sum / (2 * (to - from).max(1)) as f64).sqrt() as f32)
    }

    /// How loud it is as an ear weighs it, dB (to compare with another of the same length).
    pub fn loudness(&self) -> f32 {
        let sum: f64 = self.sides.iter().map(|s| { let mut k = KWeighting::new(f64::from(self.rate)); s.iter().map(|x| k.run(*x).powi(2)).sum::<f64>() }).sum();
        db((sum / self.len().max(1) as f64).sqrt() as f32)
    }

    /// Runs `f` over it, both sides at once.
    fn through(&self, mut f: impl FnMut(&mut [&mut [f32]; 2])) -> Self {
        let mut out = self.clone();
        let [l, r] = &mut out.sides;
        l.chunks_mut(CHUNK).zip(r.chunks_mut(CHUNK)).for_each(|(l, r)| f(&mut [l, r]));
        out
    }
}

fn db(x: f32) -> f32 {
    mite_dsp::gain_to_db(x.max(1e-7))
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// Where the drum is hit, samples.
pub fn hits(x: &Sound) -> Vec<usize> {
    let ms = x.ms(1.0).max(1);
    let p: Vec<f32> = (0..x.len() / ms).map(|i| x.peak(i * ms, ms)).collect();
    let mut found: Vec<usize> = (60..p.len().saturating_sub(60))
        .filter(|&i| {
            // The top of the 60 ms around it, and out of what was there.
            p[i - 60..i].iter().all(|v| *v < p[i]) && p[i + 1..i + 61].iter().all(|v| *v <= p[i]) && p[i] - median(p[i - 50..i - 10].to_vec()) > 8.0
        })
        .collect();
    let mut tops: Vec<f32> = found.iter().map(|&i| p[i]).collect();
    tops.sort_by(|a, b| b.total_cmp(a));
    // (The fifth loudest: one freak says nothing.)
    let loud = tops.get(FEWEST.min(tops.len().saturating_sub(1))).copied().unwrap_or(0.0);
    found.retain(|&i| p[i] > loud - SOFTEST_DB && p[i] > -60.0);
    found.iter().map(|i| i * ms).collect()
}

/// Where the stretch of `len` with the most hits begins.
fn busiest(hits: &[usize], lead: usize, len: usize) -> usize {
    hits.iter().map(|&h| h.saturating_sub(lead)).max_by_key(|&a| (hits.iter().filter(|h| (a..a + len).contains(h)).count(), std::cmp::Reverse(a))).unwrap_or(0)
}

/// What comes closest to making `f` `want`, between `lo` and `hi`; `f` rises with it.
fn solve(mut lo: f32, mut hi: f32, want: f32, mut f: impl FnMut(f32) -> f32) -> f32 {
    for _ in 0..8 {
        let mid = 0.5 * (lo + hi);
        if f(mid) < want { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

fn round(x: f32) -> f32 {
    (x * 10.0).round() / 10.0
}

/// Where a host has `v` of `spec`.
fn at(spec: &ParamSpec, v: f32) -> f64 {
    match spec.scale {
        ParamScale::Linear => f64::from((v - spec.min) / (spec.max - spec.min)),
        ParamScale::Log => log_position(spec.min, spec.max, v),
    }
}

fn choice(i: usize, of: usize) -> f64 {
    i as f64 / (of - 1) as f64
}

/// An engine as it was set, and the gain after it, dB.
#[derive(Clone)]
enum Played {
    Shape(ShapeSettings, f32),
    Comp(CompSettings, f32),
    Sat(SatSettings, f32),
    Eq(Vec<Tone>, f32),
}

impl Played {
    fn play(&self, x: &Sound) -> Sound {
        let (mut a, mut b) = ([0.0; CHUNK], [0.0; CHUNK]);
        // (None of them may delay the sound.)
        let (y, late, out) = match self {
            Played::Shape(s, out) => {
                let mut e = Shaper::new(x.rate, s);
                let y = x.through(|c| { let n = c[0].len(); e.process(c, &mut [&mut a[..n], &mut b[..n]], s); });
                (y, e.latency(s), *out)
            }
            Played::Comp(s, out) => {
                let mut e = Compressor::new(x.rate);
                e.prepare(x.rate, s);
                let y = x.through(|c| { e.process(c, None, s); });
                (y, e.latency(), *out)
            }
            Played::Eq(tone, out) => {
                let mut s = [BandSettings::default(); mite_eq_core::params::BANDS];
                s.iter_mut().zip(tone).for_each(|(s, t)| *s = t.band());
                let mut e = mite_eq_core::dsp::EqEngine::new(x.rate, &s, 0.0);
                let y = x.through(|c| { e.process(c, &s, 0.0, None, None); });
                (y, e.latency(), *out)
            }
            Played::Sat(s, out) => {
                let mut e = Saturator::new(x.rate, 1, s);
                let y = x.through(|c| { let n = c[0].len(); e.process(c, &mut [&mut a[..n], &mut b[..n]], s); });
                (y, e.latency(), *out)
            }
        };
        debug_assert_eq!(late, 0);
        y.louder(out)
    }
}

/// A sound and the effects it has been through.
struct Through {
    sound: Sound,
    effects: Vec<Effect>,
    played: Vec<Played>,
}

impl Through {
    fn new(sound: Sound) -> Self {
        Self { sound, effects: Vec::new(), played: Vec::new() }
    }

    fn go(&mut self, p: Played) {
        self.sound = p.play(&self.sound);
        self.played.push(p);
    }

    /// Attack up to the punch a close microphone lacks, and the ring where it stands clear of the
    /// bleed.
    fn shape(&mut self, hits: &[usize], want: &Want) {
        let x = &self.sound;
        let punch = median(hits.iter().map(|&h| x.peak(h, x.ms(4.0)) - x.level(h + x.ms(20.0), x.ms(40.0))).collect());
        let clear = median(hits.iter().map(|&h| x.peak(h, x.ms(4.0)) - x.level(h.saturating_sub(x.ms(40.0)), x.ms(30.0))).collect());
        let attack = round((want.punch - punch).clamp(1.0, 8.0));
        let sustain = round(want.ring * ((clear - 24.0) / 10.0).clamp(0.0, 1.0));
        let mut s = ShapeSettings::default();
        s.bands[0].attack_db = attack;
        s.bands[0].sustain_db = sustain;
        let out = round(x.loudness() - Played::Shape(s, 0.0).play(x).loudness()).clamp(-24.0, 24.0);
        // (The ranges of its parameters: Mite Shape is no library to link.)
        self.effects.push(Effect { name: "Mite Shape", on: true, set: vec![("Auto Gain", 0.0), ("Band 1 Attack", f64::from(attack + 18.0) / 36.0), ("Band 1 Sustain", f64::from(sustain + 18.0) / 36.0), ("Output", f64::from(out + 24.0) / 48.0)] });
        self.go(Played::Shape(s, out));
    }

    /// Compresses the middle one of `hits` by `cut` dB.
    fn compress(&mut self, hits: &[usize], c: &Squeeze) {
        let x = &self.sound;
        let mut s = CompSettings { style: mite_comp_core::characters::style(c.character, Default::default), ..CompSettings::default() };
        let stage = &mut s.stages[0];
        (stage.on, stage.ratio, stage.knee_db, stage.attack_ms, stage.release_ms, stage.detector) = (true, c.ratio, 6.0, c.attack_ms, c.release_ms, Detector::Peak);
        let cut = |s: &CompSettings| {
            let (mut e, mut cuts) = (Compressor::new(x.rate), Vec::new());
            e.prepare(x.rate, s);
            x.through(|c| cuts.push(-e.process(c, None, s).cut_db.iter().fold(0.0f32, |m, v| m.min(*v))));
            let deepest = |h: usize| cuts[(h / CHUNK).min(cuts.len())..((h + x.ms(60.0)) / CHUNK).min(cuts.len())].iter().fold(0.0f32, |m, v| m.max(*v));
            median(hits.iter().map(|&h| deepest(h)).collect())
        };
        let with = |down: f32| { let mut s = s; s.stages[0].threshold_db = -down; s };
        let threshold = -round(solve(0.0, 60.0, c.cut_db, |down| cut(&with(down))));
        let s = with(-threshold);
        let makeup = round(x.loudness() - Played::Comp(s, 0.0).play(x).loudness() + c.level_db).clamp(comp::MAKEUP.min, comp::MAKEUP.max);
        self.effects.push(Effect {
            name: "Mite Comp",
            on: true,
            set: vec![
                ("Character", choice(c.character, comp::CHARACTER.choices.len())),
                ("Auto Makeup", 0.0),
                ("Makeup", at(&comp::MAKEUP, makeup)),
                ("Stage 1 Detector", choice(0, comp::S_DET.choices.len())),
                ("Stage 1 Threshold", at(&comp::S_THRESH, threshold)),
                ("Stage 1 Ratio", at(&comp::S_RATIO, c.ratio)),
                ("Stage 1 Attack", at(&comp::S_ATTACK, c.attack_ms)),
                ("Stage 1 Release", at(&comp::S_RELEASE, c.release_ms)),
            ],
        });
        self.go(Played::Comp(s, makeup));
    }

    /// Drives it until its hits stand `shave` dB less over the rest.
    fn saturate(&mut self, hits: &[usize], shave: f32) {
        use mite_sat_core::params as sat;
        let x = &self.sound;
        let crest = |y: &Sound| median(hits.iter().map(|&h| y.peak(h, y.ms(8.0))).collect()) - y.loudness();
        let with = |drive: f32| {
            let mut s = SatSettings { auto_gain: false, ..SatSettings::default() };
            s.bands[0].drive_db = drive;
            s
        };
        let play = |drive: f32| Played::Sat(with(drive), 0.0).play(x);
        let before = crest(x);
        let drive = round(solve(0.0, 36.0, shave, |d| before - crest(&play(d))));
        let out = round(x.loudness() - play(drive).loudness()).clamp(sat::B_OUT.min, sat::B_OUT.max);
        self.effects.push(Effect { name: "Mite Sat", on: true, set: vec![("Oversampling", 0.0), ("Auto Gain", 0.0), ("Band 1 Drive", at(&sat::B_DRIVE, drive)), ("Band 1 Output", at(&sat::B_OUT, out))] });
        self.go(Played::Sat(with(drive), out));
    }

    /// An EQ, louder than it came by `level_db`.
    fn eq(&mut self, tone: &[Tone], level_db: f32) {
        let y = Played::Eq(tone.to_vec(), 0.0).play(&self.sound);
        let out = round(self.sound.loudness() + level_db - y.loudness()).clamp(-24.0, 24.0);
        self.effects.push(Effect { name: "Mite EQ", on: true, set: eq_set(tone, out) });
        self.go(Played::Eq(tone.to_vec(), out));
    }

    /// A reverb, as loud as `level` (dB, [`Sound::loudness`]).
    fn space(&mut self, space: &Space, level: f32) {
        use mite_verb_core::params as verb;
        let mut s = ReverbSettings { kind: ReverbKind::from_index(space.kind), decay_s: space.decay_s, predelay_ms: space.predelay_ms, ..ReverbSettings::default() };
        for (s, t) in s.eq.iter_mut().zip(&space.tone) {
            *s = t.band();
        }
        let mut e = Box::new(Reverb::new(self.sound.rate, &s));
        let y = self.sound.through(|c| {
            let n = c[0].len();
            let dry: [Vec<f32>; 2] = from_fn(|i| c[i].to_vec());
            let [l, r] = c;
            e.process([&dry[0], &dry[1]], [&mut l[..n], &mut r[..n]], true, &s);
        });
        let out = round(level - y.loudness()).clamp(verb::OUT_GAIN.min, verb::OUT_GAIN.max);
        self.effects.push(Effect { name: "Mite Verb", on: true, set: verb_set(space, out) });
        self.sound = y.louder(out);
    }
}

impl Sound {
    fn louder(mut self, db: f32) -> Self {
        let g = mite_dsp::db_to_gain(db);
        self.sides.iter_mut().flatten().for_each(|x| *x *= g);
        self
    }
}

/// What one drum should be like.
struct Want {
    /// How far the hit stands over what follows 20 to 60 ms later, dB.
    punch: f32,
    /// The ring a clean recording gets more of, dB.
    ring: f32,
    attack_ms: f32,
    cut_db: f32,
    /// How much the saturation takes off the hits, dB.
    shave: f32,
}

/// From a mix its owner was happy with (2027-01-02): attack brought up, some ring, then the peaks
/// taken down again.
fn want(part: Part) -> Want {
    match part {
        Part::Kick => Want { punch: 19.0, ring: 2.0, attack_ms: 10.0, cut_db: 4.0, shave: 2.0 },
        Part::Snare => Want { punch: 25.0, ring: 1.5, attack_ms: 8.0, cut_db: 4.0, shave: 3.0 },
        _ => Want { punch: 24.0, ring: 3.0, attack_ms: 15.0, cut_db: 4.0, shave: 2.0 },
    }
}

struct Squeeze {
    character: usize,
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
    cut_db: f32,
    /// Louder than it came by this, dB.
    level_db: f32,
}

/// Comp's characters by their place in its list.
const CLEAN: usize = 0;
const BUS: usize = 4;
/// How far under the drums the crushed copy lies, dB: to be heard when it is taken away.
const FAT_UNDER_DB: f32 = 9.0;

/// The overheads stay under this, dBFS: a snare in two or three of them adds up to more than the
/// rest of the kit.
const OH_TOP_DB: f32 = -4.0;

/// One band of an EQ.
#[derive(Clone, Copy)]
pub struct Tone {
    kind: BandType,
    hz: f32,
    db: f32,
    q: f32,
    /// A cut's place among the slopes.
    slope: usize,
}

const fn bell(hz: f32, db: f32, q: f32) -> Tone {
    Tone { kind: BandType::Bell, hz, db, q, slope: DEFAULT_SLOPE }
}

const fn cut(kind: BandType, hz: f32, slope: usize) -> Tone {
    Tone { kind, hz, db: 0.0, q: std::f32::consts::FRAC_1_SQRT_2, slope }
}

/// 12 dB/oct.
const GENTLE: usize = 1;

impl Tone {
    fn band(&self) -> BandSettings {
        BandSettings { enabled: true, kind: self.kind, freq: f64::from(self.hz), gain_db: f64::from(self.db), q: f64::from(self.q), slope: self.slope, ..BandSettings::default() }
    }

    fn kind_at(&self) -> f64 {
        choice(BandType::ALL.iter().position(|k| *k == self.kind).unwrap_or(0), BandType::ALL.len())
    }
}

const fn shelf(kind: BandType, hz: f32, db: f32) -> Tone {
    Tone { kind, hz, db, q: std::f32::consts::FRAC_1_SQRT_2, slope: DEFAULT_SLOPE }
}

/// The drums together: weight, less of what all of them have in the middle, edge and air.
const DRUMS_TONE: [Tone; 4] = [bell(85.0, 2.0, 0.8), bell(420.0, -3.0, 0.9), bell(4000.0, 1.0, 0.9), shelf(BandType::HighShelf, 11_000.0, 2.0)];

/// What a drum's hits sound like: how loud each third of an octave is, dB.
struct Spectrum(Vec<(f32, f32)>);

/// So much of a hit is looked at, ms.
const HIT_MS: f32 = 300.0;

impl Spectrum {
    fn of(x: &Sound, hits: &[usize]) -> Self {
        let n = x.ms(HIT_MS).next_power_of_two();
        let fft = realfft::RealFftPlanner::<f32>::new().plan_fft_forward(n);
        let mut power = vec![0.0f64; n / 2 + 1];
        let (mut input, mut output) = (fft.make_input_vec(), fft.make_output_vec());
        for (h, side) in hits.iter().flat_map(|h| x.sides.iter().map(move |s| (h.saturating_sub(x.ms(5.0)), s))) {
            for (k, v) in input.iter_mut().enumerate() {
                // (It ends softly.)
                let t = k as f32 / n as f32;
                let w = if t < 0.5 { 1.0 } else { (std::f32::consts::PI * (t - 0.5)).cos().powi(2) };
                *v = side.get(h + k).copied().unwrap_or(0.0) * w;
            }
            if fft.process(&mut input, &mut output).is_ok() {
                power.iter_mut().zip(&output).for_each(|(p, o)| *p += f64::from(o.norm_sqr()));
            }
        }
        let bin = |hz: f32| ((hz / x.rate * n as f32).round() as usize).min(n / 2);
        let third = |hz: f32| power[bin(hz * 2f32.powf(-1.0 / 6.0))..=bin(hz * 2f32.powf(1.0 / 6.0))].iter().sum::<f64>();
        Self((0..56).map(|k| 25.0 * 2f32.powf(k as f32 / 6.0)).filter(|hz| *hz < 0.45 * x.rate).map(|hz| (hz, (10.0 * third(hz).max(1e-20).log10()) as f32)).collect())
    }

    fn within(&self, from: f32, to: f32) -> impl Iterator<Item = &(f32, f32)> {
        self.0.iter().filter(move |b| (from..=to).contains(&b.0))
    }

    /// Where it is loudest between two frequencies, and how loud.
    fn top(&self, from: f32, to: f32) -> (f32, f32) {
        self.within(from, to).copied().fold((from, f32::MIN), |m, b| if b.1 > m.1 { b } else { m })
    }

    /// How loud it is there on the whole, dB a third of an octave.
    fn mean(&self, from: f32, to: f32) -> f32 {
        let (n, sum) = self.within(from, to).fold((0, 0.0), |(n, s), b| (n + 1, s + 10f32.powf(b.1 / 10.0)));
        10.0 * (sum / n.max(1) as f32).max(1e-12).log10()
    }

    /// What brings a stretch to `want` dB under the drum's own note, as far as `least` and `most`
    /// let it.
    fn toward(&self, note: f32, (from, to): (f32, f32), want: f32, (least, most): (f32, f32)) -> f32 {
        round((note + want - self.mean(from, to)).clamp(least, most))
    }
}

/// A drum's EQ, from what its hits lack and have too much of. Every drum gets all of it: the
/// least is what a close microphone needs in any case (it hears too much of the middle and too
/// little of the top).
fn tone(part: Part, s: &Spectrum) -> Vec<Tone> {
    let hz = |v: f32| if v < 1000.0 { v.round() } else { (v / 10.0).round() * 10.0 };
    match part {
        Part::Kick => {
            let (note, top) = s.top(40.0, 100.0);
            let (box_hz, _) = s.top(220.0, 600.0);
            vec![
                cut(BandType::LowCut, 28.0, GENTLE),
                bell(hz(note), 3.0, 1.1),
                bell(hz(box_hz), s.toward(top, (220.0, 600.0), -27.0, (-9.0, -4.0)), 1.0),
                bell(4000.0, s.toward(top, (2800.0, 5600.0), -21.0, (3.0, 9.0)), 0.9),
                // (Up there a kick mic hears cymbals.)
                shelf(BandType::HighShelf, 9000.0, s.toward(top, (8000.0, 12_000.0), -42.0, (0.0, 2.5))),
            ]
        }
        Part::Snare => {
            let (note, top) = s.top(140.0, 260.0);
            let (box_hz, _) = s.top(420.0, 850.0);
            vec![
                cut(BandType::LowCut, (0.55 * note).clamp(70.0, 120.0).round(), DEFAULT_SLOPE),
                bell(hz(note), 2.5, 1.2),
                bell(hz(box_hz), s.toward(top, (420.0, 850.0), -12.0, (-8.0, -3.0)), 1.3),
                // The stick, and apart from it the air over it: a narrower band, and a shelf that begins higher.
                bell(hz(s.top(3400.0, 4800.0).0), s.toward(top, (3200.0, 5200.0), -11.0, (2.5, 7.0)), 1.3),
                shelf(BandType::HighShelf, 10_000.0, s.toward(top, (8500.0, 13_000.0), -19.0, (1.0, 5.0))),
                // The crack: where the stick and the shell meet, under the snap.
                bell(hz(s.top(1150.0, 1750.0).0), s.toward(top, (1100.0, 1800.0), -11.0, (1.0, 4.0)), 1.2),
            ]
        }
        Part::Overhead => {
            let top = s.mean(300.0, 1000.0);
            let (mud_hz, _) = s.top(250.0, 700.0);
            vec![
                shelf(BandType::LowShelf, 160.0, s.toward(top, (80.0, 200.0), -9.0, (-9.0, -4.0))),
                bell(hz(mud_hz), -4.5, 0.8),
                bell(5000.0, s.toward(top, (3500.0, 6500.0), -6.0, (1.5, 5.0)), 0.8),
                shelf(BandType::HighShelf, 9500.0, s.toward(top, (8000.0, 14_000.0), -8.0, (2.0, 6.0))),
            ]
        }
        // (Toms of several sizes in one: a wide lift over all their notes.)
        _ => {
            let (_, top) = s.top(65.0, 220.0);
            let (mud_hz, _) = s.top(280.0, 800.0);
            vec![
                cut(BandType::LowCut, 50.0, GENTLE),
                bell(110.0, 3.0, 0.7),
                bell(hz(mud_hz), s.toward(top, (280.0, 800.0), -14.0, (-9.0, -4.0)), 0.8),
                bell(4200.0, s.toward(top, (2800.0, 6000.0), -11.0, (3.0, 8.0)), 0.8),
                shelf(BandType::HighShelf, 10_000.0, s.toward(top, (8500.0, 12_000.0), -24.0, (0.0, 2.5))),
            ]
        }
    }
}

/// The notes a snare rings on between 200 and 400 Hz once the stick is gone, in all the hits there are: the one that stands most
/// over what is around it first: a very narrow band on each, for the Ring macro. What is over 12 dB
/// is taken off, half of it. (Mite EQ's spectral mode would find them by itself, but delays.)
fn rings(x: &Sound, hits: &[usize], note: f32) -> Vec<Tone> {
    let n = x.ms(300.0).next_power_of_two();
    let fft = realfft::RealFftPlanner::<f32>::new().plan_fft_forward(n);
    let mut power = vec![0.0f64; n / 2 + 1];
    let (mut input, mut output) = (fft.make_input_vec(), fft.make_output_vec());
    // From 20 ms after the hit, for as long as one rings.
    let long = x.ms(300.0);
    for (h, side) in hits.iter().flat_map(|h| x.sides.iter().map(move |s| (h + x.ms(20.0), s))) {
        for (k, v) in input.iter_mut().enumerate() {
            let w = if k < long { (std::f32::consts::PI * k as f32 / long as f32).sin().powi(2) } else { 0.0 };
            *v = side.get(h + k).copied().unwrap_or(0.0) * w;
        }
        if fft.process(&mut input, &mut output).is_ok() {
            // (Each hit counts the same: a loud one is no better witness.)
            let all: f64 = output.iter().map(|o| f64::from(o.norm_sqr())).sum::<f64>().max(1e-20);
            power.iter_mut().zip(&output).for_each(|(p, o)| *p += f64::from(o.norm_sqr()) / all);
        }
    }
    let hz = |k: usize| k as f32 * x.rate / n as f32;
    let bin = |f: f32| ((f / x.rate * n as f32).round() as usize).clamp(1, n / 2);
    let over = |k: usize| {
        let around = median(power[bin(hz(k) * 0.75)..=bin(hz(k) * 1.33)].iter().map(|p| *p as f32).collect());
        10.0 * (power[k] as f32 / around.max(1e-20)).max(1e-6).log10()
    };
    let mut found: Vec<(f32, f32)> = (bin(RINGS_HZ.0)..=bin(RINGS_HZ.1)).filter(|&k| power[k] >= power[k - 1] && power[k] > power[k + 1]).map(|k| (hz(k), over(k))).collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut out: Vec<(f32, f32)> = Vec::new();
    for f in found {
        // (Two in one band's width are one; the first is there whatever it is.)
        if out.len() < RINGS && (f.1 > 4.0 || out.is_empty()) && out.iter().all(|o| (o.0 - f.0).abs() > 22.0) {
            out.push(f);
        }
    }
    // The drum's own note is no fault of it.
    out.iter().map(|&(hz, top)| bell(hz.round(), if (hz / note).ln().abs() < 0.12 { 0.0 } else { -round((0.5 * (top - 12.0)).clamp(0.0, 4.0)) }, 12.0)).collect()
}

/// Where a snare's rings are looked for, and how many at most.
const RINGS_HZ: (f32, f32) = (200.0, 400.0);
const RINGS: usize = 4;

/// The microphones as Mite Kit will line them up, where it is sure. (It does the same on its own
/// once it is there; what is measured here must be measured on that.)
pub fn lined_up(tracks: &[Track], sounds: &[Option<Sound>]) -> Vec<Option<Sound>> {
    let words = |t: &Track| t.name.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_owned).collect::<Vec<_>>();
    let says = |t: &Track, list: &[&str]| words(t).iter().any(|w| list.contains(&w.as_str()));
    let over = |t: &Track| t.is.is_some_and(|g| g.part == Part::Overhead);
    let centre = |t: &Track| over(t) && says(t, &["ohc", "ohm", "c", "m", "mid", "mono", "center", "centre", "middle"]);
    let alone = tracks.iter().zip(sounds).any(|(t, x)| centre(t) && x.is_some());
    let role = |(i, t): (usize, &Track)| match t.is.map(|g| g.part) {
        Some(Part::Kick) => Role::Close(0),
        Some(Part::Snare) => Role::Close(1),
        Some(Part::Tom) => Role::Close(2 + i),
        Some(Part::Overhead) if centre(t) || !alone && !says(t, &["side", "sides"]) => Role::Reference,
        _ => Role::Stay,
    };
    let Some(rate) = sounds.iter().flatten().map(|x| x.rate).next() else { return sounds.to_vec() };
    let known: Vec<(&[f32], Role)> = tracks.iter().enumerate().zip(sounds).map(|(t, x)| x.as_ref().filter(|x| !x.is_empty()).map_or((&[][..], Role::Stay), |x| (&x.sides[0][..], role(t)))).collect();
    let places = mite_dsp::align::solve(&known, f64::from(rate));
    sounds.iter().zip(places).map(|(x, p)| {
        let x = x.as_ref()?;
        let late = ((p.shift * f64::from(rate)).round().max(0.0) as usize).min(x.len());
        if !p.sure || (late, p.inverted) == (0, false) {
            return Some(x.clone());
        }
        let side = if p.inverted { -1.0 } else { 1.0 };
        Some(Sound { rate, sides: from_fn(|s| std::iter::repeat_n(0.0, late).chain(x.sides[s][..x.len() - late].iter().map(|v| v * side)).collect()) })
    }).collect()
}

/// What a crushed copy is better without: the lowest octave, which would hold the compressor down,
/// and the box.
pub const FAT_TONE: [Tone; 4] = [cut(BandType::LowCut, 90.0, DEFAULT_SLOPE), bell(500.0, -5.0, 0.9), bell(1500.0, -2.5, 1.0), shelf(BandType::HighShelf, 6000.0, 3.0)];

/// A reverb beside the drums.
pub struct Space {
    /// Its place in Verb's list of types.
    kind: usize,
    decay_s: f32,
    predelay_ms: f32,
    /// No low end, no box, no hiss.
    tone: [Tone; 3],
    /// How far under the drums, dB.
    under_db: f32,
}

/// The room around the kit: as good as glued to it.
pub const SHORT: Space = Space { kind: ReverbKind::Room as usize, decay_s: 0.7, predelay_ms: 0.0, tone: [cut(BandType::LowCut, 180.0, DEFAULT_SLOPE), bell(450.0, -3.0, 1.0), cut(BandType::HighCut, 10_000.0, GENTLE)], under_db: 14.0 };
/// The tail behind it, which waits until the hit is over.
pub const LONG: Space = Space { kind: ReverbKind::Chamber as usize, decay_s: 2.4, predelay_ms: 25.0, tone: [cut(BandType::LowCut, 280.0, DEFAULT_SLOPE), bell(500.0, -3.0, 1.0), cut(BandType::HighCut, 7000.0, GENTLE)], under_db: 18.0 };

type Set = Vec<(&'static str, f64)>;

/// What a host calls the settings of EQ's first bands.
pub const EQ_NAMES: [[&str; 6]; 10] = [
    ["Band 1 On", "Band 1 Type", "Band 1 Frequency", "Band 1 Gain", "Band 1 Q", "Band 1 Slope"],
    ["Band 2 On", "Band 2 Type", "Band 2 Frequency", "Band 2 Gain", "Band 2 Q", "Band 2 Slope"],
    ["Band 3 On", "Band 3 Type", "Band 3 Frequency", "Band 3 Gain", "Band 3 Q", "Band 3 Slope"],
    ["Band 4 On", "Band 4 Type", "Band 4 Frequency", "Band 4 Gain", "Band 4 Q", "Band 4 Slope"],
    ["Band 5 On", "Band 5 Type", "Band 5 Frequency", "Band 5 Gain", "Band 5 Q", "Band 5 Slope"],
    ["Band 6 On", "Band 6 Type", "Band 6 Frequency", "Band 6 Gain", "Band 6 Q", "Band 6 Slope"],
    ["Band 7 On", "Band 7 Type", "Band 7 Frequency", "Band 7 Gain", "Band 7 Q", "Band 7 Slope"],
    ["Band 8 On", "Band 8 Type", "Band 8 Frequency", "Band 8 Gain", "Band 8 Q", "Band 8 Slope"],
    ["Band 9 On", "Band 9 Type", "Band 9 Frequency", "Band 9 Gain", "Band 9 Q", "Band 9 Slope"],
    ["Band 10 On", "Band 10 Type", "Band 10 Frequency", "Band 10 Gain", "Band 10 Q", "Band 10 Slope"],
];

/// EQ's parameters for `tone`, and its output, dB.
pub fn eq_set(tone: &[Tone], out: f32) -> Set {
    use mite_eq_core::params as eq;
    let mut set = vec![("Output", at(&eq::OUT_GAIN, out))];
    for (n, t) in EQ_NAMES.iter().zip(tone) {
        set.extend([(n[0], 1.0), (n[1], t.kind_at()), (n[2], at(&eq::FREQ, t.hz)), (n[3], at(&eq::GAIN, t.db)), (n[4], at(&eq::Q, t.q)), (n[5], choice(t.slope, eq::SLOPE.choices.len()))]);
    }
    set
}

/// Verb's parameters for `space`, and its output, dB.
pub fn verb_set(space: &Space, out: f32) -> Set {
    use mite_verb_core::params as verb;
    const NAMES: [[&str; 6]; 3] = [
        ["Tone Band 1 On", "Tone Band 1 Type", "Tone Band 1 Frequency", "Tone Band 1 Gain", "Tone Band 1 Q", "Tone Band 1 Slope"],
        ["Tone Band 2 On", "Tone Band 2 Type", "Tone Band 2 Frequency", "Tone Band 2 Gain", "Tone Band 2 Q", "Tone Band 2 Slope"],
        ["Tone Band 3 On", "Tone Band 3 Type", "Tone Band 3 Frequency", "Tone Band 3 Gain", "Tone Band 3 Q", "Tone Band 3 Slope"],
    ];
    // (All wet: the dry drums are on their own tracks.)
    let mut set = vec![("Mix", 1.0), ("Type", choice(space.kind, verb::REVERB_TYPE.choices.len())), ("Decay", at(&verb::DECAY, space.decay_s)), ("Pre-delay", at(&verb::PREDELAY, space.predelay_ms)), ("Output", at(&verb::OUT_GAIN, out))];
    for (n, t) in NAMES.iter().zip(&space.tone) {
        set.extend([(n[0], 1.0), (n[1], t.kind_at()), (n[2], at(&verb::E_FREQ, t.hz)), (n[3], at(&verb::E_GAIN, t.db)), (n[4], at(&verb::E_Q, t.q)), (n[5], choice(t.slope, verb::E_SLOPE.choices.len()))]);
    }
    set
}

/// `x` through a built drum's bus as its settings are now. `now`: an effect's parameter by name,
/// where it is not what the effect starts with.
pub fn through_bus(x: &Sound, now: impl Fn(&str, &str) -> Option<f64>) -> Sound {
    use mite_eq_core::params as eq;
    use mite_sat_core::params as sat;
    let of = |spec: &ParamSpec, effect: &str, name: &str| now(effect, name).map_or(spec.default, |v| match spec.scale {
        ParamScale::Linear => spec.min + (spec.max - spec.min) * v as f32,
        ParamScale::Log => log_value(spec.min, spec.max, v),
    });
    // (Mite Shape's: ±18 dB, and ±24 dB for its output.)
    let shape = |name, reach: f32| now("Mite Shape", name).map_or(0.0, |v| (2.0 * v as f32 - 1.0) * reach);
    let mut s = ShapeSettings::default();
    (s.bands[0].attack_db, s.bands[0].sustain_db) = (shape("Band 1 Attack", 18.0), shape("Band 1 Sustain", 18.0));
    let tone: Vec<Tone> = EQ_NAMES.iter().filter(|n| now("Mite EQ", n[0]).is_some_and(|v| v > 0.5)).map(|n| {
        let pick = |k: usize, of: usize| (now("Mite EQ", n[k]).unwrap_or(0.0) * (of - 1) as f64).round() as usize;
        Tone { kind: BandType::ALL[pick(1, BandType::ALL.len())], hz: of(&eq::FREQ, "Mite EQ", n[2]), db: of(&eq::GAIN, "Mite EQ", n[3]), q: of(&eq::Q, "Mite EQ", n[4]), slope: pick(5, eq::SLOPE.choices.len()) }
    }).collect();
    let mut c = CompSettings { style: mite_comp_core::characters::style(CLEAN, Default::default), ..CompSettings::default() };
    let stage = &mut c.stages[0];
    (stage.on, stage.knee_db, stage.detector) = (true, 6.0, Detector::Peak);
    (stage.threshold_db, stage.ratio) = (of(&comp::S_THRESH, "Mite Comp", "Stage 1 Threshold"), of(&comp::S_RATIO, "Mite Comp", "Stage 1 Ratio"));
    (stage.attack_ms, stage.release_ms) = (of(&comp::S_ATTACK, "Mite Comp", "Stage 1 Attack"), of(&comp::S_RELEASE, "Mite Comp", "Stage 1 Release"));
    let mut d = SatSettings { auto_gain: false, ..SatSettings::default() };
    d.bands[0].punch_db = of(&sat::B_PUNCH, "Mite Sat", "Band 1 Punch");
    (d.bands[0].drive_db, d.bands[0].tone_db) = (of(&sat::B_DRIVE, "Mite Sat", "Band 1 Drive"), of(&sat::B_TONE, "Mite Sat", "Band 1 Tone"));
    [
        Played::Shape(s, shape("Output", 24.0)),
        Played::Eq(tone, of(&eq::OUT_GAIN, "Mite EQ", "Output")),
        Played::Comp(c, of(&comp::MAKEUP, "Mite Comp", "Makeup")),
        Played::Sat(d, of(&sat::B_OUT, "Mite Sat", "Band 1 Output")),
    ].iter().fold(x.clone(), |x, p| p.play(&x))
}

/// One drum's bus: what its effects are set to, from its own busiest stretch.
fn drum(x: &Sound, part: Part) -> Option<Through> {
    let found = hits(x);
    let (lead, len) = (x.ms(500.0), (STRETCH_S * f64::from(x.rate)) as usize);
    let from = busiest(&found, lead, len);
    let here: Vec<usize> = found.iter().filter(|h| (from..from + len).contains(h)).map(|h| h - from).collect();
    if here.len() < FEWEST {
        return None;
    }
    let want = want(part);
    // Back before the next hit, as a rule.
    let gap = median(here.windows(2).map(|w| (w[1] - w[0]) as f32 * 1e3 / x.rate).collect());
    let mut t = Through::new(x.part(from, len));
    t.shape(&here, &want);
    let mut tone = tone(part, &Spectrum::of(&t.sound, &here));
    if part == Part::Snare {
        // (After the first five: a ring, the crack, more rings. The macros know them by their places.)
        let mut rings = rings(x, &found, tone[1].hz).into_iter();
        let crack = tone.pop();
        tone.push(rings.next().unwrap_or(bell(300.0, 0.0, 12.0)));
        tone.extend(crack);
        tone.extend(rings);
    }
    t.eq(&tone, 0.0);
    t.compress(&here, &Squeeze { character: CLEAN, ratio: 4.0, attack_ms: want.attack_ms, release_ms: (0.35 * gap).clamp(50.0, 150.0).round(), cut_db: want.cut_db, level_db: 0.0 });
    t.saturate(&here, want.shave);
    Some(t)
}

/// What was worked out.
#[derive(Debug, Clone, Default)]
pub struct Measured {
    /// Each new track's effects; `None` where the recording does not say.
    pub effects: Vec<Option<Vec<Effect>>>,
    /// The faders of what goes to the master, dB: all the same, so that the loudest hit fits.
    pub down_db: f32,
}

/// The loudest hit of the whole kit comes to this, dBFS: nothing holds it but headroom.
const KIT_TOP_DB: f32 = -3.0;

/// The effects of each new track of `plan`, or `None` where the recording does not say.
/// `sounds`: what the old tracks play, as their faders have them; one that is not known is `None`.
pub fn measure(tracks: &[Track], plan: &Plan, sounds: &[Option<Sound>]) -> Measured {
    let lined_up = lined_up(tracks, sounds);
    let sounds = &lined_up[..];
    let sum = |holds: &[usize]| -> Option<Sound> {
        let parts = holds.iter().map(|&i| sounds.get(i)?.as_ref()).collect::<Option<Vec<_>>>()?;
        let first = parts.first()?;
        let mut all = Sound::silent(first.rate, parts.iter().map(|p| p.len()).max()?);
        parts.iter().for_each(|p| all.add(p, 1.0));
        Some(all)
    };
    let part_of = |i: usize| plan.new[i].holds.first().and_then(|&h| tracks[h].is).map_or(Part::Tom, |g| g.part);
    let raw: Vec<Option<Sound>> = plan.new.iter().map(|n| sum(&n.holds)).collect();

    // The drums, each by itself, side by side.
    let drums: Vec<Option<Through>> = std::thread::scope(|s| {
        let work: Vec<_> = plan.new.iter().zip(&raw).enumerate().map(|(i, (n, x))| (n.chain == Chain::Drum).then(|| s.spawn(move || drum(x.as_ref()?, part_of(i))))).collect();
        work.into_iter().map(|w| w.and_then(|w| w.join().ok().flatten())).collect()
    });
    let mut out: Vec<Option<Vec<Effect>>> = drums.iter().map(|d| d.as_ref().map(|t| t.effects.clone())).collect();

    // Then all together, where there is most of everything. (An older bus is not known.)
    let buses: Vec<usize> = (0..plan.new.len()).filter(|&i| plan.new[i].chain == Chain::Drum).collect();
    let known = !buses.is_empty() && buses.iter().all(|&i| raw[i].is_some()) && plan.sends.iter().all(|s| matches!(s.from, Place::New(_)));
    let mut done: Vec<(usize, Through)> = Vec::new();
    if let Some(overheads) = (0..plan.new.len()).find(|&i| plan.new[i].chain == Chain::Overheads) {
        out[overheads] = raw[overheads].as_ref().and_then(|x| {
            let (mut t, here) = stretch_of(x)?;
            // (Fast: the snare is louder up there than the cymbals, and has its own track for its snap.)
            t.compress(&here, &Squeeze { character: CLEAN, ratio: 8.0, attack_ms: 0.3, release_ms: 60.0, cut_db: 6.0, level_db: 0.0 });
            let tone = tone(Part::Overhead, &Spectrum::of(&t.sound, &here));
            // The loudest hit of all that was listened to, not of the stretch alone.
            let level = Played::Eq(tone.clone(), 0.0);
            let match_db = t.sound.loudness() - level.play(&t.sound).loudness();
            let top = level.play(&t.played.iter().fold(x.clone(), |x, p| p.play(&x))).peak(0, usize::MAX / 2) + match_db;
            t.eq(&tone, (OH_TOP_DB - top).min(0.0));
            let effects = t.effects.clone();
            done.push((overheads, t));
            Some(effects)
        });
    }
    if !known {
        return Measured { effects: out, down_db: 0.0 };
    }
    let whole = |i: usize| raw[i].as_ref().filter(|x| !x.is_empty());
    let Some(first) = buses.iter().find_map(|&i| whole(i)) else { return Measured { effects: out, down_db: 0.0 } };
    let longest = (0..plan.new.len()).filter_map(whole).map(Sound::len).max().unwrap_or(0);
    let mut all = Sound::silent(first.rate, longest);
    buses.iter().filter_map(|&i| whole(i)).for_each(|x| all.add(x, 1.0));
    let found = hits(&all);
    let len = (STRETCH_S * f64::from(all.rate)) as usize;
    let from = busiest(&found, all.ms(500.0), len);
    let played: Vec<(usize, Sound)> = std::thread::scope(|s| {
        let work: Vec<_> = buses.iter().map(|&i| { let (x, t) = (&raw[i], &drums[i]); s.spawn(move || Some((i, t.iter().flat_map(|t| &t.played).fold(x.as_ref()?.part(from, len), |x, p| p.play(&x)))))  }).collect();
        work.into_iter().filter_map(|w| w.join().ok().flatten()).collect()
    });
    let mut kit = Sound::silent(all.rate, len.min(all.len().saturating_sub(from)));
    played.iter().for_each(|(_, x)| kit.add(x, 1.0));
    // (Hats and rooms lie in the drums' own folder.)
    (0..plan.new.len()).filter(|&i| plan.new[i].chain == Chain::Drums).filter_map(whole).for_each(|x| kit.add(&x.part(from, len), 1.0));
    let here = hits(&kit);
    if here.len() < FEWEST {
        return Measured { effects: out, down_db: 0.0 };
    }
    let under = kit.loudness();
    for (i, n) in plan.new.iter().enumerate() {
        // What the sends bring.
        let sent = || {
            let mut x = Sound::silent(kit.rate, kit.len());
            for s in plan.sends.iter().filter(|s| s.to == Place::New(i)) {
                if let Some((_, y)) = played.iter().find(|p| Place::New(p.0) == s.from) {
                    x.add(y, mite_dsp::db_to_gain(s.db as f32));
                }
            }
            x
        };
        out[i] = match n.chain {
            Chain::Drums => {
                let mut t = Through::new(kit.clone());
                t.compress(&here, &Squeeze { character: BUS, ratio: 2.0, attack_ms: 30.0, release_ms: 120.0, cut_db: 2.0, level_db: 0.0 });
                t.eq(&DRUMS_TONE, 0.0);
                t.saturate(&here, 1.0);
                let effects = t.effects.clone();
                done.push((i, t));
                Some(effects)
            }
            Chain::Fat => {
                let mut t = Through::new(sent());
                t.eq(&FAT_TONE, 0.0);
                let level_db = under - FAT_UNDER_DB - t.sound.loudness();
                t.compress(&here, &Squeeze { character: CLEAN, ratio: 8.0, attack_ms: 3.0, release_ms: 80.0, cut_db: 12.0, level_db });
                let effects = t.effects.clone();
                done.push((i, t));
                Some(effects)
            }
            Chain::Short | Chain::Long => {
                let space = if n.chain == Chain::Short { SHORT } else { LONG };
                let mut t = Through::new(sent());
                t.space(&space, under - space.under_db);
                Some(t.effects)
            }
            Chain::Drum | Chain::Overheads => continue,
        };
    }
    // All of it from end to end, for its loudest hit. (The reverbs are far under it.)
    let buses: Vec<(usize, Sound)> = std::thread::scope(|s| {
        let work: Vec<_> = buses.iter().map(|&i| { let (x, t) = (&raw[i], &drums[i]); s.spawn(move || Some((i, t.iter().flat_map(|t| &t.played).fold(x.clone()?, |x, p| p.play(&x))))) }).collect();
        work.into_iter().filter_map(|w| w.join().ok().flatten()).collect()
    });
    let top = std::thread::scope(|s| {
        let (raw, buses) = (&raw, &buses);
        let work: Vec<_> = done.iter().map(|(i, t)| s.spawn(move || {
            let mut x = Sound::silent(first.rate, longest);
            match plan.new[*i].chain {
                Chain::Drums => buses.iter().map(|b| (&b.1, 1.0)).chain(raw[*i].iter().map(|x| (x, 1.0))).for_each(|(y, g)| x.add(y, g)),
                Chain::Fat => plan.sends.iter().filter(|s| s.to == Place::New(*i)).for_each(|s| if let Some(b) = buses.iter().find(|b| Place::New(b.0) == s.from) { x.add(&b.1, mite_dsp::db_to_gain(s.db as f32)) }),
                _ => raw[*i].iter().for_each(|y| x.add(y, 1.0)),
            }
            t.played.iter().fold(x, |x, p| p.play(&x))
        })).collect();
        let mut all = Sound::silent(first.rate, longest);
        work.into_iter().filter_map(|w| w.join().ok()).for_each(|x| all.add(&x, 1.0));
        all.peak(0, longest)
    });
    Measured { effects: out, down_db: round((KIT_TOP_DB - top).clamp(-18.0, 0.0)) }
}

/// The busiest stretch of `x`, and where the hits are in it.
fn stretch_of(x: &Sound) -> Option<(Through, Vec<usize>)> {
    let found = hits(x);
    let len = (STRETCH_S * f64::from(x.rate)) as usize;
    let from = busiest(&found, x.ms(500.0), len);
    let here: Vec<usize> = found.iter().filter(|h| (from..from + len).contains(h)).map(|h| h - from).collect();
    (here.len() >= FEWEST).then(|| (Through::new(x.part(from, len)), here))
}
