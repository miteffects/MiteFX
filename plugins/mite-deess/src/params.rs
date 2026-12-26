//! Mite DeEss parameters (docs/design/deess-brief.md §3).
//!
//! IDs are frozen once released (`tests/golden/mite_deess.params.txt`).

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{BoolSpec, ChoiceSpec, ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::deess::{DeEssSettings, Detection, Reduce};
use mite_plugin::{bool_param, choice_param, float_param};
use nih_plug::prelude::*;

/// The reduction gauge's scale until the user picks another, dB.
pub const GR_RANGE_DEFAULT: f32 = 12.0;

/// The state format version (`mite_plugin::state`).
///
/// - 2 (2026-11-05): REDUCE gained Spectral; [`crate::migrate::v1_to_v2`] re-normalises the
///   choice in stored snapshots.
/// - 3 (2026-11-05): AUTO GAIN (on by default); [`crate::migrate::v2_to_v3`] turns it off in
///   sessions saved before it, so they sound as they did.
/// - 4 (2026-11-05): LOOKAHEAD is a time (0…10 ms, `lookahead_ms`), not on/off;
///   [`crate::migrate::v3_to_v4`] turns on into 3 ms (what it was) and off into 0.
pub const STATE_VERSION: u32 = 4;

#[allow(clippy::too_many_arguments)] // one line per parameter reads best
const fn spec(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32, default: f32, scale: ParamScale, decimals: u8, wheel: (f32, f32), display: ParamDisplay) -> ParamSpec {
    ParamSpec { id, name, unit, min, max, default, scale, smoothing_ms: 20.0, decimals, wheel_step: wheel.0, wheel_step_fine: wheel.1, display }
}

pub const THRESHOLD: ParamSpec = spec("threshold", "Threshold", "dB", -60.0, 0.0, -15.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const DETECTION: ChoiceSpec = ChoiceSpec { id: "detection", name: "Detection", choices: &Detection::NAMES, default: 0 };
pub const RANGE: ParamSpec = spec("range", "Range", "dB", 0.0, 24.0, 12.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const RELEASE: ParamSpec = spec("release", "Release", "ms", 10.0, 500.0, 60.0, ParamScale::Log, 0, (1.0 / 24.0, 1.0 / 96.0), ParamDisplay::Time);
pub const LO: ParamSpec = spec("lo", "Band Low", "Hz", 1000.0, 16_000.0, 5000.0, ParamScale::Log, 0, (1.0 / 24.0, 1.0 / 96.0), ParamDisplay::Frequency);
pub const HI: ParamSpec = spec("hi", "Band High", "Hz", 2000.0, 20_000.0, 12_000.0, ParamScale::Log, 0, (1.0 / 24.0, 1.0 / 96.0), ParamDisplay::Frequency);
pub const REDUCE: ChoiceSpec = ChoiceSpec { id: "reduce", name: "Reduce", choices: &Reduce::NAMES, default: 0 };
pub const LOOKAHEAD: ParamSpec = spec("lookahead_ms", "Lookahead", "ms", 0.0, mite_dsp::deess::MAX_LOOKAHEAD_MS, 3.0, ParamScale::Linear, 1, (0.25, 0.05), ParamDisplay::Time);
pub const LISTEN: BoolSpec = BoolSpec { id: "listen", name: "Listen", default: false };
pub const OUT_GAIN: ParamSpec = spec("out_gain", "Output", "dB", -24.0, 24.0, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const BYPASS: BoolSpec = BoolSpec { id: "bypass", name: "Bypass", default: false };
/// Gave back the loudness the reduction took, measured over 3 s (user, 2026-11-05: "also make
/// auto gain for de-ess"). Retired 2026-12-19 with every measured auto gain (user: "make it as
/// fab filter has it so it doesnt break ever"): a meter made the level depend on what had played
/// before, and a de-esser cuts only when there is sibilance, so no fixed law gives it back without
/// lifting the rest; Pro-DS has none. The id is frozen: hidden, doing nothing, saved values load
/// and save back unchanged.
pub const AUTO_GAIN: BoolSpec = BoolSpec { id: "auto_gain", name: "Auto Gain", default: true };

const CONTINUOUS: [ParamSpec; 7] = [THRESHOLD, RANGE, RELEASE, LO, HI, OUT_GAIN, LOOKAHEAD];

pub fn manifest() -> String {
    [
        THRESHOLD.manifest_line(),
        DETECTION.manifest_line(),
        RANGE.manifest_line(),
        RELEASE.manifest_line(),
        LO.manifest_line(),
        HI.manifest_line(),
        REDUCE.manifest_line(),
        LOOKAHEAD.manifest_line(),
        LISTEN.manifest_line(),
        OUT_GAIN.manifest_line(),
        BYPASS.manifest_line(),
        AUTO_GAIN.manifest_line(),
    ]
    .join("\n")
        + "\n"
}

pub fn ids() -> Vec<String> {
    manifest().lines().filter_map(|l| l.split(" | ").next()).map(str::to_owned).collect()
}

/// Monitoring, not sound: never in presets or snapshots.
pub fn is_monitoring(id: &str) -> bool {
    [LISTEN.id, BYPASS.id].contains(&id)
}

pub fn sound_ids() -> Vec<String> {
    ids().into_iter().filter(|id| !is_monitoring(id)).collect()
}

pub fn spec_for(id: &str) -> Option<ParamSpec> {
    CONTINUOUS.iter().find(|s| s.id == id).copied()
}

pub struct DeEssParams {
    pub threshold: FloatParam,
    pub detection: IntParam,
    pub range: FloatParam,
    pub release: FloatParam,
    pub lo: FloatParam,
    pub hi: FloatParam,
    pub reduce: IntParam,
    pub lookahead: FloatParam,
    pub listen: BoolParam,
    pub out_gain: FloatParam,
    pub bypass: BoolParam,
    pub auto_gain: BoolParam,
    pub snapshots: std::sync::Arc<Snapshots>,
    pub preset: std::sync::Arc<CurrentPreset>,
    /// The gain-reduction gauge's scale, dB (0: Auto).
    pub gr_range: std::sync::Arc<mite_core::AtomicF32>,
}

impl Default for DeEssParams {
    fn default() -> Self {
        Self {
            threshold: float_param(&THRESHOLD),
            detection: choice_param(&DETECTION, DETECTION.name.to_owned()),
            range: float_param(&RANGE),
            release: float_param(&RELEASE),
            lo: float_param(&LO),
            hi: float_param(&HI),
            reduce: choice_param(&REDUCE, REDUCE.name.to_owned()),
            lookahead: float_param(&LOOKAHEAD),
            listen: bool_param(&LISTEN, LISTEN.name.to_owned()),
            out_gain: float_param(&OUT_GAIN),
            // An ordinary parameter, never the host's bypass (REAPER stops processing a
            // host-bypassed plugin, and then the editor could not turn it off).
            bypass: bool_param(&BYPASS, BYPASS.name.to_owned()),
            auto_gain: bool_param(&AUTO_GAIN, AUTO_GAIN.name.to_owned()).hide(),
            snapshots: std::sync::Arc::new(Snapshots::new()),
            preset: std::sync::Arc::new(CurrentPreset::default()),
            gr_range: std::sync::Arc::new(mite_core::AtomicF32::new(GR_RANGE_DEFAULT)),
        }
    }
}

/// The engine's settings from plain values by id.
pub fn deess_settings(p: impl Fn(&str) -> f32) -> DeEssSettings {
    let index = |v: f32| v.round().max(0.0) as usize;
    DeEssSettings {
        threshold_db: p(THRESHOLD.id),
        detection: Detection::from_index(index(p(DETECTION.id))),
        range_db: p(RANGE.id),
        release_ms: p(RELEASE.id),
        lo_hz: p(LO.id),
        hi_hz: p(HI.id),
        reduce: Reduce::from_index(index(p(REDUCE.id))),
        lookahead_ms: p(LOOKAHEAD.id),
        listen: p(LISTEN.id) >= 0.5,
        bypass: p(BYPASS.id) >= 0.5,
    }
}

impl DeEssParams {
    fn plain(&self, id: &str) -> f32 {
        let flag = |p: &BoolParam| f32::from(u8::from(p.value()));
        match id {
            "threshold" => self.threshold.value(),
            "detection" => self.detection.value() as f32,
            "range" => self.range.value(),
            "release" => self.release.value(),
            "lo" => self.lo.value(),
            "hi" => self.hi.value(),
            "reduce" => self.reduce.value() as f32,
            "lookahead_ms" => self.lookahead.value(),
            "listen" => flag(&self.listen),
            "bypass" => flag(&self.bypass),
            "auto_gain" => flag(&self.auto_gain),
            _ => 0.0,
        }
    }

    pub fn settings(&self) -> DeEssSettings {
        deess_settings(|id| self.plain(id))
    }
}

// SAFETY: every `ParamPtr` points into `self`, which nih-plug keeps alive (in an `Arc`) for as
// long as it uses the map. The ids match `manifest()` (checked by tests/params.rs).
unsafe impl Params for DeEssParams {
    fn serialize_fields(&self) -> std::collections::BTreeMap<String, String> {
        let live = mite_plugin::state::live_values(self, &sound_ids());
        let mut fields = mite_plugin::state::session_fields(STATE_VERSION, &self.snapshots, &self.preset, live);
        mite_plugin::state::add_view_range(&mut fields, mite_plugin::state::GR_RANGE_KEY, self.gr_range.load(), GR_RANGE_DEFAULT);
        fields
    }

    fn deserialize_fields(&self, serialized: &std::collections::BTreeMap<String, String>) {
        mite_plugin::state::load_session_fields(serialized, &self.snapshots, &self.preset);
        self.gr_range.store(mite_plugin::state::view_range(serialized, mite_plugin::state::GR_RANGE_KEY, GR_RANGE_DEFAULT));
    }

    fn param_map(&self) -> Vec<(String, ParamPtr, String)> {
        let p = |id: &str, ptr: ParamPtr, group: &str| (id.to_owned(), ptr, group.to_owned());
        vec![
            p(THRESHOLD.id, self.threshold.as_ptr(), "Detect"),
            p(DETECTION.id, self.detection.as_ptr(), "Detect"),
            p(RANGE.id, self.range.as_ptr(), "Reduce"),
            p(RELEASE.id, self.release.as_ptr(), "Reduce"),
            p(LO.id, self.lo.as_ptr(), "Band"),
            p(HI.id, self.hi.as_ptr(), "Band"),
            p(REDUCE.id, self.reduce.as_ptr(), "Reduce"),
            p(LOOKAHEAD.id, self.lookahead.as_ptr(), ""),
            p(LISTEN.id, self.listen.as_ptr(), ""),
            p(OUT_GAIN.id, self.out_gain.as_ptr(), ""),
            p(BYPASS.id, self.bypass.as_ptr(), ""),
            p(AUTO_GAIN.id, self.auto_gain.as_ptr(), ""),
        ]
    }
}
