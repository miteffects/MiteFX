//! Mite Organ (docs/design/organ-brief.md): a tonewheel organ, computed (`mite_dsp::organ`): 91
//! wheels under two manuals and pedals, their drawbars and preset keys, key click, percussion, scanner vibrato and chorus, into a tube amplifier
//! and a rotating speaker. MiteFX's first instrument: notes in, no audio in.

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::Arc;

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{AtomicF32, HistoryTap};
use mite_dsp::organ::WHEELS;
use nih_plug::prelude::*;

pub mod console;
pub mod dsp;
pub mod editor;
pub mod params;
pub mod presets;

use console::{part_of, ALL_BARS};
use dsp::OrganEngine;
use params::OrganParams;

/// Audio → UI telemetry, and the one key the pointer holds down the other way. Lock-free.
pub struct OrganShared {
    /// Each wheel's level (1: one drawbar full out).
    pub wheels: [AtomicF32; WHEELS],
    /// The keys down on each keyboard (`Part`), lowest in bit 0.
    pub keys: [AtomicU64; 3],
    /// Where a controller or a preset key has put each drawbar; NaN: it stands where its
    /// parameter says.
    pub bars: [AtomicF32; ALL_BARS],
    /// The drawbars (bit per bar) the editor or a loaded session takes back from them.
    pub released: Arc<AtomicU32>,
    /// The expression pedal (CC 11), 0…1.
    pub pedal: AtomicF32,
    /// The output's peak per 5 ms, dBFS.
    pub level: HistoryTap<1>,
    /// The key the pointer holds on the drawn console: the MIDI note, plus 128 a `Part` (0: none).
    /// A note, not a setting.
    pub pointer_key: AtomicU32,
    pub snapshots: Arc<Snapshots>,
    pub preset: Arc<CurrentPreset>,
}

impl OrganShared {
    pub fn new() -> Self {
        Self::with_stores(Arc::new(Snapshots::new()), Arc::new(CurrentPreset::default()), Arc::default())
    }

    pub fn with_stores(snapshots: Arc<Snapshots>, preset: Arc<CurrentPreset>, released: Arc<AtomicU32>) -> Self {
        Self {
            wheels: std::array::from_fn(|_| AtomicF32::new(0.0)),
            keys: std::array::from_fn(|_| AtomicU64::new(0)),
            bars: std::array::from_fn(|_| AtomicF32::new(f32::NAN)),
            released,
            pedal: AtomicF32::new(1.0),
            level: HistoryTap::new(400),
            pointer_key: AtomicU32::new(0),
            snapshots,
            preset,
        }
    }
}

impl Default for OrganShared {
    fn default() -> Self {
        Self::new()
    }
}

pub struct MiteOrgan {
    params: Arc<OrganParams>,
    engine: Box<OrganEngine>,
    shared: Arc<OrganShared>,
}

impl Default for MiteOrgan {
    fn default() -> Self {
        let params = Arc::new(OrganParams::default());
        let engine = Box::new(OrganEngine::new(48_000.0));
        let shared = Arc::new(OrganShared::with_stores(params.snapshots.clone(), params.preset.clone(), params.released.clone()));
        Self { params, engine, shared }
    }
}

impl MiteOrgan {
    fn play(&mut self, event: NoteEvent<()>) {
        match event {
            NoteEvent::NoteOn { note, velocity, channel, .. } => self.engine.note_on(part_of(channel), note, velocity),
            NoteEvent::NoteOff { note, channel, .. } => self.engine.note_off(part_of(channel), note),
            NoteEvent::Choke { note, channel, .. } => self.engine.choke(part_of(channel), note),
            NoteEvent::MidiCC { cc, value, channel, .. } => self.engine.control_change(part_of(channel), cc, value),
            _ => {}
        }
    }
}

impl Plugin for MiteOrgan {
    const NAME: &'static str = "Mite Organ";
    const VENDOR: &'static str = "MiteFX";
    const URL: &'static str = "https://github.com/miteffects/MiteFX";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout { main_input_channels: None, main_output_channels: NonZeroU32::new(2), ..AudioIOLayout::const_default() },
        AudioIOLayout { main_input_channels: None, main_output_channels: NonZeroU32::new(1), ..AudioIOLayout::const_default() },
    ];

    const SAMPLE_ACCURATE_AUTOMATION: bool = true;
    /// Notes, the expression and sustain pedals, the wheel for the speaker's speed, the drawbars.
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[]);
        mite_plugin::state::keep_in_range("Mite Organ", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let shared = self.shared.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Organ", editor::ACCENT, move || editor::OrganView::new(shared.clone()))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.engine.prepare(config.sample_rate);
        context.set_latency_samples(mite_dsp::speaker::latency() as u32);
        true
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let (settings, speaker, output) = (self.params.settings(), self.params.speaker_settings(), self.params.output());
        self.engine.follow_pointer(&self.shared);
        let len = buffer.samples();
        let mut next = context.next_event();
        let mut at = 0;
        while at < len {
            while let Some(e) = next.filter(|e| e.timing() as usize <= at) {
                self.play(e);
                next = context.next_event();
            }
            let end = next.map_or(len, |e| (e.timing() as usize).min(len));
            self.engine.process(buffer.as_slice(), at..end, &settings, &speaker, &output, &self.shared);
            at = end;
        }
        // Events stamped past the end of the block, or in an empty one, are not lost.
        while let Some(e) = next {
            self.play(e);
            next = context.next_event();
        }
        self.engine.publish(&self.shared);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for MiteOrgan {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.organ";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Tonewheel organ");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/miteffects/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::Instrument, ClapFeature::Synthesizer, ClapFeature::Stereo, ClapFeature::Mono];
}

impl Vst3Plugin for MiteOrgan {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Organ-001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Synth];
}

nih_export_clap!(MiteOrgan);
nih_export_vst3!(MiteOrgan);
