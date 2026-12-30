//! The mics that belong together: every Mite Align in the process, their places, and the one job
//! that listens to all of them and works the places out.
//!
//! ALIGN arms a recorder in every instance; each writes what it hears against the song's
//! position, so the takes line up whatever order the host runs the tracks in. A worker hands out
//! the memory, looks at what there is while the song plays, and ends when every mic is sure,
//! the song stops, or ALIGN is pressed again. Only a sure answer is applied; an unsure one is
//! kept beside it, for the user to take or leave.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use mite_core::handover::Handover;
use mite_core::{AtomicF32, Registry};
use mite_dsp::align::{self, POINTS};
use mite_dsp::conv::{KernelLayout, KernelSet};
use serde::{Deserialize, Serialize};

use crate::dsp::{block_len, centre, kernel_len, MAX_SHIFT_MS};
use crate::roles::{resolve, Is, Role};

/// Every Mite Align in the process.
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
}

impl Default for Mic {
    fn default() -> Self {
        Self { role: Role::Auto, shift_ms: 0.0, inverted: false, turned: true, phase: Vec::new(), found: None }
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

    pub fn kernel_set(&self, rate: f32) -> Box<KernelSet> {
        Box::new(KernelSet::new(block_len(rate), KernelLayout::Shared, &[self.kernel(rate)], centre(rate)))
    }
}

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
}

impl Recording {
    fn new(rate: f32) -> Self {
        let r = Self { rate, piece: rate as usize * PIECE_S, pieces: std::array::from_fn(|_| OnceLock::new()), start: AtomicI64::new(0), len: AtomicUsize::new(0), ended: AtomicBool::new(false) };
        r.reserve();
        r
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
    fn read(&self, from: i64, n: usize) -> Vec<f32> {
        let len = self.len();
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

/// One instance, as the others and every editor see it. Its locks are never taken by the audio
/// thread.
pub struct Member {
    pub kit: &'static Kit,
    mic: Mutex<Mic>,
    name: Mutex<String>,
    excerpts: Mutex<Arc<Vec<Excerpt>>>,
    pub rate: AtomicF32,
    /// To the audio thread: what the mic goes through, and what to record into.
    pub kernel: Handover<KernelSet>,
    pub recording: Handover<Arc<Recording>>,
}

impl Member {
    pub fn new(kit: &'static Kit) -> Self {
        Self { kit, mic: Mutex::default(), name: Mutex::default(), excerpts: Mutex::default(), rate: AtomicF32::new(48_000.0), kernel: Handover::new(), recording: Handover::new() }
    }

    pub fn mic(&self) -> Mic {
        lock(&self.mic).clone()
    }

    /// Changes the mic's settings; the audio thread gets what they come to.
    pub fn set(&self, change: impl FnOnce(&mut Mic)) {
        let mut mic = lock(&self.mic);
        let was = mic.clone();
        change(&mut mic);
        if *mic != was {
            // (Sent under the lock: the last to change it is the last to send.)
            self.kernel.send(mic.kernel_set(self.rate.load()));
            drop(mic);
            self.kit.changed();
        }
    }

    /// The kernel for a new rate; what was on its way is out of date. Not on the audio thread.
    pub fn prepare(&self, rate: f32) -> Box<KernelSet> {
        let mic = lock(&self.mic);
        self.rate.store(rate);
        drop(self.kernel.take());
        mic.kernel_set(rate)
    }

    pub fn name(&self) -> String {
        lock(&self.name).clone()
    }

    pub fn set_name(&self, name: &str) {
        name.clone_into(&mut lock(&self.name));
        self.kit.changed();
    }

    pub fn excerpts(&self) -> Arc<Vec<Excerpt>> {
        lock(&self.excerpts).clone()
    }

    pub fn save(&self) -> String {
        serde_json::to_string(&*lock(&self.mic)).unwrap_or_default()
    }

    pub fn load(&self, json: &str) {
        let mic = serde_json::from_str::<Mic>(json).unwrap_or_default().checked();
        self.set(|m| *m = mic);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Idle,
    /// Armed; the song does not play.
    Waiting,
    Listening,
    Working,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Progress {
    pub stage: Stage,
    /// Heard so far, s.
    pub seconds: f32,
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
}

impl Default for Kit {
    fn default() -> Self {
        Self::new()
    }
}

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
            progress: Mutex::new(Progress { stage: Stage::Idle, seconds: 0.0, said: "", sure: 0, of: 0 }),
            run: Mutex::new(None),
            as_recorded: AtomicBool::new(false),
            undo: Mutex::new((Vec::new(), Vec::new())),
        }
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
        let mut all: Vec<Arc<Member>> = std::iter::once(me.clone()).chain(self.members.others(me).into_iter().map(|(_, m)| m)).collect();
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
            let Some(step) = from.pop() else { return };
            to.push(now);
            step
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

    /// ALIGN: listens to every mic, or ends the run under way with what it has heard.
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
            self.say(idle("No close mics yet: put Mite Align on them too, or say what each is"));
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let takes: Vec<Take> = mics.into_iter().map(|(m, is)| {
            let rec = Arc::new(Recording::new(m.rate.load()));
            m.recording.send(Box::new(rec.clone()));
            Take { member: Arc::downgrade(&m), is, rec }
        }).collect();
        *lock(&self.progress) = Progress { stage: Stage::Waiting, of: closes, ..Progress::default() };
        if mite_core::background::spawn("mite-align", { let stop = stop.clone(); move || self.listen(&takes, &stop) }) {
            *run = Some(stop);
        } else {
            *lock(&self.progress) = Progress::default();
        }
        drop(run);
        self.changed();
    }

    /// The worker of one run.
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
                self.say(Progress { stage: Stage::Working, seconds, sure, of, said: "" });
                // (Those still a block behind the others.)
                std::thread::sleep(Duration::from_millis(60));
                said = self.finish(takes);
                break;
            }
            if seconds >= next_look {
                sure = work_out(takes).iter().zip(takes).filter(|(p, t)| matches!(t.is, Is::Close(_)) && p.as_ref().is_some_and(|p| p.sure)).count();
                if sure == of && seconds >= ENOUGH_S {
                    self.say(Progress { stage: Stage::Working, seconds, sure, of, said: "" });
                    said = self.finish(takes);
                    break;
                }
                // Each look costs what has been heard; they come further apart.
                next_look = seconds + (seconds * 0.25).max(3.0);
            }
            let now = Progress { stage: Stage::Listening, seconds: seconds.floor(), sure, of, said: "" };
            if self.progress() != now {
                self.say(now);
            }
        }
        // The recorders still armed let go.
        takes.iter().for_each(|t| t.rec.ended.store(true, Ordering::Release));
        *lock(&self.run) = None;
        let done = takes.iter().filter_map(|t| t.member.upgrade()).filter(|m| m.mic().found.is_some_and(|f| f.sure)).count();
        self.say(Progress { stage: Stage::Idle, said, sure: done, of, ..Progress::default() });
    }

    /// Works the places out and puts every sure mic there. Says how it went.
    fn finish(&self, takes: &[Take]) -> &'static str {
        let places = work_out(takes);
        let Some(first) = takes.iter().find_map(|t| t.member.upgrade()) else { return "" };
        if places.iter().all(Option::is_none) {
            return "The reference was not heard: does it play, at the same sample rate?";
        }
        self.mark(&first);
        let mut open = 0;
        for (t, p) in takes.iter().zip(&places) {
            let (Some(m), Some(p), Is::Close(_)) = (t.member.upgrade(), p, &t.is) else { continue };
            open += usize::from(!p.sure);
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
        }
        self.keep_excerpts(takes, &places);
        if open == 0 { "Every mic is in its place" } else { "Not every mic is sure: play a part where each drum is struck often" }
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
            let mut new: Vec<Excerpt> = hits.iter().map(|(d, at)| Excerpt { drum: d.clone(), rate: t.rec.rate, audio: t.rec.read(at - pre as i64, n) }).collect();
            // A drum not struck this time keeps its picture.
            let mut kept = lock(&m.excerpts);
            new.extend(kept.iter().filter(|e| hits.iter().all(|(d, _)| *d != e.drum)).cloned());
            *kept = Arc::new(new);
        }
        self.changed();
    }
}

struct Take {
    member: Weak<Member>,
    is: Is,
    rec: Arc<Recording>,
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
                let k = drums.iter().position(|x| x == d).unwrap_or_else(|| {
                    drums.push(d);
                    drums.len() - 1
                });
                align::Role::Close(k)
            }
        };
        // (Nobody asks a mic that stays: its audio is not needed.)
        heard.push((i, if role == align::Role::Stay { Vec::new() } else { t.rec.read(from, n) }, role));
    }
    let tracks: Vec<(&[f32], align::Role)> = heard.iter().map(|(_, x, r)| (x.as_slice(), *r)).collect();
    let mut out: Vec<Option<align::Placement>> = takes.iter().map(|_| None).collect();
    for ((i, ..), p) in heard.iter().zip(align::solve(&tracks, f64::from(rate))) {
        out[*i] = Some(p);
    }
    out
}
