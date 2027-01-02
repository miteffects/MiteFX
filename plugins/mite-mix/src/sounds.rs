//! Sounds kept for another time: all that is set on the buses and returns of a build, and the
//! faders and pans of the microphones in them. A file each, in the user's presets folder.

use std::path::{Path, PathBuf};

use mite_plugin::session::{Handle, Wear, Worn};
use mite_session::{built, Chain};
use serde::{Deserialize, Serialize};

use crate::desk::{Picture, Project};
use crate::macros::Base;

/// The file format.
const VERSION: u32 = 1;
const PLUGIN: &str = "Mite Mix";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    plugin: String,
    version: u32,
    pub buses: Vec<KeptBus>,
    /// From, to, and how loud (gain).
    pub sends: Vec<(String, String, f64)>,
    pub mics: Vec<KeptMic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptBus {
    /// What Build calls it.
    pub name: String,
    gain: f64,
    pan: f64,
    effects: Vec<KeptEffect>,
    /// Where Build had put its macros (`Desk::built`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct KeptEffect {
    name: String,
    on: bool,
    /// Its whole state, as the effect itself writes it: it also knows how to read an old one.
    state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptMic {
    bus: String,
    name: String,
    /// Which microphone it is taken for, for a session that calls it something else.
    mic: Option<String>,
    gain: f64,
    pan: f64,
}

/// A bus or return that is there or is to come: what Build calls it, its place among the tracks
/// (the new ones after those there), and the tracks in it.
struct Spot {
    name: &'static str,
    at: usize,
    holds: Vec<usize>,
}

/// (The short reverb had another name once.)
fn named(name: &'static str, chain: Chain) -> &'static str {
    if chain == Chain::Short { "DRUM SHORT" } else { name }
}

/// What an earlier build made.
fn there(p: &Picture) -> Vec<Spot> {
    built(&p.tracks).map_or_else(Vec::new, |(plan, at)| plan.new.iter().zip(at).map(|(n, at)| Spot { name: named(n.name, n.chain), at, holds: n.holds.clone() }).collect())
}

fn to_come(p: &Picture) -> Vec<Spot> {
    p.plan.new.iter().enumerate().map(|(i, n)| Spot { name: named(n.name, n.chain), at: p.seen.len() + i, holds: n.holds.clone() }).collect()
}

fn mic_of(p: &Picture, i: usize) -> Option<String> {
    let g = p.tracks[i].is?;
    // (A floor tom is known by its name only, and has a dial of its own.)
    let floor = ["floor", "flr"].iter().any(|w| p.seen[i].name.to_lowercase().contains(w));
    g.mic.map(|m| format!("{m:?}")).or((g.part == mite_session::Part::Tom && floor).then(|| "Floor".to_owned()))
}

/// What a sound changes in a project.
#[derive(Debug, Default, PartialEq)]
pub struct Fitting {
    pub wear: Vec<Wear>,
    /// By place.
    pub sends: Vec<(usize, usize, f64)>,
    pub settings: Vec<(Handle, f64)>,
}

impl Kept {
    /// What is set now on what was built. Main thread.
    pub fn of(p: &Picture, project: &dyn Project, base: impl Fn(&str) -> Option<Base>) -> Option<Self> {
        let spots = there(p);
        let id = |i: usize| p.seen[i].id.clone();
        let worn = project.worn(&spots.iter().map(|s| id(s.at)).collect::<Vec<_>>());
        let one = |h: Handle| project.read_settings(&[h]).first().copied().flatten();
        let mut buses = Vec::new();
        for (s, effects) in spots.iter().zip(worn) {
            let effects = effects.into_iter().map(|w| KeptEffect { name: w.effect, on: w.on, state: w.state }).collect();
            buses.push(KeptBus { name: s.name.to_owned(), gain: one(Handle::Fader(id(s.at)))?, pan: one(Handle::Pan(id(s.at))).unwrap_or(0.0), effects, base: base(&id(s.at)) });
        }
        let mut sends = Vec::new();
        for (a, b) in spots.iter().flat_map(|a| spots.iter().map(move |b| (a, b))).filter(|(a, b)| a.at != b.at) {
            if let Some(g) = one(Handle::Send(id(a.at), id(b.at))) {
                sends.push((a.name.to_owned(), b.name.to_owned(), g));
            }
        }
        let mics = spots.iter().flat_map(|s| s.holds.iter().map(move |&i| (s, i))).filter_map(|(s, i)| {
            Some(KeptMic { bus: s.name.to_owned(), name: p.seen[i].name.clone(), mic: mic_of(p, i), gain: one(Handle::Fader(id(i)))?, pan: one(Handle::Pan(id(i))).unwrap_or(0.0) })
        }).collect();
        (!buses.is_empty()).then(|| Self { plugin: PLUGIN.to_owned(), version: VERSION, buses, sends, mics })
    }

    /// What it changes in `p`: on what is there, or (`comes`) on what Build is about to add. A
    /// microphone goes by its name, else by which one it is; one that is neither stays as it is.
    pub fn fit(&self, p: &Picture, comes: bool) -> Fitting {
        let (old, new) = (there(p), to_come(p));
        let mut out = Fitting::default();
        let spots = if comes { &new } else { &old };
        for s in spots {
            let Some(b) = self.buses.iter().find(|b| b.name == s.name) else { continue };
            out.wear.push(Wear { track: s.at, gain: Some(b.gain), pan: Some(b.pan), effects: b.effects.iter().map(|e| Worn { effect: e.name.clone(), on: e.on, state: e.state.clone() }).collect() });
            let mut left: Vec<&KeptMic> = self.mics.iter().filter(|m| m.bus == s.name).collect();
            let mut loose = Vec::new();
            let mut set = |i: usize, m: &KeptMic| out.settings.extend([(Handle::Fader(p.seen[i].id.clone()), m.gain), (Handle::Pan(p.seen[i].id.clone()), m.pan)]);
            for &i in &s.holds {
                // (Two of a name here and one there: whose pan would it be?)
                let name = &p.seen[i].name;
                let as_many = s.holds.iter().filter(|&&j| p.seen[j].name == *name).count() == self.mics.iter().filter(|m| m.bus == s.name && m.name == *name).count();
                match left.iter().position(|m| m.name == *name).filter(|_| as_many) {
                    Some(k) => set(i, left.remove(k)),
                    None => loose.push(i),
                }
            }
            for &i in &loose {
                let Some(mic) = mic_of(p, i) else { continue };
                // (Two of a kind cannot be told apart.)
                if loose.iter().filter(|&&j| mic_of(p, j).as_ref() == Some(&mic)).count() > 1 || left.iter().filter(|m| m.mic.as_ref() == Some(&mic)).count() != 1 {
                    continue;
                }
                if let Some(m) = left.iter().find(|m| m.mic.as_ref() == Some(&mic)) {
                    set(i, m);
                }
            }
        }
        let place = |name: &str| old.iter().chain(&new).find(|s| s.name == name).map(|s| s.at);
        for (from, to, gain) in &self.sends {
            let (Some(a), Some(b)) = (place(from), place(to)) else { continue };
            let fresh = a.max(b) >= p.seen.len();
            if fresh != comes {
                continue;
            }
            out.sends.push((a, b, *gain));
            if !fresh {
                out.settings.push((Handle::Send(p.seen[a].id.clone(), p.seen[b].id.clone()), *gain));
            }
        }
        out
    }

    /// Where the macros of each bus had been put by Build.
    pub fn bases(&self) -> Vec<(String, Option<Base>)> {
        self.buses.iter().map(|b| (b.name.clone(), b.base.clone())).collect()
    }

    /// Names of what Build adds that this sound has nothing for.
    pub fn lacks(&self, p: &Picture) -> Vec<&'static str> {
        p.plan.new.iter().filter(|n| matches!(n.chain, Chain::Drum | Chain::Overheads)).map(|n| n.name).filter(|n| self.buses.iter().all(|b| b.name != *n)).collect()
    }

    pub fn read(path: &Path) -> Option<Self> {
        let kept: Self = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        (kept.plugin == PLUGIN && kept.version <= VERSION).then_some(kept)
    }

    /// (Beside it first: a full disk must not cost the one that was there.)
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let beside = path.with_extension("new");
        std::fs::write(&beside, serde_json::to_string(self)?)?;
        std::fs::rename(beside, path)
    }
}

/// The sounds in `dir`, by name.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<String> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned())).collect();
    out.sort_by_key(|n| n.to_lowercase());
    out
}

pub fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(mite_core::presets::file_name(name))
}
