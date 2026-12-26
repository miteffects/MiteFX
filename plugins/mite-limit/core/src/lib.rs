//! Mite Limit: the true-peak limiter — engine (`dsp`, also re-exported at the root for hosts that
//! want the engine alone), parameters and editor. The plugin crate (`mite_limit`) adds the entry
//! points; hosts that embed the plugin (Nova) link this.

use std::sync::Arc;

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{AtomicF32, HistoryTap};

/// The engine. Re-exported at the root, so a test can link the engine beside another plugin.
pub mod dsp;
pub use dsp::*;
pub mod editor;
pub mod params;
pub mod presets;

pub use dsp::{record, LoudnessTap, HISTORY_RECORDS};

/// Audio → UI telemetry (and the loudness reset, UI → audio). Lock-free and allocation-free on
/// the audio side.
pub struct LimitShared {
    /// One record per 5 ms slice (`dsp::record`).
    pub history: HistoryTap<{ record::WIDTH }>,
    pub loudness: LoudnessTap,
    pub sample_rate: AtomicF32,
    /// The latency the engine runs with, samples.
    pub latency: AtomicF32,
    /// Snapshots A–D and the current preset (the parameters' stores, shared with the editor).
    pub snapshots: Arc<Snapshots>,
    pub preset: Arc<CurrentPreset>,
    /// The history's level range picked by hand (0: Auto; the parameters' store).
    pub display_range: Arc<AtomicF32>,
    /// The gain-reduction gauge's scale (0: Auto; the parameters' store).
    pub gr_range: Arc<AtomicF32>,
}

impl LimitShared {
    pub fn new() -> Self {
        Self::with_stores(Arc::new(Snapshots::new()), Arc::new(CurrentPreset::default()), Arc::new(AtomicF32::new(params::LEVEL_RANGE_DEFAULT)), Arc::new(AtomicF32::new(params::GR_RANGE_DEFAULT)))
    }

    pub fn with_stores(snapshots: Arc<Snapshots>, preset: Arc<CurrentPreset>, display_range: Arc<AtomicF32>, gr_range: Arc<AtomicF32>) -> Self {
        Self {
            history: HistoryTap::new(HISTORY_RECORDS),
            loudness: LoudnessTap::new(),
            sample_rate: AtomicF32::new(48_000.0),
            latency: AtomicF32::new(dsp::latency_for(&dsp::LimitSettings::default(), 48_000.0) as f32),
            snapshots,
            preset,
            display_range,
            gr_range,
        }
    }
}

impl Default for LimitShared {
    fn default() -> Self {
        Self::new()
    }
}
