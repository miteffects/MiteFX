//! An instrument's macros: each moves a few real settings of the project together, from wherever they are.
//! Where a macro stands is read from the first of them, so a hand on the EQ moves the macro too.
//! At 0 a macro does nothing at all: no boost, no cut, nothing sent. What Build measured is where
//! it puts them, not what they call 0 (user, 2027-01-01).

use std::collections::{BTreeMap, HashMap};

use mite_comp_core::params as comp;
use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::eq::BandType;
use mite_eq_core::params as eq;
use mite_plugin::log_position;
use mite_plugin::session::Handle;
use mite_sat_core::params as sat;
use mite_session::{beside, Chain, Family, Mic, Part, Track, BAND};

use crate::band::{ESS, ESS_NAMES};
use crate::measure::{empty_band, EQ_NAMES as NAMES, RING_PLACE, RING_RANGE};

/// The most dials a page has.
pub const COUNT: usize = 12;

const fn spec(id: &'static str, name: &'static str, min: f32, max: f32) -> ParamSpec {
    ParamSpec { id, name, unit: "dB", min, max, default: 0.0, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals: 1, wheel_step: 0.5, wheel_step_fine: 0.1, display: ParamDisplay::Number }
}

const fn share(id: &'static str, name: &'static str, max: f32) -> ParamSpec {
    ParamSpec { unit: "%", decimals: 0, wheel_step: 5.0, wheel_step_fine: 1.0, ..spec(id, name, 0.0, max) }
}

/// The macros of one drum or instrument: a page of dials.
pub struct Kind {
    pub part: Part,
    pub name: &'static str,
    /// What Build calls its bus.
    pub bus: &'static str,
    pub dials: &'static [ParamSpec],
    /// What each does, for the line of help.
    pub says: &'static [&'static str],
}

/// In the order of their pages.
pub static KINDS: [Kind; 11] = [
    Kind { part: Part::Kick, name: "Kick", bus: "KICK", dials: &KICK, says: &KICK_SAYS },
    Kind { part: Part::Snare, name: "Snare", bus: "SNARE", dials: &SNARE, says: &SNARE_SAYS },
    Kind { part: Part::Tom, name: "Toms", bus: "TOMS", dials: &TOMS, says: &TOMS_SAYS },
    Kind { part: Part::Overhead, name: "OH", bus: "OH", dials: &OVERHEADS, says: &OVERHEADS_SAYS },
    Kind { part: Part::Bass, name: "Bass", bus: "BASS", dials: &BASS, says: &BASS_SAYS },
    Kind { part: Part::Guitar, name: "Gtr", bus: "GTR", dials: &GUITAR, says: &GUITAR_SAYS },
    Kind { part: Part::Lead, name: "Lead", bus: "LEAD GTR", dials: &GUITAR, says: &LEAD_SAYS },
    Kind { part: Part::Acoustic, name: "Ac gtr", bus: "ACOUSTIC", dials: &ACOUSTIC, says: &ACOUSTIC_SAYS },
    Kind { part: Part::Keys, name: "Keys", bus: "KEYS", dials: &KEYS, says: &KEYS_SAYS },
    Kind { part: Part::Vocal, name: "Vox", bus: "VOX", dials: &VOICE, says: &VOICE_SAYS },
    Kind { part: Part::Backing, name: "BV", bus: "BV", dials: &VOICE, says: &VOICE_SAYS },
];

/// A low cut that goes up and down in frequency.
const fn low(name: &'static str, max: f32) -> ParamSpec {
    ParamSpec { unit: "Hz", default: 20.0, scale: ParamScale::Log, decimals: 0, wheel_step: 1.0 / 6.0, wheel_step_fine: 1.0 / 48.0, display: ParamDisplay::Frequency, ..spec("lows", name, 20.0, max) }
}

pub const BASS: [ParamSpec; 10] = [
    spec("deep", "Deep", -12.0, 12.0),
    spec("weight", "Weight", -12.0, 12.0),
    spec("box", "Mud", -12.0, 12.0),
    spec("knock", "Growl", -12.0, 12.0),
    spec("click", "Pick", -12.0, 12.0),
    spec("edge", "String", -12.0, 12.0),
    spec("amp", "Amp", -24.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Squeeze", 100.0),
    share("smash", "Dirt", 200.0),
];

const BASS_SAYS: [&str; 10] = [
    "45 Hz, under the kick, and the compressor lets go slower",
    "95 Hz, over the kick, and the compressor lets go slower",
    "250 Hz, what covers everything else, and the compressor takes more",
    "800 Hz, what is heard of it on small speakers, and the compressor takes more",
    "2.4 kHz, the pick or the finger, and the compressor lets it through",
    "5.5 kHz, the strings, and a brighter saturation",
    "the amp's mic beside the DI",
    "how hard the saturation is driven",
    "how hard it is compressed: every note as loud as the last",
    "how much goes to BASS FAT: a distorted copy without lows",
];

/// Electric guitars', rhythm and lead.
pub const GUITAR: [ParamSpec; 11] = [
    low("Tight", 400.0),
    spec("body", "Body", -12.0, 12.0),
    spec("box", "Mud", -12.0, 12.0),
    spec("knock", "Honk", -12.0, 12.0),
    spec("snap", "Bite", -12.0, 12.0),
    spec("harsh", "Fizz", -18.0, 18.0),
    spec("air", "Air", -12.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Squeeze", 100.0),
    share("room", "Space", 200.0),
    share("echo", "Echo", 200.0),
];

const GUITAR_SAYS: [&str; 11] = [
    "a low cut: the higher it goes, the more room for bass and kick",
    "170 Hz, the cabinet, and the compressor lets go slower",
    "400 Hz, what covers the snare, and the compressor takes more",
    "900 Hz, the nose of it, and the compressor takes more",
    "2 kHz, the pick and the front, and the compressor lets it through",
    "a spectral band finds the amp's whistling between 3 and 6 kHz, and turns that and a little around it",
    "over 9 kHz, and a brighter saturation",
    "how hard the saturation is driven",
    "how hard it is compressed",
    "how much goes to GTR VERB",
    "how much goes to GTR DELAY",
];

const LEAD_SAYS: [&str; 11] = [
    "a low cut: the higher it goes, the more room for the rhythm guitars",
    "220 Hz, the cabinet, and the compressor lets go slower",
    "450 Hz, what makes it dull, and the compressor takes more",
    "1 kHz, its voice, and the compressor takes more",
    "2.2 kHz, the pick and the front, and the compressor lets it through",
    "a spectral band finds the amp's whistling between 3 and 6 kHz, and turns that and a little around it",
    "over 9 kHz, and a brighter saturation",
    "how hard the saturation is driven",
    "how hard it is compressed: it sings longer",
    "how much goes to GTR VERB",
    "how much goes to GTR DELAY",
];

pub const ACOUSTIC: [ParamSpec; 11] = [
    low("Tight", 400.0),
    spec("body", "Boom", -12.0, 12.0),
    spec("box", "Box", -12.0, 12.0),
    spec("knock", "Wood", -12.0, 12.0),
    spec("harsh", "Harsh", -18.0, 18.0),
    spec("snap", "Pick", -12.0, 12.0),
    spec("air", "Air", -12.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Squeeze", 100.0),
    share("room", "Space", 200.0),
    share("echo", "Echo", 200.0),
];

const ACOUSTIC_SAYS: [&str; 11] = [
    "a low cut: the higher it goes, the more it only strums",
    "190 Hz, the hole, and the compressor lets go slower",
    "the cardboard at 450 Hz, and the compressor takes more",
    "1.1 kHz, the wood, and the compressor takes more",
    "a spectral band finds what hurts between 2 and 4 kHz, and turns that and a little around it",
    "5.5 kHz, the pick, and the compressor lets it through",
    "over 11 kHz, the strings' shimmer, and a brighter saturation",
    "how hard the saturation is driven",
    "how hard it is compressed",
    "how much goes to GTR VERB",
    "how much goes to GTR DELAY",
];

pub const KEYS: [ParamSpec; 10] = [
    low("Low cut", 400.0),
    spec("body", "Body", -12.0, 12.0),
    spec("box", "Mud", -12.0, 12.0),
    spec("knock", "Nose", -12.0, 12.0),
    spec("harsh", "Harsh", -18.0, 18.0),
    spec("snap", "Front", -12.0, 12.0),
    spec("air", "Air", -12.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Squeeze", 100.0),
    share("room", "Space", 200.0),
];

const KEYS_SAYS: [&str; 10] = [
    "a low cut: the higher it goes, the more room for the bass",
    "190 Hz, the left hand, and the compressor lets go slower",
    "450 Hz, what covers the rest, and the compressor takes more",
    "1.1 kHz, and the compressor takes more",
    "a spectral band finds what hurts between 2 and 4 kHz, and turns that and a little around it",
    "5.5 kHz, the hammers and the clicks, and the compressor lets them through",
    "over 11 kHz, and a brighter saturation",
    "how hard the saturation is driven",
    "how hard it is compressed",
    "how much goes to KEYS VERB",
];

/// The lead voice's and the backing voices'.
pub const VOICE: [ParamSpec; 12] = [
    low("Low cut", 400.0),
    spec("body", "Chest", -12.0, 12.0),
    spec("box", "Box", -12.0, 12.0),
    spec("harsh", "Harsh", -18.0, 18.0),
    spec("snap", "Front", -12.0, 12.0),
    spec("air", "Air", -12.0, 12.0),
    ParamSpec { min: 0.0, ..spec("ess", "Ess", 0.0, 24.0) },
    share("punch", "Squeeze", 100.0),
    share("smash", "Fat", 200.0),
    share("double", "Double", 200.0),
    share("echo", "Echo", 200.0),
    share("room", "Space", 200.0),
];

const VOICE_SAYS: [&str; 12] = [
    "a low cut: pops, steps and the stand",
    "200 Hz, how close it is, and the compressor lets go slower",
    "the cardboard at 450 Hz, and the compressor takes more",
    "a spectral band finds what hurts between 2 and 4 kHz, and turns that and a little around it",
    "5.5 kHz, every word in front, and the compressor lets it through",
    "over 11 kHz, the breath, with the esses watched closer",
    "how far the esses are turned down at most, and how soon",
    "how hard it is compressed: every word as loud as the last",
    "how much goes to VOX FAT: crushed and driven, beside it",
    "how much goes to VOX DOUBLE: two more takes, left and right",
    "how much goes to VOX DELAY",
    "how much goes to VOX VERB",
];

/// The kick's, as dials. Their ids are kept in the saved state.
pub const KICK: [ParamSpec; 11] = [
    spec("weight", "Weight", -12.0, 12.0),
    spec("thump", "Thump", -12.0, 12.0),
    spec("box", "Box", -12.0, 12.0),
    spec("knock", "Knock", -12.0, 12.0),
    spec("click", "Click", -12.0, 12.0),
    spec("edge", "Edge", -12.0, 12.0),
    spec("sub", "Sub", -24.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Punch", 100.0),
    share("smash", "Smash", 200.0),
    share("room", "Room", 200.0),
];

const KICK_SAYS: [&str; 11] = [
    "60 Hz, what is felt, and a longer tail",
    "120 Hz, what is heard of it on small speakers, and the tail with it",
    "the cardboard at 400 Hz, and the tail with it",
    "1.8 kHz, the beater's wood, and the attack",
    "4 kHz, the beater's click, a harder attack, and the compressor lets it through",
    "a bell at 8 kHz, and a brighter saturation",
    "the sub or outside mic, and its tail",
    "how hard the saturation is driven, sparing the hits",
    "how hard it is compressed, with the hit left in front",
    "how much goes to DRUM FAT, and the attack",
    "how much goes to the reverb, and the tail",
];

/// The toms', all of them in one.
pub const TOMS: [ParamSpec; 11] = [
    spec("weight", "Weight", -12.0, 12.0),
    spec("body", "Body", -12.0, 12.0),
    spec("box", "Box", -12.0, 12.0),
    spec("knock", "Knock", -12.0, 12.0),
    spec("stick", "Stick", -12.0, 12.0),
    spec("edge", "Edge", -12.0, 12.0),
    spec("floor", "Floor", -24.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Punch", 100.0),
    share("smash", "Smash", 200.0),
    share("room", "Room", 200.0),
];

const TOMS_SAYS: [&str; 11] = [
    "80 Hz, the floor tom's note, and a longer tail",
    "150 Hz, the racks' notes, and the tail with it",
    "the cardboard at 450 Hz, and the tail with it",
    "1.8 kHz, where stick and skin meet, and the attack",
    "4.5 kHz, the stick, a harder attack, and the compressor lets it through",
    "a bell at 8 kHz, and a brighter saturation",
    "the floor tom's mic, and the tail",
    "how hard the saturation is driven, sparing the hits",
    "how hard it is compressed, with the hit left in front",
    "how much goes to DRUM FAT, and the attack",
    "how much goes to both reverbs, and the tail",
];

/// The overheads', as a whole: whatever microphones are in there, and however they are panned.
pub const OVERHEADS: [ParamSpec; 10] = [
    // (Up and down in frequency, not in level: user, 2027-01-02.)
    ParamSpec { unit: "Hz", default: 20.0, scale: ParamScale::Log, decimals: 0, wheel_step: 1.0 / 6.0, wheel_step_fine: 1.0 / 48.0, display: ParamDisplay::Frequency, ..spec("lows", "Kit", 20.0, 1000.0) },
    spec("box", "Box", -12.0, 12.0),
    spec("harsh", "Harsh", -18.0, 18.0),
    spec("ping", "Ping", -12.0, 12.0),
    spec("air", "Air", -12.0, 12.0),
    spec("wash", "Wash", -12.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Glue", 100.0),
    share("smash", "Smash", 200.0),
    share("room", "Room", 200.0),
];

const OVERHEADS_SAYS: [&str; 10] = [
    "a low cut: the higher it goes, the less of the drums is left under the cymbals",
    "the cardboard at 450 Hz",
    "a spectral band finds what hurts between 2 and 4 kHz, and turns that and a little around it",
    "6 kHz, the stick on the ride, a harder attack, and the compressor lets it through",
    "over 11 kHz, and a brighter saturation",
    "how long the cymbals ring on, and the compressor lets go sooner",
    "how hard the saturation is driven, sparing the hits",
    "how hard it is compressed: the snare steps back, the cymbals come up",
    "how much goes to DRUM FAT, and the attack",
    "how much goes to the short reverb, and the compressor lets go sooner",
];

/// The snare's.
pub const SNARE: [ParamSpec; 11] = [
    spec("body", "Body", -12.0, 12.0),
    spec("box", "Box", -12.0, 12.0),
    spec("knock", "Crack", -12.0, 12.0),
    spec("snap", "Snap", -12.0, 12.0),
    spec("air", "Sizzle", -12.0, 12.0),
    spec("rings", "Ring", -18.0, 18.0),
    spec("bottom", "Wires", -24.0, 12.0),
    spec("drive", "Drive", 0.0, 36.0),
    share("punch", "Punch", 100.0),
    share("smash", "Smash", 200.0),
    share("room", "Room", 200.0),
];

const SNARE_SAYS: [&str; 11] = [
    "190 Hz, its body, and a longer tail",
    "the cardboard at 650 Hz, and the tail with it",
    "1.4 kHz where stick and shell meet, and the attack",
    "the stick around 4 kHz, a harder attack, and the compressor lets it through",
    "a bell at 8 kHz, and a brighter saturation",
    "a spectral band finds what rings between 200 and 400 Hz and turns only that up or down",
    "the bottom mic, and the tail of its wires",
    "how hard the saturation is driven, sparing the hits",
    "how hard it is compressed, with the hit left in front",
    "how much goes to DRUM FAT, and the attack",
    "how much goes to both reverbs, and the tail",
];

/// A setting and how far it goes for each dB (or %) of the macro: normalized for a parameter, dB
/// for a fader, gain for a send.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub at: Handle,
    per: f64,
    /// Where it does nothing; `None`: it does nothing by itself (a time, a frequency).
    still: Option<f64>,
}

impl Move {
    fn by(mut self, much: f64) -> Self {
        self.per *= much;
        self
    }
}

/// The bus whose macros these are.
#[derive(Debug, Clone, PartialEq)]
pub struct Bus {
    /// Its place in [`KINDS`].
    pub kind: usize,
    pub track: usize,
    pub id: String,
    /// The first one leads.
    pub moves: Vec<Vec<Move>>,
}

/// Those that lead with a fader or a send.
pub const MICS: [&str; 4] = ["bottom", "sub", "floor", "amp"];
const SENDS: [&str; 4] = ["smash", "room", "echo", "double"];
/// The bands of a built drum's EQ, by what they are there for (`measure::tone`). The NOTE of
/// kick and toms is their weight, SNAP the click or stick, CRACK the knock, and where the snare has
/// its ring they have thump or body.
const NOTE: usize = 1;
const BOX: usize = 2;
const SNAP: usize = 3;
const TOP: usize = 4;
const THUMP: usize = RING_PLACE;
const CRACK: usize = 6;
/// The compressor's ratio with Punch all the way up.
const HARDEST: f32 = 20.0;

fn on_eq(id: &str, name: &'static str) -> Handle {
    Handle::Param { track: id.to_owned(), effect: "Mite EQ", name }
}

/// Every bus with macros whose EQ is there. `ids`: REAPER's name for each track.
pub fn buses(tracks: &[Track], ids: &[&str]) -> Vec<Bus> {
    (0..KINDS.len()).filter_map(|kind| bus(kind, tracks, ids)).collect()
}

/// A floor tom by its name.
fn is_floor(name: &str) -> bool {
    let name = name.to_lowercase();
    name.contains("floor") || name.split(|c: char| !c.is_alphabetic()).any(|w| w == "ft")
}

/// The bus of `KINDS[kind]`.
pub fn bus(kind: usize, tracks: &[Track], ids: &[&str]) -> Option<Bus> {
    let part = KINDS[kind].part;
    // (The overheads' first EQ had other bands: it came without a Mite Sat.)
    if let Some((_, _, chain)) = BAND.iter().find(|b| b.0 == part) {
        return instrument(kind, *chain, tracks, ids);
    }
    let needs: &[&str] = if part == Part::Overhead { &["Mite EQ", "Mite Sat"] } else { &["Mite EQ"] };
    let track = tracks.iter().position(|t| t.is_folder && t.is.is_some_and(|g| g.part == part) && needs.iter().all(|n| t.effects.iter().any(|e| e.contains(n))))?;
    let id = (*ids.get(track)?).to_owned();
    let param = |effect, name, per, still| Move { at: Handle::Param { track: id.clone(), effect, name }, per, still };
    let of = |effect, spec: &ParamSpec, name, much: f64| param(effect, name, much / f64::from(spec.max - spec.min), Some(f64::from(spec.normalize(0.0))));
    let gain = |band: usize| of("Mite EQ", &eq::GAIN, NAMES[band][3], 1.0);
    // (Mite Shape's ranges are ±18 dB.)
    let attack = |much: f64| param("Mite Shape", "Band 1 Attack", much / 36.0, Some(0.5));
    let sustain = |much: f64| param("Mite Shape", "Band 1 Sustain", much / 36.0, Some(0.5));
    let send = |to: Chain| beside(tracks, to).and_then(|t| ids.get(t)).map(|to| Move { at: Handle::Send(id.clone(), (*to).to_owned()), per: 0.01, still: Some(0.0) });
    // The mic that is blended in: under a snare; a kick's second one; the floor tom's.
    let second = |t: &Track| t.is.is_some_and(|g| match part {
        Part::Kick => matches!(g.mic, Some(Mic::Sub | Mic::Out)),
        Part::Tom => is_floor(&t.name),
        Part::Overhead => false,
        _ => g.mic == Some(Mic::Bottom),
    });
    let bottom = (0..tracks.len()).filter(|&i| tracks[i].folder == Some(track) && second(&tracks[i])).filter_map(|i| ids.get(i)).map(|i| Move { at: Handle::Fader((*i).to_owned()), per: 1.0, still: Some(0.0) });
    let free = |effect, name, per| param(effect, name, per, None);
    let ratio = param("Mite Comp", "Stage 1 Ratio", 0.01 * log_position(comp::S_RATIO.min, comp::S_RATIO.max, HARDEST), Some(0.0));
    // Each does several things that belong together. What leads one is never moved by another: its
    // dial would turn by itself. And what two of them move goes the same way for both, or they
    // would undo each other. (Times and frequencies go by their place on their own dial. The level
    // is left to each effect's auto gain.) Measured with `examples/conflicts.rs`.
    let note = vec![gain(NOTE), sustain(0.25)];
    let cardboard = vec![gain(BOX), sustain(0.1)];
    let crack = vec![gain(CRACK), attack(0.1), free("Mite Comp", "Stage 1 Threshold", -0.3 / 60.0)];
    let snap = vec![gain(SNAP), attack(0.35), free("Mite Comp", "Stage 1 Attack", 0.004)];
    let top = vec![gain(TOP), of("Mite Sat", &sat::B_TONE, "Band 1 Tone", 0.2)];
    let ring = vec![of("Mite EQ", &eq::RANGE, RING_RANGE, 1.0), free("Mite Comp", "Stage 1 Release", -0.006)];
    let [a, b, c, d, e, f] = if part != Part::Snare { [note, vec![gain(THUMP), sustain(0.1)], cardboard, crack, snap, top] } else { [note, cardboard, crack, snap, top, ring] };
    if part == Part::Overhead {
        let lets_go = |per| free("Mite Comp", "Stage 1 Release", per);
        let moves = vec![
            // (With the lows gone the compressor has less to go by. The shelf that was there first is
            // taken out: the cut does its work.)
            vec![param("Mite EQ", NAMES[0][2], 1.0, Some(log_position(eq::FREQ.min, eq::FREQ.max, 20.0))), free("Mite Comp", "Stage 1 Threshold", -0.15), gain(NOTE).by(0.0)],
            vec![gain(BOX), free("Mite Comp", "Stage 1 Threshold", -0.1 / 60.0)],
            // (Cymbals are dense, little stands out of them: the band itself goes along.)
            vec![of("Mite EQ", &eq::RANGE, RING_RANGE, 1.0), gain(RING_PLACE).by(0.4), lets_go(-0.003)],
            vec![gain(SNAP), attack(0.3), free("Mite Comp", "Stage 1 Attack", 0.004)],
            vec![gain(TOP), of("Mite Sat", &sat::B_TONE, "Band 1 Tone", 0.2)],
            vec![sustain(1.0), lets_go(-0.01)],
            vec![of("Mite Sat", &sat::B_DRIVE, "Band 1 Drive", 1.0), of("Mite Sat", &sat::B_PUNCH, "Band 1 Punch", -0.5)],
            vec![ratio, attack(0.01), free("Mite Comp", "Stage 1 Attack", 0.0005)],
            send(Chain::Fat).into_iter().chain([attack(0.01), free("Mite Comp", "Stage 1 Threshold", -0.01 / 60.0)]).collect(),
            send(Chain::Short).into_iter().chain([lets_go(-0.0003)]).collect(),
        ];
        return Some(Bus { kind, track, id, moves });
    }
    let moves = vec![
        a, b, c, d, e, f,
        bottom.chain([sustain(0.08)]).collect(),
        vec![of("Mite Sat", &sat::B_DRIVE, "Band 1 Drive", 1.0), of("Mite Sat", &sat::B_PUNCH, "Band 1 Punch", -0.5)],
        vec![ratio, attack(0.02), free("Mite Comp", "Stage 1 Attack", 0.0005)],
        send(Chain::Fat).into_iter().chain([attack(0.01), free("Mite Comp", "Stage 1 Threshold", -0.01 / 60.0)]).collect(),
        send(Chain::Short).into_iter().chain(send(Chain::Long)).chain([sustain(0.01)]).collect(),
    ];
    Some(Bus { kind, track, id, moves })
}

/// The bus of an instrument that is no drum.
fn instrument(kind: usize, chain: Chain, tracks: &[Track], ids: &[&str]) -> Option<Bus> {
    let Kind { part, dials, .. } = KINDS[kind];
    // (All of the chain: a folder somebody made has another.)
    let track = tracks.iter().position(|t| t.is_folder && t.is.is_some_and(|g| g.part == part) && chain.effects().iter().all(|n| t.effects.iter().any(|e| e.contains(n))))?;
    let id = (*ids.get(track)?).to_owned();
    let param = |effect, name, per, still| Move { at: Handle::Param { track: id.clone(), effect, name }, per, still };
    let of = |effect, spec: &ParamSpec, name, much: f64| param(effect, name, much / f64::from(spec.max - spec.min), Some(f64::from(spec.normalize(0.0))));
    let gain = |band: usize| of("Mite EQ", &eq::GAIN, NAMES[band][3], 1.0);
    // The compressor goes along: it takes more (dB of threshold), lets more through, lets go slower.
    let more = |db: f64| param("Mite Comp", "Stage 1 Threshold", -db / 60.0, None);
    let through = |per: f64| param("Mite Comp", "Stage 1 Attack", per, None);
    let slower = || param("Mite Comp", "Stage 1 Release", 0.004, None);
    // (Nothing is a send where its return is missing: what goes along does not go alone.)
    let to = |chain: Chain| beside(tracks, chain).and_then(|t| ids.get(t)).map(|to| Move { at: Handle::Send(id.clone(), (*to).to_owned()), per: 0.01, still: Some(0.0) }).into_iter().chain([more(0.01)]).collect::<Vec<_>>();
    let family = Family::of(part);
    let moves = dials.iter().map(|d| match d.id {
        "lows" => vec![param("Mite EQ", NAMES[0][2], 1.0, Some(log_position(eq::FREQ.min, eq::FREQ.max, 20.0))), more(9.0)],
        "deep" | "body" => vec![gain(NOTE), slower()],
        "weight" => vec![gain(THUMP), slower()],
        "box" => vec![gain(BOX), more(0.1)],
        "knock" => vec![gain(CRACK), more(0.1)],
        "harsh" => vec![of("Mite EQ", &eq::RANGE, RING_RANGE, 1.0), gain(RING_PLACE).by(0.4)],
        // (A voice's compressor is the quickest as it is.)
        "click" | "snap" => vec![gain(SNAP), through(if family == Family::Vocals { 0.002 } else { 0.004 })],
        "air" if family == Family::Vocals => vec![gain(TOP), param("Mite DeEss", ESS_NAMES[0], -0.25 / 60.0, None)],
        "air" | "edge" => vec![gain(TOP), of("Mite Sat", &sat::B_TONE, "Band 1 Tone", 0.2)],
        "ess" => vec![of("Mite DeEss", &ESS, ESS_NAMES[1], 1.0), param("Mite DeEss", ESS_NAMES[0], -0.25 / 60.0, None)],
        "amp" => (0..tracks.len()).filter(|&i| tracks[i].folder == Some(track) && tracks[i].is.is_some_and(|g| g.mic == Some(Mic::Amp))).filter_map(|i| ids.get(i)).map(|i| Move { at: Handle::Fader((*i).to_owned()), per: 1.0, still: Some(0.0) }).chain([more(0.05)]).collect(),
        "drive" => vec![of("Mite Sat", &sat::B_DRIVE, "Band 1 Drive", 1.0), of("Mite Sat", &sat::B_PUNCH, "Band 1 Punch", -0.25)],
        "punch" => vec![param("Mite Comp", "Stage 1 Ratio", 0.01 * log_position(comp::S_RATIO.min, comp::S_RATIO.max, HARDEST), Some(0.0)), slower().by(0.1)],
        "smash" => to(if family == Family::Bass { Chain::BassFat } else { Chain::VoxFat }),
        "double" => to(Chain::VoxDouble),
        "echo" => to(if family == Family::Vocals { Chain::VoxDelay } else { Chain::GtrDelay }),
        _ => to(match family { Family::Keys => Chain::KeysVerb, Family::Vocals => Chain::VoxVerb, _ => Chain::GtrVerb }),
    }).collect();
    Some(Bus { kind, track, id, moves })
}

/// Silence, for a fader, dB.
const FLOOR_DB: f64 = -90.0;
/// As far up as REAPER's faders go, dB.
const TOP_DB: f64 = 12.0;

/// A setting's value the way a macro moves it.
fn even(at: &Handle, v: f64) -> f64 {
    match at {
        Handle::Fader(_) => (20.0 * v.abs().max(1e-9).log10()).max(FLOOR_DB),
        _ => v,
    }
}

/// The other way, within what the setting can be.
fn real(at: &Handle, v: f64) -> f64 {
    match at {
        Handle::Param { .. } => v.clamp(0.0, 1.0),
        Handle::Send(..) => v.max(0.0),
        Handle::Pan(_) => v.clamp(-1.0, 1.0),
        Handle::Fader(_) if v <= FLOOR_DB => 0.0,
        Handle::Fader(_) => 10f64.powf(v / 20.0),
    }
}

/// What the settings are, by where they are.
pub type Levels = HashMap<Handle, f64>;
/// What Build did: where it put a macro (by its id), and how much of a setting that goes with it
/// came along (by both names). From there back to 0 the setting goes back to nothing with it.
pub type Base = BTreeMap<String, f64>;

/// A macro this near 0 takes nothing with it.
const LEAST: f64 = 0.25;

impl Bus {
    pub fn dials(&self) -> &'static [ParamSpec] {
        KINDS[self.kind].dials
    }

    fn together(&self, i: usize, at: &Handle) -> Option<String> {
        match at {
            Handle::Param { effect, name, .. } => Some(format!("{}/{effect} {name}", self.dials()[i].id)),
            _ => None,
        }
    }

    /// A dial in Hz goes by the place on the EQ's own frequency dial, from its lowest on: there it
    /// does nothing.
    fn inside(&self, i: usize, v: f64) -> f64 {
        let (d, at) = (&self.dials()[i], |hz: f32| log_position(eq::FREQ.min, eq::FREQ.max, hz));
        if d.unit == "Hz" { at(v.max(f64::from(d.min)) as f32) - at(d.min) } else { v }
    }

    fn on_dial(&self, i: usize, v: f64) -> f64 {
        let d = &self.dials()[i];
        if d.unit == "Hz" { f64::from(mite_plugin::log_value(eq::FREQ.min, eq::FREQ.max, v + log_position(eq::FREQ.min, eq::FREQ.max, d.min))) } else { v }
    }

    /// The low shelf the first build of the overheads' page had where there is none now.
    fn old_shelf(&self, now: &Levels) -> bool {
        let is = |name, v: f64| now.get(&on_eq(&self.id, name)).is_some_and(|x| (x - v).abs() < 1e-3);
        is(NAMES[NOTE][1], BandType::ALL.iter().position(|k| *k == BandType::LowShelf).unwrap_or(0) as f64 / (BandType::ALL.len() - 1) as f64) && is(NAMES[NOTE][2], log_position(eq::FREQ.min, eq::FREQ.max, 160.0))
    }

    /// Everything the window wants to know.
    pub fn handles(&self) -> Vec<Handle> {
        self.moves.iter().flatten().map(|m| m.at.clone()).chain(NAMES.iter().map(|n| on_eq(&self.id, n[0]))).chain(["Band 6 Spectral", NAMES[NOTE][1], NAMES[NOTE][2]].map(|n| on_eq(&self.id, n))).collect()
    }

    fn off(&self, at: &Handle, now: &Levels) -> bool {
        let Handle::Param { effect: "Mite EQ", name, .. } = at else { return false };
        let is_off = |switch| now.get(&on_eq(&self.id, switch)).is_none_or(|v| *v < 0.5);
        if *name == RING_RANGE { is_off(NAMES[RING_PLACE][0]) || is_off("Band 6 Spectral") } else { NAMES.iter().any(|n| (*name == n[2] || *name == n[3]) && is_off(n[0])) }
    }

    /// Where macro `i` stands on its dial; `None` where there is nothing to move (no such send, or
    /// the band is off: then it would turn without a sound).
    pub fn stands(&self, i: usize, now: &Levels) -> Option<f64> {
        self.stands_inside(i, now).map(|v| self.on_dial(i, v))
    }

    fn stands_inside(&self, i: usize, now: &Levels) -> Option<f64> {
        let m = self.moves.get(i)?.first()?;
        // (No bottom mic, no such send: what goes along does not go alone.)
        if (MICS.contains(&self.dials()[i].id) || SENDS.contains(&self.dials()[i].id)) == matches!(m.at, Handle::Param { .. }) || self.off(&m.at, now) {
            return None;
        }
        Some((even(&m.at, *now.get(&m.at)?) - m.still.unwrap_or(0.0)) / m.per)
    }

    /// Takes what the settings are now for what Build did.
    pub fn learn(&self, now: &Levels) -> Base {
        let stands: [f64; COUNT] = std::array::from_fn(|i| self.stands_inside(i, now).unwrap_or(0.0));
        let mut base: Base = self.dials().iter().enumerate().map(|(i, s)| (s.id.to_owned(), self.on_dial(i, stands[i]))).collect();
        let along = |i: usize, at: &Handle| self.moves[i].iter().skip(1).find(|m| m.at == *at);
        for at in self.moves.iter().flat_map(|m| m.iter().skip(1)).filter(|m| m.still.is_some() && m.per != 0.0).map(|m| &m.at) {
            // (The first that stands somewhere takes what the others do not account for.)
            let Some(owner) = (0..self.moves.len()).find(|&i| along(i, at).is_some() && stands[i].abs() >= LEAST) else { continue };
            let (Some(key), Some(v), Some(still)) = (self.together(owner, at), now.get(at), along(owner, at).and_then(|m| m.still)) else { continue };
            let others: f64 = (0..self.moves.len()).filter(|&i| i != owner).filter_map(|i| along(i, at).map(|m| m.per * stands[i])).sum();
            base.insert(key, even(at, *v) - still - others);
        }
        base
    }

    /// What gives the dials that stand nowhere something to turn, at 0: bands this drum's EQ lacks.
    /// With it the names of those dials.
    pub fn empty_bands(&self, stands: &[Option<f64>]) -> (Vec<(Handle, f64)>, Vec<&'static str>) {
        let (mut set, mut names) = (Vec::new(), Vec::new());
        for (i, m) in self.moves.iter().enumerate().filter(|(i, _)| stands.get(*i).is_some_and(Option::is_none)) {
            let Some(Handle::Param { effect: "Mite EQ", name, .. }) = m.first().map(|m| &m.at) else { continue };
            let Some(band) = NAMES.iter().position(|n| n[3] == *name) else { continue };
            set.extend(empty_band(KINDS[self.kind].part, band).into_iter().map(|(name, v)| (on_eq(&self.id, name), v)));
            names.push(self.dials()[i].name);
        }
        (set, names)
    }

    /// Macro `i` from where it stood at `start` to `to` on its dial.
    pub fn moved(&self, i: usize, start: &Levels, to: f64, base: &Base) -> Vec<(Handle, f64)> {
        let Some(from) = self.stands_inside(i, start) else { return Vec::new() };
        let to = if to == self.on_dial(i, from) { from } else { self.inside(i, to) };
        // (None of them goes on where the first one cannot.)
        let to = match self.moves[i].first() {
            Some(Move { at: Handle::Param { .. }, per, still: Some(still) }) => ((still + to * per).clamp(0.0, 1.0) - still) / per,
            _ => to,
        };
        self.moves[i].iter().enumerate().filter(|(k, m)| *k == 0 || !self.off(&m.at, start) && (m.per != 0.0 || self.old_shelf(start))).filter_map(|(k, m)| {
            let was = *start.get(&m.at)?;
            if from == to {
                return Some((m.at.clone(), was));
            }
            if let (true, Some(still)) = (m.per == 0.0, m.still) {
                return Some((m.at.clone(), still));
            }
            let lead = k == 0 || !matches!(m.at, Handle::Param { .. });
            if let (true, Some(still)) = (lead, m.still) {
                // (A fader that was over the top before stays where it was.)
                let v = still + to * m.per;
                let now = even(&m.at, was);
                // The second send, the second bottom mic: as far from the first as it was.
                let v = if k == 0 || to == 0.0 || from == 0.0 { v } else if matches!(m.at, Handle::Send(..)) { now * to / from } else { now + (to - from) * m.per };
                let v = if matches!(m.at, Handle::Fader(_)) { v.min(TOP_DB.max(now)) } else { v };
                return Some((m.at.clone(), real(&m.at, v)));
            }
            let (built, came) = (base.get(self.dials()[i].id), self.together(i, &m.at).and_then(|k| base.get(&k)));
            let way = |x: f64| match (built, came) {
                (Some(&b), Some(&c)) if m.still.is_some() && b.abs() >= LEAST && x * b > 0.0 => if x.abs() <= b.abs() { c * x / b } else { c + m.per * (x - b) },
                _ => m.per * x,
            };
            Some((m.at.clone(), real(&m.at, even(&m.at, was) + way(to) - way(from))))
        }).collect()
    }
}

impl Board {
    /// Whether a hand has been on it, where nobody knows what Build did (a drum built before it had
    /// macros): Build sets whole tenths (of a dB, of a ratio) and sends whole dB, a hand does not.
    pub fn off_the_grid(&self) -> bool {
        let off = |v: f64, least: f64| (v - v.round()).abs() > least;
        KINDS[self.kind].dials.iter().zip(self.stands).any(|(d, v)| {
            let Some(v) = v else { return false };
            match d.id {
                "punch" => off(10.0 * f64::from(mite_plugin::log_value(comp::S_RATIO.min, comp::S_RATIO.max, 0.01 * v * log_position(comp::S_RATIO.min, comp::S_RATIO.max, HARDEST))), 0.05),
                id if SENDS.contains(&id) => v > 0.0 && off(20.0 * (0.01 * v).log10(), 0.02),
                // (Faders are always the user's.)
                id if MICS.contains(&id) => false,
                "lows" => off(v, 0.05),
                _ => off(10.0 * v, 0.05),
            }
        })
    }
}

/// What the window draws of them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Board {
    pub kind: usize,
    pub track: usize,
    pub stands: [Option<f64>; COUNT],
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNARES: usize = 1;

    fn bus(kind: usize, with: &[(&str, bool)]) -> (Bus, Levels) {
        let [first, second] = [["Kick In", "Kick Sub"], ["SN Top", "SN Bot"], ["Rack 1", "Floor"], ["OH L", "OH R"], ["Bass DI", "Bass Amp"], ["GTR L", "GTR R"], ["Solo Gtr 1", "Solo Gtr 2"], ["Acoustic Gtr", "Acoustic Gtr 2"], ["Piano", "Organ"], ["Vox", "Vox 2"], ["BGV 1", "BGV 2"]][kind];
        let effects: Vec<String> = BAND.iter().find(|b| b.0 == KINDS[kind].part).map_or(&["Mite EQ", "Mite Sat"][..], |b| b.2.effects()).iter().map(|e| format!("VST3: {e} (MiteFX)")).collect();
        let tracks: Vec<Track> = [(KINDS[kind].bus, None, true, false), (first, Some(0), false, false), (second, Some(0), false, false)]
            .into_iter()
            .chain(with.iter().map(|(n, _)| (*n, None, false, true)))
            .map(|(n, folder, is_folder, is_return)| Track { name: n.into(), folder, is_folder, is_return, is: mite_session::recognise(n, &[]), has_kit: false, effects: if is_folder { effects.clone() } else { Vec::new() } })
            .collect();
        let bus = super::bus(kind, &tracks, &["s", "t", "b", "f", "h", "l", "1", "2", "3", "4", "5", "6", "7", "8"][..tracks.len()]).expect("a drum");
        let mut now: Levels = bus.handles().into_iter().map(|h| { let v = if matches!(h, Handle::Send(..)) { 0.7 } else if matches!(h, Handle::Fader(_)) { 1.0 } else { 0.5 }; (h, v) }).collect();
        NAMES.iter().for_each(|n| { now.insert(on_eq("s", n[0]), 1.0); });
        now.insert(on_eq("s", "Band 6 Spectral"), 1.0);
        if KINDS[kind].part == Part::Overhead || KINDS[kind].dials[0].id == "lows" {
            now.insert(on_eq("s", NAMES[NOTE][0]), if KINDS[kind].part == Part::Overhead { 0.0 } else { 1.0 });
            now.insert(on_eq("s", NAMES[NOTE][3]), 0.5);
            now.insert(on_eq("s", NAMES[0][2]), log_position(eq::FREQ.min, eq::FREQ.max, 150.0));
        }
        (bus, now)
    }

    fn built(kind: usize) -> (Bus, Levels, Base) {
        let (bus, mut now) = bus(kind, &["DRUM FAT", "DRUM SHORT", "DRUM LONG", "BASS FAT", "GTR VERB", "GTR DELAY", "KEYS VERB", "VOX FAT", "VOX DOUBLE", "VOX VERB", "VOX DELAY"].map(|n| (n, true)));
        let mut set = |effect, name, v: f64| { now.insert(Handle::Param { track: "s".into(), effect, name }, v); };
        if KINDS[kind].part != Part::Overhead {
            set("Mite EQ", NAMES[NOTE][3], 0.5 + 2.5 / 60.0);
        }
        set("Mite EQ", NAMES[BOX][3], 0.5 - 5.0 / 60.0);
        set("Mite EQ", NAMES[SNAP][3], 0.5 + 4.0 / 60.0);
        set("Mite Shape", "Band 1 Attack", 0.5 + 6.0 / 36.0);
        set("Mite Shape", "Band 1 Sustain", 0.5 + 1.5 / 36.0);
        set("Mite Sat", "Band 1 Drive", 0.3);
        let base = bus.learn(&now);
        (bus, now, base)
    }

    /// However Build left it and in whatever order: with every macro at 0 nothing is done.
    #[test]
    fn at_0_nothing_is_done() {
        for (bus, now, base) in (0..KINDS.len()).map(built) {
        for order in [(0..bus.moves.len()).collect::<Vec<_>>(), (0..bus.moves.len()).rev().collect()] {
            let mut now = now.clone();
            for i in order {
                let m = bus.moved(i, &now, 0.0, &base);
                now.extend(m);
            }
            for m in bus.moves.iter().flatten() {
                if let Some(still) = m.still {
                    assert!((even(&m.at, now[&m.at]) - still).abs() < 1e-9, "{:?}: {} not {still}", m.at, now[&m.at]);
                }
            }
        }
        }
    }

    #[test]
    fn a_macro_goes_from_where_things_are_and_comes_back_exactly() {
        for (bus, now, base) in (0..KINDS.len()).map(built) {
        for i in 0..bus.moves.len() {
            let from = bus.stands(i, &now).expect("there");
            assert!(bus.moved(i, &now, from, &base).iter().all(|(h, v)| now[h] == *v));
            let spec = &bus.dials()[i];
            for to in [f64::from(spec.max) * 0.5, f64::from(spec.default), if spec.unit == "Hz" { 33.0 } else { f64::from(spec.min) * 0.5 }] {
                let mut there = now.clone();
                there.extend(bus.moved(i, &now, to, &base));
                assert!((bus.stands(i, &there).expect("there") - to).abs() < if spec.unit == "Hz" { 0.02 } else { 1e-6 }, "{}", bus.dials()[i].name);
                // (Two sends both closed have forgotten how they stood to each other, if they did not stand alike.)
                let back = bus.moved(i, &there, from, &base);
                assert!(back.iter().all(|(h, v)| (now[h] - v).abs() < 1e-6), "{} by {to}", bus.dials()[i].name);
            }
        }
        }
    }

    /// The compressor in the chain never catches the hit itself, whatever the dials do.
    #[test]
    fn no_dial_makes_the_attack_faster_than_10_ms() {
        for (bus, mut now, _) in (0..KINDS.len()).map(built) {
        let at = |name| Handle::Param { track: "s".into(), effect: "Mite Comp", name };
        now.insert(at("Stage 1 Attack"), log_position(comp::S_ATTACK.min, comp::S_ATTACK.max, if bus.dials().iter().any(|d| d.id == "ess") { 16.0 } else { 30.0 }));
        now.insert(at("Stage 1 Ratio"), log_position(comp::S_RATIO.min, comp::S_RATIO.max, 4.0));
        // (As much snap as Build ever gives.)
        now.insert(on_eq("s", NAMES[SNAP][3]), 0.5 + 7.0 / 60.0);
        let base = bus.learn(&now);
        for i in 0..bus.moves.len() {
            let m = bus.moved(i, &now, f64::from(bus.dials()[i].min), &base);
            now.extend(m);
        }
        let ms = mite_plugin::log_value(comp::S_ATTACK.min, comp::S_ATTACK.max, now[&at("Stage 1 Attack")]);
        assert!(ms >= 10.0, "{ms} ms");
        }
    }

    #[test]
    fn no_macro_works_against_another() {
        for (bus, mut now, base) in (0..KINDS.len()).map(built) {
        for (i, m) in bus.moves.iter().enumerate() {
            assert!(m.len() > 1, "{}", bus.dials()[i].name);
            for (k, other) in bus.moves.iter().enumerate().filter(|(k, _)| *k != i) {
                assert!(m.iter().all(|m| m.at != other[0].at), "{} turns {}", bus.dials()[i].name, bus.dials()[k].name);
            }
        }
        let all: Vec<&Move> = bus.moves.iter().flatten().collect();
        for m in &all {
            assert!(all.iter().filter(|o| o.at == m.at).all(|o| o.per * m.per >= 0.0 && o.still == m.still), "{:?}", m.at);
        }
        // At the end of the first one, the others stop too.
        let Some(drive) = bus.dials().iter().position(|d| d.id == "drive") else { continue };
        let far = bus.moved(drive, &now, 100.0, &base);
        assert!(far[0].1 == 1.0 && far[1].1 > 0.0);
        // A band that is off moves nothing, and neither does one that is not spectral.
        if bus.kind != SNARES {
            continue;
        }
        now.insert(on_eq("s", NAMES[CRACK][0]), 0.0);
        now.insert(on_eq("s", "Band 6 Spectral"), 0.0);
        assert_eq!((bus.stands(2, &now), bus.stands(5, &now)), (None, None));
        assert!(bus.moved(2, &now, 3.0, &base).is_empty());
        }
    }

    #[test]
    fn without_reverbs_there_is_no_room() {
        let (bus, now) = bus(SNARES, &[("DRUM FAT", true)]);
        assert_eq!((bus.stands(10, &now), bus.stands(9, &now).map(f64::round)), (None, Some(70.0)));
    }

    /// A name that is not there would be passed over in silence.
    #[test]
    fn everything_a_macro_moves_is_there() {
        use nih_plug::prelude::Params;
        let names = |p: &dyn Params| -> Vec<String> {
            // SAFETY: the parameters live as long as `p`.
            p.param_map().iter().map(|(_, p, _)| unsafe { p.name() }.to_owned()).collect()
        };
        let d = ESS_NAMES.map(str::to_owned).to_vec();
        let (c, e, t) = (names(&comp::CompParams::default()), names(&eq::EqParams::default()), names(&sat::SatParams::default()));
        for h in (0..KINDS.len()).flat_map(|k| bus(k, &[]).0.handles()) {
            let Handle::Param { effect, name, .. } = h else { continue };
            let there = match effect { "Mite Comp" => &c, "Mite EQ" => &e, "Mite Sat" => &t, "Mite DeEss" => &d, _ => continue };
            assert!(there.iter().any(|n| n == name), "{effect} has no {name}");
        }
    }
    /// A drum that was built before it had macros: nobody wrote down where Build put them.
    #[test]
    fn a_hand_is_known_by_what_build_never_sets() {
        let at = |kind: usize, id: &str, v: f64| {
            let (bus, now, _) = built(kind);
            let mut b = Board { kind, track: 0, stands: std::array::from_fn(|i| bus.stands(i, &now).map(|v| (v * 10.0).round() / 10.0)) };
            let ratio = |r: f32| 100.0 * log_position(comp::S_RATIO.min, comp::S_RATIO.max, r) / log_position(comp::S_RATIO.min, comp::S_RATIO.max, HARDEST);
            for (s, d) in b.stands.iter_mut().zip(KINDS[kind].dials) {
                match d.id {
                    "punch" => *s = Some(ratio(4.0)),
                    id if SENDS.contains(&id) => *s = Some(100.0 * 10f64.powf(-6.0 / 20.0)),
                    _ => {}
                }
                if d.id == id {
                    *s = Some(if id == "punch" { ratio(v as f32) } else { v });
                }
            }
            b.off_the_grid()
        };
        for kind in 0..KINDS.len() {
            assert!(!at(kind, "", 0.0), "as built");
            assert!(at(kind, "box", -6.94) && at(kind, "punch", 8.66));
            let has = |id| KINDS[kind].dials.iter().any(|d| d.id == id);
            assert!((!has("smash") || at(kind, "smash", 95.6)) && (!has("drive") || at(kind, "drive", 25.37)));
            assert!(!at(kind, "room", 0.0), "closed");
        }
        assert!(!at(2, "floor", -3.217), "a fader");
    }

    /// The overheads are one thing: no dial goes to a microphone.
    #[test]
    fn the_overheads_macros_leave_their_mics_alone() {
        let (bus, _, _) = built(3);
        assert!(bus.moves.iter().flatten().all(|m| !matches!(m.at, Handle::Fader(_))));
    }
    /// Kit goes up and down in frequency. What the first overheads page had there instead, a shelf,
    /// goes with the first turn; a band of the user's own in that place does not.
    #[test]
    fn kit_is_a_low_cut() {
        let (bus, now, base) = built(3);
        let hz = |v: f32| log_position(eq::FREQ.min, eq::FREQ.max, v);
        assert!((bus.stands(0, &now).expect("there") - 150.0).abs() < 0.02);
        let up = bus.moved(0, &now, 400.0, &base);
        assert!((up[0].1 - hz(400.0)).abs() < 1e-6 && up[0].0 == on_eq("s", "Band 1 Frequency"));
        assert!(up.iter().all(|m| m.0 != on_eq("s", "Band 2 Gain")));
        let mut old = now.clone();
        for (name, v) in [("Band 2 On", 1.0), ("Band 2 Gain", 0.35), ("Band 2 Type", 1.0 / (BandType::ALL.len() - 1) as f64), ("Band 2 Frequency", hz(160.0))] {
            old.insert(on_eq("s", name), v);
        }
        assert_eq!(BandType::ALL[1], BandType::LowShelf);
        let gone = |now: &Levels, to: f64| bus.moved(0, now, to, &base).iter().find(|m| m.0 == on_eq("s", "Band 2 Gain")).map(|m| m.1);
        assert_eq!(gone(&old, 90.0), Some(0.5));
        assert_eq!(gone(&old, bus.stands(0, &old).expect("there")), Some(0.35), "a hand that only rests on it");
        old.insert(on_eq("s", "Band 2 Frequency"), hz(220.0));
        assert_eq!(gone(&old, 90.0), None, "theirs");
    }
}
