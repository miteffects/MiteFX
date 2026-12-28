//! Mite EQ — engine, parameters and editor. The plugin crate (`mite_eq`) adds the entry points;
//! hosts that embed the plugin (Nova) link this.

use std::sync::Arc;

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{AtomicF32, Registry, SpectrumTap, StereoMeter};
use mite_dsp::MINUS_INFINITY_DB;

pub mod dsp;
pub mod editor;
pub mod params;
pub mod presets;
pub mod reference;

use params::BANDS;

/// Points of the spectral stage's telemetry: the analyzer's points (log-spaced over the plot's
/// range), which the spectral detector also works on.
pub const SPECTRAL_POINTS: usize = mite_dsp::analyzer::SPECTRUM_POINTS;

/// The frequency of spectral telemetry point `i`.
pub use mite_dsp::analyzer::spectrum_point_freq as spectral_point_freq;

/// Every live Mite EQ in this process: editors compare their track with the others' (masking)
/// and can carve on them.
pub static INSTANCES: Registry<EqShared> = Registry::new();

/// Audio → UI telemetry. Everything is lock-free and allocation-free on the audio side.
pub struct EqShared {
    pub meter: StereoMeter,
    pub pre: SpectrumTap,
    pub post: SpectrumTap,
    /// The sidechain input (mono sum; silence while unconnected), for the masking view and EQ
    /// Match's reference.
    pub sidechain: SpectrumTap,
    pub sample_rate: AtomicF32,
    /// Each band's current dynamic gain, dB.
    pub dynamic: [AtomicF32; BANDS],
    /// Each band's detected level, dBFS (dynamic bands only).
    pub level: [AtomicF32; BANDS],
    /// The latency the engine runs with, samples.
    pub latency: AtomicF32,
    /// The spectral stage's total gain at each [`spectral_point_freq`], dB (all 0 while it is off).
    pub spectral: [AtomicF32; SPECTRAL_POINTS],
    /// The band whose per-bin detail the editor shows (the selected one), set by the editor, and
    /// that band's detected level and threshold (dBFS) and applied gain (dB) at each
    /// [`spectral_point_freq`]. Level and threshold are −150 where the band does not listen.
    pub focus: AtomicF32,
    pub focus_level: [AtomicF32; SPECTRAL_POINTS],
    pub focus_threshold: [AtomicF32; SPECTRAL_POINTS],
    pub focus_gain: [AtomicF32; SPECTRAL_POINTS],
    /// Snapshots A–D and the current preset (the parameters' stores, shared with the editor).
    pub snapshots: Arc<Snapshots>,
    /// The plot's dB range picked by hand (0: Auto; the parameters' store, saved with the state).
    pub display_range: Arc<AtomicF32>,
    /// Whether the masking regions are shown (the parameters' store, saved with the state).
    pub show_masking: Arc<std::sync::atomic::AtomicBool>,
    /// Focus mode (the parameters' store, saved with the state).
    pub focus_mode: Arc<std::sync::atomic::AtomicBool>,
    pub preset: Arc<CurrentPreset>,
    /// The measured auto gain (the parameters' store, saved with the session).
    pub auto: Arc<mite_dsp::auto_gain::AutoGain>,
    /// This instance's parameters for other instances' editors to write (a carve), once its own
    /// editor has opened (UI threads only).
    pub remote: std::sync::Mutex<Option<mite_plugin::SharedParamHost>>,
}

impl EqShared {
    pub fn new() -> Self {
        Self::with_stores(Arc::new(Snapshots::new()), Arc::new(CurrentPreset::default()))
    }

    /// Telemetry around the parameters' snapshot and preset stores.
    pub fn with_stores(snapshots: Arc<Snapshots>, preset: Arc<CurrentPreset>) -> Self {
        Self {
            snapshots,
            preset,
            auto: Arc::default(),
            meter: StereoMeter::new(MINUS_INFINITY_DB),
            pre: SpectrumTap::new(editor::ANALYZER_SIZE),
            post: SpectrumTap::new(editor::ANALYZER_SIZE),
            sidechain: SpectrumTap::new(editor::ANALYZER_SIZE),
            sample_rate: AtomicF32::new(48_000.0),
            dynamic: std::array::from_fn(|_| AtomicF32::new(0.0)),
            level: std::array::from_fn(|_| AtomicF32::new(-120.0)),
            latency: AtomicF32::new(0.0),
            spectral: std::array::from_fn(|_| AtomicF32::new(0.0)),
            focus: AtomicF32::new(-1.0),
            focus_level: std::array::from_fn(|_| AtomicF32::new(-150.0)),
            focus_threshold: std::array::from_fn(|_| AtomicF32::new(-150.0)),
            focus_gain: std::array::from_fn(|_| AtomicF32::new(0.0)),
            remote: std::sync::Mutex::new(None),
            display_range: Arc::new(AtomicF32::new(0.0)),
            show_masking: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            focus_mode: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

impl Default for EqShared {
    fn default() -> Self {
        Self::new()
    }
}
