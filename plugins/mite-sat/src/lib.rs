//! Mite Sat: saturation (BLUEPRINT §6.7, docs/design/sat-brief.md). One band or up to six, each
//! with its own model, drive, bias and tone, oversampled up to 8×.
//!
//! The plugin itself: everything else is in `mite_sat_core` (also what hosts embed).

use std::sync::Arc;
use nih_plug::prelude::*;

pub use mite_sat_core::*;

use dsp::{Output, SatEngine};
use params::SatParams;

pub struct MiteSat {
    params: Arc<SatParams>,
    engine: SatEngine,
    matrix: mite_plugin::matrix::MatrixRunner,
    shared: Arc<SatShared>,
    /// The latency last reported to the host, samples.
    reported_latency: u32,
    /// Sleeps when nothing comes in or goes out.
    rest: mite_plugin::rest::Rest,
}

impl MiteSat {
    fn output(&self) -> Output {
        let p = &self.params;
        Output { mix: p.mix.value() / 100.0, delta: p.delta.value(), bypass: p.bypass.value(), gain_db: p.out_gain.value(), pan: p.out_pan.value() / 100.0 }
    }
}

impl Default for MiteSat {
    fn default() -> Self {
        let params = Arc::new(SatParams::default());
        let mut engine = SatEngine::new(48_000.0, params.factor(), &params.settings());
        engine.measure_auto(params.auto.clone());
        let mut shared = SatShared::with_stores(params.snapshots.clone(), params.preset.clone());
        shared.auto = params.auto.clone();
        let shared = Arc::new(shared);
        let rest = mite_plugin::rest::Rest::new(params.clone(), mite_plugin::rest::MEMORY_S);
        Self { params, engine, matrix: Default::default(), shared, reported_latency: 0, rest }
    }
}

impl Plugin for MiteSat {
    const NAME: &'static str = "Mite Sat";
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
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[migrate::v1_to_v2, migrate::v2_to_v3, migrate::v3_to_v4, migrate::v4_to_v5, migrate::v5_to_v6, migrate::v6_to_v7, migrate::v7_to_v8, migrate::v8_to_v9, migrate::v9_to_v10]);
        mite_plugin::state::keep_in_range("Mite Sat", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let shared = self.shared.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Sat", editor::ACCENT, move || editor::SatView::new(shared.clone()))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.rest.prepare(config);
        let settings = self.params.settings();
        // A render waits for every Linear Phase design (playback takes them as they come).
        self.engine.set_offline(config.process_mode != ProcessMode::Realtime);
        self.engine.prepare(config.sample_rate, self.params.factor(), &settings, &self.output(), self.params.linear());
        self.shared.sample_rate.store(config.sample_rate);
        self.matrix.prepare(config.sample_rate, config.max_buffer_size as usize);
        self.reported_latency = self.engine.latency() as u32;
        context.set_latency_samples(self.reported_latency);
        self.shared.latency.store(self.reported_latency as f32);
        true
    }

    fn process_mode_changed(&mut self, mode: ProcessMode) {
        self.rest.set_offline(mode == ProcessMode::Offline);
        self.engine.set_offline(mode == ProcessMode::Offline);
    }

    fn reset(&mut self) {
        let settings = self.params.settings();
        let output = self.output();
        self.engine.reset(&settings, &output);
        self.matrix.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        if self.rest.asleep(buffer, aux) {
            return ProcessStatus::Normal;
        }
        let t = context.transport();
        let transport = mite_dsp::modulation::Transport { tempo: t.tempo.filter(|v| v.is_finite() && *v > 0.0), beats: t.pos_beats(), playing: t.playing };
        let (settings, output, factor, linear) = (self.params.settings(), self.output(), self.params.factor(), self.params.linear());
        let ms = self.params.matrix.settings();
        // The controls as they are set: a modulated drive has the auto gain of where its knob is.
        self.engine.follow_auto(buffer.as_slice(), &settings);
        let (engine, shared) = (&mut self.engine, &self.shared);
        self.matrix.run(&ms, &transport, buffer.as_slice(), None, &self.shared.matrix, params::MOD_TARGETS.len(), |sub, _, offsets| {
            if offsets.iter().any(|o| *o != 0.0) {
                let (mut s, mut out) = (settings, output);
                params::modulate_settings(&mut s, &mut out, offsets);
                engine.process(sub, &s, factor, linear, &out, &shared.history, Some([&shared.spectrum, &shared.post]));
            } else {
                engine.process(sub, &settings, factor, linear, &output, &shared.history, Some([&shared.spectrum, &shared.post]));
            }
        });
        // An oversampling or phase change switched the latency behind its dip: tell the host.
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

impl ClapPlugin for MiteSat {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.sat";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Saturation");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Distortion];
}

impl Vst3Plugin for MiteSat {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Sat---001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Distortion];
}

nih_export_clap!(MiteSat);
nih_export_vst3!(MiteSat);
