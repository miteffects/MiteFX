//! The suite's embeddable plugins behind one typed interface, [`Embedded`]: a host that is not a
//! plugin wrapper (Mite Rig's blocks, the Nova DAW's native effects) runs a plugin's own engine
//! with its own telemetry and opens its own editor, bound to a [`MemoryParamHost`]. The plugin
//! crates keep their entry points; the cores here are the same code they ship.
//!
//! A plugin's settings functions build ids as they go (they allocate): a host computes
//! [`Embedded::settings`] off the audio thread and hands the result to the engine.

use std::sync::Arc;

use mite_dsp::pitch::PitchDetector;
use mite_ui::{MemoryParamHost, View};

/// One of the suite's plugins, as a host runs it.
pub trait Embedded: Send + Sync + 'static {
    type Shared: Send + Sync + 'static;
    type Settings: Copy + Send + 'static;
    type Engine: Send + 'static;
    fn manifest() -> String;
    fn host() -> MemoryParamHost;
    /// The plugin's accent (`color.accent` in the tokens), for its full view.
    fn accent() -> &'static str;
    /// Values a pedal starts at when the plugin's own default suits a plugin, not a pedal.
    fn pedal_defaults() -> &'static [(&'static str, f32)] {
        &[]
    }
    /// The parameters the simple view shows (in order).
    fn simple() -> &'static [&'static str];
    /// Whether the block offers Dry and Wet levels besides the plugin's Mix (its `mix` is a
    /// linear balance, 100 % being the wet alone).
    fn dry_wet() -> bool {
        false
    }
    fn shared() -> Self::Shared;
    fn set_rate(shared: &Self::Shared, fs: f32);
    fn settings(p: &dyn Fn(&str) -> f32, tempo: f32) -> Self::Settings;
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine;
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, tempo: f32);
    fn latency(e: &Self::Engine) -> usize;
    fn reset(e: &mut Self::Engine, s: &Self::Settings);
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View>;
    /// A line for the tile (the tuner's note, the comp's reduction), on the UI thread.
    fn summary(_shared: &Self::Shared, _p: &dyn Fn(&str) -> f32, _scratch: &mut Scratch) -> Option<String> {
        None
    }
}

/// UI-thread scratch for readouts.
#[derive(Default)]
pub struct Scratch {
    detector: Option<PitchDetector>,
    buf: Vec<f32>,
    /// The history records read so far (and the last one's values).
    seen: usize,
    last: Vec<f32>,
}


/// A note's name and its offset in cents, for summaries.
pub fn note_of(hz: f32, reference: f32) -> Option<(String, f32)> {
    if hz <= 0.0 {
        return None;
    }
    let names = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
    let midi = 69.0 + 12.0 * (hz / reference).log2();
    let nearest = midi.round();
    let cents = (midi - nearest) * 100.0;
    let n = nearest as i32;
    Some((format!("{}{}", names[n.rem_euclid(12) as usize], n.div_euclid(12) - 1), cents))
}

// ---- the six plugins ---------------------------------------------------------------------------

pub struct CompPlugin;

impl Embedded for CompPlugin {
    type Shared = mite_comp_core::CompShared;
    type Settings = (mite_dsp::dynamics::CompSettings, mite_comp_core::dsp::Output);
    type Engine = mite_comp_core::dsp::CompEngine;
    fn manifest() -> String {
        mite_comp_core::params::manifest()
    }
    fn host() -> MemoryParamHost {
        mite_comp_core::editor::memory_host()
    }
    fn accent() -> &'static str {
        "comp"
    }
    fn simple() -> &'static [&'static str] {
        &["character", "s1_thresh", "s1_ratio", "s1_attack", "s1_release", "makeup", "mix"]
    }
    fn shared() -> Self::Shared {
        mite_comp_core::CompShared::new()
    }
    fn set_rate(shared: &Self::Shared, fs: f32) {
        shared.sample_rate.store(fs);
    }
    fn settings(p: &dyn Fn(&str) -> f32, _tempo: f32) -> Self::Settings {
        let out = mite_comp_core::dsp::Output { mix: p("mix") / 100.0, delta: p("delta") >= 0.5, bypass: p("bypass") >= 0.5, gain_db: p("out_gain"), pan: p("out_pan") / 100.0 };
        (mite_comp_core::params::comp_settings(p), out)
    }
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine {
        let mut e = mite_comp_core::dsp::CompEngine::new(fs, &s.0);
        e.prepare(fs, &s.0, &s.1);
        e
    }
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, _tempo: f32) {
        e.process(&mut [l, r], None, &s.0, &s.1, &shared.history);
    }
    fn latency(e: &Self::Engine) -> usize {
        e.latency()
    }
    fn reset(e: &mut Self::Engine, s: &Self::Settings) {
        e.reset(&s.0, &s.1);
    }
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View> {
        Box::new(mite_comp_core::editor::CompView::new(shared))
    }
    fn summary(shared: &Self::Shared, _p: &dyn Fn(&str) -> f32, scratch: &mut Scratch) -> Option<String> {
        use mite_comp_core::dsp::record;
        scratch.last.resize(record::WIDTH, 0.0);
        let last = &mut scratch.last;
        shared.history.read_since(&mut scratch.seen, |r| last.copy_from_slice(r));
        let cut = last[record::CUT].min(last[record::CUT + 1]).min(0.0);
        Some(format!("{cut:.1} dB"))
    }
}

pub struct DelayPlugin;

impl Embedded for DelayPlugin {
    type Shared = mite_delay_core::DelayShared;
    type Settings = (mite_dsp::delay::DelaySettings, mite_delay_core::dsp::Output);
    type Engine = mite_delay_core::dsp::DelayEngine;
    fn manifest() -> String {
        mite_delay_core::params::manifest()
    }
    fn host() -> MemoryParamHost {
        mite_delay_core::editor::memory_host()
    }
    fn accent() -> &'static str {
        "delay"
    }
    fn pedal_defaults() -> &'static [(&'static str, f32)] {
        // A pedal's echo starts free and on tape (the slice-2 pedal's), not synced.
        &[("mode", 1.0), ("t1_sync", 0.0), ("t1_time", 380.0), ("t1_feedback", 35.0), ("mix", 30.0)]
    }
    fn simple() -> &'static [&'static str] {
        &["mode", "t1_time", "t1_feedback", "mix", "drive", "width", "t1_sync", "t1_pingpong"]
    }
    fn dry_wet() -> bool {
        true
    }
    fn shared() -> Self::Shared {
        mite_delay_core::DelayShared::new()
    }
    fn set_rate(shared: &Self::Shared, fs: f32) {
        shared.sample_rate.store(fs);
    }
    fn settings(p: &dyn Fn(&str) -> f32, tempo: f32) -> Self::Settings {
        let out = mite_delay_core::dsp::Output { mix: p("mix") / 100.0, gain_db: p("out_gain"), bypass: p("bypass") >= 0.5 };
        (mite_delay_core::params::delay_settings(p, tempo), out)
    }
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine {
        mite_delay_core::dsp::DelayEngine::new(fs, &s.0, &s.1)
    }
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, tempo: f32) {
        shared.tempo.store(tempo);
        e.process(&mut [l, r], &s.0, &s.1, &shared.history, Some([&shared.spectrum, &shared.wet]));
    }
    fn latency(e: &Self::Engine) -> usize {
        e.latency()
    }
    fn reset(e: &mut Self::Engine, s: &Self::Settings) {
        e.reset(&s.0, &s.1);
    }
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View> {
        Box::new(mite_delay_core::editor::DelayView::new(shared))
    }
}

pub struct VerbPlugin;

impl Embedded for VerbPlugin {
    type Shared = mite_verb_core::VerbShared;
    type Settings = (mite_dsp::reverb::ReverbSettings, mite_verb_core::dsp::Output);
    type Engine = mite_verb_core::dsp::VerbEngine;
    fn manifest() -> String {
        mite_verb_core::params::manifest()
    }
    fn host() -> MemoryParamHost {
        mite_verb_core::editor::memory_host()
    }
    fn accent() -> &'static str {
        "verb"
    }
    fn pedal_defaults() -> &'static [(&'static str, f32)] {
        &[("mix", 25.0)]
    }
    fn simple() -> &'static [&'static str] {
        &["reverb_type", "decay", "size", "predelay", "mix", "width", "freeze"]
    }
    fn dry_wet() -> bool {
        true
    }
    fn shared() -> Self::Shared {
        mite_verb_core::VerbShared::new()
    }
    fn set_rate(shared: &Self::Shared, fs: f32) {
        shared.sample_rate.store(fs);
    }
    fn settings(p: &dyn Fn(&str) -> f32, _tempo: f32) -> Self::Settings {
        let out = mite_verb_core::dsp::Output { mix: p("mix") / 100.0, gain_db: p("out_gain"), bypass: p("bypass") >= 0.5 };
        (mite_verb_core::params::reverb_settings(p), out)
    }
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine {
        mite_verb_core::dsp::VerbEngine::new(fs, &s.0, &s.1)
    }
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, _tempo: f32) {
        e.process(&mut [l, r], &s.0, &s.1, &shared.history, Some([&shared.spectrum, &shared.wet]));
    }
    fn latency(e: &Self::Engine) -> usize {
        e.latency()
    }
    fn reset(e: &mut Self::Engine, s: &Self::Settings) {
        e.reset(&s.0, &s.1);
    }
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View> {
        Box::new(mite_verb_core::editor::VerbView::new(shared))
    }
}

pub struct ModPlugin;

impl Embedded for ModPlugin {
    type Shared = mite_mod_core::ModShared;
    type Settings = (mite_dsp::modulation::ModSettings, mite_mod_core::dsp::Output);
    type Engine = mite_mod_core::dsp::ModEngine;
    fn manifest() -> String {
        mite_mod_core::params::manifest()
    }
    fn host() -> MemoryParamHost {
        mite_mod_core::editor::memory_host()
    }
    fn accent() -> &'static str {
        "mod"
    }
    fn simple() -> &'static [&'static str] {
        &["mode", "rate", "depth", "feedback", "mix", "width", "sync"]
    }
    fn dry_wet() -> bool {
        true
    }
    fn shared() -> Self::Shared {
        mite_mod_core::ModShared::new()
    }
    fn set_rate(shared: &Self::Shared, fs: f32) {
        shared.sample_rate.store(fs);
    }
    fn settings(p: &dyn Fn(&str) -> f32, _tempo: f32) -> Self::Settings {
        let out = mite_mod_core::dsp::Output { gain_db: p("out_gain"), bypass: p("bypass") >= 0.5 };
        (mite_mod_core::params::mod_settings(p), out)
    }
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine {
        mite_mod_core::dsp::ModEngine::new(fs, &s.0, &s.1)
    }
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, tempo: f32) {
        shared.tempo.store(tempo);
        let transport = mite_dsp::modulation::Transport { tempo: Some(f64::from(tempo)), beats: None, playing: false };
        e.process(&mut [l, r], true, &s.0, &s.1, &transport, &shared.history);
    }
    fn latency(e: &Self::Engine) -> usize {
        e.latency()
    }
    fn reset(e: &mut Self::Engine, s: &Self::Settings) {
        e.reset(&s.0, &s.1);
    }
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View> {
        Box::new(mite_mod_core::editor::ModView::new(shared))
    }
}

pub struct DoublePlugin;

impl Embedded for DoublePlugin {
    type Shared = mite_double_core::DoubleShared;
    type Settings = (mite_dsp::doubler::DoublerSettings, mite_double_core::dsp::Output);
    type Engine = mite_double_core::dsp::DoubleEngine;
    fn manifest() -> String {
        mite_double_core::params::manifest()
    }
    fn host() -> MemoryParamHost {
        mite_double_core::editor::memory_host()
    }
    fn accent() -> &'static str {
        "double"
    }
    fn simple() -> &'static [&'static str] {
        &["voices", "timing", "pitch", "delay", "variation", "chorus", "tone"]
    }
    fn shared() -> Self::Shared {
        mite_double_core::DoubleShared::new()
    }
    fn set_rate(shared: &Self::Shared, fs: f32) {
        shared.sample_rate.store(fs);
    }
    fn settings(p: &dyn Fn(&str) -> f32, _tempo: f32) -> Self::Settings {
        let out = mite_double_core::dsp::Output { gain_db: p("out_gain"), bypass: p("bypass") >= 0.5 };
        (mite_double_core::params::doubler_settings(p), out)
    }
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine {
        mite_double_core::dsp::DoubleEngine::new(fs, &s.1)
    }
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, _tempo: f32) {
        e.process(&mut [l, r], true, &s.0, &s.1, &shared.history);
    }
    fn latency(e: &Self::Engine) -> usize {
        e.latency()
    }
    fn reset(e: &mut Self::Engine, s: &Self::Settings) {
        e.reset(&s.1);
    }
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View> {
        Box::new(mite_double_core::editor::DoubleView::new(shared))
    }
}

pub struct TunerPlugin;

impl Embedded for TunerPlugin {
    type Shared = mite_tuner_core::TunerShared;
    /// Mute, and A4's reference (for the tile).
    type Settings = (bool, f32);
    type Engine = mite_tuner_core::dsp::TunerEngine;
    fn manifest() -> String {
        mite_tuner_core::params::manifest()
    }
    fn host() -> MemoryParamHost {
        mite_tuner_core::editor::memory_host()
    }
    fn accent() -> &'static str {
        "tuner"
    }
    fn simple() -> &'static [&'static str] {
        &["reference", "mute"]
    }
    fn shared() -> Self::Shared {
        mite_tuner_core::TunerShared::new()
    }
    fn set_rate(shared: &Self::Shared, fs: f32) {
        shared.sample_rate.store(fs);
    }
    fn settings(p: &dyn Fn(&str) -> f32, _tempo: f32) -> Self::Settings {
        (p("mute") >= 0.5, p("reference"))
    }
    fn engine(fs: f32, s: &Self::Settings) -> Self::Engine {
        mite_tuner_core::dsp::TunerEngine::new(fs, s.0)
    }
    fn process(e: &mut Self::Engine, l: &mut [f32], r: &mut [f32], s: &Self::Settings, shared: &Self::Shared, _tempo: f32) {
        e.process(&mut [l, r], s.0, &shared.history, Some(&shared.input));
    }
    fn latency(_e: &Self::Engine) -> usize {
        0
    }
    fn reset(e: &mut Self::Engine, s: &Self::Settings) {
        e.reset(s.0);
    }
    fn view(shared: Arc<Self::Shared>) -> Box<dyn View> {
        Box::new(mite_tuner_core::editor::TunerView::new(shared))
    }
    fn summary(shared: &Self::Shared, p: &dyn Fn(&str) -> f32, scratch: &mut Scratch) -> Option<String> {
        const LEN: usize = 4096;
        let det = scratch.detector.get_or_insert_with(|| PitchDetector::new(LEN));
        scratch.buf.resize(LEN, 0.0);
        shared.input.read_latest(&mut scratch.buf);
        let fs = f64::from(shared.sample_rate.load());
        match det.detect(&scratch.buf, fs) {
            Some(f) if f.clarity > 0.8 && f.level_db > -60.0 => note_of(f.hz as f32, p("reference")).map(|(n, c)| format!("{n}  {c:+.0} ¢")),
            _ => Some("—".to_owned()),
        }
    }
}

