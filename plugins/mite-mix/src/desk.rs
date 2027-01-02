//! Between the window and the project: what the tracks are, what Build would make of them, and
//! Build. The project is asked on REAPER's main thread only; the window draws the last answer.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use mite_plugin::log_position;
use mite_plugin::reaper::TrackItems;
use mite_plugin::session::{Add, Again, Change, Effect, Handle, Open, SessionTrack, Worn};
use crate::macros::{self, Base, Board, Bus, Levels};
use crate::sounds::{self, Kept};
use crate::band;
use crate::measure::{model_at, BESIDE, IN_CHAIN, eq_set, measure, verb_set, Measured, Sound, FAT_TONE, LONG, SHORT};
use mite_session::{arrange, built, plan, recognise, CLOSED, Chain, Family, Guess, Part, Place, Plan, Track};

pub type Job = Box<dyn FnOnce() + Send>;
pub type OnMain = Arc<dyn Fn(Job) + Send + Sync>;

/// The part of a track nobody wants touched, in the saved state.
const LEAVE: &str = "-";
/// The undo step of a build is kept open for the effects' settings this often, this long.
const CHECKS: u32 = 40;
const CHECK: Duration = Duration::from_millis(30);
/// So much of the song is listened to, from its middle, s.
const LISTEN_S: f64 = 120.0;
/// What is read at once, and how long the main thread is kept for it.
const READ: usize = 1 << 19;
const READ_BUDGET: Duration = Duration::from_millis(15);
/// An answer that takes longer does not come.
const PATIENCE: Duration = Duration::from_secs(20);

/// The project, for Mite Mix. Main thread only.
pub trait Project: Send + Sync {
    /// A number that changes with every edit.
    fn edits(&self) -> Option<i32>;
    fn tracks(&self) -> Option<Vec<SessionTrack>>;
    /// The rate of track `i`'s files and from where to where it plays, s; `None`: nothing.
    fn plays(&self, i: usize) -> Option<(u32, (f64, f64))>;
    /// What track `i` plays before effects and fader, from sample `from`; maybe less than `n`.
    fn read(&self, i: usize, from: i64, rate: u32, n: usize) -> Option<Vec<f32>>;
    fn done_reading(&self) {}
    /// Makes the change and leaves its undo step open until `close`.
    fn change(&self, change: &Change) -> Result<Open, &'static str>;
    /// Whether the new effects have their settings.
    fn arrived(&self, open: &Open) -> bool;
    fn close(&self, called: &str);
    /// Our effects on these tracks (by id), all they are set to.
    fn worn(&self, ids: &[String]) -> Vec<Vec<Worn>>;
    /// What each setting is now; `None`: there is no such one.
    fn read_settings(&self, of: &[Handle]) -> Vec<Option<f64>>;
    fn write_settings(&self, to: &[(Handle, f64)]);
    /// What is moved between the two is one undo step.
    fn begin_step(&self);
    fn end_step(&self, name: &str);
}

impl Project for TrackItems {
    fn edits(&self) -> Option<i32> {
        TrackItems::edits(self)
    }
    fn tracks(&self) -> Option<Vec<SessionTrack>> {
        self.session()
    }
    fn change(&self, change: &Change) -> Result<Open, &'static str> {
        TrackItems::change(self, change)
    }
    fn plays(&self, i: usize) -> Option<(u32, (f64, f64))> {
        self.plays_from_to(i)
    }
    fn read(&self, i: usize, from: i64, rate: u32, n: usize) -> Option<Vec<f32>> {
        self.read_track(i, from, rate, n, READ_BUDGET)
    }
    fn done_reading(&self) {
        TrackItems::close(self);
    }
    fn arrived(&self, open: &Open) -> bool {
        TrackItems::arrived(self, open)
    }
    fn close(&self, called: &str) {
        self.close_change(called);
    }
    fn worn(&self, ids: &[String]) -> Vec<Vec<Worn>> {
        TrackItems::worn(self, ids)
    }
    fn read_settings(&self, of: &[Handle]) -> Vec<Option<f64>> {
        TrackItems::read_settings(self, of)
    }
    fn write_settings(&self, to: &[(Handle, f64)]) {
        TrackItems::write_settings(self, to);
    }
    fn begin_step(&self) {
        TrackItems::begin_step(self);
    }
    fn end_step(&self, name: &str) {
        TrackItems::end_step(self, name);
    }
}

/// What the window draws.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Picture {
    pub seen: Vec<SessionTrack>,
    pub tracks: Vec<Track>,
    pub plan: Plan,
    pub order: Vec<(Place, usize)>,
}

#[derive(Default)]
struct Inner {
    picture: Arc<Picture>,
    edits: Option<i32>,
    /// What the user said, by track id.
    said: BTreeMap<String, String>,
    note: String,
    /// What Build set the macros' settings to, by track id.
    built: BTreeMap<String, Base>,
    boards: Arc<Vec<Board>>,
    sound: Option<Chosen>,
}

/// The sound that was kept or loaded last, or that Build is to start from.
struct Chosen {
    name: String,
    /// What Build takes from it (`None`: it is on the tracks already).
    kept: Option<Arc<Kept>>,
    /// The dials as it has them, once they have arrived.
    stood: Option<Arc<Vec<Board>>>,
}

/// A macro in the hand, or just let go: until REAPER has its settings the window shows these.
struct Turning {
    /// The drum, by its place in [`macros::KINDS`], and the dial.
    which: (usize, usize),
    /// Where the dial was, and where it is.
    from: f32,
    to: f32,
    bus: Option<Bus>,
    start: Levels,
    /// Where its settings were sent.
    held: Vec<(Handle, f64)>,
    /// Its undo step is open.
    open: bool,
    let_go: Option<Instant>,
}

/// A dial further than this from where Build put it was moved by hand.
const MOVED: f64 = 0.1;

/// So long after a macro was let go its undo step is made: turns of the wheel are one.
const REST: Duration = Duration::from_millis(400);
/// An effect that does not answer by then is not waited for.
const GIVE_UP: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Desk {
    host: Mutex<Option<(Arc<dyn Project>, OnMain)>>,
    inner: Mutex<Inner>,
    /// A build whose undo step is open.
    open: Mutex<Option<Open>>,
    turning: Mutex<Option<Turning>>,
    /// A turn is on its way to the main thread.
    sent: AtomicBool,
    /// A look is on its way to the main thread.
    asked: AtomicBool,
    changes: AtomicU32,
    /// How far listening is, in hundredths and one; 0: nobody listens.
    heard: AtomicU32,
    stop: AtomicBool,
    /// Where sounds are kept, if not in the user's presets folder (tests).
    sounds_in: Mutex<Option<PathBuf>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What is known of `seen`, `said` by hand before guessed.
fn picture(seen: Vec<SessionTrack>, said: &BTreeMap<String, String>) -> Picture {
    let tracks: Vec<Track> = seen
        .iter()
        .map(|t| {
            let (mut around, mut f) = (Vec::new(), t.folder);
            while let Some(k) = f {
                around.push(seen[k].name.as_str());
                f = seen[k].folder;
            }
            let guess = recognise(&t.name, &around);
            let is = match said.get(&t.id).map(String::as_str) {
                Some(LEAVE) => None,
                Some(name) => Part::ALL.into_iter().find(|p| p.name() == name).map(|part| Guess { part, mic: guess.and_then(|g| g.mic), sure: true }),
                None => guess,
            };
            Track { name: t.name.clone(), folder: t.folder, is_folder: t.is_folder, is_return: t.receives > 0 && t.items == 0 && !t.is_folder, is, has_kit: t.kit, effects: t.effects.iter().map(|e| e.0.clone()).collect() }
        })
        .collect();
    let plan = plan(&tracks);
    let order = arrange(&tracks, &plan);
    Picture { seen, tracks, plan, order }
}

/// The effects of a new track whose sound is not known. Those on a bus wait switched off: what they
/// should do depends on the recording. The parallel ones are nothing without theirs.
fn effects(chain: Chain) -> Vec<Effect> {
    chain
        .effects()
        .iter()
        .map(|&name| {
            let set = match (chain, name) {
                // −34 dB, 8:1, 0.5 ms, 80 ms: it holds everything down.
                (Chain::Fat, "Mite Comp") => vec![("Auto Makeup", 0.0), ("Stage 1 Threshold", 26.0 / 60.0), ("Stage 1 Ratio", log_position(1.0, 100.0, 8.0)), ("Stage 1 Attack", log_position(0.05, 250.0, 0.5)), ("Stage 1 Release", log_position(5.0, 2500.0, 80.0))],
                (Chain::Fat, "Mite EQ") => eq_set(&FAT_TONE, 0.0),
                (Chain::Fat, "Mite Sat") => vec![("Oversampling", 0.0), ("Band 1 Model", model_at(BESIDE)), ("Band 1 Drive", 20.0 / 60.0)],
                (_, "Mite Sat") => vec![("Oversampling", 0.0), ("Band 1 Model", model_at(IN_CHAIN))],
                (Chain::BassFat | Chain::VoxFat, "Mite Comp") => vec![("Stage 1 Ratio", log_position(1.0, 100.0, 8.0)), ("Stage 1 Attack", log_position(0.05, 250.0, 0.5))],
                (_, "Mite DeEss") => vec![(band::ESS_NAMES[2], 0.0)],
                (Chain::Short, _) => verb_set(&SHORT, 0.0),
                (Chain::Long, _) => verb_set(&LONG, 0.0),
                _ => Vec::new(),
            };
            Effect { name, on: !matches!(chain, Chain::Drum | Chain::Drums | Chain::Overheads), set, heard: None }
        })
        .collect()
}

/// Tracks that hold another drum's recording, each with the one it repeats: an input recorded twice
/// has one wrong name. A microphone at a drum is believed before one over the kit, then the first.
fn repeats(tracks: &[Track], prints: &[Option<u64>]) -> Vec<(usize, usize)> {
    let part = |i: usize| tracks[i].is.map(|g| g.part);
    let far = |i: usize| match part(i) {
        Some(Part::Kick | Part::Snare | Part::Tom) => 0,
        Some(Part::Hat | Part::Percussion) => 1,
        _ => 2,
    };
    let mut order: Vec<usize> = (0..tracks.len()).filter(|&i| prints[i].is_some()).collect();
    order.sort_by_key(|&i| (far(i), i));
    order.iter().enumerate().filter_map(|(k, &i)| order[..k].iter().find(|&&j| prints[j] == prints[i] && part(j) != part(i)).map(|&j| (i, j))).collect()
}

/// A number for what was recorded; `None`: nothing was.
fn print_of(x: &[f32]) -> Option<u64> {
    x.iter().any(|v| *v != 0.0).then(|| x.iter().fold(0xcbf2_9ce4_8422_2325, |h: u64, v| (h ^ u64::from(v.to_bits())).wrapping_mul(0x0100_0000_01b3)))
}

/// Mite Kit for the microphones, without latency. The last one put in starts ALIGN for all.
fn kit_on(p: &Picture) -> Vec<(usize, Effect)> {
    let close = |i: usize| p.tracks[i].is.is_some_and(|g| g.part != Part::Overhead);
    let mut on: Vec<usize> = p.plan.kit.clone();
    on.sort_by_key(|&i| (close(i), i));
    let last = on.last().copied();
    on.into_iter().map(|i| (i, Effect { name: "Mite Kit", on: true, set: [("Zero Latency", 1.0)].into_iter().chain((last == Some(i)).then_some(("Align", 1.0))).collect(), heard: None })).collect()
}

fn db(x: f32) -> f64 {
    10f64.powf(f64::from(x) / 20.0)
}

/// The plan as REAPER carries it out.
pub fn change(p: &Picture, measured: &Measured) -> Change {
    let at = |place: Place| match place {
        Place::Old(i) => i,
        Place::New(i) => p.seen.len() + i,
    };
    Change {
        seen: p.seen.clone(),
        add: p.plan.new.iter().enumerate().map(|(i, n)| Add { name: n.name.to_owned(), gain: db(if n.family() != Family::Drums { measured.faders.iter().find(|f| f.0 == i).map_or(0.0, |f| f.1) } else if n.folder.is_none() { measured.down_db } else { 0.0 }), effects: measured.effects.get(i).cloned().flatten().unwrap_or_else(|| effects(n.chain)) }).collect(),
        first: kit_on(p),
        again: Vec::new(),
        wear: Vec::new(),
        settings: Vec::new(),
        called: String::new(),
        order: p.order.iter().map(|(t, depth)| (at(*t), *depth)).collect(),
        sends: p.plan.sends.iter().map(|s| (at(s.from), at(s.to), if s.db <= CLOSED { 0.0 } else { 10f64.powf(f64::from(s.db) / 20.0) })).collect(),
    }
}

/// What an earlier build made, as it would be built now, and which track each is.
fn earlier(p: &Picture) -> Option<(Picture, Vec<usize>)> {
    let (plan, at) = built(&p.tracks)?;
    Some((Picture { plan, ..p.clone() }, at))
}

/// Said when Rebuild finds nothing it may touch.
pub const NOTHING: &str = "All of it is set by hand and stays — Shift and Rebuild sets all anew";

/// The order the tracks are in.
fn as_they_are(p: &Picture) -> Vec<(usize, usize)> {
    (0..p.tracks.len()).map(|i| (i, std::iter::successors(p.tracks[i].folder, |f| p.tracks[*f].folder).count())).collect()
}

/// Whether no instrument is left to be made anew.
fn all_kept(old: &Picture, at: &[usize], kept: &[usize]) -> bool {
    !kept.is_empty() && at.iter().zip(&old.plan.new).all(|(t, n)| !n.chain.is_bus() || kept.contains(t))
}

/// New effects for what an earlier build made, and Mite Kit where it is missing. Nothing moves,
/// faders and sends stay. (The first builds left every fader at 0 dB: then nobody has set them,
/// and they come down for the headroom.)
/// `kept`: the instruments a hand has set, by their tracks. They stay as they are, and so does all
/// that is shared with them, which would change them too: the drums' among the drums, the voices'
/// among the voices.
fn change_again(p: &Picture, old: &Picture, at: &[usize], measured: &Measured, kept: &[usize]) -> Change {
    let set = |f: Family| at.iter().zip(&old.plan.new).any(|(t, n)| n.family() == f && kept.contains(t));
    let anew = |k: usize| !kept.contains(&at[k]) && (old.plan.new[k].chain.is_bus() || !set(old.plan.new[k].family()));
    let track = |place: Place| if let Place::New(k) = place { Some(at[k]) } else { None };
    let out = |k: usize| old.plan.new[k].folder.is_none() && old.plan.new[k].family() == Family::Drums;
    let untouched = (0..at.len()).filter(|&k| out(k)).all(|k| p.seen[at[k]].gain == (1.0, 1.0));
    let down = db(measured.down_db);
    Change {
        seen: p.seen.clone(),
        first: kit_on(p),
        again: at.iter().zip(&measured.effects).enumerate().filter(|(k, _)| anew(*k)).filter_map(|(k, (&track, e))| Some(Again { track, effects: e.clone()?, gain: (untouched && out(k)).then_some(down) })).collect(),
        order: as_they_are(p),
        // (Silent ones that came later. What is sent already stays as it is.)
        sends: old.plan.sends.iter().filter(|s| s.db <= CLOSED).filter_map(|s| Some((track(s.from)?, track(s.to)?, 0.0))).collect(),
        ..Change::default()
    }
}

fn levels(bus: &Bus, project: &dyn Project) -> Levels {
    let of = bus.handles();
    let now = project.read_settings(&of);
    of.into_iter().zip(now).filter_map(|(h, v)| Some((h, v?))).collect()
}

fn finish(t: &mut Turning, project: &dyn Project) {
    if std::mem::take(&mut t.open) {
        project.end_step(&format!("Mite Mix: {} {}", macros::KINDS[t.which.0].name, macros::KINDS[t.which.0].dials[t.which.1].name));
    }
}

/// What to say of instruments that could not be heard.
fn guessed(p: &Picture, m: &Measured) -> String {
    let names: Vec<&str> = m.usual.iter().map(|&i| p.plan.new[i].name).collect();
    if names.is_empty() { String::new() } else { format!("{} could not be heard, set for a usual level", names.join(", ")) }
}

/// A change worked out, and what to say of it.
struct Work {
    change: Change,
    shown: Arc<Picture>,
    /// Tracks nothing could be measured for.
    unset: Vec<String>,
    words: String,
    /// Where the macros of these buses were put, as their sound has it.
    bases: Vec<(String, Option<Base>)>,
}

impl Work {
    fn build(shown: Arc<Picture>, measured: &Measured, words: String, sound: Option<&(String, Arc<Kept>)>) -> Self {
        if let Some((name, kept)) = sound {
            let fit = kept.fit(&shown, true);
            let mut change = Change { settings: fit.settings, called: format!("build with {name}"), ..change(&shown, measured) };
            for w in &fit.wear {
                // (A parameter on its way would arrive after the state and undo part of it.)
                let Some(add) = w.track.checked_sub(shown.seen.len()).and_then(|i| change.add.get_mut(i)) else { continue };
                add.effects.iter_mut().filter(|e| w.effects.iter().any(|k| k.effect == e.name)).for_each(|e| (e.set, e.heard, e.on) = (Vec::new(), None, true));
            }
            for (from, to, gain) in fit.sends {
                change.sends.retain(|s| (s.0, s.1) != (from, to));
                change.sends.push((from, to, gain));
            }
            change.wear = fit.wear;
            let lacks = kept.lacks(&shown);
            let words = [words, format!("sound: {name}"), guessed(&shown, measured), if lacks.is_empty() { String::new() } else { format!("{} by your tracks", lacks.join(", ")) }].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ");
            return Self { change, shown, unset: Vec::new(), words, bases: kept.bases() };
        }
        let words = [words, guessed(&shown, measured)].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ");
        let unset = shown.plan.new.iter().enumerate().filter(|(i, _)| measured.effects.get(*i).is_none_or(Option::is_none)).map(|(_, n)| n.name.to_owned()).collect();
        Self { change: change(&shown, measured), shown, unset, words, bases: Vec::new() }
    }
}

impl Desk {
    /// What the host gives, from its first call to its last (main thread).
    pub fn set_host(&self, host: Option<(Arc<dyn Project>, OnMain)>) {
        let was = std::mem::replace(&mut *lock(&self.host), host);
        let turning = lock(&self.turning).take();
        if let Some((project, _)) = was {
            if let Some(mut t) = turning {
                finish(&mut t, project.as_ref());
            }
            if let Some(open) = lock(&self.open).take() {
                project.close(&open.called);
            }
        }
        self.stop();
        self.changed();
    }

    pub fn has_host(&self) -> bool {
        lock(&self.host).is_some()
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    /// Counts everything there is to draw anew.
    pub fn changes(&self) -> u32 {
        self.changes.load(Ordering::Acquire)
    }

    pub fn picture(&self) -> Arc<Picture> {
        lock(&self.inner).picture.clone()
    }

    pub fn note(&self) -> String {
        lock(&self.inner).note.clone()
    }

    pub fn said(&self) -> BTreeMap<String, String> {
        lock(&self.inner).said.clone()
    }

    pub fn set_said(&self, said: BTreeMap<String, String>) {
        let mut inner = lock(&self.inner);
        inner.picture = Arc::new(picture(inner.picture.seen.clone(), &said));
        inner.said = said;
        drop(inner);
        self.changed();
    }

    /// The user says what track `i` is (`None`: leave it alone).
    pub fn say(&self, i: usize, part: Option<Part>) {
        let mut said = self.said();
        if let Some(t) = self.picture().seen.get(i) {
            said.insert(t.id.clone(), part.map_or(LEAVE, Part::name).to_owned());
            self.set_said(said);
        }
    }

    fn on_main(self: &Arc<Self>, job: impl FnOnce(&Desk, &dyn Project) + Send + 'static) -> bool {
        let Some((_, main)) = lock(&self.host).clone() else { return false };
        let desk: Weak<Self> = Arc::downgrade(self);
        main(Box::new(move || {
            // (The plugin may have been removed meanwhile.)
            let Some(desk) = desk.upgrade() else { return };
            let project = lock(&desk.host).as_ref().map(|h| h.0.clone());
            if let Some(project) = project {
                job(&desk, project.as_ref());
            }
        }));
        true
    }

    /// Looks whether the project has changed. Any thread; the answer comes with [`Self::changes`].
    pub fn look(self: &Arc<Self>) {
        if self.asked.swap(true, Ordering::AcqRel) {
            return;
        }
        if !self.on_main(|desk, project| {
            desk.asked.store(false, Ordering::Release);
            desk.look_now(project);
        }) {
            self.asked.store(false, Ordering::Release);
        }
    }

    fn look_now(&self, project: &dyn Project) {
        self.look_at_tracks(project);
        self.settle(project, false);
        self.look_at_macros(project);
    }

    /// Whether an earlier build is there to be made anew.
    pub fn can_rebuild(&self) -> bool {
        built(&self.picture().tracks).is_some()
    }

    pub fn built(&self) -> BTreeMap<String, Base> {
        lock(&self.inner).built.clone()
    }

    pub fn set_built(&self, built: BTreeMap<String, Base>) {
        lock(&self.inner).built = built;
    }

    /// The macros of each drum, once there is something for them to move.
    pub fn boards(&self) -> Arc<Vec<Board>> {
        lock(&self.inner).boards.clone()
    }

    /// Where a macro stands (its drum's place in [`macros::KINDS`], its own), dB; in the hand it is
    /// where the hand is.
    pub fn stands(&self, i: (usize, usize)) -> Option<f32> {
        let there = self.boards().iter().find(|b| b.kind == i.0)?.stands[i.1]?;
        Some(lock(&self.turning).as_ref().filter(|t| t.which == i).map_or(there as f32, |t| t.to))
    }

    /// A hand takes macro `i`, whose dial is at `from`.
    pub fn take(self: &Arc<Self>, i: (usize, usize), from: f32) {
        let last = {
            let mut t = lock(&self.turning);
            match t.as_mut() {
                // The same one again: one turn, from where it began.
                Some(t) if t.which == i => {
                    t.let_go = None;
                    None
                }
                _ => t.replace(Turning { which: i, from, to: from, bus: None, start: Levels::new(), held: Vec::new(), open: false, let_go: None }),
            }
        };
        if let Some(mut last) = last {
            self.on_main(move |_, project| finish(&mut last, project));
        }
    }

    pub fn turn(self: &Arc<Self>, i: (usize, usize), to: f32) {
        match lock(&self.turning).as_mut().filter(|t| t.which == i) {
            Some(t) => t.to = to,
            None => return,
        }
        self.changed();
        // (What comes before the main thread has looked goes with it.)
        if !self.sent.swap(true, Ordering::AcqRel) && !self.on_main(|desk, project| {
            desk.sent.store(false, Ordering::Release);
            desk.turn_now(project);
        }) {
            self.sent.store(false, Ordering::Release);
        }
    }

    pub fn let_go(&self, i: (usize, usize)) {
        if let Some(t) = lock(&self.turning).as_mut().filter(|t| t.which == i) {
            t.let_go = Some(Instant::now());
        }
    }

    /// The window closes: nobody looks any more, so what was moved is rounded off now.
    pub fn window_gone(self: &Arc<Self>) {
        self.on_main(|desk, project| desk.settle(project, true));
    }

    fn buses(&self) -> Vec<Bus> {
        let p = self.picture();
        macros::buses(&p.tracks, &p.seen.iter().map(|t| t.id.as_str()).collect::<Vec<_>>())
    }

    fn turn_now(&self, project: &dyn Project) {
        {
            let buses = self.buses();
            let mut turning = lock(&self.turning);
            let Some(t) = turning.as_mut() else { return };
            if t.bus.is_none() {
                let Some(bus) = buses.into_iter().find(|b| b.kind == t.which.0) else { return };
                t.start = levels(&bus, project);
                t.bus = Some(bus);
            }
            let Some(bus) = &t.bus else { return };
            let base = lock(&self.inner).built.get(&bus.id).cloned().unwrap_or_default();
            let at = bus.stands(t.which.1, &t.start).unwrap_or(0.0);
            // (From past the dial's end: on from there, until it comes back onto it.)
            let to = if t.to == t.from { at } else { f64::from(t.to) };
            t.held = bus.moved(t.which.1, &t.start, to, &base);
            // (A hand that only rests on it makes no step.)
            if to != at && !std::mem::replace(&mut t.open, true) {
                project.begin_step();
            }
            if t.open {
                project.write_settings(&t.held);
            }
        }
        self.look_at_macros(project);
    }

    /// Once the last turn has come to rest and REAPER has it all, it is an undo step.
    fn settle(&self, project: &dyn Project, now: bool) {
        let mut turning = lock(&self.turning);
        let Some(t) = turning.as_mut() else { return };
        let Some(rests) = t.let_go.map(|l| l.elapsed()).filter(|r| *r >= REST).or(now.then_some(GIVE_UP)) else { return };
        let of: Vec<Handle> = t.held.iter().map(|h| h.0.clone()).collect();
        let arrived = project.read_settings(&of).iter().zip(&t.held).all(|(is, (_, v))| is.is_none_or(|is| (is - v).abs() < 1e-3));
        if now || arrived || rests >= GIVE_UP {
            if let Some(mut t) = turning.take() {
                finish(&mut t, project);
            }
        }
    }

    fn look_at_macros(&self, project: &dyn Project) {
        // (Effects just put in do not say yet what they are set to.)
        if lock(&self.open).is_some() {
            return;
        }
        let boards: Vec<Board> = self.buses().into_iter().map(|bus| {
            let mut now = levels(&bus, project);
            if let Some(t) = lock(&self.turning).as_ref() {
                now.extend(t.held.iter().cloned());
            }
            Board { kind: bus.kind, track: bus.track, stands: std::array::from_fn(|i| bus.stands(i, &now)) }
        }).collect();
        let mut inner = lock(&self.inner);
        if *inner.boards != boards {
            inner.boards = Arc::new(boards);
            self.changed();
        }
        let now = inner.boards.clone();
        if let Some(s) = inner.sound.as_mut().filter(|s| s.kept.is_none() && s.stood.is_none()) {
            s.stood = Some(now);
        }
    }

    /// From where Build put a macro to its 0, all it moves goes back to nothing with it.
    fn remember(&self, project: &dyn Project, before: &Picture, change: &Change) {
        for bus in self.buses() {
            self.remember_one(bus, project, before, change);
        }
    }

    fn remember_one(&self, bus: Bus, project: &dyn Project, before: &Picture, change: &Change) {
        let fresh = before.seen.iter().all(|t| t.id != bus.id);
        let name = self.picture().seen[bus.track].name.clone();
        let effects = if fresh { change.add.iter().find(|a| a.name == name).map(|a| &a.effects) } else { change.again.iter().find(|a| before.seen[a.track].id == bus.id).map(|a| &a.effects) };
        let Some(effects) = effects else { return };
        // (Sends say at once what they are; an effect only once it plays.)
        let mut now = levels(&bus, project);
        for (h, v) in &mut now {
            if let Handle::Param { effect, name, .. } = h {
                if let Some(set) = effects.iter().filter(|e| e.name == *effect).flat_map(|e| &e.set).find(|s| s.0 == *name) {
                    *v = set.1;
                }
            }
        }
        let base = bus.learn(&now);
        lock(&self.inner).built.insert(bus.id, base);
    }

    fn look_at_tracks(&self, project: &dyn Project) {
        let edits = project.edits();
        if edits.is_none() || lock(&self.inner).edits == edits {
            return;
        }
        let Some(seen) = project.tracks() else { return };
        let mut inner = lock(&self.inner);
        inner.edits = edits;
        if inner.picture.seen != seen {
            // (A moved fader is no other project.)
            if !SessionTrack::same(&inner.picture.seen, &seen) {
                inner.note.clear();
            }
            inner.picture = Arc::new(picture(seen, &inner.said));
            drop(inner);
            self.changed();
        }
    }

    /// How much of the listening is done, 0…1, while a build listens.
    pub fn listening(&self) -> Option<f32> {
        let n = self.heard.load(Ordering::Acquire);
        (n > 0).then(|| (n - 1) as f32 / 100.0)
    }

    /// Gives up the build that is still listening.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    fn say_heard(&self, n: u32) {
        if self.heard.swap(n, Ordering::AcqRel) != n {
            self.changed();
        }
    }

    /// Asks the project something and waits for it. Not from the main thread.
    fn ask<R: Send + 'static>(desk: &Weak<Self>, f: impl FnOnce(&dyn Project) -> Option<R> + Send + 'static) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        desk.upgrade()?.on_main(move |_, project| {
            let _ = tx.send(f(project));
        });
        rx.recv_timeout(PATIENCE).ok().flatten()
    }

    /// What the tracks the plan moves play, as their faders have them. `None` inside: a track that
    /// says nothing, or is heard through effects; `None`: it was given up.
    fn hear(desk: &Weak<Self>, shown: &Picture) -> Option<(Vec<Option<Sound>>, Vec<(usize, usize)>)> {
        let wanted: Vec<usize> = shown.plan.new.iter().flat_map(|n| n.holds.iter().copied()).filter(|&i| !shown.seen[i].changed).collect();
        let places: Vec<(usize, u32, (f64, f64))> = wanted.iter().filter_map(|&i| Self::ask(desk, move |p| p.plays(i)).map(|(rate, span)| (i, rate, span))).collect();
        let mut out: Vec<Option<Sound>> = vec![None; shown.seen.len()];
        // (All at the first one's rate: REAPER converts.)
        let Some(&(_, rate, _)) = places.first() else { return Some((out, Vec::new())) };
        let mut prints = vec![None; shown.seen.len()];
        // The drums all at once, as they have to be lined up. Every other instrument where it plays
        // itself: a solo is over before the middle of the song, or comes after it.
        let group = |i: usize| shown.plan.new.iter().position(|n| n.chain.is_bus() && n.family() != Family::Drums && n.holds.contains(&i));
        for (k, &(i, ..)) in places.iter().enumerate() {
            let (from, to) = places.iter().filter(|p| group(p.0) == group(i)).fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.2 .0), b.max(p.2 .1)));
            let (from, len) = ((0.5 * (from + to - LISTEN_S)).max(from), (to - from).min(LISTEN_S));
            let (start, n) = ((from * f64::from(rate)) as i64, (len * f64::from(rate)) as usize);
            let mut x: Vec<f32> = Vec::with_capacity(n);
            while x.len() < n {
                let d = desk.upgrade()?;
                if d.stop.load(Ordering::Acquire) {
                    return None;
                }
                d.say_heard(1 + (90.0 * (k as f64 + x.len() as f64 / n as f64) / places.len() as f64) as u32);
                drop(d);
                let (at, want) = (start + x.len() as i64, (n - x.len()).min(READ));
                let part = Self::ask(desk, move |p| p.read(i, at, rate, want)).filter(|p| !p.is_empty())?;
                x.extend(part);
            }
            prints[i] = print_of(&x);
            let (l, r) = shown.seen[i].gain;
            out[i] = Some(Sound { rate: rate as f32, sides: [l, r].map(|g| x.iter().map(|v| v * g as f32).collect()) });
        }
        Some((out, repeats(&shown.tracks, &prints)))
    }

    /// `shown` without the tracks that repeat another's recording, and what to say of them. (Where
    /// the user said what a track is, it is that.)
    fn without(&self, shown: Arc<Picture>, repeats: &[(usize, usize)]) -> (Arc<Picture>, String) {
        let mut said = self.said();
        let out: Vec<_> = repeats.iter().filter(|(i, _)| !said.contains_key(&shown.seen[*i].id)).collect();
        if out.is_empty() {
            return (shown, String::new());
        }
        said.extend(out.iter().map(|(i, _)| (shown.seen[*i].id.clone(), LEAVE.to_owned())));
        self.set_said(said.clone());
        let words: Vec<String> = out.iter().map(|(i, j)| format!("{} is {} again, left out", shown.seen[*i].name, shown.seen[*j].name)).collect();
        (Arc::new(picture(shown.seen.clone(), &said)), words.join(", "))
    }

    /// Makes `shown` of the project: what the user saw when they pressed, or nothing. First it
    /// listens to it, on a thread of its own.
    pub fn build(self: &Arc<Self>, shown: Arc<Picture>) {
        if !shown.plan.is_empty() {
            self.start(shown, None);
        }
    }

    /// Measures what an earlier build made and gives it new effects, by what Mite Mix knows now.
    /// Drums set by hand stay as they are, unless it is to be `all`.
    pub fn rebuild(self: &Arc<Self>, shown: Arc<Picture>, all: bool) {
        let kept = if all { Vec::new() } else { self.by_hand() };
        let Some((old, at)) = earlier(&shown) else { return };
        let (set, words) = self.empty_bands(&kept);
        if all_kept(&old, &at, &kept) {
            if set.is_empty() {
                lock(&self.inner).note = NOTHING.into();
                self.changed();
            } else if self.has_host() && self.heard.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                // (Nothing to listen for.)
                let change = Change { seen: shown.seen.clone(), order: as_they_are(&shown), settings: set, ..Change::default() };
                if !self.carry_out(Work { change, shown, unset: Vec::new(), words: format!("{words}, all else stays"), bases: Vec::new() }) {
                    self.say_heard(0);
                }
            }
            return;
        }
        self.start(shown, Some((kept, set, words)));
    }

    /// Where sounds are kept.
    fn sounds_in(&self) -> Option<PathBuf> {
        lock(&self.sounds_in).clone().or_else(|| mite_core::presets::user_dir("Mite Mix"))
    }

    pub fn keep_sounds_in(&self, dir: PathBuf) {
        *lock(&self.sounds_in) = Some(dir);
    }

    pub fn sounds(&self) -> Vec<String> {
        self.sounds_in().map(|d| sounds::list(&d)).unwrap_or_default()
    }

    /// The sound in use, and whether a dial has moved since.
    pub fn sound(&self) -> Option<(String, bool)> {
        // (First, as everywhere: it is held while `inner` is asked.)
        let turned = lock(&self.turning).as_ref().is_some_and(|t| t.to != t.from);
        let inner = lock(&self.inner);
        let s = inner.sound.as_ref()?;
        Some((s.name.clone(), s.stood.as_ref().is_some_and(|b| turned || **b != *inner.boards)))
    }

    fn says(&self, note: String) {
        lock(&self.inner).note = note;
        self.changed();
    }

    /// Keeps all that is set on what was built, as `name`.
    pub fn keep(self: &Arc<Self>, name: &str) {
        let Some(path) = self.sounds_in().map(|d| sounds::path(&d, name)) else { return };
        // (What the file is called is what the list shows.)
        let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.on_main(move |desk, project| {
            if lock(&desk.open).is_some() {
                desk.says("Not yet: the last change is still on its way".into());
                return;
            }
            desk.settle(project, true);
            desk.look_now(project);
            let (picture, bases) = (desk.picture(), desk.built());
            let done = Kept::of(&picture, project, |id| bases.get(id).cloned()).ok_or("nothing is built yet".to_owned()).and_then(|k| k.write(&path).map_err(|e| e.to_string()));
            if done.is_ok() {
                let mut inner = lock(&desk.inner);
                inner.sound = Some(Chosen { name: name.clone(), kept: None, stood: Some(inner.boards.clone()) });
            }
            desk.says(match done {
                Ok(()) => format!("{name} is kept"),
                Err(why) => format!("Not kept: {why}"),
            });
        });
    }

    /// Build goes by the tracks again.
    pub fn no_sound(&self) {
        lock(&self.inner).sound = None;
        self.changed();
    }

    /// Sets what was built to the sound `name`, or has Build start from it.
    pub fn load(self: &Arc<Self>, shown: Arc<Picture>, name: &str) {
        let Some(kept) = self.sounds_in().and_then(|d| Kept::read(&sounds::path(&d, name))).map(Arc::new) else {
            self.says(format!("{name} cannot be read"));
            return;
        };
        let (fit, builds) = (kept.fit(&shown, false), !shown.plan.is_empty());
        if fit.wear.is_empty() {
            if builds {
                lock(&self.inner).sound = Some(Chosen { name: name.to_owned(), kept: Some(kept), stood: None });
            }
            self.says(if builds { format!("Build starts from {name}") } else { "There is nothing here it fits".into() });
            return;
        }
        if !self.has_host() || self.heard.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        lock(&self.inner).sound = Some(Chosen { name: name.to_owned(), kept: builds.then(|| kept.clone()), stood: None });
        let change = Change { seen: shown.seen.clone(), order: as_they_are(&shown), sends: fit.sends, wear: fit.wear, settings: fit.settings, called: format!("sound {name}"), ..Change::default() };
        if !self.carry_out(Work { change, shown, unset: Vec::new(), words: format!("{name} is set"), bases: kept.bases() }) {
            self.say_heard(0);
        }
    }

    /// Whether Rebuild would do anything (without Shift).
    pub fn has_to_rebuild(&self) -> bool {
        let kept = self.by_hand();
        earlier(&self.picture()).is_some_and(|(old, at)| !all_kept(&old, &at, &kept)) || !self.empty_bands(&kept).0.is_empty()
    }

    /// What the dials of these drums lack, and what to say of it.
    fn empty_bands(&self, kept: &[usize]) -> (Vec<(Handle, f64)>, String) {
        let (boards, mut set, mut words) = (self.boards(), Vec::new(), Vec::new());
        for bus in self.buses().iter().filter(|b| kept.contains(&b.track)) {
            let Some(board) = boards.iter().find(|b| b.kind == bus.kind) else { continue };
            let (s, names) = bus.empty_bands(&board.stands);
            if !s.is_empty() {
                set.extend(s);
                words.push(format!("{} has {} now, at 0", macros::KINDS[bus.kind].bus, names.join(" and ")));
            }
        }
        (set, words.join(" · "))
    }

    /// The tracks of the drums whose dials are not where Build put them.
    pub fn by_hand(&self) -> Vec<usize> {
        let inner = lock(&self.inner);
        inner.boards.iter().filter(|b| {
            let Some(base) = inner.picture.seen.get(b.track).and_then(|t| inner.built.get(&t.id)) else { return b.off_the_grid() };
            macros::KINDS[b.kind].dials.iter().zip(b.stands).any(|(d, v)| matches!((v, base.get(d.id)), (Some(v), Some(was)) if (v - was).abs() > MOVED))
        }).map(|b| b.track).collect()
    }

    /// `again`: an earlier build, with the drums that stay as they are, what they get all the same,
    /// and what to say of that.
    fn start(self: &Arc<Self>, shown: Arc<Picture>, again: Option<(Vec<usize>, Vec<(Handle, f64)>, String)>) {
        if !self.has_host() || self.heard.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        self.stop.store(false, Ordering::Release);
        self.changed();
        let rebuilds = again.is_some();
        let sound = lock(&self.inner).sound.as_ref().and_then(|s| Some((s.name.clone(), s.kept.clone()?)));
        let desk = Arc::downgrade(self);
        let started = mite_core::background::spawn("mite-mix-listen", move || {
            let heard = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some((kept, set, more)) = &again {
                    let (old, at) = earlier(&shown)?;
                    // (What lies in a folder is heard in it, whoever it repeats.)
                    let (sounds, _) = Self::hear(&desk, &old)?;
                    desk.upgrade()?.say_heard(92);
                    let measured = measure(&old.tracks, &old.plan, &sounds);
                    let change = Change { settings: set.clone(), ..change_again(&shown, &old, &at, &measured, kept) };
                    let unset = at.iter().zip(&measured.effects).filter(|m| m.1.is_none() && !kept.contains(m.0)).map(|(i, _)| shown.seen[*i].name.clone()).collect();
                    let words = if kept.is_empty() { String::new() } else { format!("{} kept as you set {}", kept.iter().map(|i| shown.seen[*i].name.as_str()).collect::<Vec<_>>().join(", "), if kept.len() == 1 { "it" } else { "them" }) };
                    let guessed = { let m = Measured { usual: measured.usual.iter().copied().filter(|&k| !kept.contains(&at[k])).collect(), ..Measured::default() }; guessed(&old, &m) };
                    let words = [words, more.clone(), guessed].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ");
                    return Some(Work { change, shown: shown.clone(), unset, words, bases: Vec::new() });
                }
                let (sounds, repeats) = Self::hear(&desk, &shown)?;
                let (shown, words) = {
                    let desk = desk.upgrade()?;
                    desk.say_heard(92);
                    desk.without(shown.clone(), &repeats)
                };
                let measured = measure(&shown.tracks, &shown.plan, &sounds);
                Some(Work::build(shown, &measured, words, sound.as_ref()))
            }));
            let Some(desk) = desk.upgrade() else { return };
            desk.on_main(|_, p| p.done_reading());
            let stopped = desk.stop.load(Ordering::Acquire);
            // (What cannot be measured is built all the same. Made anew it is not: it was measured once.)
            let work = match heard {
                Ok(Some(w)) => Some(w),
                _ if stopped || rebuilds => None,
                Ok(None) => Some(Work::build(shown.clone(), &measure(&shown.tracks, &shown.plan, &[]), String::new(), sound.as_ref())),
                Err(_) => Some(Work::build(shown, &Measured::default(), String::new(), sound.as_ref())),
            };
            if work.is_none() && !stopped {
                lock(&desk.inner).note = "The tracks could not be heard".into();
            }
            // (The button is a button again once the tracks are there.)
            if !work.filter(|_| !stopped).is_some_and(|w| desk.carry_out(w)) {
                desk.say_heard(0);
            }
        });
        if !started {
            self.say_heard(0);
        }
    }

    fn carry_out(self: &Arc<Self>, work: Work) -> bool {
        let asked = self.on_main(move |desk, project| {
            if lock(&desk.open).is_some() {
                desk.say_heard(0);
                return;
            }
            desk.settle(project, true);
            let Work { change, shown, unset, words, bases } = work;
            let (new, again, kit) = (change.add.len(), change.again.len(), change.first.len());
            let done = project.change(&change);
            let note = match &done {
                Ok(open) => {
                    let missing = open.missing.join(", ");
                    let mut says = Vec::new();
                    if new > 0 {
                        says.push(format!("{new} tracks added{}", if unset.is_empty() && missing.is_empty() { " and set" } else { "" }));
                    }
                    if again > 0 {
                        says.push(format!("{again} track{} set anew", if again == 1 { "" } else { "s" }));
                    }
                    if !missing.is_empty() {
                        says.push(format!("not installed: {missing}"));
                    } else if !unset.is_empty() {
                        says.push(format!("not set: {}", unset.join(", ")));
                    }
                    if !words.is_empty() {
                        says.push(words);
                    }
                    if kit > 0 && !missing.contains("Mite Kit") {
                        says.push(format!("Mite Kit lines up {kit} mics"));
                    }
                    says.join(" · ")
                }
                Err(why) => (*why).to_owned(),
            };
            if let Ok(open) = done {
                *lock(&desk.open) = Some(open);
                // (REAPER counts the edit when the undo step closes: looked at now all the same, or
                // that would pass for the user's.)
                lock(&desk.inner).edits = None;
                desk.look_now(project);
                desk.remember(project, &shown, &change);
                let buses = desk.buses();
                let mut inner = lock(&desk.inner);
                for (name, base) in bases {
                    let Some(bus) = buses.iter().find(|b| macros::KINDS[b.kind].bus == name) else { continue };
                    match base {
                        Some(base) => inner.built.insert(bus.id.clone(), base),
                        None => inner.built.remove(&bus.id),
                    };
                }
                // (Build has taken what there was of it.)
                if let Some(s) = inner.sound.as_mut().filter(|_| !change.wear.is_empty()) {
                    (s.kept, s.stood) = (None, None);
                }
                drop(inner);
            } else {
                lock(&desk.inner).edits = None;
                desk.look_now(project);
            }
            lock(&desk.inner).note = note;
            // (Last: a button again once all of it is there.)
            desk.heard.store(0, Ordering::Release);
            desk.changed();
        });
        let desk = Arc::downgrade(self);
        let waits = mite_core::background::spawn("mite-mix-build", move || {
            for check in 1..=CHECKS {
                std::thread::sleep(CHECK);
                // (Without a host the step was closed when it went.)
                let Some(desk) = desk.upgrade().filter(|d| d.has_host()) else { return };
                desk.on_main(move |desk, project| desk.close_when_arrived(project, check == CHECKS));
            }
        });
        if !waits {
            self.on_main(|desk, project| desk.close_when_arrived(project, true));
        }
        asked
    }

    fn close_when_arrived(&self, project: &dyn Project, anyway: bool) {
        let mut open = lock(&self.open);
        if open.as_ref().is_some_and(|o| anyway || project.arrived(o)) {
            let called = open.take().map(|o| o.called).unwrap_or_default();
            drop(open);
            project.close(&called);
        }
    }
}
