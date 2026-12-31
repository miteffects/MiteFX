//! Leveling inside Mite Pitch: Mite Leveler's engine (`mite_dsp::leveler`) on the clips being
//! tuned, since a track holds one ARA plug-in.
//!
//! The gains come from the take as sung, never from the render: tuning a note cannot change them,
//! a note's timing carries them along ([`curve_of`]) and the level tool's edits stay on top as
//! trims. The audio thread applies them, so a change renders no note again. The settings are the
//! track's (whichever clip holds them), kept in each clip's state; off, nothing is touched.

use std::sync::{Arc, Mutex, Weak};

use mite_dsp::leveler::{Analysis, Curve, Edits, Settings, analyse};
use mite_dsp::melody::{self, NoteEdit, TimeMap};

/// The target when a track has no voice to take it from, LUFS.
pub const FALLBACK_DB: f32 = -20.0;

/// The settings' ranges, LUFS and dB.
pub const TARGET_RANGE: (f32, f32) = (-48.0, -6.0);
pub const BREATHS_RANGE: (f32, f32) = (-40.0, 12.0);

/// Off: as every project made before leveling, and every new clip.
pub const OFF: Settings = Settings { target_db: None, amount: 0.0, detail: 0.5, breaths_db: 0.0 };

/// Whether `s` changes anything.
pub fn active(s: &Settings) -> bool {
    s.amount > 0.0 || s.breaths_db != 0.0
}

pub fn to_value(s: &Settings) -> serde_json::Value {
    serde_json::json!({"target": s.target_db, "amount": s.amount, "detail": s.detail, "breaths": s.breaths_db})
}

/// The settings kept in a state (`None`: none kept).
pub fn from_value(v: &serde_json::Value) -> Option<Settings> {
    let v = v.as_object()?;
    let g = |k: &str, d: f32, lo: f32, hi: f32| v.get(k).and_then(serde_json::Value::as_f64).map_or(d, |x| (x as f32).clamp(lo, hi));
    Some(Settings {
        target_db: v.get("target").and_then(serde_json::Value::as_f64).map(|x| (x as f32).clamp(TARGET_RANGE.0, TARGET_RANGE.1)),
        amount: g("amount", OFF.amount, 0.0, 1.0),
        detail: g("detail", OFF.detail, 0.0, 1.0),
        breaths_db: g("breaths", OFF.breaths_db, BREATHS_RANGE.0, BREATHS_RANGE.1),
    })
}

/// The settings a clip's state holds.
pub fn of_state(state: &str) -> Option<Settings> {
    from_value(&serde_json::from_str::<serde_json::Value>(state).ok()?["level"])
}

/// A clip's state with the settings put in, everything else as it was.
pub fn into_state(state: &str, s: &Settings) -> String {
    let mut v = serde_json::from_str::<serde_json::Value>(state).ok().filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}));
    v["level"] = to_value(s);
    v.to_string()
}

type Slot<T> = (Weak<Vec<f32>>, Arc<Mutex<Option<Arc<T>>>>);

/// What was read from each audio buffer: shared by every instance in the process (REAPER runs an
/// editor and a player for every clip), dropped with the audio.
pub struct Readings<T>(Mutex<Vec<Slot<T>>>);

impl<T> Readings<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// The reading of `audio`: the first to ask makes it, the others wait for it.
    pub fn of(&self, audio: &Arc<Vec<f32>>, make: impl FnOnce() -> T) -> Arc<T> {
        let slot = {
            let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
        held.get_or_insert_with(|| Arc::new(make())).clone()
    }
}

static TAKES: Readings<Analysis> = Readings::new();

/// The leveler's reading of `audio`.
pub fn take_of(audio: &Arc<Vec<f32>>, fs: f64) -> Arc<Analysis> {
    TAKES.of(audio, || analyse(audio, None, fs))
}

/// What a curve was made from: the take read, the settings, the target and the notes' timing.
#[derive(Clone)]
pub struct Key {
    take: Arc<Analysis>,
    settings: Settings,
    target_db: f32,
    timing: Vec<(usize, usize, f64, f64)>,
}

impl PartialEq for Key {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.take, &o.take) && self.settings == o.settings && self.target_db == o.target_db && self.timing == o.timing
    }
}

/// The automatic target of a track, LUFS: the loudness its clips (`takes`) have as sung.
pub fn auto_target(model: &mite_ara::Model, takes: &[(u64, Arc<Analysis>)]) -> Option<f32> {
    let parts: Vec<(&Analysis, usize, usize)> = model.regions.values().filter_map(|r| {
        let a = &takes.iter().find(|t| t.0 == r.modification)?.1;
        Some((&**a, (r.start_in_modification.max(0.0) * a.fs) as usize, ((r.start_in_modification + r.duration_in_modification).max(0.0) * a.fs) as usize))
    }).collect();
    mite_dsp::leveler::loudness_of(&parts)
}

/// The gains of a take on its own time, before any note is moved.
pub fn as_sung(take: &Analysis, settings: &Settings, target_db: f32) -> Arc<Curve> {
    take.plan(settings, &Edits::default(), target_db).curve
}

/// The gains of a take of `len` samples toward `target_db`, on the time of its render. `old`
/// is kept when nothing it came from changed.
pub fn curve_of(take: &Arc<Analysis>, settings: &Settings, target_db: f32, notes: &melody::Analysis, edits: &[NoteEdit], len: usize, old: Option<&(Key, Arc<Curve>)>) -> (Key, Arc<Curve>) {
    let moved = edits.iter().any(|e| e.offset != 0.0 || e.stretch != 1.0);
    let timing = if moved { notes.notes.iter().zip(edits).map(|(n, e)| (n.start, n.end, e.offset, e.stretch)).collect() } else { Vec::new() };
    let key = Key { take: take.clone(), settings: *settings, target_db, timing };
    if let Some(o) = old.filter(|o| o.0 == key) {
        return o.clone();
    }
    let sung = as_sung(take, settings, target_db);
    let curve = if moved {
        let map = TimeMap::new(&notes.notes, edits, len);
        Arc::new(sung.warped(len, |out| map.map(out)))
    } else {
        sung
    };
    (key, curve)
}
