//! Bass, guitars, keys and voices: what each bus and return is set to. They have no hits to go by as
//! a drum has: they are measured by their loud moments.

use mite_core::ParamSpec;
use mite_dsp::deess::DeEssSettings;
use mite_dsp::eq::{BandType, DEFAULT_SLOPE};
use mite_dsp::reverb::ReverbKind;
use mite_dsp::sat::Model;
use mite_plugin::log_position;
use mite_plugin::session::Effect;
use mite_session::{Chain, Family, Part, Place, Plan};

use crate::measure::{at, bell, busiest, choice, cut, eq_set, shelf, Played, Rings, Set, Sound, Space, Spectrum, Squeeze, Through, Tone, BESIDE, CLEAN, FAST_MS, GENTLE, HARSH, IN_CHAIN, RING_PLACE, STEEPER, STRETCH_S};

/// A moment is this long, ms.
const MOMENT_MS: f32 = 100.0;
/// A moment is no softer than this under the loud ones, dB.
const SOFTEST_DB: f32 = 10.0;
/// Fewer loud moments than this say nothing (2 s).
const FEWEST: usize = 20;

/// How loud a kit is that Build has brought under full scale ([`Sound::loudness`]): each
/// instrument's fader is set against it, whether there are drums here or not. (A real kit: −22.1.)
const KIT_LOUD_DB: f32 = -22.0;
/// A fader goes up no further than this, dB: what a quiet recording lacks beyond it, the compressor
/// makes up.
const FADER_TOP_DB: f32 = 6.0;

/// Where it plays and does not rest, samples.
pub fn moments(x: &Sound) -> Vec<usize> {
    let n = x.ms(MOMENT_MS).max(1);
    let levels: Vec<f32> = (0..x.len() / n).map(|i| x.level(i * n, n)).collect();
    let mut sorted = levels.clone();
    sorted.sort_by(|a, b| b.total_cmp(a));
    // (The loudest twentieth: a bump of the microphone says nothing.)
    let loud = sorted.get(sorted.len() / 20).copied().unwrap_or(-140.0);
    (0..levels.len()).filter(|&i| levels[i] > loud - SOFTEST_DB && levels[i] > -60.0).map(|i| i * n).collect()
}

/// What an amp or an instrument plugin usually gives: notes of noise, dull as music is, with peaks
/// around −10 dBFS. For tracks that cannot be heard from outside.
fn usual(rate: f32) -> Sound {
    let mut x = Sound::silent(rate, (STRETCH_S * f64::from(rate)) as usize);
    let (mut seed, mut low) = (1u32, [0.0f32; 2]);
    let (gap, slow) = (0.5 * rate, 1.0 - (-std::f32::consts::TAU * 400.0 / rate).exp());
    for i in 0..x.len() {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let white = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
        low[0] += slow * (white - low[0]);
        low[1] += 0.15 * (white - low[1]);
        let since = (i as f32 % gap) / rate;
        let v = (1.0 - (-since / 0.003).exp()) * (-since / 0.6).exp() * (low[0] + 0.1 * low[1]);
        x.sides.iter_mut().for_each(|s| s[i] = v);
    }
    let down = -10.0 - x.peak(0, x.len());
    x.louder(down)
}

/// What one instrument should be like.
struct Want {
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
    /// What the compressor takes off a loud moment, dB.
    cut_db: f32,
    /// Where the saturation is driven to, dBFS (nothing for voices: theirs is on VOX FAT).
    over_db: f32,
    /// How loud it lies against the drums, dB.
    beside_db: f32,
}

fn want(part: Part) -> Want {
    // (Slow in the chain, as on the drums: what is fast lies beside it.)
    let w = |ratio, attack_ms, release_ms, cut_db, over_db, beside_db| Want { ratio, attack_ms, release_ms, cut_db, over_db, beside_db };
    match part {
        Part::Bass => w(6.0, 30.0, 120.0, 6.0, 0.0, -3.0),
        Part::Lead => w(3.0, 30.0, 120.0, 4.0, -4.0, -4.0),
        Part::Acoustic => w(3.0, 30.0, 100.0, 4.0, -8.0, -7.0),
        Part::Keys => w(2.5, 30.0, 150.0, 3.0, -6.0, -8.0),
        Part::Vocal => w(4.0, VOICE_ATTACK_MS, 90.0, 7.0, 0.0, -1.0),
        Part::Backing => w(5.0, VOICE_ATTACK_MS, 90.0, 8.0, 0.0, -7.0),
        // Driven guitars are dense already.
        _ => w(2.5, 30.0, 120.0, 2.5, -6.0, -4.0),
    }
}

/// A consonant is shorter than a drum's hit.
const VOICE_ATTACK_MS: f32 = 16.0;

/// The fizz of an amp, over its bite: other notes for every cabinet.
pub(crate) static FIZZ: Rings = Rings { hz: 4200.0, ..HARSH };

fn spectral(range: f32, how: &'static Rings) -> Tone {
    Tone { rings: Some((range, how)), ..bell(how.hz, crate::measure::round(0.4 * range), how.q) }
}

/// An instrument's EQ, in the places its dials know (`macros`). `s`: what it sounds like; without it
/// the usual amounts.
pub(crate) fn tone(part: Part, s: Option<&Spectrum>) -> Vec<Tone> {
    // What brings a stretch to `want` dB against another, as far as it may go.
    let to = |range: (f32, f32), against: (f32, f32), want: f32, (least, most): (f32, f32)| s.map_or(crate::measure::round(0.5 * (least + most)), |s| s.toward(s.mean(against.0, against.1), range, want, (least, most)));
    let mut all = match part {
        Part::Bass => {
            let body = (60.0, 160.0);
            vec![
                cut(BandType::LowCut, 28.0, GENTLE),
                bell(45.0, 1.0, 1.4),
                bell(250.0, to((190.0, 330.0), body, -6.0, (-6.0, -2.0)), 1.1),
                bell(2400.0, to((1800.0, 3200.0), body, -26.0, (1.0, 5.0)), 1.1),
                bell(5500.0, to((4500.0, 6800.0), body, -36.0, (0.0, 3.0)), 1.3),
                // (Over the kick's 60 Hz.)
                bell(95.0, 2.0, 1.4),
                bell(800.0, to((600.0, 1100.0), body, -16.0, (1.0, 5.0)), 1.1),
            ]
        }
        Part::Lead => vec![
            cut(BandType::LowCut, 110.0, GENTLE),
            bell(220.0, 0.0, 1.2),
            bell(450.0, to((350.0, 560.0), (700.0, 1400.0), 0.0, (-5.0, -1.0)), 1.3),
            bell(2200.0, to((1700.0, 2800.0), (700.0, 1400.0), -2.0, (1.0, 4.0)), 1.2),
            shelf(BandType::HighShelf, 9000.0, to((8000.0, 12_000.0), (700.0, 1400.0), -24.0, (0.0, 3.0))),
            bell(1000.0, 1.0, 1.3),
        ],
        Part::Acoustic => vec![
            cut(BandType::LowCut, 90.0, GENTLE),
            bell(190.0, to((140.0, 260.0), (700.0, 1400.0), 4.0, (-6.0, -1.0)), 1.2),
            bell(450.0, to((350.0, 560.0), (700.0, 1400.0), 2.0, (-5.0, -1.0)), 1.3),
            bell(5500.0, to((4500.0, 6800.0), (700.0, 1400.0), -8.0, (1.0, 4.0)), 1.2),
            shelf(BandType::HighShelf, 11_000.0, to((9000.0, 14_000.0), (700.0, 1400.0), -14.0, (1.0, 5.0))),
            bell(1100.0, -1.0, 1.3),
        ],
        Part::Keys => vec![
            cut(BandType::LowCut, 50.0, GENTLE),
            bell(190.0, -1.0, 1.2),
            bell(450.0, to((350.0, 560.0), (700.0, 1400.0), 2.0, (-4.0, -1.0)), 1.3),
            bell(5500.0, to((4500.0, 6800.0), (700.0, 1400.0), -10.0, (0.0, 3.0)), 1.2),
            shelf(BandType::HighShelf, 11_000.0, to((9000.0, 14_000.0), (700.0, 1400.0), -18.0, (0.0, 4.0))),
            bell(1100.0, 0.0, 1.3),
        ],
        Part::Vocal | Part::Backing => {
            // Under the singer's lowest notes. Backing voices leave the lead its chest and its front.
            let behind = part == Part::Backing;
            let note = s.map_or(160.0, |s| s.top(90.0, 320.0).0);
            vec![
                cut(BandType::LowCut, (0.6 * note).clamp(70.0, 130.0).round() + if behind { 50.0 } else { 0.0 }, DEFAULT_SLOPE),
                bell(200.0, if behind { -3.0 } else { -1.0 }, 1.2),
                bell(450.0, to((350.0, 560.0), (700.0, 1400.0), 1.0, (-5.0, -1.0)), 1.3),
                bell(5500.0, to((4500.0, 6800.0), (700.0, 1400.0), -7.0, if behind { (0.0, 3.0) } else { (1.0, 4.0) }), 1.2),
                shelf(BandType::HighShelf, 11_000.0, to((9000.0, 14_000.0), (700.0, 1400.0), -10.0, (1.5, 6.0))),
            ]
        }
        _ => vec![
            cut(BandType::LowCut, 90.0, GENTLE),
            bell(170.0, to((130.0, 220.0), (700.0, 1400.0), 3.0, (-4.0, 1.0)), 1.2),
            bell(400.0, to((320.0, 500.0), (700.0, 1400.0), 1.0, (-5.0, -1.0)), 1.3),
            bell(2000.0, to((1600.0, 2600.0), (700.0, 1400.0), -2.0, (0.5, 4.0)), 1.2),
            shelf(BandType::HighShelf, 9000.0, to((8000.0, 12_000.0), (700.0, 1400.0), -24.0, (0.0, 3.0))),
            bell(900.0, -1.0, 1.3),
        ],
    };
    match part {
        Part::Bass => {}
        Part::Guitar | Part::Lead => all.insert(RING_PLACE, spectral(-4.0, &FIZZ)),
        _ => all.insert(RING_PLACE, spectral(if part == Part::Keys { -2.0 } else { -4.0 }, &HARSH)),
    }
    all
}

/// Mite DeEss's ranges: it is no library to link.
const ESS_RANGE_DB: f32 = 24.0;
pub const ESS_NAMES: [&str; 3] = ["Threshold", "Range", "Lookahead"];

impl Through {
    /// Esses down by at most `range` dB. Against the voice itself, so it goes for any level, and
    /// without lookahead.
    fn deess(&mut self, range: f32) {
        let s = DeEssSettings { range_db: range, lookahead_ms: 0.0, ..DeEssSettings::default() };
        let set = vec![(ESS_NAMES[2], 0.0), (ESS_NAMES[1], f64::from(range / ESS_RANGE_DB)), (ESS_NAMES[0], f64::from(s.threshold_db + 60.0) / 60.0)];
        self.effects.push(Effect { name: "Mite DeEss", on: true, set, heard: None });
        let p = Played::DeEss(s);
        self.sound = p.play(&self.sound);
        self.played.push(p);
    }

    /// Drives it so that its loud moments come to `over` dBFS.
    fn drive_to(&mut self, moments: &[usize], model: Model, over: f32, (least, most): (f32, f32)) {
        let x = &self.sound;
        let peak = crate::measure::median(moments.iter().map(|&m| x.peak(m, x.ms(MOMENT_MS))).collect());
        self.drive(model, crate::measure::round((over - peak).clamp(least, most)), (0.0, 0.0));
    }
}

/// One instrument's bus: its effects, from its own busiest stretch.
fn instrument(x: &Sound, part: Part, known: bool) -> Option<Through> {
    let all = moments(x);
    let len = (STRETCH_S * f64::from(x.rate)) as usize;
    let from = busiest(&all, 0, len);
    let here: Vec<usize> = all.iter().filter(|m| (from..from + len).contains(m)).map(|m| m - from).collect();
    if here.len() < FEWEST {
        return None;
    }
    let (w, voice) = (want(part), Family::of(part) == Family::Vocals);
    let mut t = Through::new(x.part(from, len));
    let level_db = crate::measure::round((KIT_LOUD_DB + w.beside_db - t.sound.loudness() - FADER_TOP_DB).clamp(0.0, 24.0));
    if voice {
        t.deess(if part == Part::Vocal { 6.0 } else { 9.0 });
    }
    let spectrum = known.then(|| Spectrum::of(&t.sound, &here));
    t.eq(&tone(part, spectrum.as_ref()), 0.0);
    t.compress(&here, &Squeeze { character: CLEAN, ratio: w.ratio, attack_ms: w.attack_ms, release_ms: w.release_ms, cut_db: w.cut_db, level_db });
    if !voice {
        t.drive_to(&here, IN_CHAIN, w.over_db, (2.0, 24.0));
    }
    Some(t)
}

/// The dirt beside a bass: none of its lows, which stay clean and whole.
const BASS_FAT_TONE: [Tone; 4] = [cut(BandType::LowCut, 200.0, GENTLE), bell(400.0, -3.0, 1.0), bell(1200.0, 3.0, 0.9), cut(BandType::HighCut, 6000.0, STEEPER)];
/// A crushed voice: no boom, no box, no hiss.
const VOX_FAT_TONE: [Tone; 4] = [cut(BandType::LowCut, 150.0, GENTLE), bell(450.0, -4.0, 1.0), bell(4500.0, 2.0, 0.9), cut(BandType::HighCut, 12_000.0, GENTLE)];
/// Its doubles keep out of its way.
const DOUBLE_TONE: [Tone; 3] = [cut(BandType::LowCut, 200.0, GENTLE), bell(3000.0, -2.0, 0.9), cut(BandType::HighCut, 9000.0, GENTLE)];

const GTR_VERB: Space = Space { kind: ReverbKind::Plate as usize, decay_s: 1.6, predelay_ms: 20.0, tone: [cut(BandType::LowCut, 250.0, DEFAULT_SLOPE), bell(500.0, -3.0, 1.0), cut(BandType::HighCut, 7000.0, GENTLE)], under_db: 14.0 };
const KEYS_VERB: Space = Space { kind: ReverbKind::Hall as usize, decay_s: 2.2, predelay_ms: 15.0, tone: [cut(BandType::LowCut, 250.0, DEFAULT_SLOPE), bell(500.0, -3.0, 1.0), cut(BandType::HighCut, 8000.0, GENTLE)], under_db: 14.0 };
/// (It waits until the word is out.)
const VOX_VERB: Space = Space { kind: ReverbKind::Plate as usize, decay_s: 1.8, predelay_ms: 40.0, tone: [cut(BandType::LowCut, 250.0, DEFAULT_SLOPE), bell(500.0, -3.0, 1.0), cut(BandType::HighCut, 9000.0, GENTLE)], under_db: 13.0 };

/// An echo in the song's time, darker each time round. `note`: its place in Mite Delay's list.
fn echo(note: usize, feedback: f32, pingpong: bool) -> Vec<Effect> {
    use mite_delay_core::params as delay;
    let hz = |f: f32| log_position(delay::E_FREQ.min, delay::E_FREQ.max, f);
    let kind = |k: BandType| choice(BandType::ALL.iter().position(|b| *b == k).unwrap_or(0), BandType::ALL.len());
    let set = vec![
        ("Mix", 1.0),
        ("Machine", 0.5),
        ("Tap 1 Sync", 1.0),
        ("Tap 1 Note", choice(note, delay::T_NOTE.choices.len())),
        ("Tap 1 Feedback", at(&delay::T_FEEDBACK, feedback)),
        ("Tap 1 Ping-Pong", f64::from(u8::from(pingpong))),
        ("Loop Band 1 On", 1.0),
        ("Loop Band 1 Type", kind(BandType::LowCut)),
        ("Loop Band 1 Frequency", hz(250.0)),
        ("Loop Band 1 Slope", choice(GENTLE, delay::E_SLOPE.choices.len())),
        ("Loop Band 2 On", 1.0),
        ("Loop Band 2 Type", kind(BandType::HighCut)),
        ("Loop Band 2 Frequency", hz(5000.0)),
        ("Loop Band 2 Slope", choice(GENTLE, delay::E_SLOPE.choices.len())),
    ];
    vec![Effect { name: "Mite Delay", on: true, set, heard: None }]
}

/// Two more takes of it, left and right, and not the one that is sent.
fn doubles() -> Vec<Effect> {
    use mite_double_core::params as double;
    let pan = |p: f32| at(&double::V_PAN, p);
    let set: Set = vec![("Doubles", 0.5), ("Source Level", 0.0), ("Double 1 Pan", pan(-100.0)), ("Double 2 Pan", pan(100.0)), ("Double 1 Level", at(&double::V_LEVEL, 0.0)), ("Double 2 Level", at(&double::V_LEVEL, 0.0)), ("Mono Bass", 0.0), ("Auto Gain", 1.0)];
    vec![Effect { name: "Mite Double", on: true, set, heard: None }, Effect { name: "Mite EQ", on: true, set: eq_set(&DOUBLE_TONE, 0.0), heard: None }]
}

/// A return's effects, by what is `sent` to it from instruments that are `loud` together.
fn beside(chain: Chain, sent: &Sound, loud: f32) -> Option<Vec<Effect>> {
    let fat = |tone: &[Tone], esses: bool, cut_db: f32, over: f32, under: f32| {
        let here = moments(sent);
        if here.len() < FEWEST {
            return None;
        }
        let go = |level_db: f32| {
            let mut t = Through::new(sent.clone());
            if esses {
                t.deess(9.0);
            }
            t.eq(tone, 0.0);
            t.compress(&here, &Squeeze { character: CLEAN, ratio: 8.0, attack_ms: FAST_MS, release_ms: 80.0, cut_db, level_db });
            t.drive_to(&here, BESIDE, over, (6.0, 30.0));
            t
        };
        // (How loud it comes out is only known behind the tube.)
        let wanted = loud - under;
        let first = wanted - sent.loudness();
        Some(go(first + wanted - go(first).sound.loudness()).effects)
    };
    let space = |s: &Space| {
        let mut t = Through::new(sent.clone());
        t.space(s, loud - s.under_db);
        t.effects
    };
    match chain {
        Chain::BassFat => fat(&BASS_FAT_TONE, false, 14.0, 3.0, 7.0),
        Chain::VoxFat => fat(&VOX_FAT_TONE, true, 18.0, 0.0, 7.0),
        Chain::GtrVerb => Some(space(&GTR_VERB)),
        Chain::KeysVerb => Some(space(&KEYS_VERB)),
        Chain::VoxVerb => Some(space(&VOX_VERB)),
        // Dotted eighths for guitars, quarters for a voice.
        Chain::GtrDelay => Some(echo(10, 30.0, true)),
        Chain::VoxDelay => Some(echo(11, 25.0, false)),
        Chain::VoxDouble => Some(doubles()),
        _ => None,
    }
}

/// What one new track gets.
pub struct Settled {
    /// Its place in the plan.
    pub at: usize,
    pub effects: Vec<Effect>,
    pub fader_db: f32,
    /// It could not be heard.
    pub usual: bool,
}

/// Every new track of `plan` that is no drum's. `sound`: what the old tracks in it play together;
/// `None` where that is not known.
pub fn measure(plan: &Plan, sound: impl Fn(&[usize]) -> Option<Sound> + Sync) -> Vec<Settled> {
    let buses: Vec<(usize, Part, Through, bool)> = std::thread::scope(|s| {
        let sound = &sound;
        let work: Vec<_> = plan.new.iter().enumerate().filter(|(_, n)| matches!(n.chain, Chain::Band | Chain::Voice)).filter_map(|(i, n)| Some((i, n.part()?, &n.holds))).map(|(i, part, holds)| s.spawn(move || {
            let x = sound(holds);
            let heard = x.as_ref().and_then(|x| instrument(x, part, true));
            let usually = heard.is_none();
            Some((i, part, heard.or_else(|| instrument(&usual(x.map_or(48_000.0, |x| x.rate)), part, false))?, usually))
        })).collect();
        work.into_iter().filter_map(|w| w.join().ok().flatten()).collect()
    });
    // (For one that is not heard, as for the usual sound it was set by.)
    let faders: Vec<f32> = buses.iter().map(|(_, part, t, _)| crate::measure::round((KIT_LOUD_DB + want(*part).beside_db - t.sound.loudness()).clamp(-24.0, FADER_TOP_DB))).collect();
    let returns: Vec<Settled> = std::thread::scope(|s| {
        let (buses, faders) = (&buses, &faders);
        let work: Vec<_> = plan.new.iter().enumerate().filter(|(_, n)| n.chain.is_beside() && n.family() != Family::Drums).map(|(i, n)| s.spawn(move || {
            // What is sent, as loud as it lies in the mix, and by how much it is turned down on its way.
            let feed: Vec<(f32, f32, &Sound)> = plan.sends.iter().filter(|s| s.to == Place::New(i)).filter_map(|s| buses.iter().zip(faders).find(|(b, _)| s.from == Place::New(b.0)).map(|(b, f)| (*f, s.db as f32, &b.2.sound))).collect();
            let mut sent = Sound::silent(feed.first()?.2.rate, feed.iter().map(|f| f.2.len()).max()?);
            feed.iter().for_each(|(f, db, x)| sent.add(x, mite_dsp::db_to_gain(f + db)));
            let loud = feed.iter().map(|(f, _, x)| x.loudness() + f).fold(f32::MIN, f32::max);
            Some(Settled { at: i, effects: beside(n.chain, &sent, loud)?, fader_db: 0.0, usual: false })
        })).collect();
        work.into_iter().filter_map(|w| w.join().ok().flatten()).collect()
    });
    buses.into_iter().zip(faders).map(|((at, _, t, usual), fader_db)| Settled { at, effects: t.effects, fader_db, usual }).chain(returns).collect()
}

/// Where a host has a de-esser's range, as far up as it goes: for the dial that leads it.
pub const ESS: ParamSpec = ParamSpec { id: "range", name: "Range", min: 0.0, max: ESS_RANGE_DB, default: 0.0, ..mite_comp_core::params::MAKEUP };
