//! Settings measured from the recording: each new track's effects are tried on what will go
//! through them, with the plugins' own engines, until they do what is wanted of them.
//!
//! Two rules. Nothing here delays the sound (user: these mixes are made while the band still
//! records), so no limiter, no lookahead, no oversampling. And an effect leaves the level as it
//! was: switching it off and on tells its character, not its loudness.

use std::array::from_fn;

use mite_comp_core::params as comp;
use mite_core::{ParamScale, ParamSpec};
use mite_dsp::dynamics::{CompSettings, Compressor, Detector};
use mite_dsp::eq::{BandSettings, BandType, DEFAULT_SLOPE};
use mite_dsp::loudness::KWeighting;
use mite_dsp::reverb::{Reverb, ReverbKind, ReverbSettings};
use mite_dsp::sat::{SatSettings, Saturator};
use mite_dsp::shape::{ShapeSettings, Shaper};
use mite_plugin::log_position;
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
#[derive(Clone, Copy)]
enum Played {
    Shape(ShapeSettings, f32),
    Comp(CompSettings, f32),
    Sat(SatSettings, f32),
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
        let mut s = [BandSettings::default(); mite_eq_core::params::BANDS];
        for (s, t) in s.iter_mut().zip(tone) {
            *s = t.band();
        }
        let mut e = mite_eq_core::dsp::EqEngine::new(self.sound.rate, &s, 0.0);
        let y = self.sound.through(|c| { e.process(c, &s, 0.0, None, None); });
        debug_assert_eq!(e.latency(), 0);
        let out = round(self.sound.loudness() + level_db - y.loudness()).clamp(-24.0, 24.0);
        self.effects.push(Effect { name: "Mite EQ", on: true, set: eq_set(tone, out) });
        self.sound = y.louder(out);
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
        Part::Kick => Want { punch: 19.0, ring: 2.0, attack_ms: 10.0, cut_db: 4.0, shave: 1.0 },
        Part::Snare => Want { punch: 25.0, ring: 1.5, attack_ms: 8.0, cut_db: 4.0, shave: 1.5 },
        _ => Want { punch: 24.0, ring: 3.0, attack_ms: 15.0, cut_db: 4.0, shave: 1.0 },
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

/// A little weight, and less of the box.
const DRUMS_TONE: [Tone; 2] = [bell(100.0, 1.5, 0.8), bell(400.0, -2.0, 1.0)];
/// The cymbals come forward when the shells' boom steps back. (Bells: a low cut would turn the
/// phase against the close microphones.)
const OH_TONE: [Tone; 2] = [bell(350.0, -3.0, 0.7), Tone { kind: BandType::HighShelf, hz: 9000.0, db: 1.5, q: std::f32::consts::FRAC_1_SQRT_2, slope: DEFAULT_SLOPE }];
/// What a crushed copy is better without: the lowest octave, which would hold the compressor down,
/// and the box.
pub const FAT_TONE: [Tone; 2] = [cut(BandType::LowCut, 90.0, DEFAULT_SLOPE), bell(500.0, -4.0, 1.0)];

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

/// EQ's parameters for `tone`, and its output, dB.
pub fn eq_set(tone: &[Tone], out: f32) -> Set {
    use mite_eq_core::params as eq;
    const NAMES: [[&str; 6]; 2] = [
        ["Band 1 On", "Band 1 Type", "Band 1 Frequency", "Band 1 Gain", "Band 1 Q", "Band 1 Slope"],
        ["Band 2 On", "Band 2 Type", "Band 2 Frequency", "Band 2 Gain", "Band 2 Q", "Band 2 Slope"],
    ];
    let mut set = vec![("Output", at(&eq::OUT_GAIN, out))];
    for (n, t) in NAMES.iter().zip(tone) {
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
    t.compress(&here, &Squeeze { character: CLEAN, ratio: 4.0, attack_ms: want.attack_ms, release_ms: (0.35 * gap).clamp(50.0, 150.0).round(), cut_db: want.cut_db, level_db: 0.0 });
    t.saturate(&here, want.shave);
    Some(t)
}

/// The effects of each new track of `plan`, or `None` where the recording does not say.
/// `sounds`: what the old tracks play, as their faders have them; one that is not known is `None`.
pub fn measure(tracks: &[Track], plan: &Plan, sounds: &[Option<Sound>]) -> Vec<Option<Vec<Effect>>> {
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
    if let Some(overheads) = (0..plan.new.len()).find(|&i| plan.new[i].chain == Chain::Overheads) {
        out[overheads] = raw[overheads].as_ref().and_then(|x| {
            let (mut t, here) = stretch_of(x)?;
            // (Fast: the snare is louder up there than the cymbals, and has its own track for its snap.)
            t.compress(&here, &Squeeze { character: CLEAN, ratio: 8.0, attack_ms: 0.3, release_ms: 60.0, cut_db: 6.0, level_db: 0.0 });
            // The loudest hit of all that was listened to, not of the stretch alone.
            let top = t.played.iter().fold(x.clone(), |x, p| p.play(&x)).peak(0, usize::MAX / 2);
            t.eq(&OH_TONE, (OH_TOP_DB - top).min(0.0));
            Some(t.effects)
        });
    }
    if !known {
        return out;
    }
    let whole = |i: usize| raw[i].as_ref().filter(|x| !x.is_empty());
    let Some(first) = buses.iter().find_map(|&i| whole(i)) else { return out };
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
        return out;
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
                t.saturate(&here, 0.5);
                Some(t.effects)
            }
            Chain::Fat => {
                let mut t = Through::new(sent());
                t.eq(&FAT_TONE, 0.0);
                let level_db = under - FAT_UNDER_DB - t.sound.loudness();
                t.compress(&here, &Squeeze { character: CLEAN, ratio: 8.0, attack_ms: 3.0, release_ms: 80.0, cut_db: 12.0, level_db });
                Some(t.effects)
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
    out
}

/// The busiest stretch of `x`, and where the hits are in it.
fn stretch_of(x: &Sound) -> Option<(Through, Vec<usize>)> {
    let found = hits(x);
    let len = (STRETCH_S * f64::from(x.rate)) as usize;
    let from = busiest(&found, x.ms(500.0), len);
    let here: Vec<usize> = found.iter().filter(|h| (from..from + len).contains(h)).map(|h| h - from).collect();
    (here.len() >= FEWEST).then(|| (Through::new(x.part(from, len)), here))
}
