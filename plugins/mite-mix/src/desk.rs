//! Between the window and the project: what the tracks are, what Build would make of them, and
//! Build. The project is asked on REAPER's main thread only; the window draws the last answer.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use mite_plugin::log_position;
use mite_plugin::reaper::TrackItems;
use mite_plugin::session::{Add, Change, Effect, Open, SessionTrack};
use crate::measure::{measure, Sound};
use mite_session::{arrange, plan, recognise, Chain, Guess, Part, Place, Plan, Track};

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
    fn close(&self);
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
    fn close(&self) {
        self.close_change();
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
}

#[derive(Default)]
pub struct Desk {
    host: Mutex<Option<(Arc<dyn Project>, OnMain)>>,
    inner: Mutex<Inner>,
    /// A build whose undo step is open.
    open: Mutex<Option<Open>>,
    /// A look is on its way to the main thread.
    asked: AtomicBool,
    changes: AtomicU32,
    /// How far listening is, in hundredths and one; 0: nobody listens.
    heard: AtomicU32,
    stop: AtomicBool,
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
            Track { name: t.name.clone(), folder: t.folder, is_folder: t.is_folder, is_return: t.receives > 0 && t.items == 0 && !t.is_folder, is }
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
                // −34 dB, 8:1, 3 ms, 80 ms: it holds everything down.
                (Chain::Fat, "Mite Comp") => vec![("Auto Makeup", 0.0), ("Stage 1 Threshold", 26.0 / 60.0), ("Stage 1 Ratio", log_position(1.0, 100.0, 8.0)), ("Stage 1 Attack", log_position(0.05, 250.0, 3.0)), ("Stage 1 Release", log_position(5.0, 2500.0, 80.0))],
                // All wet: the dry drums are on their own tracks. 1.2 s.
                (Chain::Room, "Mite Verb") => vec![("Mix", 1.0), ("Decay", log_position(0.1, 30.0, 1.2))],
                _ => Vec::new(),
            };
            Effect { name, on: matches!(chain, Chain::Fat | Chain::Room), set }
        })
        .collect()
}

/// The plan as REAPER carries it out.
pub fn change(p: &Picture, measured: &[Option<Vec<Effect>>]) -> Change {
    let at = |place: Place| match place {
        Place::Old(i) => i,
        Place::New(i) => p.seen.len() + i,
    };
    Change {
        seen: p.seen.clone(),
        add: p.plan.new.iter().enumerate().map(|(i, n)| Add { name: n.name.to_owned(), effects: measured.get(i).cloned().flatten().unwrap_or_else(|| effects(n.chain)) }).collect(),
        order: p.order.iter().map(|(t, depth)| (at(*t), *depth)).collect(),
        sends: p.plan.sends.iter().map(|s| (at(s.from), at(s.to), 10f64.powf(f64::from(s.db) / 20.0))).collect(),
    }
}

impl Desk {
    /// What the host gives, from its first call to its last (main thread).
    pub fn set_host(&self, host: Option<(Arc<dyn Project>, OnMain)>) {
        let was = std::mem::replace(&mut *lock(&self.host), host);
        if let (Some((project, _)), true) = (was, lock(&self.open).take().is_some()) {
            project.close();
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
    fn hear(desk: &Weak<Self>, shown: &Picture) -> Option<Vec<Option<Sound>>> {
        let wanted: Vec<usize> = shown.plan.new.iter().flat_map(|n| n.holds.iter().copied()).filter(|&i| !shown.seen[i].changed).collect();
        let places: Vec<(usize, u32, (f64, f64))> = wanted.iter().filter_map(|&i| Self::ask(desk, move |p| p.plays(i)).map(|(rate, span)| (i, rate, span))).collect();
        let mut out: Vec<Option<Sound>> = vec![None; shown.seen.len()];
        // (All at the first one's rate: REAPER converts.)
        let Some(&(_, rate, _)) = places.first() else { return Some(out) };
        let (from, to) = places.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.2 .0), b.max(p.2 .1)));
        let (from, len) = ((0.5 * (from + to - LISTEN_S)).max(from), (to - from).min(LISTEN_S));
        let (start, n) = ((from * f64::from(rate)) as i64, (len * f64::from(rate)) as usize);
        for (k, &(i, ..)) in places.iter().enumerate() {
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
            let (l, r) = shown.seen[i].gain;
            out[i] = Some(Sound { rate: rate as f32, sides: [l, r].map(|g| x.iter().map(|v| v * g as f32).collect()) });
        }
        Some(out)
    }

    /// Makes `shown` of the project: what the user saw when they pressed, or nothing. First it
    /// listens to it, on a thread of its own.
    pub fn build(self: &Arc<Self>, shown: Arc<Picture>) {
        if shown.plan.new.is_empty() || !self.has_host() || self.heard.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        self.stop.store(false, Ordering::Release);
        self.changed();
        let desk = Arc::downgrade(self);
        let started = mite_core::background::spawn("mite-mix-listen", move || {
            let heard = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let sounds = Self::hear(&desk, &shown)?;
                desk.upgrade()?.say_heard(92);
                Some(measure(&shown.tracks, &shown.plan, &sounds))
            }));
            let Some(desk) = desk.upgrade() else { return };
            desk.on_main(|_, p| p.done_reading());
            let stopped = desk.stop.load(Ordering::Acquire);
            // (What cannot be measured is built all the same.)
            let measured = match heard {
                Ok(Some(m)) => Some(m),
                Ok(None) if stopped => None,
                _ => Some(Vec::new()),
            };
            // (The button is a button again once the tracks are there.)
            if !measured.filter(|_| !stopped).is_some_and(|m| desk.carry_out(shown, m)) {
                desk.say_heard(0);
            }
        });
        if !started {
            self.say_heard(0);
        }
    }

    fn carry_out(self: &Arc<Self>, shown: Arc<Picture>, measured: Vec<Option<Vec<Effect>>>) -> bool {
        let asked = self.on_main(move |desk, project| {
            desk.heard.store(0, Ordering::Release);
            if lock(&desk.open).is_some() {
                return;
            }
            let n = shown.plan.new.len();
            let note = match project.change(&change(&shown, &measured)) {
                Ok(open) => {
                    let missing = open.missing.join(", ");
                    *lock(&desk.open) = Some(open);
                    let unset: Vec<&str> = shown.plan.new.iter().zip(measured.iter().map(Option::as_ref).chain(std::iter::repeat(None))).filter(|(_, m)| m.is_none()).map(|(n, _)| n.name).collect();
                    if missing.is_empty() && unset.is_empty() {
                        format!("{n} tracks added and set · undo in REAPER takes them back")
                    } else if missing.is_empty() {
                        format!("{n} tracks added · not set: {}", unset.join(", "))
                    } else { format!("{n} tracks added · not installed: {missing}") }
                }
                Err(why) => why.to_owned(),
            };
            // (REAPER counts the edit when the undo step closes: looked at now all the same, or that
            // would pass for the user's.)
            lock(&desk.inner).edits = None;
            desk.look_now(project);
            lock(&desk.inner).note = note;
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
            *open = None;
            drop(open);
            project.close();
        }
    }
}
