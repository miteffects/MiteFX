//! Mite Organ parameters (docs/design/organ-brief.md §4).
//!
//! IDs are frozen once released (`tests/golden/mite_organ.params.txt`).

use std::sync::atomic::{AtomicU32, Ordering};

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{BoolSpec, ChoiceSpec, ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::organ::{OrganSettings, VIBRATOS};
use mite_dsp::speaker::{Speaker, SpeakerSettings};
use mite_plugin::{bool_param, choice_param, float_param};
use nih_plug::prelude::*;

use crate::console::{drawbars, ALL_BARS};
use crate::dsp::Output;

/// The state format version (`mite_plugin::state`).
pub const STATE_VERSION: u32 = 1;

const fn bar(id: &'static str, name: &'static str, default: f32) -> ParamSpec {
    ParamSpec { id, name, unit: "", min: 0.0, max: 8.0, default, scale: ParamScale::Linear, smoothing_ms: 6.0, decimals: 1, wheel_step: 1.0, wheel_step_fine: 0.1, display: ParamDisplay::Number }
}

const fn percent(id: &'static str, name: &'static str, default: f32) -> ParamSpec {
    ParamSpec { id, name, unit: "%", min: 0.0, max: 100.0, default, scale: ParamScale::Linear, smoothing_ms: 20.0, decimals: 0, wheel_step: 2.0, wheel_step_fine: 0.5, display: ParamDisplay::Number }
}

/// Every drawbar (`console::bars`): the upper manual's, 16′ to 1′, the lower's, the pedals'.
pub const BARS: [ParamSpec; ALL_BARS] = [
    bar("upper_16", "Upper 16'", 8.0),
    bar("upper_5_13", "Upper 5 1/3'", 8.0),
    bar("upper_8", "Upper 8'", 8.0),
    bar("upper_4", "Upper 4'", 0.0),
    bar("upper_2_23", "Upper 2 2/3'", 0.0),
    bar("upper_2", "Upper 2'", 0.0),
    bar("upper_1_35", "Upper 1 3/5'", 0.0),
    bar("upper_1_13", "Upper 1 1/3'", 0.0),
    bar("upper_1", "Upper 1'", 0.0),
    bar("lower_16", "Lower 16'", 8.0),
    bar("lower_5_13", "Lower 5 1/3'", 3.0),
    bar("lower_8", "Lower 8'", 8.0),
    bar("lower_4", "Lower 4'", 0.0),
    bar("lower_2_23", "Lower 2 2/3'", 0.0),
    bar("lower_2", "Lower 2'", 0.0),
    bar("lower_1_35", "Lower 1 3/5'", 0.0),
    bar("lower_1_13", "Lower 1 1/3'", 0.0),
    bar("lower_1", "Lower 1'", 0.0),
    bar("pedal_16", "Pedal 16'", 6.0),
    bar("pedal_8", "Pedal 8'", 4.0),
];

pub const VIBRATO: ChoiceSpec = ChoiceSpec { id: "vibrato", name: "Vibrato", choices: &["Off", "V1", "V2", "V3", "C1", "C2", "C3"], default: 0 };
/// Which manuals the scanner takes (the pedals go with the lower).
pub const VIBRATO_UPPER: BoolSpec = BoolSpec { id: "vibrato_upper", name: "Vibrato Upper", default: true };
pub const VIBRATO_LOWER: BoolSpec = BoolSpec { id: "vibrato_lower", name: "Vibrato Lower", default: true };
pub const PERCUSSION: BoolSpec = BoolSpec { id: "percussion", name: "Percussion", default: false };
pub const HARMONIC: ChoiceSpec = ChoiceSpec { id: "perc_harmonic", name: "Percussion Harmonic", choices: &["2nd", "3rd"], default: 1 };
pub const SOFT: BoolSpec = BoolSpec { id: "perc_soft", name: "Percussion Soft", default: false };
pub const FAST: BoolSpec = BoolSpec { id: "perc_fast", name: "Percussion Fast", default: true };

/// The rotating speaker, and how hard its tubes are driven.
pub const SPEAKER: ChoiceSpec = ChoiceSpec { id: "speaker", name: "Speaker", choices: &["Off", "Stop", "Slow", "Fast"], default: 2 };
pub const DRIVE: ParamSpec = percent("drive", "Drive", 50.0);

pub const CLICK: ParamSpec = percent("click", "Key Click", 45.0);
pub const LEAKAGE: ParamSpec = percent("leakage", "Leakage", 25.0);
pub const SWELL: ParamSpec = percent("swell", "Swell", 100.0);
pub const OUT_GAIN: ParamSpec =
    ParamSpec { id: "out_gain", name: "Output", unit: "dB", min: -24.0, max: 24.0, default: 0.0, scale: ParamScale::Linear, smoothing_ms: 20.0, decimals: 1, wheel_step: 0.5, wheel_step_fine: 0.1, display: ParamDisplay::Number };

const DIALS: [ParamSpec; 5] = [DRIVE, CLICK, LEAKAGE, SWELL, OUT_GAIN];

pub fn manifest() -> String {
    let mut lines: Vec<String> = BARS.iter().map(ParamSpec::manifest_line).collect();
    lines.extend([VIBRATO.manifest_line(), VIBRATO_UPPER.manifest_line(), VIBRATO_LOWER.manifest_line(), PERCUSSION.manifest_line(), HARMONIC.manifest_line(), SOFT.manifest_line(), FAST.manifest_line(), SPEAKER.manifest_line()]);
    lines.extend(DIALS.iter().map(ParamSpec::manifest_line));
    lines.join("\n") + "\n"
}

pub fn ids() -> Vec<String> {
    manifest().lines().filter_map(|l| l.split(" | ").next()).map(str::to_owned).collect()
}

/// How loud it plays in the mix, not the sound: never in presets or snapshots.
pub fn is_monitoring(id: &str) -> bool {
    id == SWELL.id || id == OUT_GAIN.id
}

pub fn sound_ids() -> Vec<String> {
    ids().into_iter().filter(|id| !is_monitoring(id)).collect()
}

/// Every continuous spec by its id, for stand-in hosts.
pub fn spec_for(id: &str) -> Option<ParamSpec> {
    BARS.iter().chain(&DIALS).find(|s| s.id == id).copied()
}

pub struct OrganParams {
    pub bars: [FloatParam; ALL_BARS],
    pub vibrato: IntParam,
    pub vibrato_upper: BoolParam,
    pub vibrato_lower: BoolParam,
    pub percussion: BoolParam,
    pub harmonic: IntParam,
    pub soft: BoolParam,
    pub fast: BoolParam,
    pub speaker: IntParam,
    pub drive: FloatParam,
    pub click: FloatParam,
    pub leakage: FloatParam,
    pub swell: FloatParam,
    pub out_gain: FloatParam,
    pub snapshots: std::sync::Arc<Snapshots>,
    pub preset: std::sync::Arc<CurrentPreset>,
    /// Drawbars to take back from the controllers and preset keys (`OrganShared::released`).
    pub released: std::sync::Arc<AtomicU32>,
}

impl Default for OrganParams {
    fn default() -> Self {
        Self {
            bars: std::array::from_fn(|i| float_param(&BARS[i])),
            vibrato: choice_param(&VIBRATO, VIBRATO.name.to_owned()),
            vibrato_upper: bool_param(&VIBRATO_UPPER, VIBRATO_UPPER.name.to_owned()),
            vibrato_lower: bool_param(&VIBRATO_LOWER, VIBRATO_LOWER.name.to_owned()),
            percussion: bool_param(&PERCUSSION, PERCUSSION.name.to_owned()),
            harmonic: choice_param(&HARMONIC, HARMONIC.name.to_owned()),
            soft: bool_param(&SOFT, SOFT.name.to_owned()),
            fast: bool_param(&FAST, FAST.name.to_owned()),
            speaker: choice_param(&SPEAKER, SPEAKER.name.to_owned()),
            drive: float_param(&DRIVE),
            click: float_param(&CLICK),
            leakage: float_param(&LEAKAGE),
            swell: float_param(&SWELL),
            out_gain: float_param(&OUT_GAIN),
            snapshots: std::sync::Arc::new(Snapshots::new()),
            preset: std::sync::Arc::new(CurrentPreset::default()),
            released: std::sync::Arc::default(),
        }
    }
}

/// The engine's settings from plain values by id.
pub fn organ_settings(p: impl Fn(&str) -> f32) -> OrganSettings {
    let mut s = OrganSettings {
        vibrato_upper: p(VIBRATO_UPPER.id) >= 0.5,
        vibrato_lower: p(VIBRATO_LOWER.id) >= 0.5,
        vibrato: (p(VIBRATO.id).round().max(0.0) as usize).min(VIBRATOS - 1),
        percussion: p(PERCUSSION.id) >= 0.5,
        perc_third: p(HARMONIC.id) >= 0.5,
        perc_soft: p(SOFT.id) >= 0.5,
        perc_fast: p(FAST.id) >= 0.5,
        click: p(CLICK.id) / 100.0,
        leakage: p(LEAKAGE.id) / 100.0,
        ..OrganSettings::default()
    };
    drawbars(&mut s).zip(&BARS).for_each(|(v, spec)| *v = p(spec.id));
    s
}

/// The speaker's settings from plain values by id.
pub fn speaker_settings(p: impl Fn(&str) -> f32) -> SpeakerSettings {
    SpeakerSettings { speaker: Speaker::from_index(p(SPEAKER.id).round().max(0.0) as usize), drive: p(DRIVE.id) / 100.0 }
}

impl OrganParams {
    pub fn speaker_settings(&self) -> SpeakerSettings {
        SpeakerSettings { speaker: Speaker::from_index(self.speaker.value().max(0) as usize), drive: self.drive.value() / 100.0 }
    }

    pub fn settings(&self) -> OrganSettings {
        let mut s = OrganSettings {
            vibrato_upper: self.vibrato_upper.value(),
            vibrato_lower: self.vibrato_lower.value(),
            vibrato: (self.vibrato.value().max(0) as usize).min(VIBRATOS - 1),
            percussion: self.percussion.value(),
            perc_third: self.harmonic.value() >= 1,
            perc_soft: self.soft.value(),
            perc_fast: self.fast.value(),
            click: self.click.value() / 100.0,
            leakage: self.leakage.value() / 100.0,
            ..OrganSettings::default()
        };
        drawbars(&mut s).zip(&self.bars).for_each(|(v, bar)| *v = bar.value());
        s
    }

    pub fn output(&self) -> Output {
        Output { swell: self.swell.value() / 100.0, gain_db: self.out_gain.value() }
    }
}

// SAFETY: every `ParamPtr` points into `self`, which nih-plug keeps alive (in an `Arc`) for as
// long as it uses the map. The ids match `manifest()` (checked by tests/params.rs).
unsafe impl Params for OrganParams {
    fn serialize_fields(&self) -> std::collections::BTreeMap<String, String> {
        let live = mite_plugin::state::live_values(self, &sound_ids());
        mite_plugin::state::session_fields(STATE_VERSION, &self.snapshots, &self.preset, live)
    }

    fn deserialize_fields(&self, serialized: &std::collections::BTreeMap<String, String>) {
        mite_plugin::state::load_session_fields(serialized, &self.snapshots, &self.preset);
        // A session brings its own drawbars, whatever a controller had set.
        self.released.store(u32::MAX, Ordering::Relaxed);
    }

    fn param_map(&self) -> Vec<(String, ParamPtr, String)> {
        let p = |id: &str, ptr: ParamPtr, group: &str| (id.to_owned(), ptr, group.to_owned());
        let mut map: Vec<_> = BARS.iter().zip(&self.bars).map(|(s, b)| p(s.id, b.as_ptr(), "Drawbars")).collect();
        map.extend([
            p(VIBRATO.id, self.vibrato.as_ptr(), ""),
            p(VIBRATO_UPPER.id, self.vibrato_upper.as_ptr(), ""),
            p(VIBRATO_LOWER.id, self.vibrato_lower.as_ptr(), ""),
            p(PERCUSSION.id, self.percussion.as_ptr(), "Percussion"),
            p(HARMONIC.id, self.harmonic.as_ptr(), "Percussion"),
            p(SOFT.id, self.soft.as_ptr(), "Percussion"),
            p(FAST.id, self.fast.as_ptr(), "Percussion"),
            p(SPEAKER.id, self.speaker.as_ptr(), "Speaker"),
            p(DRIVE.id, self.drive.as_ptr(), "Speaker"),
            p(CLICK.id, self.click.as_ptr(), ""),
            p(LEAKAGE.id, self.leakage.as_ptr(), ""),
            p(SWELL.id, self.swell.as_ptr(), ""),
            p(OUT_GAIN.id, self.out_gain.as_ptr(), ""),
        ]);
        map
    }
}
