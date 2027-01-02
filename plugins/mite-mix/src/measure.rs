//! Settings measured from the recording: each new track's effects are tried on what will go
//! through them, with the plugins' own engines, until they do what is wanted of them.
//!
//! Two rules. Nothing here delays the sound (user: these mixes are made while the band still
//! records), so no limiter, no lookahead, no oversampling. And an effect leaves the level as it
//! was, by its own auto gain: it is handed what it will hear, to measure on.

use std::array::from_fn;

use mite_comp_core::params as comp;
use mite_core::{ParamScale, ParamSpec};
use mite_dsp::align::Role;
use mite_dsp::auto_gain::{heard_before, Measured as Exact, Sample};
use mite_dsp::deess::{DeEssSettings, DeEsser};
use mite_dsp::dynamics::{CompSettings, Compressor, Detector};
use mite_dsp::eq::{BandSettings, BandType, Dynamics, DEFAULT_SLOPE};
use mite_dsp::loudness::KWeighting;
use mite_dsp::reverb::{Reverb, ReverbKind, ReverbSettings};
use mite_dsp::sat::{Model, SatSettings, Saturator};
use mite_dsp::shape::{ShapeSettings, Shaper};
use mite_plugin::{log_position, log_value};
use mite_plugin::session::Effect;
use mite_session::{Chain, Family, Part, Place, Plan, Track};

const CHUNK: usize = 64;
/// What is tried out is this long, s: the stretch with the most hits.
pub(crate) const STRETCH_S: f64 = 12.0;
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

    pub(crate) fn part(&self, from: usize, len: usize) -> Self {
        let from = from.min(self.len());
        let to = (from + len).min(self.len());
        Self { rate: self.rate, sides: from_fn(|c| self.sides[c][from..to].to_vec()) }
    }

    pub(crate) fn ms(&self, ms: f32) -> usize {
        (ms * 0.001 * self.rate) as usize
    }

    /// The highest peak of a stretch, dB.
    pub(crate) fn peak(&self, from: usize, len: usize) -> f32 {
        let to = (from + len).min(self.len());
        db(self.sides.iter().flat_map(|s| &s[from.min(to)..to]).fold(0.0f32, |m, x| m.max(x.abs())))
    }

    /// The mean level of a stretch, dB (the two sides' mean).
    pub(crate) fn level(&self, from: usize, len: usize) -> f32 {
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

pub(crate) fn median(mut v: Vec<f32>) -> f32 {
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
pub(crate) fn busiest(hits: &[usize], lead: usize, len: usize) -> usize {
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

pub(crate) fn round(x: f32) -> f32 {
    (x * 10.0).round() / 10.0
}

/// Where a host has `v` of `spec`.
pub(crate) fn at(spec: &ParamSpec, v: f32) -> f64 {
    match spec.scale {
        ParamScale::Linear => f64::from((v - spec.min) / (spec.max - spec.min)),
        ParamScale::Log => log_position(spec.min, spec.max, v),
    }
}

pub(crate) fn choice(i: usize, of: usize) -> f64 {
    i as f64 / (of - 1) as f64
}

/// An engine as it was set, and the gain after it, dB.
#[derive(Clone)]
pub(crate) enum Played {
    Shape(ShapeSettings, f32),
    Comp(CompSettings, f32),
    Sat(SatSettings, f32),
    Eq(Vec<Tone>, f32),
    /// (It has no gain to make up: an ess is no part of how loud a voice is.)
    DeEss(DeEssSettings),
}

impl Played {
    /// What its auto gain makes of `x`, dB, and `x` as the effect is to be handed it.
    fn auto(&self, x: &Sound) -> (f32, String) {
        fn of<S: Exact>(s: &S, x: &Sound) -> (f32, String) {
            let n = ((4.0 * x.rate) as usize).min(x.len());
            let sides = [&x.sides[0][..n], &x.sides[1][..n]];
            (s.makeup_db(&Sample::of(sides, None, x.rate, S::FULL_RANGE))[0].unwrap_or(0.0), heard_before::<S>(sides, x.rate))
        }
        // (From where the most is going on.)
        let n = (4.0 * x.rate) as usize;
        let found = hits(x);
        let found = if found.len() < FEWEST { crate::band::moments(x) } else { found };
        let x = &x.part(busiest(&found, x.ms(200.0), n).min(x.len().saturating_sub(n)), n);
        match self {
            Played::Shape(s, _) => of(s, x),
            Played::Comp(s, _) => of(s, x),
            Played::Sat(s, _) => of(s, x),
            Played::Eq(tone, _) => of(&mite_eq_core::dsp::EqQuestion { bands: bands(tone), mono: false, live: true }, x),
            Played::DeEss(_) => (0.0, String::new()),
        }
    }

    /// Louder by `db` than it is.
    fn and(self, db: f32) -> Self {
        match self {
            Played::Shape(s, o) => Played::Shape(s, o + db),
            Played::Comp(s, o) => Played::Comp(s, o + db),
            Played::Sat(s, o) => Played::Sat(s, o + db),
            Played::Eq(s, o) => Played::Eq(s, o + db),
            Played::DeEss(_) => self,
        }
    }

    pub(crate) fn play(&self, x: &Sound) -> Sound {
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
                let s = bands(tone);
                let mut e = mite_eq_core::dsp::EqEngine::new(x.rate, &s, 0.0);
                e.set_spectral_live(true);
                e.prepare(x.rate, &s, 0.0);
                let y = x.through(|c| { e.process(c, &s, 0.0, None, None); });
                (y, e.latency(), *out)
            }
            Played::DeEss(s) => {
                let mut e = DeEsser::new(x.rate, s);
                let y = x.through(|c| { e.process(c, s); });
                (y, e.latency(), 0.0)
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

fn bands(tone: &[Tone]) -> [BandSettings; mite_eq_core::params::BANDS] {
    from_fn(|i| tone.get(i).map_or_else(BandSettings::default, Tone::band))
}

/// A sound and the effects it has been through.
pub(crate) struct Through {
    pub sound: Sound,
    pub effects: Vec<Effect>,
    pub played: Vec<Played>,
}

impl Through {
    pub(crate) fn new(sound: Sound) -> Self {
        Self { sound, effects: Vec::new(), played: Vec::new() }
    }

    /// Puts in `p`, with its auto gain on and `set` for the rest.
    fn go(&mut self, name: &'static str, auto: &'static str, mut set: Set, p: Played) {
        let (db, heard) = p.auto(&self.sound);
        set.push((auto, 1.0));
        self.effects.push(Effect { name, on: true, set, heard: Some(heard) });
        let p = p.and(db);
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
        // (The ranges of its parameters: Mite Shape is no library to link.)
        self.go("Mite Shape", "Auto Gain", vec![("Band 1 Attack", f64::from(attack + 18.0) / 36.0), ("Band 1 Sustain", f64::from(sustain + 18.0) / 36.0)], Played::Shape(s, 0.0));
    }

    /// Compresses the middle one of `hits` by `cut` dB.
    pub(crate) fn compress(&mut self, hits: &[usize], c: &Squeeze) {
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
        let set = vec![
            ("Character", choice(c.character, comp::CHARACTER.choices.len())),
            ("Makeup", at(&comp::MAKEUP, c.level_db.clamp(comp::MAKEUP.min, comp::MAKEUP.max))),
            ("Stage 1 Detector", choice(0, comp::S_DET.choices.len())),
            ("Stage 1 Threshold", at(&comp::S_THRESH, threshold)),
            ("Stage 1 Ratio", at(&comp::S_RATIO, c.ratio)),
            ("Stage 1 Attack", at(&comp::S_ATTACK, c.attack_ms)),
            ("Stage 1 Release", at(&comp::S_RELEASE, c.release_ms)),
        ];
        self.go("Mite Comp", "Auto Makeup", set, Played::Comp(s, c.level_db));
    }

    /// Drives it until its hits stand `shave` dB less over the rest.
    fn saturate(&mut self, hits: &[usize], model: Model, shave: f32, (bright, spare): (f32, f32)) {
        let x = &self.sound;
        let crest = |y: &Sound| median(hits.iter().map(|&h| y.peak(h, y.ms(8.0))).collect()) - y.loudness();
        let with = |drive: f32| {
            let mut s = SatSettings { auto_gain: false, ..SatSettings::default() };
            (s.bands[0].drive_db, s.bands[0].model, s.bands[0].tone_db, s.bands[0].punch_db) = (drive, model, bright, spare);
            s
        };
        let play = |drive: f32| Played::Sat(with(drive), 0.0).play(x);
        let before = crest(x);
        let drive = round(solve(0.0, 36.0, shave, |d| before - crest(&play(d))));
        self.drive(model, drive, (bright, spare));
    }

    /// What is crushed already has no hits to measure by: they are driven to `over` dBFS.
    fn saturate_to(&mut self, hits: &[usize], model: Model, over: f32) {
        let x = &self.sound;
        let peak = median(hits.iter().map(|&h| x.peak(h, x.ms(60.0))).collect());
        self.drive(model, round((over - peak).clamp(6.0, 30.0)), (0.0, 0.0));
    }

    pub(crate) fn drive(&mut self, model: Model, drive: f32, (bright, spare): (f32, f32)) {
        use mite_sat_core::params as sat;
        let mut s = SatSettings { auto_gain: false, ..SatSettings::default() };
        (s.bands[0].drive_db, s.bands[0].model, s.bands[0].tone_db, s.bands[0].punch_db) = (drive, model, bright, spare);
        self.go("Mite Sat", "Auto Gain", vec![("Oversampling", 0.0), ("Band 1 Model", model_at(model)), ("Band 1 Drive", at(&sat::B_DRIVE, drive)), ("Band 1 Tone", at(&sat::B_TONE, bright)), ("Band 1 Punch", at(&sat::B_PUNCH, spare))], Played::Sat(s, 0.0));
    }

    /// Turns down the saturation that was put in last, behind it.
    fn quieter(&mut self, db: f32) {
        use mite_sat_core::params as sat;
        let db = db.max(sat::OUT_GAIN.min);
        if let (Some(e), Some(p)) = (self.effects.last_mut().filter(|e| e.name == "Mite Sat"), self.played.pop()) {
            e.set.push(("Output", at(&sat::OUT_GAIN, db)));
            self.played.push(p.and(db));
            self.sound = std::mem::take(&mut self.sound).louder(db);
        }
    }

    /// An EQ, louder than it came by `level_db`.
    pub(crate) fn eq(&mut self, tone: &[Tone], level_db: f32) {
        let level_db = round(level_db).clamp(-24.0, 24.0);
        self.go("Mite EQ", "Auto Gain", eq_set(tone, level_db), Played::Eq(tone.to_vec(), level_db));
    }

    /// A reverb, as loud as `level` (dB, [`Sound::loudness`]).
    pub(crate) fn space(&mut self, space: &Space, level: f32) {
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
        self.effects.push(Effect { name: "Mite Verb", on: true, set: verb_set(space, out), heard: None });
        self.sound = y.louder(out);
    }
}

impl Sound {
    pub(crate) fn louder(mut self, db: f32) -> Self {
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
    ratio: f32,
    /// Against back before the next hit.
    release: f32,
    /// The saturation's tone, and how far it spares the hits, dB.
    bright: f32,
    spare: f32,
}

/// In the chain itself a compressor lets the hit through and holds what follows; what is fast is
/// DRUM FAT, beside it (user, 2027-01-01).
pub(crate) const SLOW_MS: f32 = 30.0;
/// Tape on the drums themselves, tube on the crushed copy (user, 2027-01-01).
pub const IN_CHAIN: Model = Model::Tape;
pub const BESIDE: Model = Model::Tube;

/// Where a host has it.
pub fn model_at(m: Model) -> f64 {
    choice(m.index(), Model::ALL.len())
}

pub(crate) const FAST_MS: f32 = 0.5;

/// Kick and snare as the user set them on a real kit (2027-01-02: "i have set up sound on kick and
/// snare … save those settings"), here and in [`tone`]: what depends on how loud it was recorded is
/// said against its hits, and comes out as they had it on that kit.
fn want(part: Part) -> Want {
    match part {
        Part::Kick => Want { punch: 17.9, ring: 1.6, attack_ms: SLOW_MS, cut_db: 6.6, shave: 1.45, ratio: 9.0, release: 1.0, bright: 0.8, spare: -1.7 },
        Part::Snare => Want { punch: 24.3, ring: 1.7, attack_ms: SLOW_MS, cut_db: 4.9, shave: 3.3, ratio: 7.9, release: 1.2, bright: 0.35, spare: 0.0 },
        _ => Want { punch: 24.0, ring: 3.0, attack_ms: SLOW_MS, cut_db: 4.0, shave: 2.0, ratio: 4.0, release: 1.0, bright: 0.0, spare: 0.0 },
    }
}

pub(crate) struct Squeeze {
    pub character: usize,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub cut_db: f32,
    /// Louder than it came by this, dB.
    pub level_db: f32,
}

/// Comp's characters by their place in its list.
pub(crate) const CLEAN: usize = 0;
const BUS: usize = 4;
/// How far under the drums the crushed copy lies, dB: to be heard. (At 9 it added 1 dB to the kit;
/// user, 2027-01-01: "doesnt come as loud as i would expect".)
pub const FAT_UNDER_DB: f32 = 1.8;

/// The overheads stay under this, dBFS: a snare in two or three of them adds up to more than the
/// rest of the kit.
const OH_TOP_DB: f32 = -4.0;

/// One band of an EQ.
#[derive(Clone, Copy)]
pub struct Tone {
    pub(crate) kind: BandType,
    pub(crate) hz: f32,
    pub(crate) db: f32,
    pub(crate) q: f32,
    /// A cut's place among the slopes.
    pub(crate) slope: usize,
    /// Spectral: how far it moves what stands out of its surroundings, dB, and how it finds it.
    pub(crate) rings: Option<(f32, &'static Rings)>,
    /// A place kept free.
    pub(crate) off: bool,
}

pub(crate) const fn bell(hz: f32, db: f32, q: f32) -> Tone {
    Tone { kind: BandType::Bell, hz, db, q, slope: DEFAULT_SLOPE, rings: None, off: false }
}

pub(crate) const fn cut(kind: BandType, hz: f32, slope: usize) -> Tone {
    Tone { kind, hz, db: 0.0, q: std::f32::consts::FRAC_1_SQRT_2, slope, rings: None, off: false }
}

/// 12 dB/oct.
pub(crate) const GENTLE: usize = 1;
/// 18 dB/oct.
pub(crate) const STEEPER: usize = 2;

impl Tone {
    fn band(&self) -> BandSettings {
        let dynamics = self.rings.map_or_else(Dynamics::default, |(range_db, how)| Dynamics { enabled: true, spectral: true, relative: true, relative_db: f64::from(how.over_db), ratio: f64::from(how.ratio), range_db: f64::from(range_db), attack_ms: f64::from(how.attack_ms), release_ms: f64::from(how.release_ms), smoothing: f64::from(how.smooth) / 100.0, ..Dynamics::default() });
        BandSettings { dynamics, enabled: !self.off, kind: self.kind, freq: f64::from(self.hz), gain_db: f64::from(self.db), q: f64::from(self.q), slope: self.slope, ..BandSettings::default() }
    }

    fn kind_at(&self) -> f64 {
        choice(BandType::ALL.iter().position(|k| *k == self.kind).unwrap_or(0), BandType::ALL.len())
    }
}

pub(crate) const fn shelf(kind: BandType, hz: f32, db: f32) -> Tone {
    Tone { kind, hz, db, q: std::f32::consts::FRAC_1_SQRT_2, slope: DEFAULT_SLOPE, rings: None, off: false }
}

/// The drums together: weight, less of what all of them have in the middle, edge and air.
const DRUMS_TONE: [Tone; 4] = [bell(85.0, 2.0, 0.8), bell(420.0, -3.0, 0.9), bell(4000.0, 1.0, 0.9), shelf(BandType::HighShelf, 11_000.0, 2.0)];

/// What a drum's hits sound like: how loud each third of an octave is, dB.
pub(crate) struct Spectrum(Vec<(f32, f32)>);

/// So much of a hit is looked at, ms.
const HIT_MS: f32 = 300.0;

impl Spectrum {
    pub(crate) fn of(x: &Sound, hits: &[usize]) -> Self {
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
    pub(crate) fn top(&self, from: f32, to: f32) -> (f32, f32) {
        self.within(from, to).copied().fold((from, f32::MIN), |m, b| if b.1 > m.1 { b } else { m })
    }

    /// How loud it is there on the whole, dB a third of an octave.
    pub(crate) fn mean(&self, from: f32, to: f32) -> f32 {
        let (n, sum) = self.within(from, to).fold((0, 0.0), |(n, s), b| (n + 1, s + 10f32.powf(b.1 / 10.0)));
        10.0 * (sum / n.max(1) as f32).max(1e-12).log10()
    }

    /// What brings a stretch to `want` dB under the drum's own note, as far as `least` and `most`
    /// let it.
    pub(crate) fn toward(&self, note: f32, (from, to): (f32, f32), want: f32, (least, most): (f32, f32)) -> f32 {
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
            vec![
                cut(BandType::LowCut, 28.0, GENTLE),
                bell(60.0, 3.0, 1.6),
                bell(400.0, -7.2, 1.3),
                bell(4000.0, 5.4, 1.3),
                bell(8000.0, 6.4, 1.4),
                bell(120.0, -3.1, 1.6),
                bell(1800.0, 6.9, 1.3),
            ]
        }
        Part::Snare => {
            let (note, _) = s.top(140.0, 260.0);
            vec![
                cut(BandType::LowCut, (0.55 * note).clamp(70.0, 120.0).round(), DEFAULT_SLOPE),
                bell(190.0, 4.4, 1.6),
                // (Clear of what Ring turns, 200 to 400 Hz: user, 2027-01-01.)
                bell(650.0, -6.8, 1.6),
                // The stick, and an octave over it the sizzle: a bell too, no shelf (user, 2027-01-01).
                bell(hz(s.top(3400.0, 4800.0).0), 4.2, 1.3),
                bell(8000.0, 6.7, 1.4),
                // The crack: where the stick and the shell meet, under the snap.
                bell(hz(s.top(1150.0, 1750.0).0), 1.3, 1.2),
            ]
        }
        // (The same places as in a drum, so the macros find them. Each dial has its own stretch.)
        Part::Overhead => {
            let top = s.mean(300.0, 1000.0);
            vec![
                // (Kit: from 120 Hz up as deep as the 8 dB shelf a real kit wanted, and cleaner under it.)
                cut(BandType::LowCut, 150.0, GENTLE),
                Tone { off: true, ..bell(160.0, 0.0, 1.0) },
                bell(450.0, -4.5, 1.0),
                bell(6000.0, s.toward(top, (4500.0, 7500.0), -6.0, (1.5, 5.0)), 1.3),
                shelf(BandType::HighShelf, 11_000.0, s.toward(top, (9000.0, 14_000.0), -8.0, (2.0, 6.0))),
                Tone { rings: Some((-3.0, &HARSH)), ..bell(HARSH.hz, -1.2, HARSH.q) },
            ]
        }
        // (Toms of several sizes in one: the floor's note and the racks'.)
        _ => {
            let (_, top) = s.top(65.0, 220.0);
            vec![
                cut(BandType::LowCut, 50.0, GENTLE),
                bell(80.0, 2.0, 1.6),
                bell(450.0, s.toward(top, (340.0, 600.0), -14.0, (-9.0, -4.0)), 1.3),
                bell(4500.0, s.toward(top, (3200.0, 6000.0), -11.0, (3.0, 8.0)), 1.3),
                // (Cymbals, up there.)
                bell(8000.0, s.toward(top, (6500.0, 9800.0), -20.0, (0.0, 2.5)), 1.4),
                bell(150.0, 2.0, 1.6),
                bell(1800.0, s.toward(top, (1400.0, 2300.0), -16.0, (0.0, 4.0)), 1.3),
            ]
        }
    }
}

/// What switches on band `i` of a drum's EQ where an older build has none, doing nothing yet.
pub fn empty_band(part: Part, i: usize) -> Vec<(&'static str, f64)> {
    use mite_eq_core::params as eq;
    let drum = Family::of(part) == Family::Drums;
    let (tone, n) = (if drum { tone(part, &Spectrum(Vec::new())) } else { crate::band::tone(part, None) }, EQ_NAMES[i]);
    tone.get(i).map_or_else(Vec::new, |t| vec![(n[0], 1.0), (n[1], t.kind_at()), (n[2], at(&eq::FREQ, t.hz)), (n[3], at(&eq::GAIN, 0.0)), (n[4], at(&eq::Q, t.q))])
}

/// The notes a snare rings on lie between 200 and 400 Hz, other ones for every snare and tuning:
/// one spectral band over all of it finds what stands out there by itself.
#[derive(Debug)]
pub(crate) struct Rings {
    pub hz: f32,
    pub q: f32,
    pub over_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub smooth: f32,
}

static RINGS: Rings = Rings { hz: 283.0, q: 1.4, over_db: 1.0, ratio: 20.0, attack_ms: 60.0, release_ms: 1000.0, smooth: 0.0 };
static RING_BAND: Tone = Tone { rings: Some((-3.8, &RINGS)), ..bell(283.0, 0.0, 1.4) };
/// Cymbals hurt between 2 and 4 kHz, each at other places, and for as long as they ring.
pub(crate) static HARSH: Rings = Rings { hz: 3000.0, q: 1.5, over_db: 0.5, ratio: 20.0, attack_ms: 10.0, release_ms: 250.0, smooth: 0.0 };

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
    let known: Vec<(&[f32], Role)> = tracks.iter().enumerate().zip(sounds).map(|(t, x)| x.as_ref().filter(|x| !x.is_empty() && t.1.is.is_some_and(|g| Family::of(g.part) == Family::Drums)).map_or((&[][..], Role::Stay), |x| (&x.sides[0][..], role(t)))).collect();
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

/// What a crushed copy is better without: the lows, which would hold the compressor down, the box,
/// and what hisses over 10 kHz (the cuts: user, 2027-01-01).
pub const FAT_TONE: [Tone; 5] = [cut(BandType::LowCut, 150.0, GENTLE), bell(500.0, -5.0, 0.9), bell(1500.0, -2.5, 1.0), shelf(BandType::HighShelf, 6000.0, 3.0), cut(BandType::HighCut, 10_000.0, STEEPER)];

/// A reverb beside the drums.
pub struct Space {
    /// Its place in Verb's list of types.
    pub(crate) kind: usize,
    pub(crate) decay_s: f32,
    pub(crate) predelay_ms: f32,
    /// No low end, no box, no hiss.
    pub(crate) tone: [Tone; 3],
    /// How far under what it belongs to, dB.
    pub(crate) under_db: f32,
}

/// The room around the kit: as good as glued to it.
pub const SHORT: Space = Space { kind: ReverbKind::Room as usize, decay_s: 0.7, predelay_ms: 0.0, tone: [cut(BandType::LowCut, 180.0, DEFAULT_SLOPE), bell(450.0, -3.0, 1.0), cut(BandType::HighCut, 10_000.0, GENTLE)], under_db: 8.0 };
/// The tail behind it, which waits until the hit is over.
pub const LONG: Space = Space { kind: ReverbKind::Chamber as usize, decay_s: 2.4, predelay_ms: 25.0, tone: [cut(BandType::LowCut, 280.0, DEFAULT_SLOPE), bell(500.0, -3.0, 1.0), cut(BandType::HighCut, 7000.0, GENTLE)], under_db: 15.0 };

pub(crate) type Set = Vec<(&'static str, f64)>;

/// What a host calls the settings of EQ's first bands.
pub const EQ_NAMES: [[&str; 6]; 7] = [
    ["Band 1 On", "Band 1 Type", "Band 1 Frequency", "Band 1 Gain", "Band 1 Q", "Band 1 Slope"],
    ["Band 2 On", "Band 2 Type", "Band 2 Frequency", "Band 2 Gain", "Band 2 Q", "Band 2 Slope"],
    ["Band 3 On", "Band 3 Type", "Band 3 Frequency", "Band 3 Gain", "Band 3 Q", "Band 3 Slope"],
    ["Band 4 On", "Band 4 Type", "Band 4 Frequency", "Band 4 Gain", "Band 4 Q", "Band 4 Slope"],
    ["Band 5 On", "Band 5 Type", "Band 5 Frequency", "Band 5 Gain", "Band 5 Q", "Band 5 Slope"],
    ["Band 6 On", "Band 6 Type", "Band 6 Frequency", "Band 6 Gain", "Band 6 Q", "Band 6 Slope"],
    ["Band 7 On", "Band 7 Type", "Band 7 Frequency", "Band 7 Gain", "Band 7 Q", "Band 7 Slope"],
];

/// How far the spectral band goes.
pub const RING_RANGE: &str = "Band 6 Dynamic Range";
/// Where it is among the bands.
pub const RING_PLACE: usize = 5;

/// EQ's parameters for `tone`, and its output, dB.
pub fn eq_set(tone: &[Tone], out: f32) -> Set {
    use mite_eq_core::params as eq;
    let mut set = vec![("Output", at(&eq::OUT_GAIN, out))];
    for (n, t) in EQ_NAMES.iter().zip(tone) {
        set.extend([(n[0], f64::from(u8::from(!t.off))), (n[1], t.kind_at()), (n[2], at(&eq::FREQ, t.hz)), (n[3], at(&eq::GAIN, t.db)), (n[4], at(&eq::Q, t.q)), (n[5], choice(t.slope, eq::SLOPE.choices.len()))]);
    }
    if let Some((range, how)) = tone.get(RING_PLACE).and_then(|t| t.rings) {
        set.extend([
            ("Spectral Zero Latency", 1.0),
            (RING_RANGE, at(&eq::RANGE, range)),
            ("Band 6 Dynamic", 1.0),
            ("Band 6 Spectral", 1.0),
            ("Band 6 Spectral Relative", 1.0),
            ("Band 6 Relative Threshold", at(&eq::RTHRESH, how.over_db)),
            ("Band 6 Ratio", at(&eq::RATIO, how.ratio)),
            ("Band 6 Attack", at(&eq::ATTACK, how.attack_ms)),
            ("Band 6 Release", at(&eq::RELEASE, how.release_ms)),
            ("Band 6 Spectral Smoothing", at(&eq::SSMOOTH, how.smooth)),
        ]);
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
    // (Mite Shape's: ±18 dB.)
    let shape = |name| now("Mite Shape", name).map_or(0.0, |v| (2.0 * v as f32 - 1.0) * 18.0);
    let mut s = ShapeSettings::default();
    (s.bands[0].attack_db, s.bands[0].sustain_db) = (shape("Band 1 Attack"), shape("Band 1 Sustain"));
    let tone: Vec<Tone> = EQ_NAMES.iter().enumerate().map(|(i, n)| {
        let pick = |k: usize, of: usize| (now("Mite EQ", n[k]).unwrap_or(0.0) * (of - 1) as f64).round() as usize;
        let hz = of(&eq::FREQ, "Mite EQ", n[2]);
        let how = if hz > 3600.0 { &crate::band::FIZZ } else if hz > 1000.0 { &HARSH } else { &RINGS };
        Tone { off: now("Mite EQ", n[0]).is_none_or(|v| v <= 0.5), kind: BandType::ALL[pick(1, BandType::ALL.len())], hz, db: of(&eq::GAIN, "Mite EQ", n[3]), q: of(&eq::Q, "Mite EQ", n[4]), slope: pick(5, eq::SLOPE.choices.len()), rings: (i == RING_PLACE && now("Mite EQ", "Band 6 Spectral").is_some_and(|v| v > 0.5)).then(|| (of(&eq::RANGE, "Mite EQ", RING_RANGE), how)) }
    }).collect();
    let mut c = CompSettings { style: mite_comp_core::characters::style(CLEAN, Default::default), ..CompSettings::default() };
    let stage = &mut c.stages[0];
    (stage.on, stage.knee_db, stage.detector) = (true, 6.0, Detector::Peak);
    (stage.threshold_db, stage.ratio) = (of(&comp::S_THRESH, "Mite Comp", "Stage 1 Threshold"), of(&comp::S_RATIO, "Mite Comp", "Stage 1 Ratio"));
    (stage.attack_ms, stage.release_ms) = (of(&comp::S_ATTACK, "Mite Comp", "Stage 1 Attack"), of(&comp::S_RELEASE, "Mite Comp", "Stage 1 Release"));
    let mut d = SatSettings { auto_gain: false, ..SatSettings::default() };
    d.bands[0].model = now("Mite Sat", "Band 1 Model").map_or(Model::DEFAULT, |v| Model::from_index((v * (Model::ALL.len() - 1) as f64).round() as usize));
    d.bands[0].punch_db = of(&sat::B_PUNCH, "Mite Sat", "Band 1 Punch");
    (d.bands[0].drive_db, d.bands[0].tone_db) = (of(&sat::B_DRIVE, "Mite Sat", "Band 1 Drive"), of(&sat::B_TONE, "Mite Sat", "Band 1 Tone"));
    [Played::Shape(s, 0.0), Played::Eq(tone, 0.0), Played::Comp(c, 0.0), Played::Sat(d, 0.0)].into_iter().fold(x.clone(), |x, p| {
        let db = p.auto(&x).0;
        p.and(db).play(&x)
    })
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
        // (The macros know the bands by their places.)
        tone.insert(RING_PLACE, RING_BAND);
    }
    t.eq(&tone, 0.0);
    t.compress(&here, &Squeeze { character: CLEAN, ratio: want.ratio, attack_ms: want.attack_ms, release_ms: (want.release * (0.35 * gap).clamp(50.0, 150.0)).round(), cut_db: want.cut_db, level_db: 0.0 });
    t.saturate(&here, IN_CHAIN, want.shave, (want.bright, want.spare));
    Some(t)
}

/// All of `x` through `chain`: in pieces side by side, each from 3 s before it begins, by when
/// nothing in the chain remembers what was before.
fn all_through(chain: &[Played], x: &Sound) -> Sound {
    const PIECES: usize = 3;
    // (Whole chunks: each piece is cut up as the whole would be.)
    let lead = x.ms(3000.0) / CHUNK * CHUNK;
    let len = (x.len().div_ceil(PIECES) / CHUNK + 1) * CHUNK;
    let pieces: Vec<Sound> = std::thread::scope(|s| {
        let work: Vec<_> = (0..PIECES).map(|k| (k * len, (k * len).min(lead))).filter(|(at, _)| *at < x.len()).map(|(at, lead)| s.spawn(move || {
            let y = chain.iter().fold(x.part(at - lead, lead + len), |x, p| p.play(&x));
            y.part(lead, len)
        })).collect();
        work.into_iter().filter_map(|w| w.join().ok()).collect()
    });
    Sound { rate: x.rate, sides: from_fn(|c| pieces.iter().flat_map(|p| p.sides[c].iter().copied()).collect()) }
}

/// The overheads' chain, what it is measured by, and all of `x` through it.
fn overheads(x: &Sound) -> Option<(Through, Sound)> {
    let (mut t, here) = stretch_of(x)?;
    // (Neither sharper nor longer than it came: that is for the dials.)
    t.go("Mite Shape", "Auto Gain", vec![("Band 1 Attack", 0.5), ("Band 1 Sustain", 0.5)], Played::Shape(ShapeSettings::default(), 0.0));
    let tone = tone(Part::Overhead, &Spectrum::of(&t.sound, &here));
    t.eq(&tone, 0.0);
    // (The snare is louder up there than the cymbals, and has its own track for its snap.)
    t.compress(&here, &Squeeze { character: CLEAN, ratio: 3.0, attack_ms: SLOW_MS, release_ms: 120.0, cut_db: 3.0, level_db: 0.0 });
    t.saturate(&here, IN_CHAIN, 1.0, (0.0, 0.0));
    // The loudest hit of all that was listened to, not of the stretch alone. (Held at the
    // very end: before the compressor it would change what that does.)
    let all = all_through(&t.played, x);
    let down = round((OH_TOP_DB - all.peak(0, usize::MAX / 2)).min(0.0));
    t.quieter(down);
    Some((t, all.louder(down)))
}

/// What was worked out.
#[derive(Debug, Clone, Default)]
pub struct Measured {
    /// Each new track's effects; `None` where the recording does not say.
    pub effects: Vec<Option<Vec<Effect>>>,
    /// The faders of the drums that go to the master, dB: all the same, so that the loudest hit fits.
    pub down_db: f32,
    /// The other instruments' faders, dB, by their places in the plan.
    pub faders: Vec<(usize, f32)>,
    /// What could not be heard, and is set for a usual level.
    pub usual: Vec<usize>,
}

/// The loudest hit of the whole kit comes to this, dBFS: nothing holds it but headroom.
const KIT_TOP_DB: f32 = -3.0;

/// The effects of each new track of `plan`, or `None` where the recording does not say. (No drum is
/// set by guessing; an instrument behind an amp is, or it would never be set.)
/// `sounds`: what the old tracks play, as their faders have them; one that is not known is `None`.
pub fn measure(tracks: &[Track], plan: &Plan, sounds: &[Option<Sound>]) -> Measured {
    let (mut all, band) = std::thread::scope(|s| {
        let band = s.spawn(|| crate::band::measure(plan, |holds| sum(sounds, holds)));
        (drums(tracks, plan, sounds), band.join().unwrap_or_default())
    });
    for b in band {
        all.effects[b.at] = Some(b.effects);
        all.faders.push((b.at, b.fader_db));
        if b.usual {
            all.usual.push(b.at);
        }
    }
    all
}

/// Several tracks together; `None` if one of them is not known.
fn sum(sounds: &[Option<Sound>], holds: &[usize]) -> Option<Sound> {
    let parts = holds.iter().map(|&i| sounds.get(i)?.as_ref()).collect::<Option<Vec<_>>>()?;
    let first = parts.first()?;
    let mut all = Sound::silent(first.rate, parts.iter().map(|p| p.len()).max()?);
    parts.iter().for_each(|p| all.add(p, 1.0));
    Some(all)
}

fn drums(tracks: &[Track], plan: &Plan, sounds: &[Option<Sound>]) -> Measured {
    let lined_up = lined_up(tracks, sounds);
    let sounds = &lined_up[..];
    let part_of = |i: usize| plan.new[i].holds.first().and_then(|&h| tracks[h].is).map_or(Part::Tom, |g| g.part);
    let raw: Vec<Option<Sound>> = plan.new.iter().map(|n| sum(sounds, &n.holds).filter(|_| n.family() == Family::Drums)).collect();

    // The drums and the overheads, each by itself, side by side.
    let over_at = plan.new.iter().position(|n| n.chain == Chain::Overheads);
    let (drums, over): (Vec<Option<Through>>, _) = std::thread::scope(|s| {
        let over = over_at.and_then(|i| raw[i].as_ref()).map(|x| s.spawn(move || overheads(x)));
        let work: Vec<_> = plan.new.iter().zip(&raw).enumerate().map(|(i, (n, x))| (n.chain == Chain::Drum).then(|| s.spawn(move || drum(x.as_ref()?, part_of(i))))).collect();
        (work.into_iter().map(|w| w.and_then(|w| w.join().ok().flatten())).collect(), over.and_then(|o| o.join().ok().flatten()))
    });
    let mut out: Vec<Option<Vec<Effect>>> = drums.iter().map(|d| d.as_ref().map(|t| t.effects.clone())).collect();

    // Then all together, where there is most of everything. (An older bus is not known.)
    let buses: Vec<usize> = (0..plan.new.len()).filter(|&i| plan.new[i].chain == Chain::Drum).collect();
    let known = !buses.is_empty() && buses.iter().all(|&i| raw[i].is_some()) && plan.sends.iter().filter(|s| matches!(s.to, Place::New(k) if plan.new[k].family() == Family::Drums)).all(|s| matches!(s.from, Place::New(_)));
    let mut done: Vec<(usize, Through)> = Vec::new();
    let mut over_all = None;
    if let (Some(i), Some((t, all))) = (over_at, over) {
        out[i] = Some(t.effects);
        over_all = Some(all);
    }
    if !known {
        return Measured { effects: out, ..Measured::default() };
    }
    let whole = |i: usize| raw[i].as_ref().filter(|x| !x.is_empty());
    let Some(first) = buses.iter().find_map(|&i| whole(i)) else { return Measured { effects: out, ..Measured::default() } };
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
        return Measured { effects: out, ..Measured::default() };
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
                t.compress(&here, &Squeeze { character: BUS, ratio: 2.0, attack_ms: SLOW_MS, release_ms: 120.0, cut_db: 2.0, level_db: 0.0 });
                t.eq(&DRUMS_TONE, 0.0);
                t.saturate(&here, IN_CHAIN, 1.0, (0.0, 0.0));
                let effects = t.effects.clone();
                done.push((i, t));
                Some(effects)
            }
            Chain::Fat => {
                let fat = |level_db: f32| {
                    let mut t = Through::new(sent());
                    t.eq(&FAT_TONE, 0.0);
                    t.compress(&here, &Squeeze { character: CLEAN, ratio: 8.0, attack_ms: FAST_MS, release_ms: 80.0, cut_db: 22.0, level_db });
                    t.saturate_to(&here, BESIDE, 3.0);
                    t
                };
                // (How loud it comes out is only known behind the tube.)
                let wanted = under - FAT_UNDER_DB;
                let first = wanted - sent().loudness();
                let t = fat(first + wanted - fat(first).sound.loudness());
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
            _ => continue,
        };
    }
    // All of it from end to end, for its loudest hit. (The reverbs are far under it.)
    let buses: Vec<(usize, Sound)> = std::thread::scope(|s| {
        let work: Vec<_> = buses.iter().map(|&i| { let (x, t) = (&raw[i], &drums[i]); s.spawn(move || Some((i, all_through(t.as_ref().map_or(&[], |t| &t.played), x.as_ref()?)))) }).collect();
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
            all_through(&t.played, &x)
        })).collect();
        let mut all = Sound::silent(first.rate, longest);
        work.into_iter().filter_map(|w| w.join().ok()).for_each(|x| all.add(&x, 1.0));
        over_all.iter().for_each(|x| all.add(x, 1.0));
        all.peak(0, longest)
    });
    Measured { effects: out, down_db: round((KIT_TOP_DB - top).clamp(-18.0, 0.0)), ..Measured::default() }
}

/// The busiest stretch of `x`, and where the hits are in it.
fn stretch_of(x: &Sound) -> Option<(Through, Vec<usize>)> {
    let found = hits(x);
    let len = (STRETCH_S * f64::from(x.rate)) as usize;
    let from = busiest(&found, x.ms(500.0), len);
    let here: Vec<usize> = found.iter().filter(|h| (from..from + len).contains(h)).map(|h| h - from).collect();
    (here.len() >= FEWEST).then(|| (Through::new(x.part(from, len)), here))
}
