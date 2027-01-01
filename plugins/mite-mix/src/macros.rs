//! A drum's macros: each moves a few real settings of the project together, from wherever they are.
//! Where a macro stands is read from the first of them, so a hand on the EQ moves the macro too;
//! its middle is what Build measured.

use std::collections::{BTreeMap, HashMap};

use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::eq::{BandSettings, BandType};
use mite_eq_core::params as eq;
use mite_plugin::log_value;
use mite_plugin::session::Handle;
use mite_session::{beside, Chain, Mic, Part, Track};

pub const COUNT: usize = 6;
/// The bands a built EQ uses.
pub const BANDS: usize = 6;

const fn spec(id: &'static str, name: &'static str, reach: f32) -> ParamSpec {
    ParamSpec { id, name, unit: "dB", min: -reach, max: reach, default: 0.0, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals: 1, wheel_step: 0.5, wheel_step_fine: 0.1, display: ParamDisplay::Number }
}

/// The snare's, as dials: how far from what was measured, dB. Their ids are kept in the saved state.
pub const SNARE: [ParamSpec; COUNT] = [spec("body", "Body", 9.0), spec("crack", "Crack", 9.0), spec("wires", "Wires", 9.0), spec("ring", "Ring", 12.0), spec("smash", "Smash", 12.0), spec("room", "Room", 12.0)];

/// What each does, for the line of help.
pub const SAYS: [&str; COUNT] = [
    "the snare's note in the EQ, and Shape's sustain",
    "the stick in the EQ, and Shape's attack",
    "the top of the EQ, and the bottom mic",
    "one narrow band, on the note that rings longest",
    "how much goes to DRUM FAT",
    "how much goes to both reverbs",
];

/// The EQ's band each one leads with, as a place in [`Board::bands`].
pub const BAND: [Option<usize>; COUNT] = [Some(1), Some(3), Some(4), Some(5), None, None];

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

const NAMES: [[&str; 6]; BANDS] = crate::measure::EQ_NAMES;

fn on_eq(id: &str, name: &'static str) -> Handle {
    Handle::Param { track: id.to_owned(), effect: "Mite EQ", name }
}

/// The snare's bus, if its EQ is there. `ids`: REAPER's name for each track.
pub fn snare(tracks: &[Track], ids: &[&str]) -> Option<Bus> {
    let track = tracks.iter().position(|t| t.is_folder && t.is.is_some_and(|g| g.part == Part::Snare) && t.effects.iter().any(|e| e.contains("Mite EQ")))?;
    let id = (*ids.get(track)?).to_owned();
    let gain = |band: usize| Move { at: on_eq(&id, NAMES[band][3]), per_db: 1.0 / f64::from(eq::GAIN.max - eq::GAIN.min) };
    // (Mite Shape's ranges are ±18 dB.)
    let shape = |name, much: f64| Move { at: Handle::Param { track: id.clone(), effect: "Mite Shape", name }, per_db: much / 36.0 };
    let send = |to: Chain| beside(tracks, to).and_then(|t| ids.get(t)).map(|to| Move { at: Handle::Send(id.clone(), (*to).to_owned()), per_db: 1.0 });
    let bottom = (0..tracks.len()).filter(|&i| tracks[i].folder == Some(track) && tracks[i].is.is_some_and(|g| g.mic == Some(Mic::Bottom))).filter_map(|i| ids.get(i)).map(|i| Move { at: Handle::Fader((*i).to_owned()), per_db: 0.7 });
    let moves = [
        vec![gain(1), shape("Band 1 Sustain", 0.35)],
        vec![gain(3), shape("Band 1 Attack", 0.5)],
        std::iter::once(gain(4)).chain(bottom).collect(),
        vec![gain(5)],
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
        self.moves.iter().flatten().map(|m| m.at.clone()).chain(NAMES.iter().flatten().map(|n| on_eq(&self.id, n))).collect()
    }

    /// Where macro `i`'s first setting is; `None` where there is nothing to move (no such send, or
    /// the band is off: then it would turn without a sound).
    fn lead(&self, i: usize, now: &Levels) -> Option<f64> {
        let on = |b: usize| now.get(&on_eq(&self.id, NAMES[b][0])).is_some_and(|v| *v > 0.5);
        let m = self.moves[i].first().filter(|_| BAND[i].is_none_or(on))?;
        now.get(&m.at).map(|v| even(&m.at, *v))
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
        self.moves[i].iter().filter_map(|m| {
            let from = even(&m.at, *start.get(&m.at)?);
            // (What was over the top before stays where it was.)
            let to = from + by * m.per_db;
            let to = if matches!(m.at, Handle::Param { .. }) { to } else { to.min(TOP_DB.max(from)) };
            Some((m.at.clone(), if by == 0.0 { *start.get(&m.at)? } else { real(&m.at, to) }))
        }).collect()
    }

    /// The EQ as it is.
    pub fn bands(&self, now: &Levels) -> Vec<BandSettings> {
        NAMES.iter().map(|n| {
            let v = |k: usize| now.get(&on_eq(&self.id, n[k])).copied().unwrap_or(0.0) as f32;
            let pick = |k: usize, of: usize| (v(k) * (of - 1) as f32).round() as usize;
            BandSettings {
                enabled: v(0) > 0.5,
                kind: BandType::ALL[pick(1, BandType::ALL.len()).min(BandType::ALL.len() - 1)],
                freq: f64::from(log_value(eq::FREQ.min, eq::FREQ.max, f64::from(v(2)))),
                gain_db: f64::from(eq::GAIN.denormalize(v(3))),
                q: f64::from(log_value(eq::Q.min, eq::Q.max, f64::from(v(4)))),
                slope: pick(5, eq::SLOPE.choices.len()),
                ..BandSettings::default()
            }
        }).collect()
    }
}

/// What the window draws of them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Board {
    pub track: usize,
    pub stands: [Option<f64>; COUNT],
    pub bands: Vec<BandSettings>,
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
        assert_eq!((bus.stands(0, &now, &base), bus.stands(5, &now, &base)), (Some(0.0), None), "no reverb, no Room");
        // The bottom mic goes along with Wires, and only it.
        let wires = bus.moved(2, &now, 6.0);
        assert_eq!(wires.len(), 2);
        assert!((wires[0].1 - 0.6).abs() < 1e-9 && (20.0 * (wires[1].1 / 0.5).log10() - 4.2).abs() < 1e-9 && wires[1].0 == Handle::Fader("b".into()));
        // By hand: the macro says so, and goes on from there.
        now.insert(on_eq("s", NAMES[4][3]), 0.55);
        assert!((bus.stands(2, &now, &base).expect("there") - 3.0).abs() < 1e-6);
        assert!((bus.moved(2, &now, -3.0)[0].1 - 0.5).abs() < 1e-9);
        assert!(bus.moved(2, &now, 0.0).iter().all(|(h, v)| now[h] == *v));
        // A band that is off moves nothing.
        now.insert(on_eq("s", NAMES[5][0]), 0.0);
        assert_eq!(bus.stands(3, &now, &base), None);
        // A closed send opens, and none goes past what it can be.
        let fat = Handle::Send("s".into(), "f".into());
        now.insert(fat.clone(), 0.0);
        assert!(bus.moved(4, &now, 12.0)[0].1 < 1e-3);
        now.insert(fat, 3.0);
        assert!((bus.moved(4, &now, 12.0)[0].1 - 10f64.powf(0.6)).abs() < 1e-9);
    }
}
