//! Mite Kit: the microphones of one source lined up in time, polarity and phase
//! (`mite_dsp::align`, docs/design/kit-brief.md). One instance on every mic, first on its
//! track; one ALIGN press in any of them listens to all while the song plays and puts each in
//! its place, against the overheads. The places are fixed and saved.

use std::ffi::c_void;
use std::sync::Arc;

use mite_plugin::main_loop;
use mite_plugin::reaper::TrackItems;
use nih_plug::prelude::*;

pub mod cut;
pub mod dsp;
pub mod editor;
pub mod follow;
pub mod kit;
pub mod params;
pub mod presets;
pub mod roles;
pub mod drums;

use dsp::{AlignEngine, Transport};
use kit::{Member, KIT};
use params::AlignParams;

pub struct MiteKit {
    params: Arc<AlignParams>,
    engine: AlignEngine,
    member: Arc<Member>,
    /// The latency last told, and whether ALIGN was asked for already.
    told: usize,
    asked: bool,
}

/// What is done off the audio thread. (Asking for [`Task::Align`] allocates nothing.)
pub enum Task {
    Job(kit::Job),
    Align,
}

impl Default for MiteKit {
    fn default() -> Self {
        let params = Arc::new(AlignParams::default());
        let member = params.member.clone();
        KIT.members.register(&member);
        KIT.changed();
        Self { params, engine: AlignEngine::new(48_000.0, member.clone()), member, told: 0, asked: false }
    }
}

impl Drop for MiteKit {
    fn drop(&mut self) {
        self.member.leave();
    }
}

impl Plugin for MiteKit {
    const NAME: &'static str = "Mite Kit";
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
    type BackgroundTask = Task;

    fn task_executor(&mut self) -> TaskExecutor<Self> {
        let member = Arc::downgrade(&self.member);
        Box::new(move |task| match task {
            Task::Job(job) => job(),
            Task::Align => if let Some(m) = member.upgrade() { m.kit.align_when_met(&m) },
        })
    }

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[|_| {}]);
        mite_plugin::state::keep_in_range("Mite Kit", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let member = self.member.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Kit", editor::ACCENT, move || editor::AlignView::new(member.clone()))
    }

    fn track_info_listener(&self) -> Option<Arc<dyn Fn(&TrackInfo) + Send + Sync>> {
        let member = self.member.clone();
        Some(Arc::new(move |info: &TrackInfo| member.set_name(info.name.as_deref().unwrap_or_default())))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.member.look();
        self.engine.set_live(self.params.live.value());
        self.engine.prepare(config.sample_rate);
        // (Asked for and never done: a build that was undone and redone.)
        self.asked = self.params.align.value() && self.member.mic().found.is_some();
        self.engine.set_offline(config.process_mode == ProcessMode::Offline);
        self.told = self.engine.latency();
        context.set_latency_samples(self.told as u32);
        true
    }

    fn process_mode_changed(&mut self, mode: ProcessMode) {
        self.engine.set_offline(mode == ProcessMode::Offline);
    }

    fn reset(&mut self) {
        // (A render in REAPER begins with this and nothing else, VST3 on the main thread: with the
        // items as they are now. On the audio thread it does nothing.)
        nih_plug::util::permit_alloc(|| self.member.look());
        self.engine.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let t = context.transport();
        let transport = Transport { playing: t.playing, pos: t.pos_samples() };
        self.engine.process(buffer.as_slice(), transport, self.params.bypass.value(), self.params.live.value());
        let latency = self.engine.latency();
        if latency != self.told {
            self.told = latency;
            context.set_latency_samples(latency as u32);
        }
        let asked = self.params.align.value();
        if asked && !self.asked {
            context.execute_background(Task::Align);
        }
        self.asked = asked;
        ProcessStatus::Normal
    }
}

/// The host lets this instance read its track.
fn meet(context: *const c_void, items: Option<TrackItems>, main: MainThread<MiteKit>) {
    if let (Some(items), false) = (items, context.is_null()) {
        // SAFETY: `Arc::as_ptr` of the member the live instance keeps.
        let member = unsafe { &*context.cast::<Member>() };
        // (With or without a window: Mite Mix starts ALIGN with none open.)
        items.join_main_loop(context as usize);
        member.set_host(Some(Arc::new(items)), Some(Arc::new(move |job| if let Err(job) = main_loop::post(job) { main(Task::Job(job)) })));
    }
}

fn part(context: *const c_void) {
    if !context.is_null() {
        // SAFETY: as in `meet`.
        unsafe { &*context.cast::<Member>() }.set_host(None, None);
        main_loop::leave(context as usize);
    }
}

impl ClapPlugin for MiteKit {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.align";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("The microphones of one source lined up in time, polarity and phase");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Utility];

    fn clap_extension_context(&self) -> *const c_void {
        Arc::as_ptr(&self.member).cast()
    }

    // (The signature is the framework's; the host's pointer is valid by its contract.)
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    fn clap_host(context: *const c_void, host: *const c_void, main: MainThread<Self>) {
        // SAFETY: a live host past `init`; let go in `clap_host_gone`.
        meet(context, unsafe { TrackItems::from_clap(host) }, main);
    }

    fn clap_host_gone(context: *const c_void) {
        part(context);
    }
}

impl Vst3Plugin for MiteKit {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Align0001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];

    fn vst3_extension_context(&self) -> *const c_void {
        Arc::as_ptr(&self.member).cast()
    }

    // (The signature is the framework's; the host's pointer is valid by its contract.)
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    fn vst3_host(context: *const c_void, host: *mut c_void, main: MainThread<Self>) {
        // SAFETY: the host's own context; let go in `vst3_host_gone`.
        meet(context, unsafe { TrackItems::from_vst3(host) }, main);
    }

    fn vst3_host_gone(context: *const c_void) {
        part(context);
    }
}

nih_export_clap!(MiteKit);
nih_export_vst3!(MiteKit);
