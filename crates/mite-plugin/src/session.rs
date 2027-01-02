//! The whole project as REAPER lets a plugin see and change it (reaper_plugin_functions.h), for
//! Mite Mix: the tracks, and one careful change to them. Main thread only, like `reaper`.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

use crate::reaper::TrackItems;

type Ptr = *mut c_void;

/// A track of the project.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionTrack {
    /// REAPER's name for it that never changes.
    pub id: String,
    pub name: String,
    /// The folder it is in, as a place in the list.
    pub folder: Option<usize>,
    pub is_folder: bool,
    pub items: usize,
    pub receives: usize,
    /// How loud its fader and pan play it on the left and right (0: muted), its phase with it.
    pub gain: (f64, f64),
    /// Effects that change what it plays. (One that only lines up, cuts, tunes or shows does not.)
    pub changed: bool,
    /// Mite Kit is on it.
    pub kit: bool,
    /// Its effects, as REAPER calls them, and whether each is switched on.
    pub effects: Vec<(String, bool)>,
}

impl SessionTrack {
    /// Whether these are the same tracks in the same places, however their faders and effects
    /// have been moved since.
    pub fn same(a: &[Self], b: &[Self]) -> bool {
        let place = |t: &Self| Self { gain: (0.0, 0.0), changed: false, effects: Vec::new(), ..t.clone() };
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| place(a) == place(b))
    }
}

/// Effects after which a track still plays what was recorded.
const PLAIN: [&str; 4] = ["Mite Kit", "Mite Tuner", "Mite Analyzer", "Mite Mix"];

/// An effect to put on a new track.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub name: &'static str,
    /// Switched off it waits for its settings.
    pub on: bool,
    /// Parameters by name, normalized.
    pub set: Vec<(&'static str, f64)>,
    /// The sound its auto gain measures on, as its state keeps it (`auto_gain::heard_before`).
    pub heard: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Add {
    pub name: String,
    /// Its fader (1: 0 dB).
    pub gain: f64,
    pub effects: Vec<Effect>,
}

/// New effects for a track that Mite Mix made before, in the place of the ones it put there.
#[derive(Debug, Clone, PartialEq)]
pub struct Again {
    pub track: usize,
    pub effects: Vec<Effect>,
    /// Its fader, if that is to change (1: 0 dB).
    pub gain: Option<f64>,
}

/// An effect as it is set: all of it, in its own words.
#[derive(Debug, Clone, PartialEq)]
pub struct Worn {
    /// "Mite EQ".
    pub effect: String,
    pub on: bool,
    /// Its state, the JSON our plugins write.
    pub state: String,
}

/// What a track is to be set to, its effects by name: one it has is set, one it lacks is added.
#[derive(Debug, Clone, PartialEq)]
pub struct Wear {
    pub track: usize,
    pub gain: Option<f64>,
    pub pan: Option<f64>,
    pub effects: Vec<Worn>,
}

/// One setting of the project. Tracks by REAPER's own name for them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Handle {
    /// A parameter of the first effect of this name on a track; normalized.
    Param { track: String, effect: &'static str, name: &'static str },
    /// A track's fader; gain.
    Fader(String),
    /// −1…1.
    Pan(String),
    /// How loud a track is sent to another; gain.
    Send(String, String),
}

/// The project as it will be. Tracks are counted through: the ones there first, then the new.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    /// The tracks there when this was worked out, in order: if they are others now, nothing is done.
    pub seen: Vec<SessionTrack>,
    pub add: Vec<Add>,
    /// Effects that come first on tracks there already.
    pub first: Vec<(usize, Effect)>,
    /// Effects made anew.
    pub again: Vec<Again>,
    /// Every track once, top to bottom, with how deep in folders it is.
    pub order: Vec<(usize, usize)>,
    /// From, to, and how loud (gain). One that is there stays as it is.
    pub sends: Vec<(usize, usize, f64)>,
    /// Tracks set as they were kept, the new ones too.
    pub wear: Vec<Wear>,
    /// Settings of what stays.
    pub settings: Vec<(Handle, f64)>,
    /// What the undo step is called after the plugin's name ("build" if empty).
    pub called: String,
}

/// A change made, its undo step still open: REAPER keeps an effect's settings in that step, and an
/// effect that is playing has them from its next audio block on.
#[derive(Debug, Default)]
pub struct Open {
    /// Effects that are not installed.
    pub missing: Vec<String>,
    pub called: String,
    /// Track, effect, parameter and its value.
    settings: Vec<(usize, c_int, c_int, f64)>,
}

/// REAPER's functions, by their names there.
pub(crate) struct SessionApi {
    current: unsafe extern "C" fn(c_int, *mut c_char, c_int) -> Ptr,
    count: unsafe extern "C" fn(Ptr) -> c_int,
    track: unsafe extern "C" fn(Ptr, c_int) -> Ptr,
    text: unsafe extern "C" fn(Ptr, *const c_char, *mut c_char, bool) -> bool,
    value: unsafe extern "C" fn(Ptr, *const c_char) -> f64,
    set_value: unsafe extern "C" fn(Ptr, *const c_char, f64) -> bool,
    items: unsafe extern "C" fn(Ptr) -> c_int,
    sends: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    send: unsafe extern "C" fn(Ptr, Ptr) -> c_int,
    send_info: unsafe extern "C" fn(Ptr, c_int, c_int, *const c_char, Ptr) -> Ptr,
    send_value: unsafe extern "C" fn(Ptr, c_int, c_int, *const c_char) -> f64,
    delete_fx: unsafe extern "C" fn(Ptr, c_int) -> bool,
    set_send: unsafe extern "C" fn(Ptr, c_int, c_int, *const c_char, f64) -> bool,
    insert: unsafe extern "C" fn(c_int, bool),
    select_only: unsafe extern "C" fn(Ptr),
    reorder: unsafe extern "C" fn(c_int, c_int) -> bool,
    add_fx: unsafe extern "C" fn(Ptr, *const c_char, bool, c_int) -> c_int,
    fx_params: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    fx_param_name: unsafe extern "C" fn(Ptr, c_int, c_int, *mut c_char, c_int) -> bool,
    set_fx_param: unsafe extern "C" fn(Ptr, c_int, c_int, f64) -> bool,
    fx_param: unsafe extern "C" fn(Ptr, c_int, c_int) -> f64,
    fx_config: unsafe extern "C" fn(Ptr, c_int, *const c_char, *mut c_char, c_int) -> bool,
    set_fx_config: unsafe extern "C" fn(Ptr, c_int, *const c_char, *const c_char) -> bool,
    exists: unsafe extern "C" fn(Ptr, Ptr, *const c_char) -> bool,
    enable_fx: unsafe extern "C" fn(Ptr, c_int, bool),
    fx_count: unsafe extern "C" fn(Ptr) -> c_int,
    fx_name: unsafe extern "C" fn(Ptr, c_int, *mut c_char, c_int) -> bool,
    fx_enabled: unsafe extern "C" fn(Ptr, c_int) -> bool,
    begin: unsafe extern "C" fn(Ptr),
    end: unsafe extern "C" fn(Ptr, *const c_char, c_int),
    hold_ui: unsafe extern "C" fn(c_int),
    relist: unsafe extern "C" fn(bool),
}

impl SessionApi {
    pub(crate) fn load(get: impl Fn(&CStr) -> Ptr) -> Option<Self> {
        macro_rules! f {
            ($name:literal) => {{
                let p = get($name);
                if p.is_null() {
                    return None;
                }
                // SAFETY: REAPER's function of this name has the type of the field it goes to.
                unsafe { std::mem::transmute(p) }
            }};
        }
        Some(Self {
            current: f!(c"EnumProjects"),
            count: f!(c"CountTracks"),
            track: f!(c"GetTrack"),
            text: f!(c"GetSetMediaTrackInfo_String"),
            value: f!(c"GetMediaTrackInfo_Value"),
            set_value: f!(c"SetMediaTrackInfo_Value"),
            items: f!(c"GetTrackNumMediaItems"),
            sends: f!(c"GetTrackNumSends"),
            send: f!(c"CreateTrackSend"),
            send_info: f!(c"GetSetTrackSendInfo"),
            send_value: f!(c"GetTrackSendInfo_Value"),
            delete_fx: f!(c"TrackFX_Delete"),
            set_send: f!(c"SetTrackSendInfo_Value"),
            insert: f!(c"InsertTrackAtIndex"),
            select_only: f!(c"SetOnlyTrackSelected"),
            reorder: f!(c"ReorderSelectedTracks"),
            add_fx: f!(c"TrackFX_AddByName"),
            fx_params: f!(c"TrackFX_GetNumParams"),
            fx_param_name: f!(c"TrackFX_GetParamName"),
            set_fx_param: f!(c"TrackFX_SetParamNormalized"),
            fx_param: f!(c"TrackFX_GetParamNormalized"),
            fx_config: f!(c"TrackFX_GetNamedConfigParm"),
            set_fx_config: f!(c"TrackFX_SetNamedConfigParm"),
            exists: f!(c"ValidatePtr2"),
            enable_fx: f!(c"TrackFX_SetEnabled"),
            fx_count: f!(c"TrackFX_GetCount"),
            fx_name: f!(c"TrackFX_GetFXName"),
            fx_enabled: f!(c"TrackFX_GetEnabled"),
            begin: f!(c"Undo_BeginBlock2"),
            end: f!(c"Undo_EndBlock2"),
            hold_ui: f!(c"PreventUIRefresh"),
            relist: f!(c"TrackList_AdjustWindows"),
        })
    }

    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn get_text(&self, track: Ptr, what: &CStr) -> String {
        // (REAPER asks for room, not for how much of it there is: names are far shorter.)
        let mut buf = vec![0u8; 1 << 16];
        // SAFETY: as the caller promises.
        unsafe { (self.text)(track, what.as_ptr(), buf.as_mut_ptr().cast(), false) };
        String::from_utf8_lossy(&buf[..buf.iter().position(|b| *b == 0).unwrap_or(0)]).into_owned()
    }

    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn gain(&self, track: Ptr) -> (f64, f64) {
        // SAFETY: as the caller promises.
        let value = |what: &CStr| unsafe { (self.value)(track, what.as_ptr()) };
        if value(c"B_MUTE") != 0.0 {
            return (0.0, 0.0);
        }
        let (v, pan) = (value(c"D_VOL") * if value(c"B_PHASE") != 0.0 { -1.0 } else { 1.0 }, value(c"D_PAN"));
        (v * (1.0 - pan).min(1.0), v * (1.0 + pan).min(1.0))
    }

    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn changed(&self, track: Ptr) -> bool {
        // SAFETY: as the caller promises; the buffer is as long as said.
        unsafe {
            (self.value)(track, c"I_FXEN".as_ptr()) != 0.0
                && self.effects(track).any(|(name, on)| on && !PLAIN.iter().any(|p| name.contains(p)))
        }
    }

    /// The track's effects: each one's name, and whether it is switched on.
    ///
    /// # Safety
    /// Main thread; `track` exists for as long as they are asked for.
    unsafe fn effects(&self, track: Ptr) -> impl Iterator<Item = (String, bool)> + '_ {
        // SAFETY: as the caller promises; the buffer is as long as said.
        (0..unsafe { (self.fx_count)(track) }).map(move |fx| unsafe {
            let mut buf = [0u8; 256];
            (self.fx_name)(track, fx, buf.as_mut_ptr().cast(), 255);
            (String::from_utf8_lossy(&buf[..buf.iter().position(|b| *b == 0).unwrap_or(0)]).into_owned(), (self.fx_enabled)(track, fx))
        })
    }

    /// # Safety
    /// Main thread; `project` exists.
    unsafe fn list(&self, project: Ptr) -> (Vec<Ptr>, Vec<SessionTrack>) {
        let (mut pointers, mut out, mut around): (Vec<Ptr>, Vec<SessionTrack>, Vec<usize>) = (Vec::new(), Vec::new(), Vec::new());
        // SAFETY: as the caller promises; each track is checked.
        unsafe {
            for i in 0..(self.count)(project) {
                let t = (self.track)(project, i);
                if t.is_null() {
                    continue;
                }
                let step = (self.value)(t, c"I_FOLDERDEPTH".as_ptr()) as i32;
                let count = |n: c_int| usize::try_from(n).unwrap_or(0);
                out.push(SessionTrack { id: self.get_text(t, c"GUID"), name: self.get_text(t, c"P_NAME"), folder: around.last().copied(), is_folder: step > 0, items: count((self.items)(t)), receives: count((self.sends)(t, -1)), gain: self.gain(t), changed: self.changed(t), kit: self.effects(t).any(|e| e.0.contains("Mite Kit")), effects: self.effects(t).collect() });
                pointers.push(t);
                if step > 0 {
                    around.push(out.len() - 1);
                }
                for _ in step..0 {
                    around.pop();
                }
            }
        }
        (pointers, out)
    }

    /// Takes out the first effect of each of these names, and a limiter that is switched off (the
    /// first builds left one on every bus). Returns the place of the first that went.
    ///
    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn take_out(&self, track: Ptr, like: &[Effect]) -> c_int {
        // SAFETY: as the caller promises.
        unsafe {
            let names: Vec<(String, bool)> = self.effects(track).collect();
            let mut out: Vec<usize> = like.iter().filter_map(|e| names.iter().position(|n| n.0.contains(e.name))).collect();
            out.extend(names.iter().position(|n| n.0.contains("Mite Limit") && !n.1));
            out.sort_unstable();
            out.dedup();
            for fx in out.iter().rev() {
                (self.delete_fx)(track, *fx as c_int);
            }
            out.first().map_or(names.len(), |f| *f) as c_int
        }
    }

    /// # Safety
    /// Main thread; `project` exists.
    unsafe fn find(&self, project: Ptr, of: &[Handle]) -> Vec<Option<Grip>> {
        // SAFETY: as the caller promises; each track and effect is one that was just listed.
        unsafe {
            let tracks: Vec<(String, Ptr)> = (0..(self.count)(project)).map(|i| (self.track)(project, i)).filter(|t| !t.is_null()).map(|t| (self.get_text(t, c"GUID"), t)).collect();
            let track = |id: &str| tracks.iter().find(|t| t.0 == id).map(|t| t.1);
            // (An effect's parameters are listed once, however many are asked for.)
            let mut lists: Vec<((Ptr, &str), Option<(c_int, Vec<Vec<u8>>)>)> = Vec::new();
            of.iter().map(|h| match h {
                Handle::Fader(id) => Some(Grip::Track(track(id)?, c"D_VOL")),
                Handle::Pan(id) => Some(Grip::Track(track(id)?, c"D_PAN")),
                Handle::Send(from, to) => {
                    let (from, to) = (track(from)?, track(to)?);
                    (0..(self.sends)(from, 0)).find(|s| (self.send_info)(from, 0, *s, c"P_DESTTRACK".as_ptr(), std::ptr::null_mut()) == to).map(|s| Grip::Send(from, s))
                }
                Handle::Param { track: id, effect, name } => {
                    let t = track(id)?;
                    if !lists.iter().any(|l| l.0 == (t, *effect)) {
                        let fx = self.effects(t).position(|e| e.0.contains(effect)).map(|fx| fx as c_int);
                        lists.push(((t, effect), fx.map(|fx| (fx, self.params(t, fx)))));
                    }
                    let (fx, names) = lists.iter().find(|l| l.0 == (t, *effect))?.1.as_ref()?;
                    names.iter().position(|n| n == name.as_bytes()).map(|p| Grip::Param(t, *fx, p as c_int))
                }
            }).collect()
        }
    }

    /// The names of an effect's parameters.
    ///
    /// # Safety
    /// Main thread; the track and the effect exist.
    unsafe fn params(&self, track: Ptr, fx: c_int) -> Vec<Vec<u8>> {
        // SAFETY: as the caller promises; the buffer is as long as said.
        (0..unsafe { (self.fx_params)(track, fx) }).map(|p| unsafe {
            let mut buf = [0u8; 256];
            (self.fx_param_name)(track, fx, p, buf.as_mut_ptr().cast(), 255);
            buf[..buf.iter().position(|b| *b == 0).unwrap_or(0)].to_vec()
        }).collect()
    }

    /// Hands a new effect the sound it is going to get.
    ///
    /// # Safety
    /// Main thread; `track` exists and has effect `fx`.
    unsafe fn give(&self, track: Ptr, fx: c_int, heard: &str) {
        // SAFETY: as the caller promises.
        unsafe {
            let Some((kind, chunk)) = self.chunk(track, fx) else { return };
            if let Some(chunk) = with_heard(&chunk, heard).and_then(|c| CString::new(c).ok()) {
                (self.set_fx_config)(track, fx, kind.as_ptr(), chunk.as_ptr());
            }
        }
    }

    /// Puts an effect on a track.
    ///
    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn add(&self, track: Ptr, name: &str, place: c_int, open: &mut Open) -> Option<c_int> {
        // SAFETY: as the caller promises.
        let fx = ["VST3:", "CLAP:"].iter().filter_map(|kind| CString::new(format!("{kind}{name}")).ok()).map(|n| unsafe { (self.add_fx)(track, n.as_ptr(), false, place) }).find(|fx| *fx >= 0);
        if fx.is_none() && !open.missing.iter().any(|m| m == name) {
            open.missing.push(name.to_owned());
        }
        fx
    }

    /// The effect's state as REAPER has it, and under which name.
    ///
    /// # Safety
    /// Main thread; `track` exists and has effect `fx`.
    unsafe fn chunk(&self, track: Ptr, fx: c_int) -> Option<(&'static CStr, String)> {
        let mut buf = vec![0u8; 1 << 22];
        // SAFETY: as the caller promises; the buffer is as long as said.
        let kind = [c"vst_chunk", c"clap_chunk"].into_iter().find(|kind| unsafe { (self.fx_config)(track, fx, kind.as_ptr(), buf.as_mut_ptr().cast(), buf.len() as c_int - 1) })?;
        buf.truncate(buf.iter().position(|b| *b == 0)?);
        Some((kind, String::from_utf8(buf).ok()?))
    }

    /// Our effects on a track, all they are set to.
    ///
    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn worn(&self, track: Ptr) -> Vec<Worn> {
        // SAFETY: as the caller promises; each effect was just listed.
        unsafe {
            let all: Vec<(String, bool)> = self.effects(track).collect();
            all.iter().enumerate().filter_map(|(fx, (full, on))| {
                let effect = ours(full)?.to_owned();
                let state = String::from_utf8(state_in(&text::decode(&self.chunk(track, fx as c_int)?.1)?)?.to_vec()).ok()?;
                Some(Worn { effect, on: *on, state })
            }).collect()
        }
    }

    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn wear(&self, track: Ptr, w: &Wear, open: &mut Open) {
        // SAFETY: as the caller promises; each effect is one that is there.
        unsafe {
            for (k, e) in w.effects.iter().enumerate() {
                let here = self.effects(track).position(|(full, _)| ours(&full) == Some(&e.effect)).map(|fx| fx as c_int);
                let Some(fx) = here.or_else(|| self.add(track, &e.effect, FIRST - k as c_int, open)) else { continue };
                let chunk = self.chunk(track, fx).and_then(|(kind, chunk)| Some((kind, CString::new(with_state(&chunk, e.state.as_bytes())?).ok()?)));
                if let Some((kind, chunk)) = chunk {
                    (self.set_fx_config)(track, fx, kind.as_ptr(), chunk.as_ptr());
                }
                (self.enable_fx)(track, fx, e.on);
            }
            for (what, v) in [(c"D_VOL", w.gain), (c"D_PAN", w.pan)] {
                if let Some(v) = v {
                    (self.set_value)(track, what.as_ptr(), v);
                }
            }
        }
    }

    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn put(&self, track: Ptr, e: &Effect, place: c_int, open: &mut Open) {
        // SAFETY: as the caller promises; the effect is checked.
        unsafe {
            let Some(fx) = self.add(track, e.name, place, open) else { return };
            // (First: a state brings the parameters it was taken with.)
            if let Some(heard) = &e.heard {
                self.give(track, fx, heard);
            }
            for (p, name) in self.params(track, fx).iter().enumerate() {
                if let Some((_, v)) = e.set.iter().find(|(n, _)| n.as_bytes() == name) {
                    (self.set_fx_param)(track, fx, p as c_int, *v);
                    open.settings.push((track as usize, fx, p as c_int, *v));
                }
            }
            if !e.on {
                (self.enable_fx)(track, fx, false);
            }
        }
    }
}

/// "Mite EQ" of "VST3: Mite EQ (MiteFX)", if it is one of ours that makes the sound of a bus.
fn ours(full: &str) -> Option<&str> {
    let name = full.split_once(": ").map_or(full, |n| n.1);
    let name = name.split(" (").next().unwrap_or(name);
    (name.starts_with("Mite ") && !PLAIN.contains(&name)).then_some(name)
}

/// The JSON in a state: that is its length, a word of REAPER's, the JSON, and for VST3 eight bytes
/// more.
fn state_in(bytes: &[u8]) -> Option<&[u8]> {
    let len = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    bytes.get(8..8 + len)
}

/// A state with another JSON in it.
fn with_state(chunk: &str, json: &[u8]) -> Option<String> {
    let bytes = text::decode(chunk)?;
    let rest = bytes.get(8 + state_in(&bytes)?.len()..)?;
    let mut out = u32::try_from(json.len()).ok()?.to_le_bytes().to_vec();
    out.extend_from_slice(&bytes[4..8]);
    out.extend_from_slice(json);
    out.extend_from_slice(rest);
    Some(text::encode(&out))
}

/// A new effect's state with what its auto gain is to measure on.
fn with_heard(chunk: &str, heard: &str) -> Option<String> {
    let bytes = text::decode(chunk)?;
    let mut state: serde_json::Value = serde_json::from_slice(state_in(&bytes)?).ok()?;
    state.get_mut("fields")?.as_object_mut()?.insert("auto_gain".into(), heard.into());
    with_state(chunk, &serde_json::to_vec(&state).ok()?)
}

/// Base64, as REAPER has it.
mod text {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for c in bytes.chunks(3) {
            let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
            (0..4).for_each(|i| out.push(if i <= c.len() { char::from(LETTERS[(n >> (18 - 6 * i)) as usize & 63]) } else { '=' }));
        }
        out
    }

    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(text.len() / 4 * 3);
        let (mut n, mut bits) = (0u32, 0);
        for c in text.bytes().filter(|c| *c != b'=' && !c.is_ascii_whitespace()) {
            n = n << 6 | u32::try_from(LETTERS.iter().position(|l| *l == c)?).ok()?;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((n >> bits) as u8);
                n &= (1 << bits) - 1;
            }
        }
        Some(out)
    }
}

/// Where a setting is, for as long as nothing changes.
enum Grip {
    Param(Ptr, c_int, c_int),
    Track(Ptr, &'static CStr),
    Send(Ptr, c_int),
}

/// Where `TrackFX_AddByName` puts an effect that is to be there once more.
const LAST: c_int = -1;
/// (Less one for every effect it comes after.)
const FIRST: c_int = -1000;

/// How far each track steps into or out of folders, REAPER's way, from how deep they are.
fn steps(depths: &[usize]) -> Vec<i32> {
    (0..depths.len()).map(|i| depths.get(i + 1).map_or(0, |d| *d as i32) - depths[i] as i32).collect()
}

impl TrackItems {
    /// The project's tracks, top to bottom. `None` off the main thread or where REAPER is too old.
    pub fn session(&self) -> Option<Vec<SessionTrack>> {
        let (api, project) = self.session_api()?;
        // SAFETY: on the main thread, a project that exists.
        Some(unsafe { api.list(project) }.1)
    }

    fn nth(&self, i: usize) -> Option<Ptr> {
        let (api, project) = self.session_api()?;
        // SAFETY: on the main thread, a project that exists; a place past the last gives null.
        Some(unsafe { (api.track)(project, i as c_int) }).filter(|t| !t.is_null())
    }

    /// The rate of track `i`'s files, and from where to where it plays something, s.
    pub fn plays_from_to(&self, i: usize) -> Option<(u32, (f64, f64))> {
        let (track, rate) = (self.nth(i)?, self.file_rate_of(self.nth(i)?)?);
        Some((rate, self.span_of(track, rate)?))
    }

    /// What track `i` plays before its effects and fader: as [`Self::read`].
    pub fn read_track(&self, i: usize, from: i64, rate: u32, n: usize, budget: std::time::Duration) -> Option<Vec<f32>> {
        self.read_of(self.nth(i)?, from, rate, n, budget)
    }

    /// Carries `change` out, or says why nothing was done. The undo step stays open until
    /// [`Self::close_change`], which has to come soon: what the user does meanwhile becomes part of it.
    pub fn change(&self, change: &Change) -> Result<Open, &'static str> {
        let (api, project) = self.session_api().ok_or("REAPER does not answer")?;
        let old = change.seen.len();
        let mut open = Open { called: change.called.clone(), ..Open::default() };
        // SAFETY: on the main thread, in the project this instance is in, which is the one in
        // front (the functions without a project mean that one); tracks are checked as they come.
        unsafe {
            if (api.current)(-1, std::ptr::null_mut(), 0) != project {
                return Err("Another project is in front");
            }
            let (mut tracks, now) = api.list(project);
            if !SessionTrack::same(&now, &change.seen) {
                return Err("The project has changed since");
            }
            let mut counted: Vec<usize> = change.order.iter().map(|o| o.0).collect();
            counted.sort_unstable();
            if counted != (0..old + change.add.len()).collect::<Vec<_>>() || change.order.first().is_some_and(|o| o.1 != 0) || change.order.windows(2).any(|w| w[1].1 > w[0].1 + 1) {
                return Err("The plan is not one");
            }
            (api.begin)(project);
            (api.hold_ui)(1);
            for a in &change.add {
                let at = (api.count)(project);
                (api.insert)(at, false);
                let t = (api.track)(project, at);
                tracks.push(t);
                if let Ok(name) = CString::new(a.name.as_str()) {
                    (api.text)(t, c"P_NAME".as_ptr(), name.as_ptr().cast_mut(), true);
                }
                (api.set_value)(t, c"D_VOL".as_ptr(), a.gain);
                for e in &a.effects {
                    api.put(t, e, LAST, &mut open);
                }
            }
            for (t, e) in &change.first {
                if let Some(t) = tracks.get(*t).filter(|_| *t < old) {
                    api.put(*t, e, FIRST, &mut open);
                }
            }
            for a in &change.again {
                let Some(t) = tracks.get(a.track).filter(|_| a.track < old) else { continue };
                let at = api.take_out(*t, &a.effects);
                for (k, e) in a.effects.iter().enumerate() {
                    api.put(*t, e, FIRST - at - k as c_int, &mut open);
                }
                if let Some(g) = a.gain {
                    (api.set_value)(*t, c"D_VOL".as_ptr(), g);
                }
            }
            for w in &change.wear {
                if let Some(t) = tracks.get(w.track) {
                    api.wear(*t, w, &mut open);
                }
            }
            // Flat while they move: a folder would take its tracks along.
            let chosen: Vec<f64> = tracks.iter().map(|t| (api.value)(*t, c"I_SELECTED".as_ptr())).collect();
            for t in &tracks {
                (api.set_value)(*t, c"I_FOLDERDEPTH".as_ptr(), 0.0);
            }
            for (to, (i, _)) in change.order.iter().enumerate() {
                if (api.track)(project, to as c_int) != tracks[*i] {
                    (api.select_only)(tracks[*i]);
                    (api.reorder)(to as c_int, 0);
                }
            }
            let depths: Vec<usize> = change.order.iter().map(|o| o.1).collect();
            for ((i, _), step) in change.order.iter().zip(steps(&depths)) {
                (api.set_value)(tracks[*i], c"I_FOLDERDEPTH".as_ptr(), f64::from(step));
            }
            for (from, to, gain) in &change.sends {
                let there = |s: c_int| (api.send_info)(tracks[*from], 0, s, c"P_DESTTRACK".as_ptr(), std::ptr::null_mut()) == tracks[*to];
                if (0..(api.sends)(tracks[*from], 0)).any(there) {
                    continue;
                }
                let s = (api.send)(tracks[*from], tracks[*to]);
                if s >= 0 {
                    (api.set_send)(tracks[*from], 0, s, c"D_VOL".as_ptr(), *gain);
                }
            }
            let of: Vec<Handle> = change.settings.iter().map(|s| s.0.clone()).collect();
            for (g, (_, v)) in api.find(project, &of).into_iter().zip(&change.settings) {
                match g {
                    Some(Grip::Param(t, fx, p)) => {
                        (api.set_fx_param)(t, fx, p, *v);
                        open.settings.push((t as usize, fx, p, *v));
                    }
                    Some(Grip::Track(t, what)) => { (api.set_value)(t, what.as_ptr(), *v); }
                    Some(Grip::Send(t, s)) => { (api.set_send)(t, 0, s, c"D_VOL".as_ptr(), *v); }
                    None => {}
                }
            }
            for (t, was) in tracks.iter().zip(chosen) {
                (api.set_value)(*t, c"I_SELECTED".as_ptr(), was);
            }
            (api.hold_ui)(-1);
            (api.relist)(false);
        }
        Ok(open)
    }

    /// What each setting is now; `None`: there is no such one.
    pub fn read_settings(&self, of: &[Handle]) -> Vec<Option<f64>> {
        let Some((api, project)) = self.session_api() else { return vec![None; of.len()] };
        // SAFETY: on the main thread, a project that exists; what is found is asked at once.
        unsafe {
            api.find(project, of).into_iter().map(|g| match g? {
                Grip::Param(t, fx, p) => Some((api.fx_param)(t, fx, p)),
                Grip::Track(t, what) => Some((api.value)(t, what.as_ptr())),
                Grip::Send(t, s) => Some((api.send_value)(t, 0, s, c"D_VOL".as_ptr())),
            }).collect()
        }
    }

    /// Our effects on each of these tracks, all they are set to.
    pub fn worn(&self, ids: &[String]) -> Vec<Vec<Worn>> {
        let Some((api, project)) = self.session_api() else { return vec![Vec::new(); ids.len()] };
        let of: Vec<Handle> = ids.iter().map(|id| Handle::Fader(id.clone())).collect();
        // SAFETY: as in `read_settings`.
        unsafe { api.find(project, &of).into_iter().map(|g| if let Some(Grip::Track(t, _)) = g { api.worn(t) } else { Vec::new() }).collect() }
    }

    /// Moves settings, inside an undo step ([`Self::begin_step`]): outside one REAPER makes its own of
    /// every effect that is touched.
    pub fn write_settings(&self, to: &[(Handle, f64)]) {
        let Some((api, project)) = self.session_api() else { return };
        let of: Vec<Handle> = to.iter().map(|t| t.0.clone()).collect();
        // SAFETY: as in `read_settings`.
        unsafe {
            for (g, (_, v)) in api.find(project, &of).into_iter().zip(to) {
                match g {
                    Some(Grip::Param(t, fx, p)) => { (api.set_fx_param)(t, fx, p, *v); }
                    Some(Grip::Track(t, what)) => { (api.set_value)(t, what.as_ptr(), *v); }
                    Some(Grip::Send(t, s)) => { (api.set_send)(t, 0, s, c"D_VOL".as_ptr(), *v); }
                    None => {}
                }
            }
        }
    }

    /// Opens an undo step. It has to be closed soon: what the user does meanwhile becomes part of it.
    pub fn begin_step(&self) {
        if let Some((api, project)) = self.session_api() {
            // SAFETY: on the main thread, a project that exists.
            unsafe { (api.begin)(project) };
        }
    }

    pub fn end_step(&self, name: &str) {
        if let (Some((api, project)), Ok(name)) = (self.session_api(), CString::new(name)) {
            // SAFETY: as in `begin_step`.
            unsafe { (api.end)(project, name.as_ptr(), -1) };
        }
    }

    /// Whether every effect has its settings.
    pub fn arrived(&self, open: &Open) -> bool {
        let Some((api, project)) = self.session_api() else { return true };
        // SAFETY: on the main thread; a track the user removed meanwhile is not asked.
        open.settings.iter().all(|&(t, fx, p, v)| unsafe { !(api.exists)(project, t as Ptr, c"MediaTrack*".as_ptr()) || ((api.fx_param)(t as Ptr, fx, p) - v).abs() < 0.01 })
    }

    /// Ends the undo step of a [`Self::change`].
    pub fn close_change(&self, called: &str) {
        let called = CString::new(format!("Mite Mix: {}", if called.is_empty() { "build" } else { called })).unwrap_or_default();
        if let Some((api, project)) = self.session_api() {
            // SAFETY: on the main thread, a project that exists.
            unsafe { (api.end)(project, called.as_ptr(), -1) };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn folders_open_and_close_where_the_depths_say() {
        // DRUMS { KICK { in, out }, SNARE { top } }, OH { l }
        assert_eq!(super::steps(&[0, 1, 2, 2, 1, 2, 0, 1]), [1, 1, 0, -1, 1, -2, 1, -1]);
        assert_eq!(super::steps(&[0, 0]), [0, 0]);
    }

    #[test]
    fn a_new_effect_is_handed_what_it_will_hear() {
        for rest in [&b""[..], &[0; 8]] {
            let json = br#"{"version":"1","params":{"a":{"f32":1.0}},"fields":{"preset":"\"x\""}}"#;
            let mut state = (json.len() as u32).to_le_bytes().to_vec();
            state.extend([0, 0, 1, 0]);
            state.extend(json);
            state.extend(rest);
            let text = super::text::encode(&state);
            assert_eq!(super::text::decode(&text).as_deref(), Some(&state[..]));
            let with = super::text::decode(&super::with_heard(&text, "0;abc").expect("a state")).expect("text");
            let len = u32::from_le_bytes(with[..4].try_into().unwrap()) as usize;
            let v: serde_json::Value = serde_json::from_slice(&with[8..8 + len]).unwrap();
            assert_eq!((v["fields"]["auto_gain"].as_str(), v["params"]["a"]["f32"].as_f64(), &with[4..8], &with[8 + len..]), (Some("0;abc"), Some(1.0), &[0, 0, 1, 0][..], rest));
        }
        assert_eq!(super::with_heard("AAAA", "x"), None);
    }
}
