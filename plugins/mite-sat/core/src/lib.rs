//! Mite Sat: saturation — engine, parameters and editor. The plugin crate (`mite_sat`) adds the
//! entry points; hosts that embed the plugin (Nova) link this.

use std::sync::Arc;

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{AtomicF32, HistoryTap, SpectrumTap};

pub mod dsp;
pub mod editor;
pub mod migrate;
pub mod params;
pub mod presets;

use dsp::{record, HISTORY_RECORDS};

/// Audio → UI telemetry. Lock-free and allocation-free on the audio side.
pub struct SatShared {
    /// One record per 5 ms slice (`dsp::record`).
    pub history: HistoryTap<{ record::WIDTH }>,
    /// The input and the output (mono), for the spectrum and the harmonics it adds.
    pub spectrum: SpectrumTap,
    pub post: SpectrumTap,
    pub sample_rate: AtomicF32,
    /// The latency the engine runs with, samples.
    pub latency: AtomicF32,
    /// Snapshots A–D and the current preset (the parameters' stores, shared with the editor).
    pub snapshots: Arc<Snapshots>,
    pub preset: Arc<CurrentPreset>,
    /// The measured auto gain (the parameters' store, saved with the session).
    pub auto: Arc<mite_dsp::auto_gain::AutoGain>,
    /// The modulation matrix now (sources, LFO places, offsets).
    pub matrix: mite_core::modmatrix::MatrixTap,
}

impl SatShared {
    pub fn new() -> Self {
        Self::with_stores(Arc::new(Snapshots::new()), Arc::new(CurrentPreset::default()))
    }

    pub fn with_stores(snapshots: Arc<Snapshots>, preset: Arc<CurrentPreset>) -> Self {
        Self {
            history: HistoryTap::new(HISTORY_RECORDS),
            spectrum: SpectrumTap::new(editor::ANALYZER_SIZE),
            post: SpectrumTap::new(editor::ANALYZER_SIZE),
            sample_rate: AtomicF32::new(48_000.0),
            latency: AtomicF32::new(mite_dsp::oversample::Oversampler::latency_of(4, mite_dsp::oversample::Filter::MinimumPhase) as f32),
            snapshots,
            preset,
            auto: Arc::default(),
            matrix: mite_core::modmatrix::MatrixTap::new(),
        }
    }
}

impl Default for SatShared {
    fn default() -> Self {
        Self::new()
    }
}
