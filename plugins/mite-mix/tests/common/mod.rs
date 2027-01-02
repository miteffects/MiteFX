//! A project that is not one: REAPER's part, as far as Mite Mix sees it.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use mite_mix::desk::{Desk, Project};
use std::collections::HashMap;

use mite_plugin::session::{Change, Effect, Handle, Open, SessionTrack, Worn};

pub const BARE: [&str; 16] = ["Click", "Kick In", "Kick Sub", "SN Top", "SN Bot", "Rack", "Floor", "HH", "OH L", "OH R", "Talk 1", "Ref L", "Ref R", "Mark", "Talk 2", "Talk 3"];

/// A whole band.
pub const FULL: [&str; 20] = ["Click", "Kick In", "Kick Sub", "SN Top", "SN Bot", "Rack", "Floor", "HH", "OH L", "OH R", "Bass DI", "Bass Amp", "GTR L", "GTR R", "Lead Gtr", "Acoustic Gtr", "Hammond", "Lead Vox", "BGV 1", "BGV 2"];

pub const FS: f32 = 48_000.0;

/// A drum of `hz` hit every `gap` s, not twice the same, over a quiet wash.
pub fn drum(hz: f32, gap: f32, ring: f32, level: f32) -> Vec<f32> {
    let (mut noise, n) = (1u32, (20.0 * FS) as usize);
    (0..n)
        .map(|i| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hiss = noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
            let t = i as f32 / FS;
            let (hit, since) = ((t / gap) as u32, t % gap);
            let hard = [1.0, 0.8, 0.9, 0.7][hit as usize % 4];
            level * (hard * (0.7 * (std::f32::consts::TAU * hz * since).sin() * (-since / ring).exp() + 0.5 * hiss * (-since / 0.004).exp()) + 0.002 * hiss)
        })
        .collect()
}

/// What the tracks of [`BARE`] play: a kit, and nothing anybody hears of the rest.
pub fn kit() -> Vec<Vec<f32>> {
    let (kick, snare, tom) = (drum(60.0, 0.5, 0.08, 0.8), drum(190.0, 1.0, 0.1, 0.8), drum(90.0, 2.0, 0.25, 0.8));
    let over: Vec<f32> = (0..kick.len()).map(|i| 0.4 * (kick[i] + snare[i] + tom[i])).collect();
    let less = |x: &[f32], g: f32| x.iter().map(|v| v * g).collect::<Vec<_>>();
    // (A little more than the 12 s that settings are tried on.)
    let short = |mut x: Vec<f32>| { x.truncate((14.0 * FS) as usize); x };
    (0..BARE.len()).map(|i| short(match i { 1 => kick.clone(), 2 => less(&kick, 0.5), 3 => snare.clone(), 4 => less(&snare, 0.5), 5 => tom.clone(), 6 => less(&tom, 0.7), 8 | 9 => less(&over, 0.5 + 0.1 * i as f32), _ => less(&over, 0.01) })).collect()
}

#[derive(Default)]
pub struct Fake(pub Mutex<(i32, Vec<SessionTrack>)>, pub Mutex<Vec<Change>>, pub std::sync::atomic::AtomicU32, pub Vec<Vec<f32>>, pub Settings);

/// What the effects, faders and sends are set to, and the undo steps made of them.
#[derive(Default)]
pub struct Settings(pub Mutex<HashMap<Handle, f64>>, pub Mutex<Vec<String>>, pub std::sync::atomic::AtomicBool);

impl Settings {
    fn put(&self, track: &str, effects: &[Effect]) {
        let mut all = self.0.lock().unwrap();
        for e in effects {
            e.set.iter().for_each(|(name, v)| { all.insert(Handle::Param { track: track.into(), effect: e.name, name }, *v); });
        }
    }
}

fn named(effects: &[Effect]) -> Vec<(String, bool)> {
    effects.iter().map(|e| (format!("VST3: {} (MiteFX)", e.name), e.on)).collect()
}

impl Project for Fake {
    fn edits(&self) -> Option<i32> {
        Some(self.0.lock().unwrap().0)
    }
    fn tracks(&self) -> Option<Vec<SessionTrack>> {
        Some(self.0.lock().unwrap().1.clone())
    }
    fn change(&self, c: &Change) -> Result<Open, &'static str> {
        let mut project = self.0.lock().unwrap();
        if !SessionTrack::same(&project.1, &c.seen) {
            return Err("The project has changed since");
        }
        let mut all = c.seen.clone();
        // (As REAPER: no two tracks ever have the same.)
        let old = all.iter().filter(|t| t.id.starts_with("new")).count();
        c.first.iter().for_each(|(i, _)| all[*i].kit = true);
        all.extend(c.add.iter().enumerate().map(|(i, a)| SessionTrack { id: format!("new {}", old + i), name: a.name.clone(), gain: (a.gain, a.gain), effects: named(&a.effects), ..SessionTrack::default() }));
        c.add.iter().enumerate().for_each(|(i, a)| self.4.put(&format!("new {}", old + i), &a.effects));
        for a in &c.again {
            self.4.put(&all[a.track].id, &a.effects);
            all[a.track].effects = named(&a.effects);
            if let Some(g) = a.gain {
                all[a.track].gain = (g, g);
            }
        }
        for w in &c.wear {
            let (id, mut set) = (all[w.track].id.clone(), self.4 .0.lock().unwrap());
            for e in &w.effects {
                let effect: &'static str = e.effect.clone().leak();
                let state: std::collections::BTreeMap<String, f64> = serde_json::from_str(&e.state).unwrap();
                set.retain(|h, _| !matches!(h, Handle::Param { track, effect: n, .. } if *track == id && *n == effect));
                set.extend(state.into_iter().map(|(name, v)| (Handle::Param { track: id.clone(), effect, name: name.leak() }, v)));
                let full = format!("VST3: {effect} (MiteFX)");
                match all[w.track].effects.iter_mut().find(|f| f.0 == full) {
                    Some(f) => f.1 = e.on,
                    None => all[w.track].effects.push((full, e.on)),
                }
            }
            set.extend(w.gain.map(|g| (Handle::Fader(id.clone()), g)));
            set.extend(w.pan.map(|g| (Handle::Pan(id.clone()), g)));
        }
        for (from, to, gain) in &c.sends {
            if self.4 .0.lock().unwrap().contains_key(&Handle::Send(all[*from].id.clone(), all[*to].id.clone())) {
                continue;
            }
            all[*to].receives += 1;
            self.4 .0.lock().unwrap().insert(Handle::Send(all[*from].id.clone(), all[*to].id.clone()), *gain);
        }
        self.4 .0.lock().unwrap().extend(c.settings.iter().cloned());
        for t in &all {
            self.4 .0.lock().unwrap().entry(Handle::Fader(t.id.clone())).or_insert(1.0);
        }
        let (mut out, mut around): (Vec<SessionTrack>, Vec<usize>) = (Vec::new(), Vec::new());
        for (k, (i, depth)) in c.order.iter().enumerate() {
            around.truncate(*depth);
            let is_folder = c.order.get(k + 1).is_some_and(|n| n.1 > *depth);
            out.push(SessionTrack { folder: around.last().copied(), is_folder, ..all[*i].clone() });
            around.push(k);
        }
        // (As REAPER: an edit counts once its undo step is closed.)
        project.1 = out;
        self.1.lock().unwrap().push(c.clone());
        Ok(Open::default())
    }
    fn plays(&self, i: usize) -> Option<(u32, (f64, f64))> {
        let x = self.3.get(i)?;
        Some((48_000, (0.0, x.len() as f64 / 48_000.0)))
    }
    fn read(&self, i: usize, from: i64, _: u32, n: usize) -> Option<Vec<f32>> {
        let from = from as usize;
        Some(self.3[i][from..from + n].to_vec())
    }
    fn read_settings(&self, of: &[Handle]) -> Vec<Option<f64>> {
        let all = self.4 .0.lock().unwrap();
        of.iter().map(|h| all.get(h).copied()).collect()
    }
    fn write_settings(&self, to: &[(Handle, f64)]) {
        assert!(self.4 .2.load(std::sync::atomic::Ordering::Acquire), "REAPER would make undo steps of its own");
        self.4 .0.lock().unwrap().extend(to.iter().cloned());
    }
    fn begin_step(&self) {
        assert!(!self.4 .2.swap(true, std::sync::atomic::Ordering::AcqRel), "one is open");
    }
    fn end_step(&self, name: &str) {
        assert!(self.4 .2.swap(false, std::sync::atomic::Ordering::AcqRel), "none is open");
        self.4 .1.lock().unwrap().push(name.to_owned());
    }
    fn arrived(&self, _: &Open) -> bool {
        false
    }
    /// (An effect's state here: its parameters.)
    fn worn(&self, ids: &[String]) -> Vec<Vec<Worn>> {
        let (project, all) = (self.0.lock().unwrap(), self.4 .0.lock().unwrap());
        ids.iter().map(|id| {
            let t = project.1.iter().find(|t| t.id == *id).expect("track");
            t.effects.iter().map(|(full, on)| {
                let effect = full.trim_start_matches("VST3: ").trim_end_matches(" (MiteFX)").to_owned();
                let set: std::collections::BTreeMap<&str, f64> = all.iter().filter_map(|(h, v)| match h { Handle::Param { track, effect: e, name } if track == id && *e == effect => Some((*name, *v)), _ => None }).collect();
                Worn { effect, on: *on, state: serde_json::to_string(&set).unwrap() }
            }).collect()
        }).collect()
    }
    fn close(&self, _: &str) {
        self.0.lock().unwrap().0 += 1;
        self.2.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// A desk over recorded tracks of these names.
pub fn desk(names: &[&str]) -> (Arc<Desk>, Arc<Fake>) {
    playing(names, Vec::new())
}

/// The same, with what each track plays (48 kHz).
pub fn playing(names: &[&str], sounds: Vec<Vec<f32>>) -> (Arc<Desk>, Arc<Fake>) {
    let tracks = names.iter().enumerate().map(|(i, n)| SessionTrack { id: format!("{i}"), name: (*n).to_owned(), items: 1, gain: (1.0, 1.0), ..SessionTrack::default() }).collect();
    let fake = Arc::new(Fake(Mutex::new((1, tracks)), Mutex::default(), 0.into(), sounds, Settings::default()));
    let desk = Arc::new(Desk::default());
    desk.set_host(Some((fake.clone(), Arc::new(|job| job()))));
    desk.look();
    (desk, fake)
}
