//! A drum's macros: each moves a few real settings of the project together, from wherever they are.
//! Where a macro stands is read from the first of them, so a hand on the EQ moves the macro too;
//! its middle is what Build measured.

use std::collections::{BTreeMap, HashMap};

use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_eq_core::params as eq;
use mite_sat_core::params as sat;
use mite_plugin::session::Handle;
use mite_session::{beside, Chain, Mic, Part, Track};

pub const COUNT: usize = 8;

const fn spec(id: &'static str, name: &'static str, min: f32, max: f32) -> ParamSpec {
    ParamSpec { id, name, unit: "dB", min, max, default: 0.0, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals: 1, wheel_step: 0.5, wheel_step_fine: 0.1, display: ParamDisplay::Number }
}

/// The snare's, as dials: how far from what was measured, dB. Their ids are kept in the saved state.
pub const SNARE: [ParamSpec; COUNT] = [
    spec("body", "Body", -9.0, 9.0),
    spec("knock", "Crack", -9.0, 9.0),
    spec("snap", "Snap", -9.0, 9.0),
    spec("rings", "Ring", -12.0, 12.0),
    spec("bottom", "Wires", -24.0, 12.0),
    spec("drive", "Drive", -18.0, 18.0),
    spec("smash", "Smash", -12.0, 12.0),
    spec("room", "Room", -12.0, 12.0),
];

/// What each does, for the line of help.
pub const SAYS: [&str; COUNT] = [
    "the snare's note, and how long it stays",
    "where stick and shell meet, around 1.4 kHz",
    "the stick, 4.5 kHz and up, and Shape's attack",
    "only the notes this snare rings on, 200 to 400 Hz",
    "how much of the bottom mic",
    "how hard the saturation is driven",
    "how much goes to DRUM FAT",
    "how much goes to both reverbs",
];

/// A setting and how far it goes for each dB of the macro: normalized for a parameter, dB for a
/// fader or a send.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub at: Handle,
    per_db: f64,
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
/// The bands of a built snare's EQ, by what they are there for (`measure::drum`).
const NOTE: usize = 1;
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
    let param = |effect, name, per_db| Move { at: Handle::Param { track: id.clone(), effect, name }, per_db };
    let gain = |band: usize, much: f64| param("Mite EQ", NAMES[band][3], much / f64::from(eq::GAIN.max - eq::GAIN.min));
    // (Mite Shape's ranges are ±18 dB.)
    let shape = |name, much: f64| param("Mite Shape", name, much / 36.0);
    let send = |to: Chain| beside(tracks, to).and_then(|t| ids.get(t)).map(|to| Move { at: Handle::Send(id.clone(), (*to).to_owned()), per_db: 1.0 });
    let bottom = (0..tracks.len()).filter(|&i| tracks[i].folder == Some(track) && tracks[i].is.is_some_and(|g| g.mic == Some(Mic::Bottom))).filter_map(|i| ids.get(i)).map(|i| Move { at: Handle::Fader((*i).to_owned()), per_db: 1.0 });
    let moves = [
        vec![gain(NOTE, 1.0), shape("Band 1 Sustain", 0.35)],
        vec![gain(CRACK, 1.0)],
        vec![gain(SNAP, 1.0), gain(TOP, 0.6), shape("Band 1 Attack", 0.35)],
        RINGS.map(|b| gain(b, 1.0)).to_vec(),
        bottom.collect(),
        // (Driven harder it gets louder, on a real snare by about this much.)
        vec![param("Mite Sat", "Band 1 Drive", 1.0 / f64::from(sat::B_DRIVE.max - sat::B_DRIVE.min)), param("Mite Sat", "Band 1 Output", -0.2 / f64::from(sat::B_OUT.max - sat::B_OUT.min))],
        send(Chain::Fat).into_iter().collect(),
        [Chain::Short, Chain::Long].into_iter().filter_map(send).collect(),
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
        let band = NAMES.iter().find(|n| matches!(&m.at, Handle::Param { effect: "Mite EQ", name, .. } if *name == n[3]));
        if band.is_some_and(|n| now.get(&on_eq(&self.id, n[0])).is_none_or(|v| *v < 0.5)) {
            return None;
        }
        now.get(&m.at).map(|v| even(&m.at, *v))
    }

    /// Whether macro `id` leads with a fader or a send: those outlive the effects.
    pub fn leads_outside(&self, id: &str) -> bool {
        SNARE.iter().zip(&self.moves).any(|(s, m)| s.id == id && m.first().is_some_and(|m| !matches!(m.at, Handle::Param { .. })))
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

    /// Macro `i` from where it stood at `start` to `by` dB further.
    pub fn moved(&self, i: usize, start: &Levels, by: f64) -> Vec<(Handle, f64)> {
        // (None of them goes on where the first one cannot.)
        let by = match self.moves[i].first() {
            Some(m) if matches!(m.at, Handle::Param { .. }) => start.get(&m.at).map_or(by, |v| ((v + by * m.per_db).clamp(0.0, 1.0) - v) / m.per_db),
            _ => by,
        };
        self.moves[i].iter().filter_map(|m| {
            let from = even(&m.at, *start.get(&m.at)?);
            // (What was over the top before stays where it was.)
            let to = from + by * m.per_db;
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
        assert_eq!((bus.stands(0, &now, &base), bus.stands(7, &now, &base)), (Some(0.0), None), "no reverb, no Room");
        // Wires is the bottom mic, and nothing else.
        let wires = bus.moved(4, &now, -6.0);
        assert!(wires.len() == 1 && wires[0].0 == Handle::Fader("b".into()) && (20.0 * (wires[0].1 / 0.5).log10() + 6.0).abs() < 1e-9);
        // By hand: the macro says so, and goes on from there; what goes along does.
        now.insert(on_eq("s", NAMES[SNAP][3]), 0.55);
        assert!((bus.stands(2, &now, &base).expect("there") - 3.0).abs() < 1e-6);
        let snap = bus.moved(2, &now, -3.0);
        assert!((snap[0].1 - 0.5).abs() < 1e-9 && (snap[1].1 - 0.5 + 0.03).abs() < 1e-9);
        assert!(bus.moved(2, &now, 0.0).iter().all(|(h, v)| now[h] == *v));
        // At the end of the first one, the others stop too.
        now.insert(on_eq("s", NAMES[SNAP][3]), 0.05);
        assert!((bus.moved(2, &now, -9.0)[1].1 - (0.5 - 0.03)).abs() < 1e-9);
        // A band that is off moves nothing.
        now.insert(on_eq("s", NAMES[CRACK][0]), 0.0);
        assert_eq!(bus.stands(1, &now, &base), None);
        // A closed send opens, and none goes past what it can be.
        let fat = Handle::Send("s".into(), "f".into());
        now.insert(fat.clone(), 0.0);
        assert!(bus.moved(6, &now, 12.0)[0].1 < 1e-3);
        now.insert(fat, 3.0);
        assert!((bus.moved(6, &now, 12.0)[0].1 - 10f64.powf(0.6)).abs() < 1e-9);
    }
}
