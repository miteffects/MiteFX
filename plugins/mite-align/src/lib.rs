//! Mite Align: the microphones of one source lined up in time, polarity and phase
//! (`mite_dsp::align`, docs/design/align-brief.md). One instance on every mic, first on its
//! track; one ALIGN press in any of them listens to all while the song plays and puts each in
//! its place, against the overheads. The places are fixed and saved.

use std::sync::Arc;

use nih_plug::prelude::*;

pub mod dsp;
pub mod editor;
pub mod kit;
pub mod params;
pub mod presets;
pub mod roles;

use dsp::{AlignEngine, Transport};
use kit::{Member, KIT};
use params::AlignParams;

pub struct MiteAlign {
    params: Arc<AlignParams>,
    engine: AlignEngine,
    member: Arc<Member>,
}

impl Default for MiteAlign {
    fn default() -> Self {
        let params = Arc::new(AlignParams::default());
        let member = params.member.clone();
        KIT.members.register(&member);
        Self { params, engine: AlignEngine::new(48_000.0, member.clone()), member }
    }
}

impl Plugin for MiteAlign {
    const NAME: &'static str = "Mite Align";
    const VENDOR: &'static str = "MiteFX";
    const URL: &'static str = "https://github.com/ansabic/MiteFX";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout { main_input_channels: NonZeroU32::new(2), main_output_channels: NonZeroU32::new(2), ..AudioIOLayout::const_default() },
        AudioIOLayout { main_input_channels: NonZeroU32::new(1), main_output_channels: NonZeroU32::new(1), ..AudioIOLayout::const_default() },
    ];

    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[]);
        mite_plugin::state::keep_in_range("Mite Align", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let member = self.member.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Align", editor::ACCENT, move || editor::AlignView::new(member.clone()))
    }

    fn track_info_listener(&self) -> Option<Arc<dyn Fn(&TrackInfo) + Send + Sync>> {
        let member = self.member.clone();
        Some(Arc::new(move |info: &TrackInfo| member.set_name(info.name.as_deref().unwrap_or_default())))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.engine.prepare(config.sample_rate);
        self.engine.set_offline(config.process_mode == ProcessMode::Offline);
        context.set_latency_samples(dsp::latency(config.sample_rate) as u32);
        true
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let t = context.transport();
        let transport = Transport { playing: t.playing, pos: t.pos_samples() };
        self.engine.process(buffer.as_slice(), transport, self.params.bypass.value());
        ProcessStatus::Normal
    }
}

impl ClapPlugin for MiteAlign {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.align";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("The microphones of one source lined up in time, polarity and phase");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Utility];
}

impl Vst3Plugin for MiteAlign {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Align0001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nih_export_clap!(MiteAlign);
nih_export_vst3!(MiteAlign);
