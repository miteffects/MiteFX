//! Mite Gate: gate, expander and ducker — engine, parameters and editor. The plugin crate
//! (`mite_gate`) adds the entry points; hosts that embed the plugin (Nova) link this.

use std::sync::Arc;

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{AtomicF32, HistoryTap, SpectrumTap};

pub mod dsp;
pub mod editor;
pub mod params;
pub mod presets;

use dsp::{record, HISTORY_RECORDS};
/// Audio → UI telemetry. Lock-free and allocation-free on the audio side.
pub struct GateShared {
    pub history: HistoryTap<{ record::WIDTH }>,
    /// The key (before the sidechain EQ, mono), for its spectrum under the EQ.
    pub key_spectrum: SpectrumTap,
    pub sample_rate: AtomicF32,
    pub latency: AtomicF32,
    pub snapshots: Arc<Snapshots>,
    pub preset: Arc<CurrentPreset>,
    pub display_range: Arc<AtomicF32>,
    /// The gain-reduction gauge's scale (0: Auto; the parameters' store).
    pub gr_range: Arc<AtomicF32>,
}

impl GateShared {
    pub fn new() -> Self {
        Self::with_stores(Arc::new(Snapshots::new()), Arc::new(CurrentPreset::default()), Arc::new(AtomicF32::new(params::LEVEL_RANGE_DEFAULT)), Arc::new(AtomicF32::new(params::GR_RANGE_DEFAULT)))
    }

    pub fn with_stores(snapshots: Arc<Snapshots>, preset: Arc<CurrentPreset>, display_range: Arc<AtomicF32>, gr_range: Arc<AtomicF32>) -> Self {
        Self { history: HistoryTap::new(HISTORY_RECORDS), key_spectrum: SpectrumTap::new(mite_dsp::analyzer::ANALYZER_SIZE), sample_rate: AtomicF32::new(48_000.0), latency: AtomicF32::new(0.0), snapshots, preset, display_range, gr_range }
    }
}

impl Default for GateShared {
    fn default() -> Self {
        Self::new()
    }
}
