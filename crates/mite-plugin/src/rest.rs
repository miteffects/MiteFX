//! Sleep in silence (docs/design/performance-plan.md, step 2). Nothing coming in and nothing going
//! out cost as much as music: 47 % of a core over the user's project, with every track silent.
//!
//! A plugin asks [`Rest::asleep`] first and tells [`Rest::heard`] what it put out. Once the input
//! is digital silence, the output has died away, no parameter moves and all of that has lasted
//! longer than the plugin remembers, its block is silence and its engine is left alone. The first
//! sound, a parameter moved or the editor opened (its history keeps moving) wakes it, at the start
//! of that block. Offline nothing sleeps: a render is the same every time.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use nih_plug::prelude::{AuxiliaryBuffers, Buffer, BufferConfig, ParamPtr, Params, ProcessMode};

/// The largest input that is still silence: −180 dBFS.
const SILENT_IN: f32 = 1e-9;
/// The largest output that has died away: −140 dBFS.
const SILENT_OUT: f32 = 1e-7;

/// How long every plugin here remembers, seconds: the longest release (2.5 s) falls from 40 dB of
/// reduction to a hundredth of one in 20.
pub const MEMORY_S: f32 = 20.0;

/// Windows open per instance, by the address of its parameters (which the plugin and its editor
/// share, and which lives as long as either).
static WINDOWS: Mutex<Vec<(usize, Weak<AtomicUsize>)>> = Mutex::new(Vec::new());

/// How many editor windows the instance with these parameters has open. Main thread.
pub(crate) fn windows(params: &Arc<dyn Params>) -> Arc<AtomicUsize> {
    let at = Arc::as_ptr(params).cast::<()>() as usize;
    let mut all = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(_, w)| w.strong_count() > 0);
    if let Some(w) = all.iter().find(|(a, _)| *a == at).and_then(|(_, w)| w.upgrade()) {
        return w;
    }
    let w = Arc::new(AtomicUsize::new(0));
    all.push((at, Arc::downgrade(&w)));
    w
}

/// An open editor window: counted until it is dropped.
pub(crate) struct OpenWindow(Arc<AtomicUsize>);

impl OpenWindow {
    pub(crate) fn new(windows: Arc<AtomicUsize>) -> Self {
        windows.fetch_add(1, Ordering::AcqRel);
        Self(windows)
    }
}

impl Drop for OpenWindow {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct Rest {
    /// Keeps the pointers below alive.
    _params: Arc<dyn Params>,
    list: Vec<ParamPtr>,
    windows: Arc<AtomicUsize>,
    /// How long the plugin remembers, seconds and samples.
    memory_s: f32,
    memory: usize,
    /// Samples of silence in and out so far.
    quiet: usize,
    /// The block at hand came in silent.
    silent_in: bool,
    /// The parameters' values, as one number.
    values: u64,
    offline: bool,
}

impl Rest {
    /// `memory_s`: silence this long leaves nothing in the plugin that the next sound could tell
    /// (releases, holds, windows and latency run out). Main thread; allocates.
    pub fn new(params: Arc<dyn Params>, memory_s: f32) -> Self {
        let list = params.param_map().into_iter().map(|(_, p, _)| p).collect();
        let windows = windows(&params);
        Self { _params: params, list, windows, memory_s, memory: usize::MAX, quiet: 0, silent_in: false, values: 0, offline: false }
    }

    /// From `initialize`.
    pub fn prepare(&mut self, config: &BufferConfig) {
        self.memory = (self.memory_s * config.sample_rate) as usize;
        self.set_offline(config.process_mode != ProcessMode::Realtime);
    }

    /// From `process_mode_changed`.
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
        self.quiet = 0;
    }

    fn values(&self) -> u64 {
        // SAFETY: the parameters live as long as `_params`.
        self.list.iter().fold(0xcbf2_9ce4_8422_2325, |h, p| (h ^ u64::from(unsafe { p.unmodulated_normalized_value() }.to_bits())).wrapping_mul(0x0100_0000_01b3).rotate_left(5))
    }

    /// Before a block: whether the plugin sleeps through it (`buffer` is then silence, and the
    /// block is done). Lock- and allocation-free.
    pub fn asleep(&mut self, buffer: &mut Buffer, aux: &AuxiliaryBuffers) -> bool {
        // (Written so that a NaN is not silence.)
        let silent = |channels: &[&mut [f32]]| channels.iter().all(|c| c.iter().fold(true, |s, v| s & (v.abs() <= SILENT_IN)));
        self.silent_in = !self.offline && self.windows.load(Ordering::Acquire) == 0 && silent(buffer.as_slice_immutable()) && aux.inputs.iter().all(|b| silent(b.as_slice_immutable()));
        if !self.silent_in {
            self.quiet = 0;
            return false;
        }
        let values = self.values();
        if values != self.values {
            self.values = values;
            self.quiet = 0;
        }
        if self.quiet < self.memory {
            return false;
        }
        for c in buffer.as_slice() {
            c.fill(0.0);
        }
        true
    }

    /// After a block the plugin worked on: what it put out.
    pub fn heard(&mut self, buffer: &Buffer) {
        if !self.silent_in {
            return;
        }
        let out = buffer.as_slice_immutable();
        if out.iter().all(|c| c.iter().fold(true, |s, v| s & (v.abs() <= SILENT_OUT))) {
            self.quiet = self.quiet.saturating_add(buffer.samples());
        } else {
            self.quiet = 0;
        }
    }
}
