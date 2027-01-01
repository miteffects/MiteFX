//! The mics that belong together: every Mite Kit in the process, their places, and the one job
//! that listens to all of them and works the places out.
//!
//! In REAPER, ALIGN reads every mic's items from the project, the whole song without playing it
//! ([`Items`]): the reading runs on the host's main thread, a few ms at a time, the rest on a
//! worker. Where that cannot be, it listens while the song plays.
//!
//! Listening, ALIGN arms a recorder in every instance; each writes what it hears against the song's
//! position, so the takes line up whatever order the host runs the tracks in. A worker hands out
//! the memory, looks at what there is while the song plays, and ends when every mic is sure,
//! the song stops, or ALIGN is pressed again. Only a sure answer is applied; an unsure one is
//! kept beside it, for the user to take or leave.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use mite_core::handover::Handover;
use mite_core::{AtomicF32, Registry};
use mite_dsp::align::{self, POINTS};
use mite_dsp::conv::{KernelLayout, KernelSet};
use mite_dsp::strikes;
use serde::{Deserialize, Serialize};

use crate::cut::{Cut, SongGain};
use crate::follow::{apart, follow, unread, Piece, Seg};
use crate::dsp::{block_len, centre, kernel_len, MAX_SHIFT_MS};
use crate::roles::{resolve, Is, Role};

/// Every Mite Kit in the process.
pub static KIT: Kit = Kit::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a mic belongs, as worked out.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    pub shift_ms: f32,
    pub inverted: bool,
    pub phase: Vec<f32>,
    pub sure: bool,
    pub hits: usize,
}

/// One mic's settings: what the state keeps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mic {
    pub role: Role,
    /// Later when positive.
    pub shift_ms: f32,
    pub inverted: bool,
    /// Whether [`Mic::phase`] is applied.
    pub turned: bool,
    /// The phase the shift leaves (`mite_dsp::align::point_hz`); empty: none.
    pub phase: Vec<f32>,
    pub found: Option<Found>,
    /// A drum's own hits, and what is done with the rest.
    #[serde(skip_serializing_if = "Cut::is_default")]
    pub cut: Cut,
    /// What its track played when it was read: what was found is in this order of things
    /// ([`crate::follow`]). Empty: not known, everything is taken to be where it was.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<Piece>,
}

impl Default for Mic {
    fn default() -> Self {
        Self { role: Role::Auto, shift_ms: 0.0, inverted: false, turned: true, phase: Vec::new(), found: None, cut: Cut::default(), read: Vec::new() }
    }
}

impl Mic {
    /// What a file may say and we may not.
    fn checked(mut self) -> Self {
        let shift = |v: f32| if v.is_finite() { v.clamp(-MAX_SHIFT_MS, MAX_SHIFT_MS) } else { 0.0 };
        let phase = |p: &mut Vec<f32>| if p.len() != POINTS || p.iter().any(|v| !v.is_finite()) { p.clear() };
        self.shift_ms = shift(self.shift_ms);
        phase(&mut self.phase);
        if let Some(f) = &mut self.found {
            f.shift_ms = shift(f.shift_ms);
            phase(&mut f.phase);
        }
        self.cut = std::mem::take(&mut self.cut).checked();
        self.read.retain(|p| [p.at, p.len, p.from].iter().all(|v| v.abs() < 1e6) && p.len > 0.0 && (1e-3..1e3).contains(&p.rate));
        self.read.truncate(MOST_PIECES);
        self
    }

    /// Puts it where it was found to belong.
    pub fn take_found(&mut self) {
        if let Some(f) = self.found.clone() {
            (self.shift_ms, self.inverted, self.phase) = (f.shift_ms, f.inverted, f.phase);
        }
    }

    pub fn as_recorded(&mut self) {
        (self.shift_ms, self.inverted) = (0.0, false);
        self.phase.clear();
    }

    /// The found place, not taken.
    pub fn open_question(&self) -> bool {
        self.found.as_ref().is_some_and(|f| !f.sure && (f.shift_ms, f.inverted) != (self.shift_ms, self.inverted))
    }

    /// What it goes through, as an FIR for `rate`.
    pub fn kernel(&self, rate: f32) -> Vec<f64> {
        let phase: &[f32] = if self.turned { &self.phase } else { &[] };
        align::kernel(phase, f64::from(self.shift_ms) * 1e-3, self.inverted, f64::from(rate), centre(rate), kernel_len(rate))
    }

    /// As [`Member::direct`] has it: no mic can play earlier than it comes.
    fn direct(&self) -> f32 {
        (1.0 + self.shift_ms.max(0.0)) * if self.inverted { -1.0 } else { 1.0 }
    }

    /// What is left of it without latency.
    pub fn without_latency(&self) -> Self {
        Self { shift_ms: self.shift_ms.max(0.0), turned: false, ..self.clone() }
    }

    pub fn kernel_set(&self, rate: f32) -> Box<KernelSet> {
        Box::new(KernelSet::new(block_len(rate), KernelLayout::Shared, &[self.kernel(rate)], centre(rate)))
    }
}

/// More pieces than any track has; a file may say it.
const MOST_PIECES: usize = 50_000;

/// A track's own sound as the project has it, before the effects. Asked on the main thread only.
pub trait Items: Send + Sync {
    /// Whether this is the main thread.
    fn on_main(&self) -> bool;
    /// The rate its files are at, if they say.
    fn file_rate(&self) -> Option<u32> {
        None
    }
    /// The project it is in: one number each, 0: not known.
    fn project(&self) -> usize {
        0
    }
    /// The rate the song plays at.
    fn plays_at(&self, _rate: u32) {}
    /// The project has something to save.
    fn changed(&self) {}
    /// What the track plays now, stretch by stretch; `None`: it cannot be said.
    fn layout(&self) -> Option<Vec<Piece>> {
        None
    }
    /// A number that changes with every edit of the project.
    fn edits(&self) -> Option<i32> {
        None
    }
    /// From where to where in the song, s, there is anything.
    fn span(&self, rate: u32) -> Option<(f64, f64)>;
    /// Mono, from song sample `from` at `rate`: as many of `n` samples as fit into `budget`.
    fn read(&self, from: i64, rate: u32, n: usize, budget: Duration) -> Option<Vec<f32>>;
    /// Done with reading.
    fn close(&self);
}

impl Items for mite_plugin::reaper::TrackItems {
    fn on_main(&self) -> bool {
        self.on_main()
    }
    fn file_rate(&self) -> Option<u32> {
        self.file_rate()
    }
    fn project(&self) -> usize {
        self.project()
    }
    fn plays_at(&self, rate: u32) {
        self.plays_at(rate);
    }
    fn changed(&self) {
        self.mark_changed();
    }
    fn layout(&self) -> Option<Vec<Piece>> {
        self.layout()
    }
    fn edits(&self) -> Option<i32> {
        self.edits()
    }
    fn span(&self, rate: u32) -> Option<(f64, f64)> {
        self.span(rate)
    }
    fn read(&self, from: i64, rate: u32, n: usize, budget: Duration) -> Option<Vec<f32>> {
        self.read(from, rate, n, budget)
    }
    fn close(&self) {
        self.close();
    }
}

/// Something to do on the host's main thread, and what gets it there.
pub type Job = Box<dyn FnOnce() + Send>;
pub type OnMain = Arc<dyn Fn(Job) + Send + Sync>;

/// The main thread is kept this long at a time. (It comes round some 30 times a second.)
const READ_BUDGET: Duration = Duration::from_millis(15);
/// Files at these rates are read as they are: converting them takes most of the time.
const FILE_RATES: std::ops::RangeInclusive<u32> = 44_100..=48_000;
/// It has not answered for this long: a dialog is open, or it never will.
const MAIN_PATIENCE: Duration = Duration::from_secs(5);
/// The most samples read, all mics together (1.2 GB, given back at the end): eight minutes of
/// thirteen mics at 48 kHz. What lies beyond is not cut.
const MOST_SAMPLES: usize = 300_000_000;

/// The longest take, s, in pieces the worker hands out as they are needed.
pub const LONGEST_S: usize = 180;
const PIECE_S: usize = 5;
const PIECES: usize = LONGEST_S / PIECE_S;

/// What one mic heard: written by its audio thread, read by the worker.
pub struct Recording {
    pub rate: f32,
    piece: usize,
    pieces: [OnceLock<Box<[AtomicU32]>>; PIECES],
    start: AtomicI64,
    len: AtomicUsize,
    ended: AtomicBool,
    /// Read from the project instead of heard.
    whole: Vec<f32>,
}

impl Recording {
    fn new(rate: f32) -> Self {
        let r = Self { rate, piece: rate as usize * PIECE_S, pieces: std::array::from_fn(|_| OnceLock::new()), start: AtomicI64::new(0), len: AtomicUsize::new(0), ended: AtomicBool::new(false), whole: Vec::new() };
        r.reserve();
        r
    }

    fn read_already(rate: f32, start: i64, whole: Vec<f32>) -> Self {
        Self { rate, piece: 1, pieces: std::array::from_fn(|_| OnceLock::new()), start: AtomicI64::new(start), len: AtomicUsize::new(whole.len()), ended: AtomicBool::new(true), whole }
    }

    /// Worker: memory for what comes in the next seconds.
    fn reserve(&self) {
        let at = self.len() / self.piece.max(1);
        for p in self.pieces.iter().skip(at).take(2) {
            p.get_or_init(|| (0..self.piece).map(|_| AtomicU32::new(0)).collect());
        }
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::Acquire)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Audio thread: one block at song position `pos`, `at(i)` its samples. It ends when the song
    /// stops, jumps, or there is no room. Allocation-free.
    pub fn write(&self, playing: bool, pos: Option<i64>, n: usize, at: impl Fn(usize) -> f32) {
        let len = self.len.load(Ordering::Relaxed);
        if self.has_ended() || (!playing && len == 0) {
            return;
        }
        let pos = pos.unwrap_or(len as i64);
        if len == 0 {
            self.start.store(pos, Ordering::Relaxed);
        }
        if !playing || (pos - self.start.load(Ordering::Relaxed) - len as i64).abs() > 1 {
            self.ended.store(true, Ordering::Release);
            return;
        }
        for i in 0..n {
            let k = len + i;
            let Some(piece) = self.pieces.get(k / self.piece).and_then(OnceLock::get) else {
                self.len.store(k, Ordering::Release);
                self.ended.store(true, Ordering::Release);
                return;
            };
            let v = at(i);
            piece[k % self.piece].store(if v.is_finite() { v } else { 0.0 }.to_bits(), Ordering::Relaxed);
        }
        self.len.store(len + n, Ordering::Release);
    }

    fn start(&self) -> i64 {
        self.start.load(Ordering::Relaxed)
    }

    /// `n` samples from song position `from` (silence where nothing was heard).
    fn read(&self, from: i64, n: usize) -> Cow<'_, [f32]> {
        let len = self.len();
        if !self.whole.is_empty() {
            let at = from - self.start();
            return match usize::try_from(at).ok().and_then(|a| self.whole.get(a..a + n)) {
                Some(x) => Cow::Borrowed(x),
                None => (0..n as i64).map(|i| usize::try_from(at + i).ok().and_then(|k| self.whole.get(k)).copied().unwrap_or(0.0)).collect(),
            };
        }
        (0..n as i64).map(|i| {
            usize::try_from(from + i - self.start()).ok().filter(|k| *k < len).and_then(|k| self.pieces[k / self.piece].get().map(|p| f32::from_bits(p[k % self.piece].load(Ordering::Relaxed)))).unwrap_or(0.0)
        }).collect()
    }
}

/// A stretch of a mic around one drum's hardest hit, for drawing: [`EXCERPT_PRE_MS`] before it
/// and [`EXCERPT_POST_MS`] after.
#[derive(Debug, Clone, PartialEq)]
pub struct Excerpt {
    pub drum: String,
    pub rate: f32,
    pub audio: Vec<f32>,
}

pub const EXCERPT_PRE_MS: f32 = 60.0;
pub const EXCERPT_POST_MS: f32 = 90.0;

/// A drum's whole track, to draw: its loudest every [`PEAK_S`], from `from` s into the song.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Picture {
    pub from: f64,
    pub peaks: Vec<f32>,
}

pub const PEAK_S: f64 = 1e-3;

impl Picture {
    /// Of `x`, which starts `from` samples into the song.
    pub fn new(x: &[f32], from: i64, rate: f32) -> Self {
        // (A step is no whole number of samples at 44.1 kHz: each begins where it does.)
        let at = |k: usize| ((k as f64 * PEAK_S * f64::from(rate)) as usize).min(x.len());
        let n = (x.len() as f64 / (PEAK_S * f64::from(rate))) as usize;
        Self { from: from as f64 / f64::from(rate), peaks: (0..n).map(|k| x[at(k)..at(k + 1)].iter().fold(0.0f32, |m, v| m.max(v.abs()))).collect() }
    }
}

/// One instance, as the others and every editor see it. Its locks are never taken by the audio
/// thread.
pub struct Member {
    pub kit: &'static Kit,
    mic: Mutex<Mic>,
    name: Mutex<String>,
    excerpts: Mutex<Arc<Vec<Excerpt>>>,
    picture: Mutex<Arc<Picture>>,
    /// Where the song is, s (bits; NaN: it does not play).
    pub playing_at: AtomicU64,
    pub rate: AtomicF32,
    /// To the audio thread: what the mic goes through, and what to record into.
    pub kernel: Handover<KernelSet>,
    /// The same without latency: 1 + the shift, ms; negative: turned over.
    pub direct: AtomicF32,
    pub recording: Handover<Arc<Recording>>,
    /// And the gain over the song that leaves a drum its own hits (`None`: none).
    pub gain: Handover<Option<SongGain>>,
    /// Its track's items and the way to the main thread, in a host that gives them.
    items: Mutex<Option<Arc<dyn Items>>>,
    on_main: Mutex<Option<OnMain>>,
    /// The project it is in ([`Items::project`]).
    project: AtomicUsize,
    /// What its track plays now, as last looked at, and the project's edits then.
    now: Mutex<Option<Arc<Vec<Piece>>>>,
    edits: Mutex<Option<i32>>,
    /// The host is about to hear that there is something to save.
    telling: AtomicBool,
    /// Its instance was removed: whoever still holds it lets it go.
    gone: AtomicBool,
}

impl Member {
    pub fn new(kit: &'static Kit) -> Self {
        Self { kit, mic: Mutex::default(), name: Mutex::default(), excerpts: Mutex::default(), picture: Mutex::default(), playing_at: AtomicU64::new(f64::NAN.to_bits()), gain: Handover::new(), rate: AtomicF32::new(48_000.0), kernel: Handover::new(), direct: AtomicF32::new(1.0), recording: Handover::new(), items: Mutex::default(), on_main: Mutex::default(), project: AtomicUsize::new(0), now: Mutex::default(), edits: Mutex::default(), telling: AtomicBool::new(false), gone: AtomicBool::new(false) }
    }

    pub fn mic(&self) -> Mic {
        lock(&self.mic).clone()
    }

    /// Changes the mic's settings; the audio thread gets what they come to, and the host hears
    /// that the project has something to save.
    pub fn set(self: &Arc<Self>, change: impl FnOnce(&mut Mic)) {
        if self.put(change) {
            self.tell();
        }
    }

    /// None of this is a parameter, so the host would close the project without asking.
    fn tell(self: &Arc<Self>) {
        let Some(on_main) = lock(&self.on_main).clone() else { return };
        if !self.telling.swap(true, Ordering::AcqRel) {
            let me = Arc::downgrade(self);
            on_main(Box::new(move || {
                let Some(me) = me.upgrade() else { return };
                me.telling.store(false, Ordering::Release);
                if let Some(i) = me.items().filter(|i| i.on_main()) {
                    i.changed();
                }
            }));
        }
    }

    /// Whether `change` changed anything.
    fn put(&self, change: impl FnOnce(&mut Mic)) -> bool {
        let mut mic = lock(&self.mic);
        let was = mic.clone();
        change(&mut mic);
        if *mic != was {
            // (Sent under the lock: the last to change it is the last to send.)
            let rate = self.rate.load();
            if (mic.shift_ms, mic.inverted, mic.turned, &mic.phase) != (was.shift_ms, was.inverted, was.turned, &was.phase) {
                self.kernel.send(mic.kernel_set(rate));
                self.direct.store(mic.direct());
            }
            if mic.cut != was.cut || mic.read != was.read {
                self.gain.send(Box::new(self.gain_of(&mic, rate)));
            }
            drop(mic);
            self.kit.changed();
            return true;
        }
        false
    }

    /// Where what was read is now; `None`: not known, so it is where it was.
    fn segs_of(&self, mic: &Mic) -> Option<Vec<Seg>> {
        let now = lock(&self.now).clone()?;
        (!mic.read.is_empty()).then(|| follow(&mic.read, &now))
    }

    pub fn segs(&self) -> Option<Vec<Seg>> {
        self.segs_of(&lock(&self.mic))
    }

    fn gain_of(&self, mic: &Mic, rate: f32) -> Option<SongGain> {
        if !mic.cut.acts() {
            return None;
        }
        mic.cut.gain_along(rate, self.segs_of(mic).as_deref())
    }

    /// Looks where the track's items are, and takes the cut along. Main thread; elsewhere it does
    /// nothing.
    pub fn look(&self) {
        let Some(items) = self.items().filter(|i| i.on_main()) else { return };
        items.plays_at(self.rate.load() as u32);
        let edits = items.edits();
        let Some(new) = items.layout() else { return };
        *lock(&self.edits) = edits;
        {
            let mut now = lock(&self.now);
            if now.as_ref().is_some_and(|n| **n == new) {
                return;
            }
            *now = Some(Arc::new(new));
        }
        // (Sent under the lock, as in `put`.)
        let mic = lock(&self.mic);
        if mic.cut.acts() && !mic.read.is_empty() {
            self.gain.send(Box::new(self.gain_of(&mic, self.rate.load())));
        }
        drop(mic);
        self.kit.changed();
    }

    /// [`Self::look`], if the project was edited since. (`anyway`: a script may not count as one.)
    fn look_again(&self, anyway: bool) {
        let Some(edits) = self.items().filter(|i| i.on_main()).map(|i| i.edits()) else { return };
        if anyway || edits.is_none() || edits != *lock(&self.edits) {
            self.look();
        }
    }

    /// The kernel and the gain for a new rate; what was on its way is out of date. Not on the
    /// audio thread.
    pub fn prepare(&self, rate: f32) -> (Box<KernelSet>, Box<Option<SongGain>>) {
        let mic = lock(&self.mic);
        self.rate.store(rate);
        drop(self.kernel.take());
        drop(self.gain.take());
        self.direct.store(mic.direct());
        (mic.kernel_set(rate), Box::new(self.gain_of(&mic, rate)))
    }

    pub fn name(&self) -> String {
        lock(&self.name).clone()
    }

    pub fn set_name(&self, name: &str) {
        name.clone_into(&mut lock(&self.name));
        self.look_up_project();
        self.kit.changed();
    }

    /// What the host gives, from its first call to its last (main thread).
    pub fn set_host(&self, items: Option<Arc<dyn Items>>, on_main: Option<OnMain>) {
        *lock(&self.items) = items;
        let there = on_main.is_some();
        *lock(&self.on_main) = on_main;
        self.look_up_project();
        if there {
            self.look();
            self.kit.keep_looking();
        }
    }

    /// (Off the main thread, or while the host does not know: what was known stays.)
    fn look_up_project(&self) {
        if let Some(p) = self.items().filter(|i| i.on_main()).map(|i| i.project()).filter(|p| *p != 0) {
            self.project.store(p, Ordering::Release);
        }
    }

    /// Whether the two are in one project, as far as the host says. (Every open project's
    /// instances are in one list.)
    fn is_with(&self, other: &Self) -> bool {
        let (a, b) = (self.project.load(Ordering::Acquire), other.project.load(Ordering::Acquire));
        a == b || a == 0 || b == 0
    }

    /// The instance goes. (An open editor holds its mics, so the list alone would not notice.)
    pub fn leave(&self) {
        self.gone.store(true, Ordering::Release);
        self.kit.changed();
    }

    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    /// Whether ALIGN reads the project from here, rather than listening.
    pub fn reads_items(&self) -> bool {
        lock(&self.items).is_some() && lock(&self.on_main).is_some()
    }

    fn items(&self) -> Option<Arc<dyn Items>> {
        lock(&self.items).clone()
    }

    pub fn excerpts(&self) -> Arc<Vec<Excerpt>> {
        lock(&self.excerpts).clone()
    }

    pub fn set_picture(&self, picture: Arc<Picture>) {
        *lock(&self.picture) = picture;
        self.kit.changed();
    }

    pub fn picture(&self) -> Arc<Picture> {
        lock(&self.picture).clone()
    }

    pub fn save(&self) -> String {
        serde_json::to_string(&*lock(&self.mic)).unwrap_or_default()
    }

    pub fn load(&self, json: &str) {
        let mic = serde_json::from_str::<Mic>(json).unwrap_or_default().checked();
        // (The project's own words: nothing new to save.)
        self.put(|m| *m = mic);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Idle,
    /// Armed; the song does not play.
    Waiting,
    Listening,
    /// Reading the project.
    Reading,
    Working,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Progress {
    pub stage: Stage,
    /// Heard so far, s.
    pub seconds: f32,
    /// Read so far, of 1.
    pub read: f32,
    /// How the last run ended, for the editor to say.
    pub said: &'static str,
    /// The close mics whose place is sure so far, and all there are.
    pub sure: usize,
    pub of: usize,
}

type Step = Vec<(Weak<Member>, Mic)>;

pub struct Kit {
    pub members: Registry<Member>,
    version: AtomicU64,
    progress: Mutex<Progress>,
    /// The run under way; storing `true` ends it.
    run: Mutex<Option<Arc<AtomicBool>>>,
    /// Every mic as recorded, to compare (never in a render).
    pub as_recorded: AtomicBool,
    undo: Mutex<(Vec<Step>, Vec<Step>)>,
    /// Someone looks where the items are.
    looking: Mutex<bool>,
}

impl Default for Kit {
    fn default() -> Self {
        Self::new()
    }
}

const LOOK_EVERY: Duration = Duration::from_millis(200);
/// Before the first look, s, and the least heard before it may end by itself.
const FIRST_LOOK_S: f32 = 5.0;
const ENOUGH_S: f32 = 10.0;
/// Armed and nothing plays for this long: forgotten.
const PATIENCE: Duration = Duration::from_secs(600);

impl Kit {
    pub const fn new() -> Self {
        Self {
            members: Registry::new(),
            version: AtomicU64::new(0),
            progress: Mutex::new(Progress { stage: Stage::Idle, seconds: 0.0, read: 0.0, said: "", sure: 0, of: 0 }),
            run: Mutex::new(None),
            as_recorded: AtomicBool::new(false),
            undo: Mutex::new((Vec::new(), Vec::new())),
            looking: Mutex::new(false),
        }
    }

    /// Follows the items of every mic from now on, until none is left: a look on the main thread
    /// every [`LOOK_EVERY`], which asks no more than whether anything was edited.
    fn keep_looking(&'static self) {
        let mut looking = lock(&self.looking);
        if *looking {
            return;
        }
        *looking = mite_core::background::spawn("mite-kit-items", move || {
            // (Lit while a look is on its way; one that is thrown away puts it out too.)
            struct OnItsWay(Arc<AtomicBool>);
            impl Drop for OnItsWay {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let on_its_way = Arc::new(AtomicBool::new(false));
            for turn in 0usize.. {
                std::thread::sleep(LOOK_EVERY);
                let ways: Vec<OnMain> = self.members.all().iter().filter(|m| !m.is_gone()).filter_map(|m| lock(&m.on_main).clone()).collect();
                if ways.is_empty() {
                    let mut looking = lock(&self.looking);
                    // (One may have come just now.)
                    if self.members.all().iter().all(|m| lock(&m.on_main).is_none()) {
                        *looking = false;
                        return;
                    }
                    continue;
                }
                if on_its_way.swap(true, Ordering::AcqRel) {
                    continue;
                }
                let guard = OnItsWay(on_its_way.clone());
                ways[turn % ways.len()](Box::new(move || {
                    let _guard = guard;
                    self.members.all().iter().filter(|m| !m.is_gone()).for_each(|m| m.look_again(turn % 10 == 0));
                }));
            }
        });
    }

    /// What the edits since ALIGN ask of the user, if anything.
    pub fn asks(&self, me: &Arc<Member>) -> Option<String> {
        let mics: Vec<(Arc<Member>, Is, Vec<Seg>)> = self.mics(me).into_iter().filter(|(_, is)| *is != Is::Leave).filter_map(|(m, is)| m.segs().map(|s| (m, is, s))).collect();
        let (refs, closes): (Vec<_>, Vec<_>) = mics.iter().partition(|m| m.1 == Is::Reference);
        let alone: Vec<&&(Arc<Member>, Is, Vec<Seg>)> = closes.iter().filter(|c| refs.iter().any(|r| apart(&c.2, &r.2))).collect();
        // (All of them against the reference: it is the reference that moved.)
        let who = if alone.len() > 1 && alone.len() == closes.len() { refs.first() } else { alone.first().copied() };
        if let Some((m, ..)) = who {
            let name: String = m.name().chars().take(24).collect();
            return Some(format!("{} moved without the others: press Align", if name.is_empty() { "A mic" } else { &name }));
        }
        let new = closes.iter().any(|(m, is, s)| is.is_drum() && m.mic().cut.acts() && unread(s) > 0.05);
        new.then(|| "Some of this is new or changed since Align, and not cut: press Align".to_owned())
    }

    pub fn changed(&self) {
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn progress(&self) -> Progress {
        lock(&self.progress).clone()
    }

    fn say(&self, p: Progress) {
        *lock(&self.progress) = p;
        self.changed();
    }

    /// `me` and every other mic, with what each is: the reference first, then drum by drum.
    pub fn mics(&self, me: &Arc<Member>) -> Vec<(Arc<Member>, Is)> {
        let mut all: Vec<Arc<Member>> = std::iter::once(me.clone()).chain(self.members.others(me).into_iter().map(|(_, m)| m).filter(|m| !m.is_gone() && m.is_with(me))).collect();
        // (By name, then by number: the order must not depend on who asks.)
        all.sort_by_cached_key(|m| (m.name(), self.members.number(m)));
        let is = resolve(&all.iter().map(|m| (m.mic().role, m.name())).collect::<Vec<_>>());
        let mut out: Vec<(Arc<Member>, Is)> = all.into_iter().zip(is).collect();
        out.sort_by(|a, b| a.1.order().cmp(&b.1.order()));
        out
    }

    /// Remembers every mic as it is, before a change by hand or by a run.
    pub fn mark(&self, me: &Arc<Member>) {
        let mut u = lock(&self.undo);
        u.0.push(self.all(me));
        if u.0.len() > 100 {
            u.0.remove(0);
        }
        u.1.clear();
    }

    fn all(&self, me: &Arc<Member>) -> Step {
        self.mics(me).iter().map(|(m, _)| (Arc::downgrade(m), m.mic())).collect()
    }

    pub fn undo(&self, me: &Arc<Member>, redo: bool) {
        let now = self.all(me);
        let step = {
            let mut u = lock(&self.undo);
            let (from, to) = { let (a, b) = &mut *u; if redo { (b, a) } else { (a, b) } };
            loop {
                // (Another project's steps wait for it.)
                let here = |s: &Step| s.iter().any(|(m, _)| m.upgrade().is_some_and(|m| m.is_with(me)));
                let Some(k) = from.iter().rposition(here) else { return };
                let step = from.remove(k);
                // (A click that changed nothing is no step.)
                if step.iter().any(|(m, mic)| m.upgrade().is_some_and(|m| m.mic() != *mic)) {
                    to.push(now);
                    break step;
                }
            }
        };
        for (m, mic) in step {
            if let Some(m) = m.upgrade() {
                m.set(|x| *x = mic);
            }
        }
    }

    pub fn running(&self) -> bool {
        lock(&self.run).is_some()
    }

    /// ALIGN: reads or listens to every mic, or ends the run under way (one that listens uses what
    /// it has heard).
    pub fn align(&'static self, me: &Arc<Member>) {
        let mut run = lock(&self.run);
        if let Some(stop) = &*run {
            stop.store(true, Ordering::Release);
            return;
        }
        let mics = self.mics(me);
        let closes = mics.iter().filter(|(_, is)| matches!(is, Is::Close(_))).count();
        let idle = |said| Progress { said, ..Progress::default() };
        if !mics.iter().any(|(_, is)| *is == Is::Reference) {
            self.say(idle("No reference yet: say which track is the overheads"));
            return;
        }
        if closes == 0 {
            self.say(idle("No close mics yet: put Mite Kit on them too, or say what each is"));
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        // (Only where every mic asked can be read: one that listens and one that reads do not meet.)
        let on_main = lock(&me.on_main).clone().filter(|_| mics.iter().all(|(m, is)| *is == Is::Leave || lock(&m.items).is_some()));
        *lock(&self.progress) = Progress { stage: if on_main.is_some() { Stage::Reading } else { Stage::Waiting }, of: closes, ..Progress::default() };
        let mics: Vec<(Weak<Member>, Is)> = mics.into_iter().map(|(m, is)| (Arc::downgrade(&m), is)).collect();
        if mite_core::background::spawn("mite-kit", { let stop = stop.clone(); move || self.run_to_its_end(mics, on_main, &stop) }) {
            *run = Some(stop);
        } else {
            *lock(&self.progress) = Progress::default();
        }
        drop(run);
        self.changed();
    }

    /// ALIGN asked for from outside, with the kit's other instances perhaps still on their way.
    pub fn align_when_met(&'static self, me: &Arc<Member>) {
        let me = Arc::downgrade(me);
        mite_core::background::spawn("mite-kit-meet", move || {
            let mut met = 0;
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(250));
                let Some(me) = me.upgrade() else { return };
                let mics = self.mics(&me);
                let whole = mics.iter().any(|m| m.1 == Is::Reference) && mics.iter().any(|m| matches!(m.1, Is::Close(_)));
                if whole && mics.len() == met {
                    if !self.running() {
                        self.align(&me);
                    }
                    return;
                }
                met = mics.len();
            }
        });
    }

    /// (A run that breaks must not leave ALIGN lit for good.)
    fn run_to_its_end(&'static self, mics: Vec<(Weak<Member>, Is)>, on_main: Option<OnMain>, stop: &AtomicBool) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(mics, on_main, stop))).is_err() {
            *lock(&self.run) = None;
            self.say(Progress { said: "Something went wrong here: press Align again", ..Progress::default() });
        }
    }

    /// The worker of one run.
    fn run(&'static self, mics: Vec<(Weak<Member>, Is)>, on_main: Option<OnMain>, stop: &AtomicBool) {
        if let Some(on_main) = on_main {
            let takes = self.read_project(&mics, &on_main, stop);
            for (m, _) in &mics {
                let m = m.clone();
                on_main(Box::new(move || if let Some(i) = m.upgrade().and_then(|m| m.items()) { i.close() }));
            }
            let stopped = stop.load(Ordering::Acquire);
            if takes.is_some() || stopped {
                let of = mics.iter().filter(|(_, is)| matches!(is, Is::Close(_))).count();
                self.say(Progress { stage: Stage::Working, read: 1.0, of, ..Progress::default() });
                let said = takes.as_ref().filter(|_| !stopped).map_or("", |t| self.finish(t, true));
                self.end(&mics, of, said);
                return;
            }
        }
        let takes: Vec<Take> = mics.into_iter().filter_map(|(member, is)| {
            let m = member.upgrade()?;
            let rec = Arc::new(Recording::new(m.rate.load()));
            m.recording.send(Box::new(rec.clone()));
            let layout = lock(&m.now).as_deref().cloned();
            Some(Take { member, is, rec, layout })
        }).collect();
        let of = takes.iter().filter(|t| matches!(t.is, Is::Close(_))).count();
        self.say(Progress { stage: Stage::Waiting, of, ..Progress::default() });
        self.listen(&takes, stop);
    }

    /// Every mic's items, the song from the first close mic's to the last's. `None`: stopped, or
    /// the project cannot be read here.
    fn read_project(&self, mics: &[(Weak<Member>, Is)], on_main: &OnMain, stop: &AtomicBool) -> Option<Vec<Take>> {
        let rate = mics.iter().find(|(_, is)| *is == Is::Reference)?.0.upgrade()?.rate.load();
        // One mic asked something on the main thread, when it gets to it.
        fn ask<R: Send + 'static>(on_main: &OnMain, stop: &AtomicBool, m: &Weak<Member>, f: impl FnOnce(&dyn Items) -> Option<R> + Send + 'static) -> Option<R> {
            let (tx, rx) = mpsc::channel();
            let m = m.clone();
            on_main(Box::new(move || {
                let items = m.upgrade().and_then(|m| m.items()).filter(|i| i.on_main());
                let _ = tx.send(items.and_then(|i| f(&*i)));
            }));
            let asked = Instant::now();
            loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(answer) => return answer,
                    Err(mpsc::RecvTimeoutError::Timeout) if !stop.load(Ordering::Acquire) && asked.elapsed() < MAIN_PATIENCE => {}
                    Err(_) => return None,
                }
            }
        }
        let asked: Vec<&(Weak<Member>, Is)> = mics.iter().filter(|(_, is)| *is != Is::Leave).collect();
        let mut rates: Vec<u32> = Vec::new();
        for (m, _) in &asked {
            let plays_at = m.upgrade().map_or(0, |m| m.rate.load() as u32);
            rates.extend(ask(on_main, stop, m, move |i| { i.plays_at(plays_at); Some(i.file_rate()) })?.filter(|r| FILE_RATES.contains(r)));
        }
        // What most of them are at.
        let many = |r: u32| rates.iter().filter(|x| **x == r).count();
        let rate = rates.iter().copied().max_by_key(|r| (many(*r), *r)).map_or(rate, |r| r as f32);
        let mut spans = Vec::new();
        for (m, _) in &asked {
            // (A track without items is no failure: it has nothing to say.)
            spans.push(ask(on_main, stop, m, move |i| Some(i.span(rate as u32)))?);
        }
        let song = |k: usize| spans[k].map(|(a, b)| ((a * f64::from(rate)).floor() as i64, (b * f64::from(rate)).ceil() as i64));
        let close = || (0..asked.len()).filter(|k| asked[*k].1 != Is::Reference).filter_map(song);
        let (from, to) = (close().map(|s| s.0).min()?, close().map(|s| s.1).max()?);
        let n = usize::try_from(to - from).ok()?.min(MOST_SAMPLES / asked.len());
        let mut takes = Vec::new();
        for (k, (m, is)) in asked.iter().enumerate() {
            let mut whole = Vec::with_capacity(n);
            let mut layout = None;
            while spans[k].is_some() && whole.len() < n {
                let (at, left) = (from + whole.len() as i64, n - whole.len());
                // (Its items at the very moment the reader takes them.)
                let first = whole.is_empty();
                let (items, part) = ask(on_main, stop, m, move |i| Some((if first { i.layout() } else { None }, i.read(at, rate as u32, left, READ_BUDGET)?))).filter(|p| !p.1.is_empty())?;
                if first {
                    layout = items;
                }
                whole.extend(part);
                let read = (k as f32 + whole.len() as f32 / n as f32) / asked.len() as f32;
                let read = (read * 100.0).floor() / 100.0;
                if self.progress().read != read {
                    self.say(Progress { stage: Stage::Reading, read, of: asked.len() - 1, ..Progress::default() });
                }
            }
            takes.push(Take { member: m.clone(), is: is.clone(), rec: Arc::new(Recording::read_already(rate, from, whole)), layout });
        }
        Some(takes)
    }

    fn end(&self, mics: &[(Weak<Member>, Is)], of: usize, said: &'static str) {
        *lock(&self.run) = None;
        let done = mics.iter().filter_map(|(m, _)| m.upgrade()).filter(|m| m.mic().found.is_some_and(|f| f.sure)).count();
        self.say(Progress { stage: Stage::Idle, said, sure: done, of, ..Progress::default() });
    }

    /// Hears every mic while the song plays.
    fn listen(&'static self, takes: &[Take], stop: &AtomicBool) {
        let armed = Instant::now();
        let of = takes.iter().filter(|t| matches!(t.is, Is::Close(_))).count();
        let (mut next_look, mut sure) = (FIRST_LOOK_S, 0);
        let mut said = "";
        loop {
            std::thread::sleep(Duration::from_millis(30));
            if takes.iter().all(|t| t.member.strong_count() == 0) {
                break;
            }
            takes.iter().filter(|t| !t.rec.has_ended()).for_each(|t| t.rec.reserve());
            let heard: Vec<&Take> = takes.iter().filter(|t| !t.rec.is_empty()).collect();
            let seconds = heard.iter().map(|t| t.rec.len() as f32 / t.rec.rate).fold(0.0, f32::max);
            let over = !heard.is_empty() && heard.iter().all(|t| t.rec.has_ended());
            let stopped = stop.load(Ordering::Acquire);
            if heard.is_empty() {
                if stopped || armed.elapsed() > PATIENCE {
                    said = "Nothing played: press Align, then play the song";
                    break;
                }
                continue;
            }
            if over || stopped {
                self.say(Progress { stage: Stage::Working, seconds, sure, of, ..Progress::default() });
                // (Those still a block behind the others.)
                std::thread::sleep(Duration::from_millis(60));
                said = self.finish(takes, false);
                break;
            }
            if seconds >= next_look {
                sure = work_out(takes).iter().zip(takes).filter(|(p, t)| matches!(t.is, Is::Close(_)) && p.as_ref().is_some_and(|p| p.sure)).count();
                if sure == of && seconds >= ENOUGH_S {
                    self.say(Progress { stage: Stage::Working, seconds, sure, of, ..Progress::default() });
                    said = self.finish(takes, false);
                    break;
                }
                // Each look costs what has been heard; they come further apart.
                next_look = seconds + (seconds * 0.25).max(3.0);
            }
            let now = Progress { stage: Stage::Listening, seconds: seconds.floor(), sure, of, ..Progress::default() };
            if self.progress() != now {
                self.say(now);
            }
        }
        // The recorders still armed let go.
        takes.iter().for_each(|t| t.rec.ended.store(true, Ordering::Release));
        self.end(&takes.iter().map(|t| (t.member.clone(), t.is.clone())).collect::<Vec<_>>(), of, said);
    }

    /// Works the places out and puts every sure mic there. Says how it went.
    fn finish(&self, takes: &[Take], whole_song: bool) -> &'static str {
        // (The two do not need each other.)
        let (places, struck) = std::thread::scope(|s| {
            let struck = whole_song.then(|| s.spawn(|| find_strikes(takes)));
            (work_out(takes), struck.and_then(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))))
        });
        let Some(first) = takes.iter().find_map(|t| t.member.upgrade()) else { return "" };
        if places.iter().all(Option::is_none) {
            return if whole_song { "The reference's track has nothing on it" } else { "The reference was not heard: does it play, at the same sample rate?" };
        }
        self.mark(&first);
        let mut open = 0;
        for (t, p) in takes.iter().zip(&places) {
            let (Some(m), Some(p), Is::Close(_)) = (t.member.upgrade(), p, &t.is) else { continue };
            // Not struck at all: what is known of it stays.
            if p.hits == 0 {
                continue;
            }
            m.set(|mic| {
                let found = Found { shift_ms: (p.shift * 1e3) as f32, inverted: p.inverted, phase: p.phase.clone(), sure: p.sure, hits: p.hits };
                // An unsure answer does not unseat a sure one.
                if found.sure || !mic.found.as_ref().is_some_and(|f| f.sure) {
                    mic.found = Some(found);
                    if p.sure {
                        mic.take_found();
                    }
                }
            });
            open += usize::from(!m.mic().found.is_some_and(|f| f.sure));
        }
        self.keep_excerpts(takes, &places);
        if let Some(struck) = &struck {
            self.cut_drums(struck);
        }
        // (A cut that was not found anew stays in the order it was found in.)
        for t in takes.iter().filter(|t| !t.rec.is_empty()) {
            if let (Some(m), Some(l)) = (t.member.upgrade(), &t.layout) {
                m.set(|mic| if !mic.cut.ready() { mic.read.clone_from(l) });
            }
        }
        if open == 0 { "Every mic is in its place" } else if whole_song { "Not every mic is sure: the amber ones are for you to take or leave" } else { "Not every mic is sure: play a part where each drum is struck often" }
    }

    /// Every drum's mics get its hits, and one cut: the first's that has one. (One Mite Kit may
    /// have come to a drum already cut.)
    fn cut_drums(&self, struck: &Struck<'_>) {
        let drums = struck.heard.iter().filter_map(|h| h.2).max().map_or(0, |d| d + 1);
        let cuts: Vec<Option<Cut>> = (0..drums).map(|d| {
            let its: Vec<Cut> = struck.heard.iter().filter(|h| h.2 == Some(d)).filter_map(|h| Some((h.0.member.upgrade()?.mic(), h.0.layout.as_ref()))).map(|(mut mic, now)| {
                let segs = now.filter(|_| !mic.read.is_empty()).map(|now| follow(&mic.read, now));
                mic.cut.go_along(segs.as_deref());
                mic.cut
            }).collect();
            its.iter().find(|c| c.ready()).or(its.first()).cloned()
        }).collect();
        for (t, x, drum) in &struck.heard {
            let (Some(m), Some(drum)) = (t.member.upgrade(), drum) else { continue };
            m.set_picture(Arc::new(Picture::new(x, struck.from, struck.rate)));
            m.set(|mic| {
                if let Some(cut) = &cuts[*drum] {
                    mic.cut.clone_from(cut);
                }
                mic.read = t.layout.clone().unwrap_or_default();
                mic.cut.found(&struck.found, x, *drum, t.is.is_tom(), struck.from, struck.rate);
            });
        }
        self.changed();
    }

    fn keep_excerpts(&self, takes: &[Take], places: &[Option<align::Placement>]) {
        let from = overlap(takes).map_or(0, |(from, _)| from);
        let mut hits: Vec<(String, i64)> = Vec::new();
        for (t, p) in takes.iter().zip(places) {
            if let (Is::Close(d), Some(at)) = (&t.is, p.as_ref().and_then(|p| p.strongest)) {
                if hits.iter().all(|(h, _)| h != d) {
                    hits.push((d.clone(), from + at as i64));
                }
            }
        }
        for t in takes {
            let Some(m) = t.member.upgrade() else { continue };
            let samples = |ms: f32| (ms * 1e-3 * t.rec.rate) as usize;
            let (pre, n) = (samples(EXCERPT_PRE_MS), samples(EXCERPT_PRE_MS + EXCERPT_POST_MS));
            let mut new: Vec<Excerpt> = hits.iter().map(|(d, at)| Excerpt { drum: d.clone(), rate: t.rec.rate, audio: t.rec.read(at - pre as i64, n).into_owned() }).collect();
            // A drum not struck this time keeps its picture.
            let mut kept = lock(&m.excerpts);
            new.extend(kept.iter().filter(|e| hits.iter().all(|(d, _)| *d != e.drum)).cloned());
            *kept = Arc::new(new);
        }
        self.changed();
    }
}

/// Which drum each hit of the song was, for the cuts: with every mic's audio and drum.
struct Struck<'a> {
    heard: Vec<(&'a Take, Cow<'a, [f32]>, Option<usize>)>,
    found: strikes::Heard,
    from: i64,
    rate: f32,
}

/// Tells every drum's own hits from the rest of the kit's, over the whole song. (Only where the
/// song was read: what was merely heard ends somewhere, and so would the drum.) `None`: no drums.
fn find_strikes(takes: &[Take]) -> Option<Struck<'_>> {
    let (Some((from, n)), Some(rate)) = (overlap(takes), rate(takes)) else { return None };
    let mut drums: Vec<&str> = Vec::new();
    let mut heard = Vec::new();
    for t in takes.iter().filter(|t| t.is != Is::Leave && !t.rec.is_empty() && t.rec.rate == rate) {
        // ("Other" is no one drum: it helps to tell, like an overhead.)
        let drum = if let (true, Is::Close(d)) = (t.is.is_drum(), &t.is) {
            Some(drums.iter().position(|x| x == d).unwrap_or_else(|| { drums.push(d); drums.len() - 1 }))
        } else {
            None
        };
        heard.push((t, t.rec.read(from, n), drum));
    }
    if drums.is_empty() {
        return None;
    }
    // (A sidestick sounds nothing like the drum struck full.)
    let snare: Vec<usize> = drums.iter().position(|d| *d == "Snare").into_iter().collect();
    let mics: Vec<strikes::Mic<'_>> = heard.iter().map(|(_, x, drum)| strikes::Mic { audio: x, drum: *drum }).collect();
    let found = strikes::listen(&mics, drums.len(), &snare, rate, &|| false);
    Some(Struck { heard, found, from, rate })
}

struct Take {
    member: Weak<Member>,
    is: Is,
    rec: Arc<Recording>,
    /// What the track played then.
    layout: Option<Vec<Piece>>,
}

/// The rate the reference was heard at.
fn rate(takes: &[Take]) -> Option<f32> {
    takes.iter().find(|t| t.is == Is::Reference && !t.rec.is_empty()).map(|t| t.rec.rate)
}

/// The stretch of the song every mic heard: from, samples.
fn overlap(takes: &[Take]) -> Option<(i64, usize)> {
    let rate = rate(takes)?;
    let heard = || takes.iter().filter(|t| !t.rec.is_empty() && t.rec.rate == rate);
    let from = heard().map(|t| t.rec.start()).max()?;
    let to = heard().map(|t| t.rec.start() + t.rec.len() as i64).min()?;
    usize::try_from(to - from).ok().filter(|n| *n > 0).map(|n| (from, n))
}

/// Each mic's place; `None` for one that was not heard with the reference.
fn work_out(takes: &[Take]) -> Vec<Option<align::Placement>> {
    let (Some((from, n)), Some(rate)) = (overlap(takes), rate(takes)) else { return takes.iter().map(|_| None).collect() };
    let mut drums: Vec<&str> = Vec::new();
    let mut heard = Vec::new();
    for (i, t) in takes.iter().enumerate().filter(|(_, t)| !t.rec.is_empty() && t.rec.rate == rate) {
        let role = match &t.is {
            Is::Reference => align::Role::Reference,
            Is::Leave => align::Role::Stay,
            Is::Close(d) => {
                // (Two of "Other" are two sources.)
                let k = drums.iter().position(|x| x == d && t.is.is_drum()).unwrap_or_else(|| {
                    drums.push(d);
                    drums.len() - 1
                });
                align::Role::Close(k)
            }
        };
        // (Nobody asks a mic that stays: its audio is not needed.)
        heard.push((i, if role == align::Role::Stay { Cow::default() } else { t.rec.read(from, n) }, role));
    }
    let tracks: Vec<(&[f32], align::Role)> = heard.iter().map(|(_, x, r)| (&**x, *r)).collect();
    let mut out: Vec<Option<align::Placement>> = takes.iter().map(|_| None).collect();
    for ((i, ..), p) in heard.iter().zip(align::solve(&tracks, f64::from(rate))) {
        out[*i] = Some(p);
    }
    out
}
