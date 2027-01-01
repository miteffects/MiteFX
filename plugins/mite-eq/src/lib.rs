//! Mite EQ — the flagship (BLUEPRINT §8). First slice: zero-latency matched bands (Bell,
//! shelves, cuts 6–96 dB/oct, notch, band pass, tilt), 24 bands, analyzer and the EQ editor.
//!
//! The plugin itself: everything else is in `mite_eq_core` (also what hosts embed).

use std::num::NonZeroU32;
use std::sync::Arc;
use nih_plug::prelude::*;

pub use mite_eq_core::*;

use mite_dsp::eq::BandSettings;

use dsp::{EqEngine, Output, PhaseMode};
use params::{EqParams, BANDS};

pub struct MiteEq {
    params: Arc<EqParams>,
    engine: EqEngine,
    shared: Arc<EqShared>,
    /// The latency last reported to the host, samples.
    reported_latency: u32,
    /// Sleeps when nothing comes in or goes out.
    rest: mite_plugin::rest::Rest,
}

impl MiteEq {
    fn settings(&self) -> [BandSettings; BANDS] {
        std::array::from_fn(|i| self.params.bands[i].settings())
    }

    /// The output stage as the parameters set it; the soloed band is the first with solo on.
    fn output(&self) -> Output {
        let p = &self.params;
        Output {
            mix: p.mix.value() / 100.0,
            delta: p.delta.value(),
            bypass: p.bypass.value(),
            auto_gain: p.auto_gain.value(),
            pan: p.out_pan.value() / 100.0,
            solo: p.bands.iter().position(|b| b.solo.value() && b.on.value()),
        }
    }

    fn set_mode(&mut self) {
        let mode = PhaseMode::from_index(self.params.mode.value().max(0) as usize);
        self.engine.set_mode(mode, self.params.lp_res.value().max(0) as usize);
        self.engine.set_spectral_live(self.params.spectral_live.value());
    }
}

impl Default for MiteEq {
    fn default() -> Self {
        let params = Arc::new(EqParams::default());
        let settings = std::array::from_fn(|i| params.bands[i].settings());
        let mut engine = EqEngine::new(48_000.0, &settings, params.out_gain.value());
        engine.measure_auto(params.auto.clone());
        let mut shared = EqShared::with_stores(params.snapshots.clone(), params.preset.clone());
        shared.display_range = params.display_range.clone();
        shared.show_masking = params.show_masking.clone();
        shared.focus_mode = params.focus_mode.clone();
        shared.auto = params.auto.clone();
        let shared = Arc::new(shared);
        INSTANCES.register(&shared);
        let rest = mite_plugin::rest::Rest::new(params.clone(), mite_plugin::rest::MEMORY_S);
        Self { params, engine, shared, reported_latency: 0, rest }
    }
}

impl Plugin for MiteEq {
    const NAME: &'static str = "Mite EQ";
    const VENDOR: &'static str = "MiteFX";
    const URL: &'static str = "https://github.com/ansabic/MiteFX";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        // A sidechain input for dynamic bands that detect from it (silent when unconnected).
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

    type SysExMessage = ();
    type BackgroundTask = ();

    fn filter_state(state: &mut PluginState) {
        mite_plugin::state::migrate(state, params::STATE_VERSION, &[]);
        mite_plugin::state::keep_in_range("Mite EQ", state);
    }

    fn params(&self) -> Arc<dyn Params> {
        mite_plugin::midi::params(self.params.clone())
    }

    fn midi_controllers(&self) -> Option<Arc<dyn MidiControllers>> {
        mite_plugin::midi::controllers(self.params.clone())
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let shared = self.shared.clone();
        let own = self.shared.clone();
        mite_plugin::create_editor_with(
            self.params.clone(),
            "Mite EQ",
            editor::ACCENT,
            move || editor::EqView::new(shared.clone()),
            move |host| *own.remote.lock().unwrap_or_else(|e| e.into_inner()) = Some(host),
        )
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.rest.prepare(config);
        let settings = self.settings();
        self.set_mode();
        self.engine.set_output(self.output());
        // A render waits for every kernel the designer makes, so it never drops out and comes
        // out the same each time (playback cannot wait: it takes them as they come).
        self.engine.set_offline(config.process_mode != ProcessMode::Realtime);
        self.engine.prepare(config.sample_rate, &settings, self.params.out_gain.value());
        self.shared.sample_rate.store(config.sample_rate);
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
        let settings = self.settings();
        self.engine.set_output(self.output());
        self.engine.reset(&settings, self.params.out_gain.value());
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        if self.rest.asleep(buffer, aux) {
            return ProcessStatus::Normal;
        }
        let settings = self.settings();
        self.set_mode();
        self.engine.set_output(self.output());
        let mut sidechain: [&[f32]; 2] = [&[], &[]];
        let mut sc_channels = 0;
        if let Some(sc) = aux.inputs.first_mut() {
            for (slot, ch) in sidechain.iter_mut().zip(sc.as_slice_immutable()) {
                *slot = ch;
                sc_channels += 1;
            }
        }
        match &sidechain[..sc_channels] {
            [l, r] => self.shared.sidechain.push(l.iter().zip(r.iter()).map(|(a, b)| 0.5 * (a + b))),
            [m] => self.shared.sidechain.push(m.iter().copied()),
            _ => self.shared.sidechain.push(std::iter::repeat_n(0.0, buffer.samples())),
        }
        let (left, right) = self.engine.process_sidechain(
            buffer.as_slice(),
            (sc_channels > 0).then_some(&sidechain[..sc_channels]),
            &settings,
            self.params.out_gain.value(),
            Some(&self.shared.pre),
            Some(&self.shared.post),
        );
        self.shared.meter.store(left, right);
        for (slot, db) in self.shared.dynamic.iter().zip(self.engine.dynamic_gains()) {
            slot.store(db);
        }
        for (slot, db) in self.shared.level.iter().zip(self.engine.detector_levels()) {
            slot.store(db);
        }
        for (i, slot) in self.shared.spectral.iter().enumerate() {
            slot.store(self.engine.spectral_gain_db(spectral_point_freq(i)));
        }
        let focus = self.shared.focus.load();
        if focus >= 0.0 && (focus as usize) < BANDS {
            for i in 0..SPECTRAL_POINTS {
                let (level, threshold, gain) = self.engine.spectral_band_db(focus as usize, i);
                self.shared.focus_level[i].store(level);
                self.shared.focus_threshold[i].store(threshold);
                self.shared.focus_gain[i].store(gain);
            }
        }
        // A mode change switched latency behind its dip: tell the host (signalled, not polled).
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

impl ClapPlugin for MiteEq {
    const CLAP_ID: &'static str = "io.github.ansabic.mitefx.eq";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Parametric equaliser");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = Some("https://github.com/ansabic/MiteFX/issues");
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Equalizer];
}

impl Vst3Plugin for MiteEq {
    const VST3_CLASS_ID: [u8; 16] = *b"MiteFX-EQ---0001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Eq];
}

nih_export_clap!(MiteEq);
nih_export_vst3!(MiteEq);
