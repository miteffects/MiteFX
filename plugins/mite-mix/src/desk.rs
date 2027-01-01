//! Between the window and the project: what the tracks are, what Build would make of them, and
//! Build. The project is asked on REAPER's main thread only; the window draws the last answer.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use mite_plugin::log_position;
use mite_plugin::reaper::TrackItems;
use mite_plugin::session::{Add, Change, Effect, Open, SessionTrack};
use mite_session::{arrange, plan, recognise, Chain, Guess, Part, Place, Plan, Track};

pub type Job = Box<dyn FnOnce() + Send>;
pub type OnMain = Arc<dyn Fn(Job) + Send + Sync>;

/// The part of a track nobody wants touched, in the saved state.
const LEAVE: &str = "-";
/// The undo step of a build is kept open for the effects' settings this often, this long.
const CHECKS: u32 = 40;
const CHECK: Duration = Duration::from_millis(30);

/// The project, for Mite Mix. Main thread only.
pub trait Project: Send + Sync {
    /// A number that changes with every edit.
    fn edits(&self) -> Option<i32>;
    fn tracks(&self) -> Option<Vec<SessionTrack>>;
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

/// The effects of a new track. Those on a bus wait switched off: what they should do depends on
/// the recording, which nobody has measured yet. The parallel ones are nothing without theirs.
fn effects(chain: Chain) -> Vec<Effect> {
    chain
        .effects()
        .iter()
        .map(|&name| {
            let set = match (chain, name) {
                // −34 dB, 8:1, 3 ms, 80 ms: it holds everything down.
                (Chain::Fat, "Mite Comp") => vec![("Stage 1 Threshold", 26.0 / 60.0), ("Stage 1 Ratio", log_position(1.0, 100.0, 8.0)), ("Stage 1 Attack", log_position(0.05, 250.0, 3.0)), ("Stage 1 Release", log_position(5.0, 2500.0, 80.0))],
                // All wet: the dry drums are on their own tracks. 1.2 s.
                (Chain::Room, "Mite Verb") => vec![("Mix", 1.0), ("Decay", log_position(0.1, 30.0, 1.2))],
                _ => Vec::new(),
            };
            Effect { name, on: matches!(chain, Chain::Fat | Chain::Room), set }
        })
        .collect()
}

/// The plan as REAPER carries it out.
pub fn change(p: &Picture) -> Change {
    let at = |place: Place| match place {
        Place::Old(i) => i,
        Place::New(i) => p.seen.len() + i,
    };
    Change {
        seen: p.seen.clone(),
        add: p.plan.new.iter().map(|n| Add { name: n.name.to_owned(), effects: effects(n.chain) }).collect(),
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
            inner.picture = Arc::new(picture(seen, &inner.said));
            inner.note.clear();
            drop(inner);
            self.changed();
        }
    }

    /// Makes `shown` of the project: what the user saw when they pressed, or nothing.
    pub fn build(self: &Arc<Self>, shown: Arc<Picture>) {
        if shown.plan.new.is_empty() {
            return;
        }
        self.on_main(move |desk, project| {
            if lock(&desk.open).is_some() {
                return;
            }
            let n = shown.plan.new.len();
            let note = match project.change(&change(&shown)) {
                Ok(open) => {
                    let missing = open.missing.join(", ");
                    *lock(&desk.open) = Some(open);
                    if missing.is_empty() { format!("{n} tracks added · undo in REAPER takes them back") } else { format!("{n} tracks added · not installed: {missing}") }
                }
                Err(why) => why.to_owned(),
            };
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
