//! Mite Limit: a brickwall limiter (BLUEPRINT §6.3, docs/design/limit-brief.md). The ceiling
//! holds in sample peak always (proved) and in true peak when True Peak is on; oversampled up
//! to 16×, six styles, EBU R128 loudness.
//!
//! The plugin itself: everything else is in `mite_limit_core` (also what hosts embed).

use std::num::NonZeroU32;
use std::sync::Arc;

use nih_plug::prelude::*;

pub use mite_limit_core::*;

use dsp::LimitEngine;
use params::LimitParams;

pub struct MiteLimit {
    params: Arc<LimitParams>,
    engine: LimitEngine,
    shared: Arc<LimitShared>,
    /// The latency last reported to the host, samples.
    reported_latency: u32,
    /// Sleeps when nothing comes in or goes out.
    rest: mite_plugin::rest::Rest,
}

impl Default for MiteLimit {
    fn default() -> Self {
        let params = Arc::new(LimitParams::default());
        let engine = LimitEngine::new(48_000.0, &params.settings());
        let shared = Arc::new(LimitShared::with_stores(params.snapshots.clone(), params.preset.clone(), params.display_range.clone(), params.gr_range.clone()));
        let rest = mite_plugin::rest::Rest::new(params.clone(), mite_plugin::rest::MEMORY_S);
        Self { params, engine, shared, reported_latency: 0, rest }
    }
}

impl Plugin for MiteLimit {
    const NAME: &'static str = "Mite Limit";
    const VENDOR: &'static str = "MiteFX";
    const URL: &'static str = "https://github.com/ansabic/MiteFX";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout { main_input_channels: NonZeroU32::new(2), main_output_channels: NonZeroU32::new(2), ..AudioIOLayout::const_default() },
        AudioIOLayout { main_input_channels: NonZeroU32::new(1), main_output_channels: NonZeroU32::new(1), ..AudioIOLayout::const_default() },
    ];

    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[]);
        mite_plugin::state::keep_in_range("Mite Limit", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let shared = self.shared.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Limit", editor::ACCENT, move || editor::LimitView::new(shared.clone()))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.rest.prepare(config);
        let settings = self.params.settings();
        self.engine.prepare(config.sample_rate, &settings);
        self.shared.sample_rate.store(config.sample_rate);
        self.reported_latency = self.engine.latency() as u32;
        context.set_latency_samples(self.reported_latency);
        self.shared.latency.store(self.reported_latency as f32);
        true
    }

    fn process_mode_changed(&mut self, mode: ProcessMode) {
        self.rest.set_offline(mode == ProcessMode::Offline);
    }

    fn reset(&mut self) {
        let settings = self.params.settings();
        self.engine.reset(&settings);
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        if self.rest.asleep(buffer, aux) {
            return ProcessStatus::Normal;
        }
        let settings = self.params.settings();
        self.engine.process(buffer.as_slice(), &settings, &self.shared.history, &self.shared.loudness);
        // A lookahead, true peak or oversampling change switched the latency behind its dip.
        let latency = self.engine.latency() as u32;
        if latency != self.reported_latency {
            self.reported_latency = latency;
            context.set_latency_samples(latency);
            self.shared.latency.store(latency as f32);
        }
        self.rest.heard(buffer);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for MiteLimit {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.limit";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Brickwall limiter");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Limiter, ClapFeature::Mastering];
}

impl Vst3Plugin for MiteLimit {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Limit-001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Dynamics];
}

nih_export_clap!(MiteLimit);
nih_export_vst3!(MiteLimit);

#[cfg(test)]
mod tests {
    #[test]
    fn every_target_is_a_platform_with_its_name() {
        assert_eq!(crate::dsp::PLATFORMS.len(), crate::params::TARGETS.len());
        for (p, name) in crate::dsp::PLATFORMS.iter().zip(crate::params::TARGETS) {
            assert_eq!(p.name, name);
        }
    }
}
