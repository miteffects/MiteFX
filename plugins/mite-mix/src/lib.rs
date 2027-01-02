//! Mite Mix (docs/design/mix-brief.md): the initial setup of a mix in REAPER. It finds out what each
//! track is and builds the folders, sends and chains that are missing. The sound passes through
//! untouched: everything it makes is the project's own.

use std::ffi::c_void;
use std::num::NonZeroU32;
use std::sync::Arc;

use mite_plugin::main_loop;
use mite_plugin::reaper::TrackItems;
use nih_plug::prelude::*;

pub mod band;
pub mod desk;
pub mod editor;
pub mod macros;
pub mod measure;
pub mod menu;
pub mod params;
pub mod sounds;

use desk::Desk;
use params::MixParams;

#[derive(Default)]
pub struct MiteMix {
    params: Arc<MixParams>,
}

impl Plugin for MiteMix {
    const NAME: &'static str = "Mite Mix";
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
    type BackgroundTask = desk::Job;

    fn task_executor(&mut self) -> TaskExecutor<Self> {
        Box::new(|job| job())
    }

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[|_| {}]);
        mite_plugin::state::keep_in_range("Mite Mix", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let desk = self.params.desk.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Mix", editor::ACCENT, move || editor::MixView::new(desk.clone()))
    }

    fn process(&mut self, _buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, _context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        ProcessStatus::Normal
    }
}

/// The host lets this instance see its project.
fn meet(context: *const c_void, items: Option<TrackItems>, main: MainThread<MiteMix>) {
    if let (Some(items), false) = (items, context.is_null()) {
        // SAFETY: `Arc::as_ptr` of the desk the live instance keeps.
        let desk = unsafe { &*context.cast::<Desk>() };
        // (A window closed while it builds must not leave the undo step open.)
        items.join_main_loop(context as usize);
        desk.set_host(Some((Arc::new(items), Arc::new(move |job| if let Err(job) = main_loop::post(job) { main(job) }))));
    }
}

fn part(context: *const c_void) {
    if !context.is_null() {
        // SAFETY: as in `meet`.
        unsafe { &*context.cast::<Desk>() }.set_host(None);
        main_loop::leave(context as usize);
    }
}

impl ClapPlugin for MiteMix {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.mix";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Sets up a mix in REAPER: folders, sends and chains");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Utility];

    fn clap_extension_context(&self) -> *const c_void {
        Arc::as_ptr(&self.params.desk).cast()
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

impl Vst3Plugin for MiteMix {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Mix-00001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];

    fn vst3_extension_context(&self) -> *const c_void {
        Arc::as_ptr(&self.params.desk).cast()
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

nih_export_clap!(MiteMix);
nih_export_vst3!(MiteMix);
