//! Mite Sat parameters (BLUEPRINT §6.7; docs/design/sat-brief.md §4).
//!
//! IDs are frozen once released (`tests/golden/mite_sat.params.txt`): globals by name, the five
//! crossovers as `x{N}_{param}`, the six bands as `b{N}_{param}`, the modulation sources as
//! `lfo{N}_*` and `env_*`, and the eight modulation slots as `m{N}_*`. Slots are fixed:
//! crossover slot N, when on, owns band N + 1 (the region above it); band 1 is always the lowest
//! region. Every parameter of the full design exists from the first release, at a neutral
//! default until its feature is built, so the state stays at version 1 as features arrive.

use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_core::{BoolSpec, ChoiceSpec, DialCurve, ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::sat::{BandSat, Model, SatSettings, BANDS, CROSSOVERS, DEFAULT_CROSSOVERS, DRIVE_MAX_DB, FACTORS, FREQ_MAX, FREQ_MIN, TONE_MAX_DB};
use mite_plugin::{bool_param, choice_param, float_param, float_param_named};
use nih_plug::prelude::*;

/// The state format version (`mite_plugin::state`). Bump it, with a migration step in
/// `MiteSat::filter_state` and a new golden state file, when a release changes what a state
/// means.
/// - 2 (2026-11-10): Left and Right appended to each band's stereo choices; snapshots rescaled
///   ([`crate::migrate::v1_to_v2`]).
/// - 3 (2026-11-10): each band's output L/R and M/S balance (`b{N}_lr`, `b{N}_ms`) appended; a
///   version 2 state gets them centred, what it was.
/// - 4 (2026-11-10): `phase` (Minimum Phase or Linear Phase: how the bands are split) appended; a
///   version 3 state gets Minimum Phase, what it was.
/// - 9 (2026-11-25): the tape machine (`tape_*`) appended; a version 8 state gets it off. Unused
///   and hidden since 2026-11-26 (the deck is Mite Tape now).
/// - 10 (2026-12-19): Hard's and Fold's knees 20 and 12 dB nearer (`mite_dsp::sat::knee_db`);
///   such a band's drive comes down to keep its sound ([`crate::migrate::v9_to_v10`]).
pub const STATE_VERSION: u32 = 10;

#[allow(clippy::too_many_arguments)] // one line per parameter reads best
const fn spec(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32, default: f32, scale: ParamScale, decimals: u8, wheel: (f32, f32), display: ParamDisplay) -> ParamSpec {
    ParamSpec { id, name, unit, min, max, default, scale, smoothing_ms: 20.0, decimals, wheel_step: wheel.0, wheel_step_fine: wheel.1, display }
}

// ---- Global -------------------------------------------------------------------------------

/// 16× appended (2026-11-24: hard clipping aliased at −54 dB at 4×, −90 at 16×); the default is 4×
/// (was 2×: −40 dB on Hard at moderate drive).
pub const OVERSAMPLING: ChoiceSpec = ChoiceSpec { id: "oversampling", name: "Oversampling", choices: &["1×", "2×", "4×", "8×", "16×"], default: 2 };
/// How the bands are split: LR4 crossovers (no latency; each band's phase turns around its
/// crossovers) or linear-phase FIR bands (the same magnitudes, no phase shift; ~91 ms latency).
pub const PHASE: ChoiceSpec = ChoiceSpec { id: "phase", name: "Phase", choices: &["Minimum Phase", "Linear Phase"], default: 0 };
/// Each band gives back what its drive takes from a −14 dBFS sine (Saturn 2's static law, since
/// 2026-12-19; `mite_dsp::sat::AUTO_REF_DB`): from the settings alone, no meters.
pub const AUTO_GAIN: BoolSpec = BoolSpec { id: "auto_gain", name: "Auto Gain", default: true };
/// Session field: the measured auto gain and the sound it was measured on, once there is one.
pub const AUTO_GAIN_KEY: &str = "auto_gain";
/// Whether moving the parameter `id` asks for the auto gain again.
pub fn auto_gain_matters(id: &str) -> bool {
    !matches!(id, "mix" | "out_pan" | "out_gain" | "delta" | "bypass" | "oversampling" | "phase") && !(id.starts_with('b') && ["_out", "_lr", "_ms", "_mute", "_solo"].iter().any(|e| id.ends_with(e))) && !id.starts_with('m')
}
pub const MIX: ParamSpec = spec("mix", "Mix", "%", 0.0, 100.0, 100.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const OUT_PAN: ParamSpec = spec("out_pan", "Output Pan", "%", -100.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const OUT_GAIN: ParamSpec = spec("out_gain", "Output", "dB", -24.0, 24.0, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const DELTA: BoolSpec = BoolSpec { id: "delta", name: "Delta", default: false };
pub const BYPASS: BoolSpec = BoolSpec { id: "bypass", name: "Bypass", default: false };

// ---- Tape machine (2026-11-25, sat-brief §1.4; unused since 2026-11-26: Mite Tape) -----------

/// One deck after the bands are summed: off by default (a version 8 state gets it off).
pub const TAPE_ON: BoolSpec = BoolSpec { id: "tape_on", name: "Tape", default: false };
/// Record level: 0 dB puts a −18 dBFS tone at the deck's operating level; it comes back off after
/// the tape, so it moves the saturation, not the volume.
pub const TAPE_DRIVE: ParamSpec = spec("tape_drive", "Tape Level", "dB", mite_dsp::tape::DRIVE_DB.0, mite_dsp::tape::DRIVE_DB.1, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
/// −100 % under-biased (brighter, grittier) … 0 calibrated … +100 % over-biased (darker, cleaner).
pub const TAPE_BIAS: ParamSpec = spec("tape_bias", "Tape Bias", "%", -100.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
/// By `mite_dsp::tape::Speed` index (append only).
pub const TAPE_SPEED: ChoiceSpec = ChoiceSpec { id: "tape_speed", name: "Tape Speed", choices: &mite_dsp::tape::Speed::NAMES, default: 2 };
/// By `mite_dsp::tape::Standard` index (append only).
pub const TAPE_EQ: ChoiceSpec = ChoiceSpec { id: "tape_eq", name: "Tape EQ", choices: &mite_dsp::tape::Standard::NAMES, default: 0 };
pub const TAPE_WOW: ParamSpec = spec("tape_wow", "Tape Wow", "%", 0.0, 100.0, 10.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const TAPE_FLUTTER: ParamSpec = spec("tape_flutter", "Tape Flutter", "%", 0.0, 100.0, 10.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
/// 100 %: the deck's own noise for its speed.
pub const TAPE_HISS: ParamSpec = spec("tape_hiss", "Tape Hiss", "%", 0.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);

// ---- Crossovers ---------------------------------------------------------------------------

pub const X_ON: BoolSpec = BoolSpec { id: "on", name: "On", default: false };
pub const X_FREQ: ParamSpec = spec("freq", "Frequency", "Hz", FREQ_MIN, FREQ_MAX, 1000.0, ParamScale::Log, 0, (1.0 / 6.0, 1.0 / 48.0), ParamDisplay::Frequency);
pub static X_FREQS: [ParamSpec; CROSSOVERS] = [
    ParamSpec { default: DEFAULT_CROSSOVERS[0], ..X_FREQ },
    ParamSpec { default: DEFAULT_CROSSOVERS[1], ..X_FREQ },
    ParamSpec { default: DEFAULT_CROSSOVERS[2], ..X_FREQ },
    ParamSpec { default: DEFAULT_CROSSOVERS[3], ..X_FREQ },
    ParamSpec { default: DEFAULT_CROSSOVERS[4], ..X_FREQ },
];

// ---- Bands --------------------------------------------------------------------------------

/// The model, by `Model` index (append only).
pub const B_MODEL: ChoiceSpec = ChoiceSpec { id: "model", name: "Model", choices: &Model::NAMES, default: 1 };
pub const B_DRIVE: ParamSpec = spec("drive", "Drive", "dB", 0.0, DRIVE_MAX_DB, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const B_BIAS: ParamSpec = spec("bias", "Bias", "%", -100.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const B_TONE: ParamSpec = spec("tone", "Tone", "dB", -TONE_MAX_DB, TONE_MAX_DB, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const B_MIX: ParamSpec = spec("mix", "Band Mix", "%", 0.0, 100.0, 100.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const B_OUT: ParamSpec = spec("out", "Band Output", "dB", -24.0, 24.0, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
/// Per-band dynamics after the model: below 0 compresses (−50 % is 2:1), above lifts what passes
/// the threshold (+100 % is 1:2).
pub const B_DYN: ParamSpec = spec("dyn", "Dynamics", "%", -100.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
/// Saved but unused since 2026-11-03: the threshold is automatic (the band's own average level).
pub const B_DYN_THR: ParamSpec = spec("dyn_thr", "Dynamics Threshold", "dBFS", -60.0, 0.0, -24.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const B_DYN_ATT: ParamSpec = spec("dyn_att", "Dynamics Attack", "ms", 0.1, 100.0, 10.0, ParamScale::Log, 1, (0.25, 1.0 / 16.0), ParamDisplay::Time);
pub const B_DYN_REL: ParamSpec = spec("dyn_rel", "Dynamics Release", "ms", 10.0, 1000.0, 150.0, ParamScale::Log, 0, (0.25, 1.0 / 16.0), ParamDisplay::Time);
/// What part of the stereo image the band saturates (slice 5).
/// The band's output balance (as Saturn 2's band output): −100 % the left only … 0 … +100 %
/// the right only; and −100 % the mid only (mono) … +100 % the side only.
pub const B_LR: ParamSpec = spec("lr", "L/R Balance", "%", -100.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const B_MS: ParamSpec = spec("ms", "M/S Balance", "%", -100.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
/// Feedback (2026-11-24, as Saturn 2's): the band's saturated signal back into its curve through a
/// resonant band-pass, ringing at the frequency. Appended after `phase`, so host order only grows.
pub const B_FB: ParamSpec = spec("fb", "Feedback", "%", 0.0, 100.0, 0.0, ParamScale::Linear, 0, (5.0, 1.0), ParamDisplay::Number);
pub const B_FB_FREQ: ParamSpec = spec("fb_freq", "Feedback Frequency", "Hz", mite_dsp::sat::FEEDBACK_HZ.0, mite_dsp::sat::FEEDBACK_HZ.1, 250.0, ParamScale::Log, 0, (0.25, 1.0 / 16.0), ParamDisplay::Frequency);
/// Harmonic's recipe (2026-11-24): each band's 2nd…9th harmonics at full scale, dB against the
/// fundamental (−72 is off); and Punch and Body, extra drive on the hits and on what sustains.
/// Appended after the feedback.
pub const B_HARM: [ParamSpec; 8] = {
    const fn h(id: &'static str, name: &'static str, default: f32) -> ParamSpec {
        spec(id, name, "dB", mite_dsp::sat::HARMONIC_FLOOR_DB, 0.0, default, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number)
    }
    let d = mite_dsp::sat::DEFAULT_HARMONICS_DB;
    [h("h2", "Harmonic 2", d[0]), h("h3", "Harmonic 3", d[1]), h("h4", "Harmonic 4", d[2]), h("h5", "Harmonic 5", d[3]), h("h6", "Harmonic 6", d[4]), h("h7", "Harmonic 7", d[5]), h("h8", "Harmonic 8", d[6]), h("h9", "Harmonic 9", d[7])]
};
pub const B_PUNCH: ParamSpec = spec("punch", "Punch", "dB", -mite_dsp::sat::PUSH_MAX_DB, mite_dsp::sat::PUSH_MAX_DB, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const B_BODY: ParamSpec = spec("body", "Body", "dB", -mite_dsp::sat::PUSH_MAX_DB, mite_dsp::sat::PUSH_MAX_DB, 0.0, ParamScale::Linear, 1, (0.5, 0.1), ParamDisplay::Number);
pub const B_STEREO: ChoiceSpec = ChoiceSpec { id: "stereo", name: "Stereo", choices: &["Stereo", "Mid", "Side", "M/S", "Left", "Right"], default: 0 };
/// Clean, but still heard.
pub const B_BYPASS: BoolSpec = BoolSpec { id: "bypass", name: "Bypass", default: false };
/// A muted band drops out of the sum (sound: kept in presets).
pub const B_MUTE: BoolSpec = BoolSpec { id: "mute", name: "Mute", default: false };
/// Hear only this band (monitoring: never in presets).
pub const B_SOLO: BoolSpec = BoolSpec { id: "solo", name: "Solo", default: false };

/// Drive: 0–12 dB takes half the travel.
pub const DRIVE_DIAL: DialCurve = DialCurve(&[(0.0, 0.0), (0.5, 30.0), (0.8, 45.0), (1.0, DRIVE_MAX_DB)]);

// ---- Modulation (slice 7) -----------------------------------------------------------------

pub use mite_core::modmatrix::{lfo_id, mod_id, ENV_ATT, ENV_GAIN, ENV_REL, ENV_SRC, LFO_DIV, LFO_PHASE, LFO_RATE, LFO_SHAPE, LFO_SYNC, MOD_SLOTS, M_AMT, M_SRC};
/// What a slot moves: an index into [`MOD_TARGET_IDS`] (frozen, append only; not automatable, so
/// growing the list never moves host automation).
pub const M_DST: ChoiceSpec = ChoiceSpec { id: "dst", name: "Target", choices: &MOD_TARGETS, default: 0 };

pub static MOD_TARGETS: [&str; 56] = [
    "None",
    "Band 1 Drive",
    "Band 1 Bias",
    "Band 1 Tone",
    "Band 1 Mix",
    "Band 1 Output",
    "Band 1 Dynamics",
    "Band 2 Drive",
    "Band 2 Bias",
    "Band 2 Tone",
    "Band 2 Mix",
    "Band 2 Output",
    "Band 2 Dynamics",
    "Band 3 Drive",
    "Band 3 Bias",
    "Band 3 Tone",
    "Band 3 Mix",
    "Band 3 Output",
    "Band 3 Dynamics",
    "Band 4 Drive",
    "Band 4 Bias",
    "Band 4 Tone",
    "Band 4 Mix",
    "Band 4 Output",
    "Band 4 Dynamics",
    "Band 5 Drive",
    "Band 5 Bias",
    "Band 5 Tone",
    "Band 5 Mix",
    "Band 5 Output",
    "Band 5 Dynamics",
    "Band 6 Drive",
    "Band 6 Bias",
    "Band 6 Tone",
    "Band 6 Mix",
    "Band 6 Output",
    "Band 6 Dynamics",
    "Crossover 1",
    "Crossover 2",
    "Crossover 3",
    "Crossover 4",
    "Crossover 5",
    "Mix",
    "Output",
    "Band 1 Feedback",
    "Band 1 Feedback Frequency",
    "Band 2 Feedback",
    "Band 2 Feedback Frequency",
    "Band 3 Feedback",
    "Band 3 Feedback Frequency",
    "Band 4 Feedback",
    "Band 4 Feedback Frequency",
    "Band 5 Feedback",
    "Band 5 Feedback Frequency",
    "Band 6 Feedback",
    "Band 6 Feedback Frequency",
];
/// The parameter each modulation target moves (`none` for the first).
pub static MOD_TARGET_IDS: [&str; 56] = [
    "none",
    "b1_drive",
    "b1_bias",
    "b1_tone",
    "b1_mix",
    "b1_out",
    "b1_dyn",
    "b2_drive",
    "b2_bias",
    "b2_tone",
    "b2_mix",
    "b2_out",
    "b2_dyn",
    "b3_drive",
    "b3_bias",
    "b3_tone",
    "b3_mix",
    "b3_out",
    "b3_dyn",
    "b4_drive",
    "b4_bias",
    "b4_tone",
    "b4_mix",
    "b4_out",
    "b4_dyn",
    "b5_drive",
    "b5_bias",
    "b5_tone",
    "b5_mix",
    "b5_out",
    "b5_dyn",
    "b6_drive",
    "b6_bias",
    "b6_tone",
    "b6_mix",
    "b6_out",
    "b6_dyn",
    "x1_freq",
    "x2_freq",
    "x3_freq",
    "x4_freq",
    "x5_freq",
    "mix",
    "out_gain",
    "b1_fb",
    "b1_fb_freq",
    "b2_fb",
    "b2_fb_freq",
    "b3_fb",
    "b3_fb_freq",
    "b4_fb",
    "b4_fb_freq",
    "b5_fb",
    "b5_fb_freq",
    "b6_fb",
    "b6_fb_freq",
];

pub const TARGETS: mite_core::modmatrix::Targets = mite_core::modmatrix::Targets { names: &MOD_TARGETS, ids: &MOD_TARGET_IDS };

/// The matrix's `offsets` (one per target in [`MOD_TARGETS`]) applied to the settings and the
/// output: each target moved along its knob from where the settings have it. A crossover that is
/// off stays off.
pub fn modulate_settings(s: &mut SatSettings, out: &mut crate::dsp::Output, offsets: &[f32]) {
    use mite_core::modmatrix::modulate;
    let off = |t: usize| offsets.get(t).copied().unwrap_or(0.0);
    for (b, band) in s.bands.iter_mut().enumerate() {
        let t = 1 + b * 6;
        if (t..t + 6).all(|k| off(k) == 0.0) {
            continue;
        }
        band.drive_db = modulate(&B_DRIVE, band.drive_db, off(t));
        band.bias = modulate(&B_BIAS, band.bias * 100.0, off(t + 1)) / 100.0;
        band.tone_db = modulate(&B_TONE, band.tone_db, off(t + 2));
        band.mix = modulate(&B_MIX, band.mix * 100.0, off(t + 3)) / 100.0;
        band.out_db = modulate(&B_OUT, band.out_db, off(t + 4));
        band.dyn_amount = modulate(&B_DYN, band.dyn_amount * 100.0, off(t + 5)) / 100.0;
    }
    for (k, x) in s.crossovers.iter_mut().enumerate() {
        if let Some(f) = x {
            *f = modulate(&X_FREQS[k], *f, off(1 + BANDS * 6 + k));
        }
    }
    let t = 1 + BANDS * 6 + CROSSOVERS;
    out.mix = modulate(&MIX, out.mix * 100.0, off(t)) / 100.0;
    out.gain_db = modulate(&OUT_GAIN, out.gain_db, off(t + 1));
    // Appended (2026-11-24): each band's feedback and its frequency.
    for (b, band) in s.bands.iter_mut().enumerate() {
        let t = t + 2 + b * 2;
        band.feedback = modulate(&B_FB, band.feedback * 100.0, off(t)) / 100.0;
        band.feedback_hz = modulate(&B_FB_FREQ, band.feedback_hz, off(t + 1));
    }
}

/// A crossover parameter's host id, e.g. `x2_freq` (`slot` from 0).
pub fn cross_id(slot: usize, param: &str) -> mite_core::ParamId {
    mite_core::ParamId::indexed("x", slot + 1, 0, param)
}

/// A band parameter's host id, e.g. `b3_drive` (`band` from 0).
pub fn band_id(band: usize, param: &str) -> mite_core::ParamId {
    mite_core::ParamId::indexed("b", band + 1, 0, param)
}

/// The continuous band parameters, in host order.
pub const BAND_SPECS: [ParamSpec; 9] = [B_DRIVE, B_BIAS, B_TONE, B_MIX, B_OUT, B_DYN, B_DYN_THR, B_DYN_ATT, B_DYN_REL];
/// Every continuous band parameter (`BAND_SPECS` and the balance), for stand-in hosts.
pub const BAND_ALL_SPECS: [ParamSpec; 23] = [B_DRIVE, B_BIAS, B_TONE, B_MIX, B_OUT, B_DYN, B_DYN_THR, B_DYN_ATT, B_DYN_REL, B_LR, B_MS, B_FB, B_FB_FREQ, B_HARM[0], B_HARM[1], B_HARM[2], B_HARM[3], B_HARM[4], B_HARM[5], B_HARM[6], B_HARM[7], B_PUNCH, B_BODY];

/// Every parameter's manifest line, in host order.
pub fn manifest() -> String {
    let mut lines = vec![OVERSAMPLING.manifest_line(), AUTO_GAIN.manifest_line()];
    lines.extend([MIX, OUT_PAN, OUT_GAIN].iter().map(ParamSpec::manifest_line));
    lines.push(DELTA.manifest_line());
    lines.push(BYPASS.manifest_line());
    for (x, freq) in X_FREQS.iter().enumerate() {
        let prefix = |line: String| format!("x{}_{line}", x + 1);
        lines.push(prefix(X_ON.manifest_line()));
        lines.push(prefix(freq.manifest_line()));
    }
    for b in 0..BANDS {
        let prefix = |line: String| format!("b{}_{line}", b + 1);
        lines.push(prefix(B_MODEL.manifest_line()));
        for spec in BAND_SPECS {
            lines.push(prefix(spec.manifest_line()));
        }
        lines.push(prefix(B_STEREO.manifest_line()));
        for spec in [B_BYPASS, B_MUTE, B_SOLO] {
            lines.push(prefix(spec.manifest_line()));
        }
    }
    lines.extend(mite_core::modmatrix::manifest_lines(&M_DST, true));
    for b in 0..BANDS {
        lines.extend([B_LR, B_MS].iter().map(|s| format!("b{}_{}", b + 1, s.manifest_line())));
    }
    lines.push(PHASE.manifest_line());
    for b in 0..BANDS {
        lines.extend([B_FB, B_FB_FREQ].iter().map(|s| format!("b{}_{}", b + 1, s.manifest_line())));
    }
    for b in 0..BANDS {
        lines.extend(B_HARM.iter().chain([&B_PUNCH, &B_BODY]).map(|s| format!("b{}_{}", b + 1, s.manifest_line())));
    }
    lines.push(TAPE_ON.manifest_line());
    lines.extend([TAPE_DRIVE, TAPE_BIAS].iter().map(ParamSpec::manifest_line));
    lines.push(TAPE_SPEED.manifest_line());
    lines.push(TAPE_EQ.manifest_line());
    lines.extend([TAPE_WOW, TAPE_FLUTTER, TAPE_HISS].iter().map(ParamSpec::manifest_line));
    lines.join("\n") + "\n"
}

/// Every parameter id, in host order.
pub fn ids() -> Vec<String> {
    manifest().lines().filter_map(|l| l.split(" | ").next()).map(str::to_owned).collect()
}

/// Parameters that are monitoring, not sound: never in presets or snapshots.
pub fn is_monitoring(id: &str) -> bool {
    id == DELTA.id || id == BYPASS.id || id.ends_with(&format!("_{}", B_SOLO.id))
}

/// The sound parameters: what presets, snapshots and undo cover.
pub fn sound_ids() -> Vec<String> {
    ids().into_iter().filter(|id| !is_monitoring(id)).collect()
}

/// The oversampling factor a choice index means.
pub fn factor(index: i32) -> usize {
    FACTORS[(index.max(0) as usize).min(FACTORS.len() - 1)]
}

pub struct CrossParams {
    pub on: BoolParam,
    pub freq: FloatParam,
}

impl CrossParams {
    fn new(slot: usize) -> Self {
        let name = |what: &str| format!("Crossover {} {what}", slot + 1);
        Self { on: bool_param(&X_ON, name("On")), freq: float_param_named(&X_FREQS[slot], name("Frequency")) }
    }
}

pub struct BandParams {
    pub model: IntParam,
    /// Drive, bias, tone, mix, output, dynamics and its threshold, attack and release
    /// ([`BAND_SPECS`] order).
    pub floats: [FloatParam; 9],
    pub stereo: IntParam,
    pub bypass: BoolParam,
    pub mute: BoolParam,
    pub solo: BoolParam,
    pub lr: FloatParam,
    pub ms: FloatParam,
    pub fb: FloatParam,
    pub fb_freq: FloatParam,
    pub harm: [FloatParam; 8],
    pub punch: FloatParam,
    pub body: FloatParam,
}

impl BandParams {
    fn new(band: usize) -> Self {
        let name = |what: &str| format!("Band {} {what}", band + 1);
        static SPECS: [ParamSpec; 9] = BAND_SPECS;
        let names = ["Drive", "Bias", "Tone", "Mix", "Output", "Dynamics", "Dynamics Threshold", "Dynamics Attack", "Dynamics Release"];
        Self {
            model: choice_param(&B_MODEL, name("Model")),
            floats: std::array::from_fn(|k| float_param_named(&SPECS[k], name(names[k]))),
            stereo: choice_param(&B_STEREO, name("Stereo")),
            bypass: bool_param(&B_BYPASS, name("Bypass")),
            mute: bool_param(&B_MUTE, name("Mute")),
            solo: bool_param(&B_SOLO, name("Solo")),
            lr: float_param_named(&B_LR, name("L/R Balance")),
            ms: float_param_named(&B_MS, name("M/S Balance")),
            fb: float_param_named(&B_FB, name("Feedback")),
            fb_freq: float_param_named(&B_FB_FREQ, name("Feedback Frequency")),
            harm: std::array::from_fn(|k| float_param_named(&B_HARM[k], name(B_HARM[k].name))),
            punch: float_param_named(&B_PUNCH, name("Punch")),
            body: float_param_named(&B_BODY, name("Body")),
        }
    }

    pub fn sat(&self) -> BandSat {
        let f = |k: usize| self.floats[k].value();
        BandSat {
            model: Model::from_index(self.model.value().max(0) as usize),
            drive_db: f(0),
            bias: f(1) / 100.0,
            tone_db: f(2),
            mix: f(3) / 100.0,
            out_db: f(4),
            dyn_amount: f(5) / 100.0,
            dyn_threshold_db: f(6),
            dyn_attack_ms: f(7),
            dyn_release_ms: f(8),
            stereo: mite_dsp::sat::StereoMode::from_index(self.stereo.value().max(0) as usize),
            bypass: self.bypass.value(),
            mute: self.mute.value(),
            solo: self.solo.value(),
            lr: self.lr.value() / 100.0,
            ms: self.ms.value() / 100.0,
            feedback: self.fb.value() / 100.0,
            feedback_hz: self.fb_freq.value(),
            harmonics_db: std::array::from_fn(|k| self.harm[k].value()),
            punch_db: self.punch.value(),
            body_db: self.body.value(),
        }
    }
}

/// The tape machine's parameters, unused since 2026-11-26: the deck moved to Mite Tape (user: a
/// tape-style curve and a tape machine in one plugin made little sense). Their ids are frozen, so
/// they stay, hidden from the host and doing nothing; saved values load and save back unchanged.
pub struct TapeParams {
    pub on: BoolParam,
    pub drive: FloatParam,
    pub bias: FloatParam,
    pub speed: IntParam,
    pub eq: IntParam,
    pub wow: FloatParam,
    pub flutter: FloatParam,
    pub hiss: FloatParam,
}

impl Default for TapeParams {
    fn default() -> Self {
        Self {
            on: bool_param(&TAPE_ON, TAPE_ON.name.to_owned()).hide(),
            drive: float_param(&TAPE_DRIVE).hide(),
            bias: float_param(&TAPE_BIAS).hide(),
            speed: choice_param(&TAPE_SPEED, TAPE_SPEED.name.to_owned()).hide(),
            eq: choice_param(&TAPE_EQ, TAPE_EQ.name.to_owned()).hide(),
            wow: float_param(&TAPE_WOW).hide(),
            flutter: float_param(&TAPE_FLUTTER).hide(),
            hiss: float_param(&TAPE_HISS).hide(),
        }
    }
}

pub struct SatParams {
    pub oversampling: IntParam,
    pub phase: IntParam,
    pub auto_gain: BoolParam,
    pub mix: FloatParam,
    pub out_pan: FloatParam,
    pub out_gain: FloatParam,
    pub delta: BoolParam,
    pub bypass: BoolParam,
    pub crossovers: [CrossParams; CROSSOVERS],
    pub bands: [BandParams; BANDS],
    pub tape: TapeParams,
    /// The modulation matrix (`mite_plugin::matrix`).
    pub matrix: mite_plugin::matrix::MatrixParams,
    /// Snapshots A–D and the current preset's name (not parameters: saved with the state through
    /// `serialize_fields`).
    pub snapshots: std::sync::Arc<Snapshots>,
    pub preset: std::sync::Arc<CurrentPreset>,
    /// The measured auto gain (a session field, `auto_gain`, once there is one).
    pub auto: std::sync::Arc<mite_dsp::auto_gain::AutoGain>,
}

impl Default for SatParams {
    fn default() -> Self {
        let flag = |spec: &'static BoolSpec| bool_param(spec, spec.name.to_owned());
        Self {
            oversampling: choice_param(&OVERSAMPLING, OVERSAMPLING.name.to_owned()),
            phase: choice_param(&PHASE, PHASE.name.to_owned()),
            auto_gain: flag(&AUTO_GAIN),
            mix: float_param(&MIX),
            out_pan: float_param(&OUT_PAN),
            out_gain: float_param(&OUT_GAIN),
            delta: flag(&DELTA),
            // Not the host's bypass (`make_bypass`): REAPER stops processing a bypassed plugin, so
            // a change from the editor never reached it and bypass could not be turned off (user,
            // 2026-11-03). An ordinary parameter keeps processing, so every change lands.
            bypass: flag(&BYPASS),
            crossovers: std::array::from_fn(CrossParams::new),
            bands: std::array::from_fn(BandParams::new),
            tape: TapeParams::default(),
            matrix: mite_plugin::matrix::MatrixParams::new(&M_DST, true),
            snapshots: std::sync::Arc::new(Snapshots::new()),
            preset: std::sync::Arc::new(CurrentPreset::default()),
            auto: std::sync::Arc::default(),
        }
    }
}

impl SatParams {
    pub fn settings(&self) -> SatSettings {
        SatSettings {
            crossovers: std::array::from_fn(|k| self.crossovers[k].on.value().then(|| self.crossovers[k].freq.value())),
            bands: std::array::from_fn(|b| self.bands[b].sat()),
            auto_gain: self.auto_gain.value(),
            auto_offset_db: [0.0; BANDS],
        }
    }

    pub fn factor(&self) -> usize {
        factor(self.oversampling.value())
    }

    /// Whether the bands are split in linear phase.
    pub fn linear(&self) -> bool {
        self.phase.value() == 1
    }
}

// SAFETY: every `ParamPtr` points into `self`, which nih-plug keeps alive (in an `Arc`) for as
// long as it uses the map. The ids match `manifest()` (checked by tests/params.rs).
unsafe impl Params for SatParams {
    fn serialize_fields(&self) -> std::collections::BTreeMap<String, String> {
        let live = mite_plugin::state::live_values(self, &sound_ids());
        let mut fields = mite_plugin::state::session_fields(STATE_VERSION, &self.snapshots, &self.preset, live);
        if let Some(text) = self.auto.save() {
            fields.insert(AUTO_GAIN_KEY.to_owned(), text);
        }
        fields
    }

    fn deserialize_fields(&self, serialized: &std::collections::BTreeMap<String, String>) {
        mite_plugin::state::load_session_fields(serialized, &self.snapshots, &self.preset);
        self.auto.load(serialized.get(AUTO_GAIN_KEY).map(String::as_str));
    }

    fn param_map(&self) -> Vec<(String, ParamPtr, String)> {
        let global = |id: &str, ptr: ParamPtr| (id.to_owned(), ptr, String::new());
        let mut map = vec![
            global(OVERSAMPLING.id, self.oversampling.as_ptr()),
            global(AUTO_GAIN.id, self.auto_gain.as_ptr()),
            global(MIX.id, self.mix.as_ptr()),
            global(OUT_PAN.id, self.out_pan.as_ptr()),
            global(OUT_GAIN.id, self.out_gain.as_ptr()),
            global(DELTA.id, self.delta.as_ptr()),
            global(BYPASS.id, self.bypass.as_ptr()),
        ];
        for (i, x) in self.crossovers.iter().enumerate() {
            let group = "Crossovers".to_owned();
            map.push((String::from(cross_id(i, X_ON.id)), x.on.as_ptr(), group.clone()));
            map.push((String::from(cross_id(i, X_FREQ.id)), x.freq.as_ptr(), group));
        }
        for (i, b) in self.bands.iter().enumerate() {
            let group = format!("Band {}", i + 1);
            map.push((String::from(band_id(i, B_MODEL.id)), b.model.as_ptr(), group.clone()));
            for (spec, p) in BAND_SPECS.iter().zip(&b.floats) {
                map.push((String::from(band_id(i, spec.id)), p.as_ptr(), group.clone()));
            }
            map.push((String::from(band_id(i, B_STEREO.id)), b.stereo.as_ptr(), group.clone()));
            map.push((String::from(band_id(i, B_BYPASS.id)), b.bypass.as_ptr(), group.clone()));
            map.push((String::from(band_id(i, B_MUTE.id)), b.mute.as_ptr(), group.clone()));
            map.push((String::from(band_id(i, B_SOLO.id)), b.solo.as_ptr(), group));
        }
        self.matrix.param_map(&mut map);
        for (i, b) in self.bands.iter().enumerate() {
            let group = format!("Band {}", i + 1);
            map.push((String::from(band_id(i, B_LR.id)), b.lr.as_ptr(), group.clone()));
            map.push((String::from(band_id(i, B_MS.id)), b.ms.as_ptr(), group));
        }
        map.push(global(PHASE.id, self.phase.as_ptr()));
        for (i, b) in self.bands.iter().enumerate() {
            let group = format!("Band {}", i + 1);
            map.push((String::from(band_id(i, B_FB.id)), b.fb.as_ptr(), group.clone()));
            map.push((String::from(band_id(i, B_FB_FREQ.id)), b.fb_freq.as_ptr(), group));
        }
        for (i, b) in self.bands.iter().enumerate() {
            let group = format!("Band {}", i + 1);
            for (spec, p) in B_HARM.iter().zip(&b.harm) {
                map.push((String::from(band_id(i, spec.id)), p.as_ptr(), group.clone()));
            }
            map.push((String::from(band_id(i, B_PUNCH.id)), b.punch.as_ptr(), group.clone()));
            map.push((String::from(band_id(i, B_BODY.id)), b.body.as_ptr(), group));
        }
        let t = &self.tape;
        let tape = |id: &str, ptr: ParamPtr| (id.to_owned(), ptr, "Tape".to_owned());
        map.extend([
            tape(TAPE_ON.id, t.on.as_ptr()),
            tape(TAPE_DRIVE.id, t.drive.as_ptr()),
            tape(TAPE_BIAS.id, t.bias.as_ptr()),
            tape(TAPE_SPEED.id, t.speed.as_ptr()),
            tape(TAPE_EQ.id, t.eq.as_ptr()),
            tape(TAPE_WOW.id, t.wow.as_ptr()),
            tape(TAPE_FLUTTER.id, t.flutter.as_ptr()),
            tape(TAPE_HISS.id, t.hiss.as_ptr()),
        ]);
        map
    }
}
