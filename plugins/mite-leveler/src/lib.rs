//! Mite Leveler: automatic clip gain for vocals (`mite_dsp::leveler`). An ARA plugin (over
//! VST3): it reads the whole track from the host, finds its phrases and breaths and gives each
//! phrase one steady gain toward a common loudness, before any compressor; every gain can be
//! moved by hand. The project's items are never touched.

use std::sync::Arc;

use nih_plug::prelude::*;

pub mod ara;
pub mod dsp;
pub mod editor;
pub mod params;
pub mod presets;
pub mod session;

use dsp::{LevelerEngine, Transport};
use params::LevelerParams;
use session::Session;

/// What the editor reads.
pub struct LevelerShared {
    pub session: Arc<Session>,
}

pub struct MiteLeveler {
    params: Arc<LevelerParams>,
    engine: LevelerEngine,
    shared: Arc<LevelerShared>,
}

impl Default for MiteLeveler {
    fn default() -> Self {
        Self { params: Arc::new(LevelerParams::default()), engine: LevelerEngine::new(48_000.0), shared: Arc::new(LevelerShared { session: Session::new() }) }
    }
}

impl Plugin for MiteLeveler {
    const NAME: &'static str = "Mite Leveler";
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
        mite_plugin::state::keep_in_range("Mite Leveler", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let shared = self.shared.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Leveler", editor::ACCENT, move || editor::LevelerView::new(shared.clone()))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.engine.prepare(config.sample_rate);
        self.engine.set_offline(config.process_mode == ProcessMode::Offline);
        self.shared.session.set_sample_rate(config.sample_rate);
        context.set_latency_samples(0);
        true
    }

    fn process_mode_changed(&mut self, mode: ProcessMode) {
        self.engine.set_offline(mode == ProcessMode::Offline);
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let t = context.transport();
        let transport = Transport { playing: t.playing, pos: t.pos_samples() };
        self.engine.process(buffer.as_slice(), transport, self.params.bypass.value(), &self.shared.session);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for MiteLeveler {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.leveler";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Automatic clip gain for vocals: one steady gain a phrase");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Utility];

    fn clap_factory(id: &std::ffi::CStr) -> *const std::ffi::c_void {
        ara::clap_factory(id)
    }

    fn clap_extension(id: &std::ffi::CStr) -> *const std::ffi::c_void {
        ara::clap_extension(id)
    }

    fn clap_extension_context(&self) -> *const std::ffi::c_void {
        Arc::as_ptr(&self.shared).cast()
    }
}

impl Vst3Plugin for MiteLeveler {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Leveler01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Dynamics];

    fn vst3_ara_factory() -> *const std::ffi::c_void {
        mite_ara::factory(&ara::INFO).cast()
    }

    fn vst3_ara_bind(context: *const std::ffi::c_void, document_controller: *mut std::ffi::c_void, known_roles: i32, assigned_roles: i32) -> *const std::ffi::c_void {
        // SAFETY: `context` is this instance's `vst3_extension_context`; the host passes a
        // document controller made by our factory.
        unsafe { ara::bind(context.cast(), document_controller.cast(), known_roles, assigned_roles) }.cast()
    }

    fn vst3_extension_context(&self) -> *const std::ffi::c_void {
        Arc::as_ptr(&self.shared).cast()
    }
}

nih_export_clap!(MiteLeveler);
nih_export_vst3!(MiteLeveler);
