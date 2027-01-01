//! What REAPER lets a plugin ask about its own track (reaper_vst3_interfaces.h, reaper_plugin.h):
//! here, the sound of the track's items as it enters the first effect, read without playing.
//! Everything is for the main thread only and says so by refusing elsewhere.

use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread::ThreadId;

type GetFunc = unsafe extern "C" fn(*const c_char) -> *mut c_void;

/// `IReaperHostApplication`, asked for in the VST3 host context (REAPER 5.02+).
#[repr(C)]
struct HostVtable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_reaper_api: unsafe extern "system" fn(*mut c_void, *const c_char) -> *mut c_void,
    get_reaper_parent: unsafe extern "system" fn(*mut c_void, u32) -> *mut c_void,
}

/// 79655E36 77EE4267 A573FEF7 4912C27C, in the order VST3 keeps ids in on each platform.
const HOST_IID: [u8; 16] = if cfg!(windows) {
    [0x36, 0x5E, 0x65, 0x79, 0xEE, 0x77, 0x67, 0x42, 0xA5, 0x73, 0xFE, 0xF7, 0x49, 0x12, 0xC2, 0x7C]
} else {
    [0x79, 0x65, 0x5E, 0x36, 0x77, 0xEE, 0x42, 0x67, 0xA5, 0x73, 0xFE, 0xF7, 0x49, 0x12, 0xC2, 0x7C]
};

/// `reaper_plugin_info_t`, as the CLAP host extension `cockos.reaper_extension` gives it.
#[repr(C)]
struct PluginInfo {
    caller_version: c_int,
    hwnd_main: *mut c_void,
    register: *const c_void,
    get_func: Option<GetFunc>,
}

type ClapContext = unsafe extern "C" fn(*const c_void, c_int) -> *mut c_void;

enum Host {
    Vst3(*mut c_void),
    Clap { host: *const c_void, context: ClapContext },
}

struct Api {
    create: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    destroy: unsafe extern "C" fn(*mut c_void),
    start: unsafe extern "C" fn(*mut c_void) -> f64,
    end: unsafe extern "C" fn(*mut c_void) -> f64,
    samples: unsafe extern "C" fn(*mut c_void, c_int, c_int, f64, c_int, *mut f64) -> c_int,
    track_value: unsafe extern "C" fn(*mut c_void, *const c_char) -> f64,
    files: Option<Files>,
    layout: Option<Layout>,
    dirty: Option<unsafe extern "C" fn(*mut c_void)>,
    session: Option<crate::session::SessionApi>,
    register: Option<crate::main_loop::Register>,
}

/// What says where an item is and what it plays.
struct Layout {
    item_value: unsafe extern "C" fn(*mut c_void, *const c_char) -> f64,
    take_value: unsafe extern "C" fn(*mut c_void, *const c_char) -> f64,
    item_info: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void) -> *mut c_void,
    file_name: unsafe extern "C" fn(*mut c_void, *mut c_char, c_int),
    kind: unsafe extern "C" fn(*mut c_void, *mut c_char, c_int),
    length: unsafe extern "C" fn(*mut c_void, *mut bool) -> f64,
    parent: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    section: unsafe extern "C" fn(*mut c_void, *mut f64, *mut f64, *mut bool) -> bool,
    markers: unsafe extern "C" fn(*mut c_void) -> c_int,
    marker: unsafe extern "C" fn(*mut c_void, c_int, *mut f64, *mut f64) -> c_int,
    edits: unsafe extern "C" fn(*mut c_void) -> c_int,
}

/// A stretch of a track that plays one file straight on: `len` s of the song from `at`, the file
/// from `from` s at `rate`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Piece {
    /// The item, and what it plays: numbers to tell them apart, the same in every session.
    pub id: u64,
    pub file: u64,
    pub at: f64,
    pub len: f64,
    pub from: f64,
    pub rate: f64,
}

/// FNV-1a: it must not change from one version to the next, it is saved.
fn number(parts: &[&[u8]]) -> u64 {
    parts.iter().flat_map(|p| p.iter().chain(&[0xff])).fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// An item that loops its file this often is not followed any further.
const MOST_LOOPS: usize = 1000;

/// `len` s of the song from `at` that play a file `whole` s long from `from` on: once round after
/// the other if it `loops`, else only what there is.
fn rounds(piece: Piece, whole: f64, loops: bool) -> Vec<Piece> {
    let Piece { at, len, from, rate, .. } = piece;
    if !loops {
        let (a, b) = (from.max(0.0), (from + len * rate).min(whole));
        return if b > a { vec![Piece { at: at + (a - from) / rate, len: (b - a) / rate, from: a, ..piece }] } else { Vec::new() };
    }
    let (mut out, mut done, mut from) = (Vec::new(), 0.0, from.rem_euclid(whole));
    while len - done > 1e-6 && out.len() < MOST_LOOPS {
        let part = ((whole - from) / rate).min(len - done);
        if part > 1e-6 {
            out.push(Piece { at: at + done, len: part, from, ..piece });
        }
        (done, from) = (done + part, 0.0);
    }
    out
}

/// The way from a track to its items' files.
struct Files {
    items: unsafe extern "C" fn(*mut c_void) -> c_int,
    item: unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void,
    take: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    source: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    rate: unsafe extern "C" fn(*mut c_void) -> c_int,
}

impl Api {
    fn load(get: impl Fn(&CStr) -> *mut c_void) -> Option<Self> {
        let f = |name: &CStr| Some(get(name)).filter(|p| !p.is_null());
        // SAFETY: as below.
        let files = || unsafe {
            type Next = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
            type Number = unsafe extern "C" fn(*mut c_void) -> c_int;
            Some(Files {
                items: std::mem::transmute::<*mut c_void, Number>(f(c"GetTrackNumMediaItems")?),
                item: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void>(f(c"GetTrackMediaItem")?),
                take: std::mem::transmute::<*mut c_void, Next>(f(c"GetActiveTake")?),
                source: std::mem::transmute::<*mut c_void, Next>(f(c"GetMediaItemTake_Source")?),
                rate: std::mem::transmute::<*mut c_void, Number>(f(c"GetMediaSourceSampleRate")?),
            })
        };
        // SAFETY: as below.
        let layout = || unsafe {
            type Value = unsafe extern "C" fn(*mut c_void, *const c_char) -> f64;
            type Text = unsafe extern "C" fn(*mut c_void, *mut c_char, c_int);
            type Number = unsafe extern "C" fn(*mut c_void) -> c_int;
            Some(Layout {
                item_value: std::mem::transmute::<*mut c_void, Value>(f(c"GetMediaItemInfo_Value")?),
                take_value: std::mem::transmute::<*mut c_void, Value>(f(c"GetMediaItemTakeInfo_Value")?),
                item_info: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void) -> *mut c_void>(f(c"GetSetMediaItemInfo")?),
                file_name: std::mem::transmute::<*mut c_void, Text>(f(c"GetMediaSourceFileName")?),
                kind: std::mem::transmute::<*mut c_void, Text>(f(c"GetMediaSourceType")?),
                length: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut bool) -> f64>(f(c"GetMediaSourceLength")?),
                parent: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> *mut c_void>(f(c"GetMediaSourceParent")?),
                section: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut f64, *mut f64, *mut bool) -> bool>(f(c"PCM_Source_GetSectionInfo")?),
                markers: std::mem::transmute::<*mut c_void, Number>(f(c"GetTakeNumStretchMarkers")?),
                marker: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, c_int, *mut f64, *mut f64) -> c_int>(f(c"GetTakeStretchMarker")?),
                edits: std::mem::transmute::<*mut c_void, Number>(f(c"GetProjectStateChangeCount")?),
            })
        };
        // SAFETY: REAPER's functions of these names have these types (reaper_plugin_functions.h).
        unsafe {
            Some(Self {
                create: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> *mut c_void>(f(c"CreateTrackAudioAccessor")?),
                destroy: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(f(c"DestroyAudioAccessor")?),
                start: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> f64>(f(c"GetAudioAccessorStartTime")?),
                end: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> f64>(f(c"GetAudioAccessorEndTime")?),
                samples: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, c_int, c_int, f64, c_int, *mut f64) -> c_int>(f(c"GetAudioAccessorSamples")?),
                track_value: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *const c_char) -> f64>(f(c"GetMediaTrackInfo_Value")?),
                files: files(),
                layout: layout(),
                session: crate::session::SessionApi::load(&get),
                dirty: f(c"MarkProjectDirty").map(|p| std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(p)),
            register: {
                let f = get(c"plugin_register");
                // SAFETY: REAPER's function of this name and signature.
                (!f.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, crate::main_loop::Register>(f) })
            },
            })
        }
    }
}

/// The items of the track a plugin instance is on.
pub struct TrackItems {
    host: Host,
    api: Api,
    main: ThreadId,
    reading: Mutex<Option<Reading>>,
    /// The rate the song plays at (0: not said).
    song_rate: AtomicU32,
}

/// A reader kept open from slice to slice. (Opened anew it starts up to a sample of the file's
/// off where it stopped, when the file's rate is not the project's.)
struct Reading {
    accessor: *mut c_void,
    track: *mut c_void,
    /// The media playback offset, s, and the song sample and rate it reads next at.
    late: f64,
    next: i64,
    rate: u32,
}

// SAFETY: every use of the pointers checks that it is on the main thread first.
unsafe impl Send for TrackItems {}
// SAFETY: as above.
unsafe impl Sync for TrackItems {}

/// Frames asked for at once.
const CHUNK: usize = 1 << 14;

impl TrackItems {
    /// From the context `Vst3Plugin::vst3_host` got; `None` outside REAPER. Main thread.
    ///
    /// # Safety
    /// `context` must be null or a live `FUnknown`. What comes back must be dropped at the latest
    /// in `vst3_host_gone`, on the main thread.
    pub unsafe fn from_vst3(context: *mut c_void) -> Option<Self> {
        if context.is_null() {
            return None;
        }
        // SAFETY: a COM object starts with its vtable, `FUnknown`'s three functions first; REAPER
        // answers for its own interface.
        unsafe {
            let mut host = std::ptr::null_mut();
            let found = ((**context.cast::<*const HostVtable>()).query_interface)(context, &HOST_IID, &mut host);
            if found != 0 || host.is_null() {
                return None;
            }
            let table = &**host.cast::<*const HostVtable>();
            let Some(api) = Api::load(|name| (table.get_reaper_api)(host, name.as_ptr())) else {
                (table.release)(host);
                return None;
            };
            Some(Self { host: Host::Vst3(host), api, main: std::thread::current().id(), reading: Mutex::new(None), song_rate: AtomicU32::new(0) })
        }
    }

    /// From the host `ClapPlugin::clap_host` got; `None` outside REAPER. Main thread.
    ///
    /// # Safety
    /// `host` must be null or a live `clap_host` past `init`. What comes back must be dropped at
    /// the latest in `clap_host_gone`.
    pub unsafe fn from_clap(host: *const c_void) -> Option<Self> {
        if host.is_null() {
            return None;
        }
        let clap = host.cast::<clap_sys::host::clap_host>();
        // SAFETY: as the caller promises; the extension is REAPER's own struct.
        unsafe {
            let info = ((*clap).get_extension?)(clap, c"cockos.reaper_extension".as_ptr()).cast::<PluginInfo>();
            let get = (!info.is_null()).then(|| (*info).get_func).flatten()?;
            let context = get(c"clap_get_reaper_context".as_ptr());
            if context.is_null() {
                return None;
            }
            let context = std::mem::transmute::<*mut c_void, ClapContext>(context);
            Some(Self { host: Host::Clap { host, context }, api: Api::load(|name| get(name.as_ptr()))?, main: std::thread::current().id(), reading: Mutex::new(None), song_rate: AtomicU32::new(0) })
        }
    }

    /// From now on [`crate::main_loop::post`] works for instance `user`, until
    /// [`crate::main_loop::leave`]. On the main thread; whether it does.
    pub fn join_main_loop(&self, user: usize) -> bool {
        self.on_main() && crate::main_loop::join(user, self.api.register)
    }

    /// Whether this is the thread REAPER may be asked on.
    pub fn on_main(&self) -> bool {
        std::thread::current().id() == self.main
    }

    fn reading(&self) -> MutexGuard<'_, Option<Reading>> {
        self.reading.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The track, asked anew each time, so that it is one that exists; `None` off the main thread
    /// or on no track (an item's own effects).
    fn track(&self) -> Option<*mut c_void> {
        self.parent(1)
    }

    /// What the instance is in: 1, a track; 3, a project.
    fn parent(&self, which: u8) -> Option<*mut c_void> {
        if !self.on_main() {
            return None;
        }
        // SAFETY: on the main thread, with the live host.
        let parent = unsafe {
            match self.host {
                Host::Vst3(h) => ((**h.cast::<*const HostVtable>()).get_reaper_parent)(h, u32::from(which)),
                Host::Clap { host, context } => context(host, c_int::from(which)),
            }
        };
        (!parent.is_null()).then_some(parent)
    }

    /// The whole project, and what changes it (`session`). `None` off the main thread.
    pub(crate) fn session_api(&self) -> Option<(&crate::session::SessionApi, *mut c_void)> {
        Some((self.api.session.as_ref()?, self.parent(3)?))
    }

    /// A number for the project (the tab) the instance is in, to tell it from the others open; 0
    /// off the main thread or when REAPER does not say.
    pub fn project(&self) -> usize {
        self.parent(3).map_or(0, |p| p as usize)
    }

    /// Tells REAPER the project has something to save. (It sees parameters change, nothing else.)
    /// Does nothing off the main thread.
    pub fn mark_changed(&self) {
        if let (Some(project), Some(dirty)) = (self.parent(3), self.api.dirty) {
            // SAFETY: on the main thread, a project that exists.
            unsafe { dirty(project) };
        }
    }

    /// The rate the song plays at: a playback offset given in samples is in these, whatever rate
    /// the files are read at.
    pub fn plays_at(&self, rate: u32) {
        self.song_rate.store(rate, Ordering::Relaxed);
    }

    /// The sample rate of the track's files: the first item's that has one. Read at that rate the
    /// items come some thirty times faster than converted to another.
    pub fn file_rate(&self) -> Option<u32> {
        self.file_rate_of(self.track()?)
    }

    pub(crate) fn file_rate_of(&self, track: *mut c_void) -> Option<u32> {
        let f = self.api.files.as_ref().filter(|_| self.on_main())?;
        // SAFETY: on the main thread; each comes from the one before and is checked.
        unsafe {
            (0..(f.items)(track)).find_map(|i| {
                let there = |p: *mut c_void| (!p.is_null()).then_some(p);
                let source = there((f.source)(there((f.take)(there((f.item)(track, i))?))?))?;
                u32::try_from((f.rate)(source)).ok().filter(|r| *r > 0)
            })
        }
    }

    /// A number that changes with every edit of the project; `None` off the main thread.
    pub fn edits(&self) -> Option<i32> {
        let (project, l) = (self.parent(3)?, self.api.layout.as_ref()?);
        // SAFETY: on the main thread, a project that exists.
        Some(unsafe { (l.edits)(project) })
    }

    /// What the track plays, stretch by stretch, as the effects hear it; `None` off the main
    /// thread, on no track, or in a REAPER that cannot say.
    pub fn layout(&self) -> Option<Vec<Piece>> {
        let (track, l, f) = (self.track()?, self.api.layout.as_ref()?, self.api.files.as_ref()?);
        let there = |p: *mut c_void| (!p.is_null()).then_some(p);
        let mut out = Vec::new();
        // SAFETY: on the main thread; each comes from the one before and is checked, and the names
        // are of the types asked for.
        unsafe {
            let late = self.late(track, 48_000);
            let lanes = (self.api.track_value)(track, c"I_FREEMODE".as_ptr()) == 2.0;
            for i in 0..(f.items)(track) {
                let Some(item) = there((f.item)(track, i)) else { continue };
                let value = |name: &CStr| (l.item_value)(item, name.as_ptr());
                let lane = value(c"C_LANEPLAYS");
                if value(c"B_MUTE_ACTUAL") != 0.0 || lane < 0.0 || lanes && lane == 0.0 {
                    continue;
                }
                let Some(take) = there((f.take)(item)) else { continue };
                let of_take = |name: &CStr| (l.take_value)(take, name.as_ptr());
                let id = there((l.item_info)(item, c"GUID".as_ptr(), std::ptr::null_mut())).map_or(0, |g| number(&[&*g.cast::<[u8; 16]>()]));
                let piece = Piece { id, file: 0, at: value(c"D_POSITION") + late, len: value(c"D_LENGTH"), from: of_take(c"D_STARTOFFS"), rate: of_take(c"D_PLAYRATE") };
                if ![piece.at, piece.len, piece.from, piece.rate].iter().all(|v| v.is_finite()) || piece.len <= 0.0 || piece.rate <= 0.0 {
                    continue;
                }
                out.extend(self.plays(l, f, take, piece, value(c"B_LOOPSRC") != 0.0));
            }
        }
        Some(out)
    }

    /// The files `take` plays, `piece` saying when and how fast.
    ///
    /// # Safety
    /// Main thread; `take` exists.
    unsafe fn plays(&self, l: &Layout, f: &Files, take: *mut c_void, piece: Piece, loops: bool) -> Vec<Piece> {
        // One that can only be followed whole: what it is made of tells it from others.
        let whole = |parts: &[&[u8]]| {
            let bits = [piece.from.to_bits().to_le_bytes(), piece.rate.to_bits().to_le_bytes()];
            let parts: Vec<&[u8]> = parts.iter().copied().chain(bits.iter().map(|b| &b[..])).collect();
            vec![Piece { file: number(&parts), from: 0.0, rate: 1.0, ..piece }]
        };
        let text = |get: unsafe extern "C" fn(*mut c_void, *mut c_char, c_int), of: *mut c_void| {
            let mut buf = vec![0u8; 4096];
            // SAFETY: `of` exists; the buffer is as long as said, less the zero it may leave out.
            unsafe { get(of, buf.as_mut_ptr().cast(), buf.len() as c_int - 1) };
            buf.truncate(buf.iter().position(|b| *b == 0).unwrap_or(0));
            buf
        };
        // SAFETY: as the caller promises; what comes back is checked.
        unsafe {
            let top = (f.source)(take);
            // (A section of a file, or one reversed, has the file under it.)
            let (mut root, mut from, mut odd) = (top, 0.0, top.is_null());
            for _ in 0..8 {
                if root.is_null() || text(l.kind, root) != b"SECTION" {
                    break;
                }
                let (mut a, mut len, mut back) = (0.0, 0.0, false);
                odd |= !(l.section)(root, &mut a, &mut len, &mut back) || back;
                from += a;
                root = (l.parent)(root);
            }
            // (By the file's own name: a project that was moved still knows its files.)
            let path = if root.is_null() { Vec::new() } else { text(l.file_name, root) };
            let name = path.rsplit(|b| matches!(b, b'/' | b'\\')).next().unwrap_or_default();
            if name.is_empty() {
                return whole(&[&piece.id.to_le_bytes()]);
            }
            let length = |s: *mut c_void| { let mut beats = false; let v = (l.length)(s, &mut beats); if beats || !v.is_finite() { 0.0 } else { v } };
            let (long, all) = (length(top), length(root));
            let bent = (l.markers)(take);
            if odd || bent > 0 || long <= 1e-3 {
                let mut bends = Vec::new();
                for i in 0..bent {
                    let (mut a, mut b) = (0.0, 0.0);
                    (l.marker)(take, i, &mut a, &mut b);
                    bends.extend(a.to_bits().to_le_bytes().into_iter().chain(b.to_bits().to_le_bytes()));
                }
                return whole(&[name, &bends, &[u8::from(odd)], &from.to_bits().to_le_bytes()]);
            }
            let file = number(&[name, &((all * 1e3).round() as u64).to_le_bytes()]);
            rounds(Piece { file, ..piece }, long, loops).into_iter().map(|p| Piece { from: p.from + from, ..p }).collect()
        }
    }

    /// The track's media playback offset, s: the effects hear it that much later. `rate`: for one
    /// in samples, unless the song's is known.
    ///
    /// # Safety
    /// Main thread; `track` exists.
    unsafe fn late(&self, track: *mut c_void, rate: u32) -> f64 {
        let song = match self.song_rate.load(Ordering::Relaxed) { 0 => rate, r => r };
        // SAFETY: as the caller promises.
        let value = |name: &CStr| unsafe { (self.api.track_value)(track, name.as_ptr()) };
        // Bit 0: off; bit 1: in samples.
        let (flags, offset) = (value(c"I_PLAY_OFFSET_FLAG") as i64, value(c"D_PLAY_OFFSET"));
        if flags & 1 != 0 || !offset.is_finite() { 0.0 } else if flags & 2 != 0 { offset / f64::from(song) } else { offset }
    }

    /// A reader on the track, and the track's media playback offset, s (the reader leaves it out,
    /// the effects hear it); `None` off the main thread. `track` exists.
    fn open(&self, track: *mut c_void, rate: u32) -> Option<(*mut c_void, f64)> {
        if !self.on_main() {
            return None;
        }
        // SAFETY: on the main thread, a track that exists.
        unsafe {
            let offset = self.late(track, rate);
            let accessor = (self.api.create)(track);
            (!accessor.is_null()).then_some((accessor, offset))
        }
    }

    /// From where to where in the song, s, there are items.
    pub fn span(&self, rate: u32) -> Option<(f64, f64)> {
        self.span_of(self.track()?, rate)
    }

    pub(crate) fn span_of(&self, track: *mut c_void, rate: u32) -> Option<(f64, f64)> {
        let (a, late) = self.open(track, rate)?;
        // SAFETY: just opened, on the main thread.
        let (from, to) = unsafe {
            let span = ((self.api.start)(a) + late, (self.api.end)(a) + late);
            (self.api.destroy)(a);
            span
        };
        (from.is_finite() && to.is_finite() && to > from).then_some((from, to))
    }

    /// The items' sound from song sample `from` at `rate`, its two channels' mean, silence between
    /// items; as many of `n` samples as fit into `budget`, at least one chunk. Slices that follow
    /// each other are read as one; [`Self::close`] when done.
    pub fn read(&self, from: i64, rate: u32, n: usize, budget: std::time::Duration) -> Option<Vec<f32>> {
        self.read_of(self.track()?, from, rate, n, budget)
    }

    pub(crate) fn read_of(&self, track: *mut c_void, from: i64, rate: u32, n: usize, budget: std::time::Duration) -> Option<Vec<f32>> {
        let t = std::time::Instant::now();
        if !self.on_main() {
            return None;
        }
        if !self.reading().as_ref().is_some_and(|r| r.next == from && r.rate == rate && r.track == track) {
            self.close();
            let (accessor, late) = self.open(track, rate)?;
            *self.reading() = Some(Reading { accessor, track, late, next: from, rate });
        }
        let mut reading = self.reading();
        let r = reading.as_mut()?;
        let mut out = Vec::with_capacity(n.min(1 << 18));
        let mut chunk = vec![0.0f64; 2 * CHUNK];
        while out.len() < n && (out.is_empty() || t.elapsed() < budget) {
            let k = CHUNK.min(n - out.len());
            chunk.fill(0.0);
            // SAFETY: the accessor is open; `chunk` holds two channels of `k`.
            let got = unsafe { (self.api.samples)(r.accessor, rate as c_int, 2, r.next as f64 / f64::from(rate) - r.late, k as c_int, chunk.as_mut_ptr()) };
            if got < 0 {
                return None;
            }
            r.next += k as i64;
            out.extend(chunk[..2 * k].chunks_exact(2).map(|c| if got == 0 { 0.0 } else { (0.5 * (c[0] + c[1])) as f32 }));
        }
        Some(out)
    }

    /// Lets the reader go. Does nothing off the main thread.
    pub fn close(&self) {
        if self.on_main() {
            if let Some(r) = self.reading().take() {
                // SAFETY: opened by us, on the main thread.
                unsafe { (self.api.destroy)(r.accessor) };
            }
        }
    }
}

impl Drop for TrackItems {
    fn drop(&mut self) {
        self.close();
        if let Host::Vst3(h) = self.host {
            // (Off the main thread the reference is left: a leak, not a crash.)
            if self.on_main() {
                // SAFETY: the reference `query_interface` gave us.
                unsafe { ((**h.cast::<*const HostVtable>()).release)(h) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_looped_item_plays_its_file_round_and_round() {
        let p = Piece { at: 10.0, len: 5.0, from: 1.0, rate: 1.0, ..Piece::default() };
        let of = |v: Vec<Piece>| v.iter().map(|p| (p.at, p.len, p.from)).collect::<Vec<_>>();
        assert_eq!(of(rounds(p, 3.0, true)), [(10.0, 2.0, 1.0), (12.0, 3.0, 0.0)]);
        assert_eq!(of(rounds(p, 3.0, false)), [(10.0, 2.0, 1.0)]);
        assert_eq!(of(rounds(Piece { from: -1.0, rate: 2.0, ..p }, 3.0, false)), [(10.5, 1.5, 0.0)]);
        assert_eq!(of(rounds(Piece { from: -1.0, len: 1.5, ..p }, 3.0, true)), [(10.0, 1.0, 2.0), (11.0, 0.5, 0.0)]);
    }
}
