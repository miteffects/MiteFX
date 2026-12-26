//! Mite Leveler's session: the ARA document as this instance sees it, the reading of each take
//! in it, and what the audio thread plays.
//!
//! - **Tracks:** each region sequence (the host's track) with clips. Its settings are kept in
//!   the modification state of each of its clips, so the project keeps them; so are the edits
//!   by hand, in their own clip's.
//! - **Reading:** `mite_dsp::leveler::analyse` over each whole audio source, once a process
//!   (REAPER binds an editor and a hidden player to a track, and splits of one take share a
//!   source). No setting is in it, so turning a dial only plans the gains again.
//! - **Target:** set by hand, or the loudness the track's voice already has over everything it
//!   plays, all its clips together.
//!
//! The worker thread does all of it; the editor and the audio thread read what it publishes.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use mite_core::Handover;
use mite_dsp::leveler::{Analysis, Edits, MAX_TRIM_DB, Plan, Settings, analyse, loudness_of};
use mite_dsp::resample::SincTable;
use serde::{Deserialize, Serialize};

use crate::dsp::{Rendered, Segment};

/// The target when a track has no voice to take it from, LUFS.
pub const FALLBACK_DB: f32 = -20.0;
/// Undo steps kept.
const UNDO_DEPTH: usize = 100;

/// What the editor shows of a track.
#[derive(Clone, Debug)]
pub struct Track {
    /// Its region sequence.
    pub sequence: u64,
    pub name: String,
    pub settings: Settings,
    /// The loudness its voice has as recorded, LUFS (the automatic target).
    pub auto_db: f32,
    pub clips: Vec<Clip>,
    /// Where its clips play, in song order.
    pub regions: Vec<Region>,
}

impl Track {
    pub fn target_db(&self) -> f32 {
        self.settings.target_db.unwrap_or(self.auto_db)
    }

    pub fn clip(&self, modification: u64) -> Option<&Clip> {
        self.clips.iter().find(|c| c.modification == modification)
    }
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub modification: u64,
    pub take: Arc<Take>,
    pub plan: Arc<Plan>,
}

/// A clip played on the song: from `song_s`, `len_s` long, from `from_s` in its take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub modification: u64,
    pub song_s: f64,
    pub from_s: f64,
    pub len_s: f64,
}

/// An audio source, read.
#[derive(Debug)]
pub struct Take {
    pub analysis: Analysis,
    /// Its waveform: the lowest and highest sample in each [`PEAK_HOP`], and the same coarser
    /// (each level [`PEAK_STEP`] of the one before), so a whole song draws as fast as a word.
    pub peaks: Vec<Vec<(f32, f32)>>,
}

/// Samples per waveform peak, and peaks per coarser peak.
pub const PEAK_HOP: usize = 64;
pub const PEAK_STEP: usize = 8;

fn peaks_of(mid: &[f32], side: Option<&[f32]>) -> Vec<Vec<(f32, f32)>> {
    let span = |c: &[f32]| c.iter().fold((0.0f32, 0.0f32), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    let mut first: Vec<(f32, f32)> = mid.chunks(PEAK_HOP).map(span).collect();
    if let Some(s) = side {
        // The louder channel.
        for (k, p) in first.iter_mut().enumerate() {
            let r = k * PEAK_HOP..((k + 1) * PEAK_HOP).min(mid.len());
            for (m, s) in mid[r.clone()].iter().zip(&s[r]) {
                *p = (p.0.min(m + s).min(m - s), p.1.max(m + s).max(m - s));
            }
        }
    }
    let mut out = vec![first];
    while out.last().is_some_and(|l| l.len() > 256) {
        let next = out[out.len() - 1].chunks(PEAK_STEP).map(|c| c.iter().fold((0.0f32, 0.0f32), |(l, h), p| (l.min(p.0), h.max(p.1)))).collect();
        out.push(next);
    }
    out
}

type TakeSlot = (Weak<Vec<f32>>, Arc<Mutex<Option<Arc<Take>>>>);

/// The takes read, by their audio: shared by every instance in the process, dropped with it.
static TAKES: Mutex<Vec<TakeSlot>> = Mutex::new(Vec::new());

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The reading of `audio`: the first instance to ask makes it, the others wait for it.
fn take_of(s: &Session, audio: &Arc<Vec<f32>>, side: Option<&Arc<Vec<f32>>>, fs: f64) -> Arc<Take> {
    let slot = {
        let mut all = guard(&TAKES);
        all.retain(|(a, _)| a.strong_count() > 0);
        match all.iter().find(|(a, _)| std::ptr::eq(a.as_ptr(), Arc::as_ptr(audio))) {
            Some((_, slot)) => slot.clone(),
            None => {
                let slot = Arc::new(Mutex::new(None));
                all.push((Arc::downgrade(audio), slot.clone()));
                slot
            }
        }
    };
    let mut held = guard(&slot);
    if let Some(t) = &*held {
        return t.clone();
    }
    s.set_status(Status::Listening);
    s.takes_read.fetch_add(1, Ordering::AcqRel);
    let side = side.map(|s| s.as_slice());
    let t = Arc::new(Take { analysis: analyse(audio, side, fs), peaks: peaks_of(audio, side) });
    *held = Some(t.clone());
    t
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    /// Not bound to an ARA document: Mite Leveler needs one (a VST3 host with ARA).
    Unbound,
    /// Reading the clips' audio from the host.
    Reading,
    /// Finding the phrases.
    Listening,
    Ready,
}

/// What a clip's modification state holds (JSON): its track's settings, its edits by hand.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct ModState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsState>,
    /// (from, to, dB), clip samples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trims: Vec<(usize, usize, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<usize>,
    /// (from, to, is a breath).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<(usize, usize, bool)>,
}

/// [`Settings`] as saved.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct SettingsState {
    /// Set by hand, LUFS (none: automatic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_db: Option<f32>,
    pub amount: f32,
    pub detail: f32,
    pub breaths_db: f32,
}

impl From<Settings> for SettingsState {
    fn from(s: Settings) -> Self {
        Self { target_db: s.target_db, amount: s.amount, detail: s.detail, breaths_db: s.breaths_db }
    }
}

impl From<SettingsState> for Settings {
    fn from(s: SettingsState) -> Self {
        Self { target_db: s.target_db, amount: s.amount, detail: s.detail, breaths_db: s.breaths_db }
    }
}

/// An edit by hand on a clip, in its samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edit {
    /// The phrase `from`..`to` this much louder than its automatic gain.
    Trim { from: usize, to: usize, db: f32 },
    /// A phrase ends here and the next begins.
    Split { at: usize },
    /// The phrases `from`..`end` and `start`..`to` are one, with the first one's trim.
    Join { from: usize, end: usize, start: usize, to: usize },
    /// `from`..`to` is a breath, or voice.
    Kind { from: usize, to: usize, breath: bool },
    /// `from`..`to` as found: no trim, no kind set by hand.
    Reset { from: usize, to: usize },
}

/// Takes `from`..`to` out of spans.
fn carve<T: Copy>(spans: &mut Vec<(usize, usize, T)>, from: usize, to: usize) {
    *spans = spans
        .iter()
        .flat_map(|&(a, b, v)| [(a, b.min(from), v), (a.max(to), b, v)])
        .filter(|s| s.1 > s.0)
        .collect();
}

impl ModState {
    pub fn parse(json: &str) -> Self {
        if json.trim().is_empty() { Self::default() } else { serde_json::from_str(json).unwrap_or_default() }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn edits(&self) -> Edits {
        Edits { trims: self.trims.clone(), splits: self.splits.clone(), joins: self.joins.clone(), kinds: self.kinds.clone() }
    }

    fn apply(&mut self, e: Edit) {
        match e {
            Edit::Trim { from, to, db } => {
                carve(&mut self.trims, from, to);
                if db.abs() >= 0.05 {
                    self.trims.push((from, to, db.clamp(-MAX_TRIM_DB, MAX_TRIM_DB)));
                }
            }
            Edit::Split { at } => {
                self.joins.retain(|j| j.abs_diff(at) > 4800);
                if !self.splits.contains(&at) {
                    self.splits.push(at);
                }
            }
            Edit::Join { from, end, start, to } => {
                let margin = 480;
                self.splits.retain(|s| s + margin < end || *s > start + margin);
                self.joins.push(end + (start - end.min(start)) / 2);
                let first = self.trims.iter().find(|t| t.0 <= from && t.1 >= end.min(from + 1)).map(|t| t.2);
                carve(&mut self.trims, from, to);
                if let Some(db) = first {
                    self.trims.push((from, to, db));
                }
            }
            Edit::Kind { from, to, breath } => {
                carve(&mut self.kinds, from, to);
                self.kinds.push((from, to, breath));
            }
            Edit::Reset { from, to } => {
                carve(&mut self.trims, from, to);
                carve(&mut self.kinds, from, to);
            }
        }
    }
}

struct State {
    status: Status,
    tracks: Arc<Vec<Track>>,
    /// The track this instance sits on.
    own: Option<u64>,
}

enum Job {
    /// Look at the ARA document now.
    Sync,
    /// The user changed track `sequence`'s settings.
    Settings(u64, Settings),
    /// The user edited clip `modification`.
    Edit(u64, Edit),
    /// A step begins here: undo comes back to now.
    Mark,
    Undo,
    Redo,
}

pub struct Session {
    state: Mutex<State>,
    /// Renders for the audio thread.
    pub renders: Handover<Rendered>,
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    /// Jobs waiting or running (tests, the status).
    busy: AtomicUsize,
    /// Bumped whenever what the editor shows changes.
    pub version: AtomicU64,
    /// Bound, and the first gains are not there yet (an offline render waits for them).
    pub pending: AtomicBool,
    /// The transport as the audio thread last saw it (host samples), and whether it plays.
    pub playhead: AtomicI64,
    pub playing: AtomicBool,
    /// Takes this instance's worker read (tests: instances share them).
    pub takes_read: AtomicUsize,
    sample_rate: Mutex<f32>,
    ara: Mutex<Option<Arc<mite_ara::Instance>>>,
}

impl Session {
    pub fn new() -> Arc<Self> {
        let (tx, rx) = mpsc::channel();
        let s = Arc::new(Self {
            state: Mutex::new(State { status: Status::Unbound, tracks: Arc::new(Vec::new()), own: None }),
            renders: Handover::new(),
            jobs: Mutex::new(Some(tx)),
            busy: AtomicUsize::new(0),
            version: AtomicU64::new(0),
            pending: AtomicBool::new(false),
            playhead: AtomicI64::new(0),
            playing: AtomicBool::new(false),
            takes_read: AtomicUsize::new(0),
            sample_rate: Mutex::new(48_000.0),
            ara: Mutex::new(None),
        });
        let weak = Arc::downgrade(&s);
        let _ = std::thread::Builder::new().name("mite-leveler-worker".into()).spawn(move || worker(weak, rx));
        s
    }

    fn send(&self, job: Job) {
        if let Some(tx) = &*guard(&self.jobs) {
            self.busy.fetch_add(1, Ordering::AcqRel);
            if tx.send(job).is_err() {
                self.busy.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    fn set_status(&self, status: Status) {
        guard(&self.state).status = status;
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    /// Binds to an ARA document (the host's call).
    pub fn bind_ara(&self, inst: Arc<mite_ara::Instance>) {
        *guard(&self.ara) = Some(inst);
        self.pending.store(true, Ordering::Release);
        self.set_status(Status::Reading);
        self.send(Job::Sync);
    }

    pub fn ara(&self) -> Option<Arc<mite_ara::Instance>> {
        guard(&self.ara).clone()
    }

    /// Looks at the document now (the worker also does every 40 ms).
    pub fn sync_ara(&self) {
        self.send(Job::Sync);
    }

    pub fn set_sample_rate(&self, fs: f32) {
        *guard(&self.sample_rate) = fs;
        self.send(Job::Sync);
    }

    pub fn host_rate(&self) -> f64 {
        f64::from(*guard(&self.sample_rate))
    }

    pub fn status(&self) -> Status {
        guard(&self.state).status
    }

    pub fn tracks(&self) -> Arc<Vec<Track>> {
        guard(&self.state).tracks.clone()
    }

    /// The track this instance sits on.
    pub fn own_track(&self) -> Option<u64> {
        guard(&self.state).own
    }

    /// Waits until the worker has nothing left to do (tests).
    pub fn wait_idle(&self, timeout: std::time::Duration) -> bool {
        let t0 = std::time::Instant::now();
        while t0.elapsed() < timeout {
            if self.busy.load(Ordering::Acquire) == 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    pub fn set_settings(&self, sequence: u64, settings: Settings) {
        self.send(Job::Settings(sequence, settings));
    }

    pub fn edit(&self, modification: u64, edit: Edit) {
        self.send(Job::Edit(modification, edit));
    }

    /// An undo step begins: call before the first change of a gesture.
    pub fn mark(&self) {
        self.send(Job::Mark);
    }

    pub fn undo(&self) {
        self.send(Job::Undo);
    }

    pub fn redo(&self) {
        self.send(Job::Redo);
    }
}

/// Where Mite Leveler keeps its log.
pub fn data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))).unwrap_or_else(std::env::temp_dir);
    base.join("MiteFX").join("Leveler")
}

/// One clip as the worker sees it.
struct Unit {
    modification: u64,
    sequence: u64,
    audio: Arc<Vec<f32>>,
    side: Option<Arc<Vec<f32>>>,
    take: Arc<Take>,
    state: ModState,
}

/// A region this instance plays: its clip, timeline start and length in the host's samples,
/// offset in the clip's, the clip's samples per host sample.
type Played = (u64, i64, usize, usize, f64);

/// A take's audio: its channels' mean, and half their difference (`None`: mono).
type Channels = (Arc<Vec<f32>>, Option<Arc<Vec<f32>>>);

/// Every clip's state, for undo.
type States = BTreeMap<u64, String>;

/// The worker's view of the document.
#[derive(Default)]
struct AraState {
    seen: Option<u64>,
    host: f64,
    renders: bool,
    /// Each clip's gains, with what they were planned from.
    plans: HashMap<u64, (String, Arc<Plan>)>,
    audio: HashMap<u64, Channels>,
    regions: Vec<Played>,
    sincs: Vec<((u64, u64), Arc<SincTable>)>,
    undo: Vec<States>,
    redo: Vec<States>,
}

impl AraState {
    /// Brings everything up to date with the document. Returns whether what plays changed.
    fn sync(&mut self, s: &Session, force: bool) -> bool {
        let Some(inst) = s.ara() else { return false };
        let v = inst.document.version.load(Ordering::Acquire).wrapping_add(inst.version.load(Ordering::Acquire));
        let host = s.host_rate();
        if self.seen == Some(v) && !force && host == self.host {
            return false;
        }
        self.seen = Some(v);
        self.host = host;
        let model = inst.document.snapshot();
        let st = inst.state();
        self.renders = inst.roles & mite_ara::sys::kARAPlaybackRendererRole as i32 != 0;
        // Every clip in the document that plays somewhere.
        let mut units: Vec<Unit> = Vec::new();
        let mut unread = false;
        for md in model.modifications.values() {
            let Some(src) = model.sources.get(&md.source) else { continue };
            let Some(r) = model.regions.values().find(|r| r.modification == md.id) else { continue };
            let Some(audio) = src.audio.clone() else {
                unread = true;
                continue;
            };
            let take = take_of(s, &audio, src.side.as_ref(), src.sample_rate);
            units.push(Unit { modification: md.id, sequence: r.sequence, audio, side: src.side.clone(), take, state: ModState::parse(&md.state) });
        }
        // The tracks, each with its settings and the loudness of all it plays.
        let mut changed = force;
        let mut tracks: Vec<Track> = Vec::new();
        for u in &units {
            if tracks.iter().any(|t| t.sequence == u.sequence) {
                continue;
            }
            let own = || units.iter().filter(|v| v.sequence == u.sequence);
            let settings = own().find_map(|v| v.state.settings).map(Settings::from).unwrap_or_default();
            let mut regions: Vec<Region> = model
                .regions
                .values()
                .filter(|r| own().any(|v| v.modification == r.modification))
                .map(|r| Region { modification: r.modification, song_s: r.start_in_playback, from_s: r.start_in_modification, len_s: r.duration_in_playback })
                .collect();
            regions.sort_by(|a, b| a.song_s.total_cmp(&b.song_s));
            let parts: Vec<(&Analysis, usize, usize)> = regions
                .iter()
                .filter_map(|r| {
                    let a = &own().find(|v| v.modification == r.modification)?.take.analysis;
                    Some((a, (r.from_s.max(0.0) * a.fs) as usize, ((r.from_s + r.len_s).max(0.0) * a.fs) as usize))
                })
                .collect();
            let auto_db = loudness_of(&parts).unwrap_or(FALLBACK_DB);
            let target = settings.target_db.unwrap_or(auto_db);
            let clips = own()
                .map(|v| {
                    // (The settings are the track's, whichever clip holds them.)
                    let key = format!("{:p}|{settings:?}|{}|{}", Arc::as_ptr(&v.take), target.to_bits(), ModState { settings: None, ..v.state.clone() }.to_json());
                    let plan = match self.plans.get(&v.modification) {
                        Some((k, p)) if *k == key => p.clone(),
                        _ => {
                            changed = true;
                            let p = Arc::new(v.take.analysis.plan(&settings, &v.state.edits(), target));
                            self.plans.insert(v.modification, (key, p.clone()));
                            p
                        }
                    };
                    Clip { modification: v.modification, take: v.take.clone(), plan }
                })
                .collect();
            tracks.push(Track { sequence: u.sequence, name: model.sequences.get(&u.sequence).cloned().unwrap_or_default(), settings, auto_db, clips, regions });
        }
        self.plans.retain(|m, _| units.iter().any(|u| u.modification == *m));
        self.audio = units.iter().map(|u| (u.modification, (u.audio.clone(), u.side.clone()))).collect();
        // Where each played region sits.
        let playing: &[u64] = if self.renders { &st.playback } else { &[] };
        let regions: Vec<Played> = playing
            .iter()
            .filter_map(|id| {
                let r = model.regions.get(id)?;
                let fs = model.modifications.get(&r.modification).and_then(|m| model.sources.get(&m.source)).map(|s| s.sample_rate)?;
                self.audio.contains_key(&r.modification).then(|| (r.modification, (r.start_in_playback * host).round() as i64, (r.start_in_modification * fs).round().max(0.0) as usize, (r.duration_in_playback * host).round().max(0.0) as usize, fs / host))
            })
            .collect();
        for &(_, _, _, _, rate) in &regions {
            let key = ((rate * host).to_bits(), host.to_bits());
            if (rate - 1.0).abs() > 1e-9 && !self.sincs.iter().any(|(k, _)| *k == key) {
                self.sincs.push((key, Arc::new(SincTable::for_rates(rate * host, host))));
            }
        }
        if regions != self.regions {
            self.regions = regions;
            changed = true;
        }
        let mine = st.playback.iter().chain(&st.editor).filter_map(|id| model.regions.get(id)).map(|r| r.sequence).chain(st.sequences.iter().copied()).chain(st.selected_sequences.iter().copied());
        let own = mine.into_iter().find(|q| tracks.iter().any(|t| t.sequence == *q));
        {
            let mut state = guard(&s.state);
            state.tracks = Arc::new(tracks);
            state.status = if unread { Status::Reading } else { Status::Ready };
            state.own = own;
        }
        s.version.fetch_add(1, Ordering::AcqRel);
        changed
    }

    fn segments(&self) -> Vec<Segment> {
        self.regions
            .iter()
            .filter_map(|&(m, start, offset, len, rate)| {
                let (mid, side) = self.audio.get(&m)?.clone();
                let curve = self.plans.get(&m)?.1.curve.clone();
                let len = len.min((mid.len().saturating_sub(offset) as f64 / rate) as usize);
                let same = (rate - 1.0).abs() <= 1e-9;
                let sinc = if same { None } else { Some(self.sincs.iter().find(|(k, _)| *k == ((rate * self.host).to_bits(), self.host.to_bits())).map(|(_, t)| t.clone())?) };
                Some(Segment { start, offset, len, mid, side, rate: if same { 1.0 } else { rate }, sinc, curve })
            })
            .collect()
    }

    /// Writes `change` into the state of every clip `pick` selects (the host keeps it).
    fn write(s: &Session, pick: impl Fn(&mite_ara::Model, &mite_ara::PlaybackRegion) -> bool, change: impl Fn(&mut ModState)) {
        let Some(inst) = s.ara() else { return };
        let model = inst.document.snapshot();
        for md in model.modifications.values() {
            if model.regions.values().any(|r| r.modification == md.id && pick(&model, r)) {
                let mut st = ModState::parse(&md.state);
                change(&mut st);
                inst.document.set_state(md.id, st.to_json(), false);
            }
        }
    }

    /// An edit on clip `m`, and on the other halves of it: the clips of the same take on the
    /// same track that place it at the same moment of the song (an item split in the host is
    /// still one performance).
    fn edit(s: &Session, m: u64, e: Edit) {
        let place = |r: &mite_ara::PlaybackRegion| r.start_in_playback - r.start_in_modification;
        let source = |model: &mite_ara::Model, r: &mite_ara::PlaybackRegion| model.modifications.get(&r.modification).map(|m| m.source);
        Self::write(
            s,
            |model, r| r.modification == m || model.regions.values().any(|q| q.modification == m && q.sequence == r.sequence && source(model, q) == source(model, r) && (place(q) - place(r)).abs() < 5e-3),
            |st| st.apply(e),
        );
    }

    fn states(s: &Session) -> States {
        s.ara().map(|i| i.document.snapshot().modifications.values().map(|m| (m.id, m.state.clone())).collect()).unwrap_or_default()
    }

    /// Back to the last step that differs from now (undo), or forward again.
    fn step(&mut self, s: &Session, back: bool) {
        let Some(inst) = s.ara() else { return };
        let now = Self::states(s);
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        while let Some(then) = from.pop() {
            // (Clips that came or went since are left alone.)
            let differs: Vec<(&u64, &String)> = then.iter().filter(|(m, v)| now.get(m).is_some_and(|n| n != *v)).collect();
            if !differs.is_empty() {
                for (m, v) in differs {
                    inst.document.set_state(*m, v.clone(), false);
                }
                to.push(now);
                return;
            }
        }
    }
}

fn worker(session: Weak<Session>, rx: mpsc::Receiver<Job>) {
    let mut ara = AraState::default();
    loop {
        let first = match rx.recv_timeout(std::time::Duration::from_millis(40)) {
            Ok(j) => Some(j),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let Some(s) = session.upgrade() else { return };
        let mut jobs: Vec<Job> = first.into_iter().collect();
        while let Ok(more) = rx.try_recv() {
            jobs.push(more);
        }
        let n = jobs.len();
        let mut force = false;
        for job in jobs {
            match job {
                Job::Sync => force = true,
                Job::Settings(seq, settings) => AraState::write(&s, |_, r| r.sequence == seq, |st| st.settings = Some(settings.into())),
                Job::Edit(m, e) => AraState::edit(&s, m, e),
                Job::Mark => {
                    let now = AraState::states(&s);
                    if ara.undo.last() != Some(&now) {
                        ara.undo.push(now);
                        if ara.undo.len() > UNDO_DEPTH {
                            ara.undo.remove(0);
                        }
                    }
                    ara.redo.clear();
                }
                Job::Undo => ara.step(&s, true),
                Job::Redo => ara.step(&s, false),
            }
        }
        if ara.sync(&s, force) {
            s.renders.send(Box::new(Rendered { segments: ara.segments(), ara: ara.renders }));
            // Everything this instance plays is in: an offline render may go on.
            if s.status() == Status::Ready && !(ara.renders && ara.regions.is_empty()) {
                s.pending.store(false, Ordering::Release);
            }
        }
        s.busy.fetch_sub(n, Ordering::AcqRel);
    }
}
