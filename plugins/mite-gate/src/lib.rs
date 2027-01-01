//! Mite Gate: gate, expander and ducker (BLUEPRINT §6.9, docs/design/gate-brief.md), with
//! hysteresis, hold and lookahead, and a sidechain with its own EQ.
//!
//! The plugin itself: everything else is in `mite_gate_core` (also what hosts embed).

use std::num::NonZeroU32;
use std::sync::Arc;

use nih_plug::prelude::*;

pub use mite_gate_core::*;

use dsp::GateEngine;
use params::GateParams;

/// Version 2 appended parameters whose defaults sound as version 1 did: nothing to change.
fn v1_to_v2(_state: &mut PluginState) {}

pub struct MiteGate {
    params: Arc<GateParams>,
    engine: GateEngine,
    shared: Arc<GateShared>,
    reported_latency: u32,
    /// Sleeps when nothing comes in or goes out.
    rest: mite_plugin::rest::Rest,
}

impl Default for MiteGate {
    fn default() -> Self {
        let params = Arc::new(GateParams::default());
        let engine = GateEngine::new(48_000.0, &params.settings(), &params.output());
        let shared = Arc::new(GateShared::with_stores(params.snapshots.clone(), params.preset.clone(), params.display_range.clone(), params.gr_range.clone()));
        let rest = mite_plugin::rest::Rest::new(params.clone(), mite_plugin::rest::MEMORY_S);
        Self { params, engine, shared, reported_latency: 0, rest }
    }
}

impl Plugin for MiteGate {
    const NAME: &'static str = "Mite Gate";
    const VENDOR: &'static str = "MiteFX";
    const URL: &'static str = "https://github.com/ansabic/MiteFX";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        // The sidechain feeds the detector when the source is External (silent when unconnected).
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            aux_input_ports: &[new_nonzero_u32(2)],
            names: PortNames { aux_inputs: &["Sidechain"], ..PortNames::const_default() },
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            aux_input_ports: &[new_nonzero_u32(1)],
            names: PortNames { aux_inputs: &["Sidechain"], ..PortNames::const_default() },
            ..AudioIOLayout::const_default()
        },
    ];

    const SAMPLE_ACCURATE_AUTOMATION: bool = true;
    /// The trigger's notes (brief §1.5), among whatever comes in: a host gives a plugin with a MIDI
    /// input and output the track's MIDI to replace, and an instrument after the gate needs it.
    const MIDI_OUTPUT: MidiConfig = MidiConfig::MidiCCs;
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[v1_to_v2]);
        mite_plugin::state::keep_in_range("Mite Gate", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let shared = self.shared.clone();
        mite_plugin::create_editor(self.params.clone(), "Mite Gate", editor::ACCENT, move || editor::GateView::new(shared.clone()))
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.rest.prepare(config);
        self.engine.prepare(config.sample_rate, &self.params.settings(), &self.params.output());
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
        self.engine.reset(&self.params.settings(), &self.params.output());
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        if self.rest.asleep(buffer, aux) {
            while let Some(e) = context.next_event() {
                context.send_event(e);
            }
            return ProcessStatus::Normal;
        }
        let settings = self.params.settings();
        let output = self.params.output();
        let mut key: [&[f32]; 2] = [&[], &[]];
        let mut key_channels = 0;
        if let Some(sc) = aux.inputs.first_mut() {
            for (slot, ch) in key.iter_mut().zip(sc.as_slice_immutable()) {
                *slot = ch;
                key_channels += 1;
            }
        }
        let key = (key_channels > 0).then_some(&key[..key_channels]);
        self.engine.midi = self.params.midi();
        self.engine.process(buffer.as_slice(), key, &settings, &output, &self.shared.history, Some(&self.shared.key_spectrum));
        let mut passing = context.next_event();
        for n in self.engine.midi_notes() {
            let timing = n.offset as u32;
            while let Some(e) = passing.take_if(|e| e.timing() <= timing) {
                context.send_event(e);
                passing = context.next_event();
            }
            context.send_event(if n.on {
                NoteEvent::NoteOn { timing, voice_id: None, channel: n.channel, note: n.note, velocity: f32::from(n.velocity) / 127.0 }
            } else {
                NoteEvent::NoteOff { timing, voice_id: None, channel: n.channel, note: n.note, velocity: 0.0 }
            });
        }
        while let Some(e) = passing {
            context.send_event(e);
            passing = context.next_event();
        }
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

impl ClapPlugin for MiteGate {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.gate";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Gate, expander and ducker");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Gate, ClapFeature::Expander];
}

impl Vst3Plugin for MiteGate {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-Gate-0001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Dynamics];
}

nih_export_clap!(MiteGate);
nih_export_vst3!(MiteGate);
