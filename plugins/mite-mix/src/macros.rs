//! A drum's macros: each moves a few real settings of the project together, from wherever they are.
//! Where a macro stands is read from the first of them, so a hand on the EQ moves the macro too;
//! its middle is what Build measured.

use std::collections::{BTreeMap, HashMap};

use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_eq_core::params as eq;
use mite_comp_core::params as comp;
use mite_sat_core::params as sat;
use mite_plugin::session::Handle;
use mite_session::{beside, Chain, Mic, Part, Track};

pub const COUNT: usize = 9;

const fn spec(id: &'static str, name: &'static str, min: f32, max: f32) -> ParamSpec {
    ParamSpec { id, name, unit: "dB", min, max, default: 0.0, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals: 1, wheel_step: 0.5, wheel_step_fine: 0.1, display: ParamDisplay::Number }
}

/// The snare's, as dials: how far from what was measured, dB. Their ids are kept in the saved state.
pub const SNARE: [ParamSpec; COUNT] = [
    spec("body", "Body", -9.0, 9.0),
    spec("knock", "Crack", -9.0, 9.0),
    spec("snap", "Snap", -9.0, 9.0),
    spec("air", "Air", -9.0, 9.0),
    spec("rings", "Ring", -12.0, 12.0),
    spec("bottom", "Wires", -24.0, 12.0),
    spec("drive", "Drive", -12.0, 12.0),
    spec("smash", "Smash", -12.0, 12.0),
    spec("room", "Room", -12.0, 12.0),
];

/// What each does, for the line of help.
pub const SAYS: [&str; COUNT] = [
    "its note up, the box down, a longer tail and a lower low cut",
    "1.4 kHz where stick and shell meet, squeezed harder, less box",
    "the stick around 4 kHz, a harder attack, and the compressor lets it through",
    "8 kHz and up, higher the more there is, and a brighter saturation",
    "the notes this snare rings on, its tail, and how soon the compressor lets go",
    "the bottom mic, its tail, and less of the box it brings",
    "how hard the saturation is driven, at the same level and sparing the hits",
    "more of it in DRUM FAT, squeezed harder, the attack kept",
    "more of it in both reverbs, a longer tail, the attack kept in front",
];

/// A setting and how far it goes for each dB of the macro: normalized for a parameter, dB for a
/// fader or a send.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub at: Handle,
    per_db: f64,
    /// The same under the middle.
    below: f64,
}

/// The bus whose macros these are.
#[derive(Debug, Clone, PartialEq)]
pub struct Bus {
    pub track: usize,
    pub id: String,
    /// The first one leads.
    pub moves: [Vec<Move>; COUNT],
}

use crate::measure::EQ_NAMES as NAMES;
/// Those that lead with a fader or a send.
const LEADS_OUTSIDE: [&str; 3] = ["bottom", "smash", "room"];
/// The bands of a built snare's EQ, by what they are there for (`measure::drum`).
const NOTE: usize = 1;
const BOX: usize = 2;
const SNAP: usize = 3;
const TOP: usize = 4;
const CRACK: usize = 6;
const RINGS: [usize; 4] = [5, 7, 8, 9];

fn on_eq(id: &str, name: &'static str) -> Handle {
    Handle::Param { track: id.to_owned(), effect: "Mite EQ", name }
}

/// The snare's bus, if its EQ is there. `ids`: REAPER's name for each track.
pub fn snare(tracks: &[Track], ids: &[&str]) -> Option<Bus> {
    let track = tracks.iter().position(|t| t.is_folder && t.is.is_some_and(|g| g.part == Part::Snare) && t.effects.iter().any(|e| e.contains("Mite EQ")))?;
    let id = (*ids.get(track)?).to_owned();
    let param = |effect, name, per_db| Move { at: Handle::Param { track: id.clone(), effect, name }, per_db, below: per_db };
    let gain = |band: usize, much: f64| param("Mite EQ", NAMES[band][3], much / f64::from(eq::GAIN.max - eq::GAIN.min));
    // (Mite Shape's ranges are ±18 dB.)
    let shape = |name, much: f64| param("Mite Shape", name, much / 36.0);
    let send = |to: Chain| beside(tracks, to).and_then(|t| ids.get(t)).map(|to| Move { at: Handle::Send(id.clone(), (*to).to_owned()), per_db: 1.0, below: 1.0 });
    let bottom = (0..tracks.len()).filter(|&i| tracks[i].folder == Some(track) && tracks[i].is.is_some_and(|g| g.mic == Some(Mic::Bottom))).filter_map(|i| ids.get(i)).map(|i| Move { at: Handle::Fader((*i).to_owned()), per_db: 1.0, below: 1.0 });
    let comp = |spec: &ParamSpec, name, much: f64| param("Mite Comp", name, much / f64::from(spec.max - spec.min));
    let sat = |spec: &ParamSpec, name, much: f64| param("Mite Sat", name, much / f64::from(spec.max - spec.min));
    let threshold = |much| comp(&comp::S_THRESH, "Stage 1 Threshold", much);
    let makeup = |much| comp(&comp::MAKEUP, "Makeup", much);
    let (attack, sustain) = (|much| shape("Band 1 Attack", much), |much| shape("Band 1 Sustain", much));
    // What a dial adds in level is taken back before the compressor and the saturation: they would
    // answer it, and the dial would change what Drive and Crack are for.
    let level = |much| param("Mite EQ", eq::OUT_GAIN.name, much / f64::from(eq::OUT_GAIN.max - eq::OUT_GAIN.min));
    // Each does several things that belong together. What leads one is never moved by another: its
    // dial would turn by itself. And what two of them move goes the same way for both, or they
    // would undo each other. (Times and frequencies go by their place on their own dial: 0.01 is
    // about 9 %.) Measured with `examples/conflicts.rs`.
    let moves = [
        vec![gain(NOTE, 1.0), sustain(0.25), gain(BOX, -0.15), param("Mite EQ", NAMES[0][2], -0.005), level(-0.3)],
        vec![gain(CRACK, 1.0), threshold(-0.4), makeup(0.2), gain(BOX, -0.15), level(-0.1)],
        vec![gain(SNAP, 1.0), attack(0.35), param("Mite Comp", "Stage 1 Attack", 0.01), level(-0.2)],
        vec![gain(TOP, 1.0), param("Mite EQ", NAMES[TOP][2], 0.003), sat(&sat::B_TONE, "Band 1 Tone", 0.2)],
        RINGS.map(|b| gain(b, 1.0)).into_iter().chain([sustain(0.1), param("Mite Comp", "Stage 1 Release", -0.01), level(-0.1)]).collect(),
        bottom.chain([sustain(0.08), gain(BOX, -0.1), level(-0.2)]).collect(),
        // (Driven harder it gets louder, driven less it does not get quieter. The hits are spared,
        // or it would take what Snap gives.)
        vec![sat(&sat::B_DRIVE, "Band 1 Drive", 1.0), Move { below: 0.0, ..sat(&sat::B_OUT, "Band 1 Output", -0.2) }, sat(&sat::B_PUNCH, "Band 1 Punch", -0.5)],
        send(Chain::Fat).into_iter().chain([threshold(-0.2), makeup(0.1), attack(0.1)]).collect(),
        send(Chain::Short).into_iter().chain(send(Chain::Long).map(|m| Move { per_db: 0.7, below: 0.7, ..m })).chain([sustain(0.08), attack(0.1)]).collect(),
    ];
    Some(Bus { track, id, moves })
}

/// Silence, for a fader, dB.
const FLOOR_DB: f64 = -90.0;
/// As far up as REAPER's faders go, dB.
const TOP_DB: f64 = 12.0;

/// A setting's value the way a macro moves it.
fn even(at: &Handle, v: f64) -> f64 {
    match at {
        Handle::Param { .. } => v,
        _ => (20.0 * v.abs().max(1e-9).log10()).max(FLOOR_DB),
    }
}

/// The other way, within what the setting can be.
fn real(at: &Handle, v: f64) -> f64 {
    match at {
        Handle::Param { .. } => v.clamp(0.0, 1.0),
        _ if v <= FLOOR_DB => 0.0,
        _ => 10f64.powf(v / 20.0),
    }
}

/// What the settings are, by where they are.
pub type Levels = HashMap<Handle, f64>;
/// What Build set each macro's first setting to (as [`even`] has it), by macro.
pub type Base = BTreeMap<String, f64>;

impl Bus {
    /// Everything the window wants to know.
    pub fn handles(&self) -> Vec<Handle> {
        self.moves.iter().flatten().map(|m| m.at.clone()).chain(NAMES.iter().map(|n| on_eq(&self.id, n[0]))).collect()
    }

    /// Where macro `i`'s first setting is; `None` where there is nothing to move (no such send, or
    /// the band is off: then it would turn without a sound).
    fn lead(&self, i: usize, now: &Levels) -> Option<f64> {
        let m = self.moves[i].first()?;
        // (No bottom mic, no such send: what goes along does not go alone.)
        if LEADS_OUTSIDE.contains(&SNARE[i].id) != !matches!(m.at, Handle::Param { .. }) {
            return None;
        }
        let band = NAMES.iter().find(|n| matches!(&m.at, Handle::Param { effect: "Mite EQ", name, .. } if *name == n[3]));
        if band.is_some_and(|n| now.get(&on_eq(&self.id, n[0])).is_none_or(|v| *v < 0.5)) {
            return None;
        }
        now.get(&m.at).map(|v| even(&m.at, *v))
    }

    /// Whether macro `id` leads with a fader or a send: those outlive the effects.
    pub fn leads_outside(id: &str) -> bool {
        LEADS_OUTSIDE.contains(&id)
    }

    /// Takes what the settings are now for what was built, where that is not known.
    pub fn learn(&self, now: &Levels, base: &mut Base) -> bool {
        let before = base.len();
        for (i, s) in SNARE.iter().enumerate() {
            if let Some(v) = self.lead(i, now) {
                base.entry(s.id.to_owned()).or_insert(v);
            }
        }
        base.len() != before
    }

    /// Where macro `i` stands, dB from what was built.
    pub fn stands(&self, i: usize, now: &Levels, base: &Base) -> Option<f64> {
        Some((self.lead(i, now)? - base.get(SNARE[i].id)?) / self.moves[i].first()?.per_db)
    }

    /// Macro `i` from where it stood at `start`, `at` on its dial, to `by` dB further.
    pub fn moved(&self, i: usize, start: &Levels, at: f64, by: f64) -> Vec<(Handle, f64)> {
        // (None of them goes on where the first one cannot.)
        let by = match self.moves[i].first() {
            Some(m) if matches!(m.at, Handle::Param { .. }) => start.get(&m.at).map_or(by, |v| ((v + by * m.per_db).clamp(0.0, 1.0) - v) / m.per_db),
            _ => by,
        };
        // (A band that is off stays as it is.)
        let off = |m: &Move| NAMES.iter().any(|n| matches!(&m.at, Handle::Param { effect: "Mite EQ", name, .. } if *name == n[3]) && start.get(&on_eq(&self.id, n[0])).is_some_and(|v| *v < 0.5));
        self.moves[i].iter().filter(|m| !off(m)).filter_map(|m| {
            let from = even(&m.at, *start.get(&m.at)?);
            // (What was over the top before stays where it was.)
            let way = |x: f64| x * if x < 0.0 { m.below } else { m.per_db };
            let to = from + way(at + by) - way(at);
            let to = if matches!(m.at, Handle::Param { .. }) { to } else { to.min(TOP_DB.max(from)) };
            Some((m.at.clone(), if by == 0.0 { *start.get(&m.at)? } else { real(&m.at, to) }))
        }).collect()
    }
}

/// What the window draws of them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Board {
    pub track: usize,
    pub stands: [Option<f64>; COUNT],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macro_goes_from_where_things_are_and_comes_back_exactly() {
        let tracks: Vec<Track> = [("SNARE", None, true, false), ("SN Top", Some(0), false, false), ("SN Bot", Some(0), false, false), ("DRUM FAT", None, false, true)]
            .into_iter()
            .map(|(n, folder, is_folder, is_return)| Track { name: n.into(), folder, is_folder, is_return, is: mite_session::recognise(n, &[]), has_kit: false, effects: if is_folder { vec!["VST3: Mite EQ (MiteFX)".into()] } else { Vec::new() } })
            .collect();
        let bus = snare(&tracks, &["s", "t", "b", "f"]).expect("a snare");
        let mut now: Levels = bus.handles().into_iter().map(|h| (h, 0.5)).collect();
        NAMES.iter().for_each(|n| { now.insert(on_eq("s", n[0]), 1.0); });
        let mut base = Base::new();
        assert!(bus.learn(&now, &mut base) && !bus.learn(&now, &mut base));
        assert_eq!((bus.stands(0, &now, &base), bus.stands(8, &now, &base)), (Some(0.0), None), "no reverb, no Room");
        // No dial turns another: what leads one is in no other, and each does more than one thing.
        for (i, m) in bus.moves.iter().enumerate() {
            assert!(m.len() > 1, "{}", SNARE[i].name);
            for (k, other) in bus.moves.iter().enumerate().filter(|(k, _)| *k != i && *k != 8) {
                assert!(m.iter().all(|m| m.at != other[0].at), "{} turns {}", SNARE[i].name, SNARE[k].name);
            }
        }
        // Nor does one undo another: what two of them move goes the same way for both, and with all
        // of them at their ends nothing goes further than it can.
        let all: Vec<&Move> = bus.moves.iter().flatten().collect();
        for m in &all {
            assert!(all.iter().filter(|o| o.at == m.at).all(|o| o.per_db * m.per_db > 0.0), "{:?}", m.at);
            assert!(m.below == 0.0 || m.below * m.per_db > 0.0);
        }
        // Drive, over the middle and back in two turns: as it was.
        let up: Levels = bus.moved(6, &now, -4.0, 9.0).into_iter().collect();
        let back = bus.moved(6, &up, 5.0, -9.0);
        assert!(back.len() == 3 && back.iter().all(|(h, v)| (now[h] - v).abs() < 1e-9));
        // Wires is the bottom mic first of all.
        let wires = bus.moved(5, &now, 0.0, -6.0);
        assert!(wires[0].0 == Handle::Fader("b".into()) && (20.0 * (wires[0].1 / 0.5).log10() + 6.0).abs() < 1e-9);
        // By hand: the macro says so, and goes on from there; what goes along does.
        now.insert(on_eq("s", NAMES[SNAP][3]), 0.55);
        assert!((bus.stands(2, &now, &base).expect("there") - 3.0).abs() < 1e-6);
        let snap = bus.moved(2, &now, 0.0, -3.0);
        assert!((snap[0].1 - 0.5).abs() < 1e-9 && (snap[1].1 - 0.5 + 1.05 / 36.0).abs() < 1e-9);
        assert!(bus.moved(2, &now, 0.0, 0.0).iter().all(|(h, v)| now[h] == *v));
        // At the end of the first one, the others stop too.
        now.insert(on_eq("s", NAMES[SNAP][3]), 0.05);
        assert!((bus.moved(2, &now, 0.0, -9.0)[1].1 - (0.5 - 1.05 / 36.0)).abs() < 1e-9);
        // A band that is off moves nothing.
        now.insert(on_eq("s", NAMES[CRACK][0]), 0.0);
        assert_eq!(bus.stands(1, &now, &base), None);
        // A closed send opens, and none goes past what it can be.
        let fat = Handle::Send("s".into(), "f".into());
        now.insert(fat.clone(), 0.0);
        assert!(bus.moved(7, &now, 0.0, 12.0)[0].1 < 1e-3);
        now.insert(fat, 3.0);
        assert!((bus.moved(7, &now, 0.0, 12.0)[0].1 - 10f64.powf(0.6)).abs() < 1e-9);
    }

    /// A name that is not there would be passed over in silence.
    #[test]
    fn everything_a_macro_moves_is_there() {
        use nih_plug::prelude::Params;
        let names = |p: &dyn Params| -> Vec<String> {
            // SAFETY: the parameters live as long as `p`.
            p.param_map().iter().map(|(_, p, _)| unsafe { p.name() }.to_owned()).collect()
        };
        let (c, e, t) = (names(&comp::CompParams::default()), names(&eq::EqParams::default()), names(&sat::SatParams::default()));
        let tracks = [Track { name: "SNARE".into(), folder: None, is_folder: true, is_return: false, is: mite_session::recognise("SNARE", &[]), has_kit: false, effects: vec!["Mite EQ".into()] }];
        for h in snare(&tracks, &["s"]).expect("a snare").handles() {
            let Handle::Param { effect, name, .. } = h else { continue };
            let there = match effect { "Mite Comp" => &c, "Mite EQ" => &e, "Mite Sat" => &t, _ => continue };
            assert!(there.iter().any(|n| n == name), "{effect} has no {name}");
        }
    }
}
