//! State migrations (`mite_plugin::state::migrate`, from `Plugin::filter_state`).
//!
//! **1 → 2 (2026-11-10): Left and Right join each band's stereo choices** (user: "i need l/r or
//! m/s control in saturation"). The list grew from 4 (Stereo, Mid, Side, M/S) to 6, appended, so
//! the saved plain index means the same; but a snapshot stores values normalized over the list
//! (i/3 then, i/5 now), so every `b{N}_stereo` in every slot is rescaled.

use mite_plugin::state::SNAPSHOTS_KEY;
use nih_plug::wrapper::state::{ParamValue, PluginState};

/// The stereo list's last index, before and after.
const OLD_LAST: f64 = 3.0;
const NEW_LAST: f64 = 5.0;

/// **2 → 3 (2026-11-10):** each band's L/R and M/S balance appended, centred (as it was).
pub fn v2_to_v3(_state: &mut PluginState) {}

pub fn v1_to_v2(state: &mut PluginState) {
    if let Some(json) = state.fields.get_mut(SNAPSHOTS_KEY) {
        if let Some(lifted) = rescale_stereo(json) {
            *json = lifted;
        }
    }
}

fn rescale_stereo(json: &str) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(json).ok()?;
    for slot in v.get_mut("slots")?.as_array_mut()?.iter_mut() {
        let Some(values) = slot.as_object_mut() else { continue };
        for (id, x) in values.iter_mut() {
            if id.starts_with('b') && id.ends_with("_stereo") {
                if let Some(n) = x.as_f64() {
                    *x = serde_json::json!(((n * OLD_LAST).round() / NEW_LAST) as f32);
                }
            }
        }
    }
    serde_json::to_string(&v).ok()
}

/// **3 → 4 (2026-11-10):** `phase` appended; a version 3 state gets Minimum Phase, what it had.
pub fn v3_to_v4(_state: &mut PluginState) {}

/// **4 → 5 (2026-11-24): the drive law.** Drive 0 dB used to put a −12 dBFS signal right at the
/// curves' knee, and the first 6 dB faded the saturation in as a mix: no gentle range (measured
/// against Saturn 2, docs/compare/saturn-2.md). The curves now take 24 dB less at the same
/// drive and the range runs to 60 dB, so a setting keeps its push at `d + 24` from 6 dB up; the
/// old fade-in, 0…6, spreads over 0…30 (0 stays 0, the band untouched). A modulation of drive
/// moves a share of the knob's travel, so its amount scales by the old range over the new.
pub fn v4_to_v5(state: &mut PluginState) {
    let drive_targets = drive_target_indices();
    for (id, v) in state.params.iter_mut() {
        if is_drive(id) {
            if let ParamValue::F32(d) = v {
                *d = lift_drive(*d);
            }
        }
    }
    let ids: Vec<String> = state.params.keys().cloned().collect();
    for id in ids.iter().filter(|id| id.starts_with('m') && id.ends_with("_dst")) {
        let target = match state.params.get(id) {
            Some(ParamValue::I32(i)) => *i as usize,
            Some(ParamValue::F32(f)) => f.round() as usize,
            _ => continue,
        };
        if drive_targets.contains(&target) {
            let amt = id.replace("_dst", "_amt");
            if let Some(ParamValue::F32(a)) = state.params.get_mut(&amt) {
                *a *= OLD_DRIVE_MAX / NEW_DRIVE_MAX;
            }
        }
    }
    if let Some(json) = state.fields.get_mut(SNAPSHOTS_KEY) {
        if let Some(lifted) = lift_snapshots(json, &drive_targets) {
            *json = lifted;
        }
    }
}

/// **5 → 6 (2026-11-24): feedback.** Each band's `fb` and `fb_freq` are appended (a state 5
/// gets 0 %, as it had), and so are their twelve modulation targets. A snapshot stores a slot's
/// target normalized over the list (`i/43` then, `i/55` now), so every `m{N}_dst` in every slot
/// is rescaled; the plain index in the parameters means the same.
pub fn v5_to_v6(state: &mut PluginState) {
    if let Some(json) = state.fields.get_mut(SNAPSHOTS_KEY) {
        if let Some(lifted) = rescale_targets(json, 43.0, 55.0) {
            *json = lifted;
        }
    }
}

fn rescale_targets(json: &str, old_last: f64, new_last: f64) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(json).ok()?;
    for slot in v.get_mut("slots")?.as_array_mut()?.iter_mut() {
        let Some(values) = slot.as_object_mut() else { continue };
        for (id, x) in values.iter_mut() {
            if id.starts_with('m') && id.ends_with("_dst") {
                if let Some(n) = x.as_f64() {
                    *x = serde_json::json!(((n * old_last).round() / new_last) as f32);
                }
            }
        }
    }
    serde_json::to_string(&v).ok()
}

/// **6 → 7 (2026-11-24): 16× oversampling appended.** The saved plain index means the same; a
/// snapshot stores it normalized over the list (`i/3` then, `i/4` now), so it is rescaled.
pub fn v6_to_v7(state: &mut PluginState) {
    if let Some(json) = state.fields.get_mut(SNAPSHOTS_KEY) {
        if let Some(lifted) = rescale_choice(json, "oversampling", 3.0, 4.0) {
            *json = lifted;
        }
    }
}

fn rescale_choice(json: &str, id: &str, old_last: f64, new_last: f64) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(json).ok()?;
    for slot in v.get_mut("slots")?.as_array_mut()?.iter_mut() {
        if let Some(x) = slot.as_object_mut().and_then(|o| o.get_mut(id)) {
            if let Some(n) = x.as_f64() {
                *x = serde_json::json!(((n * old_last).round() / new_last) as f32);
            }
        }
    }
    serde_json::to_string(&v).ok()
}

/// **7 → 8 (2026-11-24): Harmonic (drawn harmonics) appended to the models, each band's recipe,
/// Punch and Body appended to the parameters.** A snapshot stores a band's model normalized over
/// the list (`i/7` then, `i/8` now), so every `b{N}_model` is rescaled; the new parameters take
/// their defaults (Punch and Body 0: the band as it was).
pub fn v7_to_v8(state: &mut PluginState) {
    if let Some(json) = state.fields.get_mut(SNAPSHOTS_KEY) {
        for b in 1..=6 {
            if let Some(lifted) = rescale_choice(json, &format!("b{b}_model"), 7.0, 8.0) {
                *json = lifted;
            }
        }
    }
}

/// **8 → 9 (2026-11-25): the tape machine appended**, off (the sound as it was).
pub fn v8_to_v9(_state: &mut PluginState) {}

const OLD_DRIVE_MAX: f32 = 36.0;
const NEW_DRIVE_MAX: f32 = 60.0;
/// The old fade-in's top, where the old and new laws join (old 6 dB = new 30 dB).
const OLD_ENGAGE: f32 = 6.0;
const OFFSET: f32 = 24.0;

fn is_drive(id: &str) -> bool {
    id.starts_with('b') && id.ends_with("_drive")
}

/// A drive (dB) saved under the old law, under the new one.
pub fn lift_drive(d: f32) -> f32 {
    let d = d.clamp(0.0, OLD_DRIVE_MAX);
    if d < OLD_ENGAGE { d * (OLD_ENGAGE + OFFSET) / OLD_ENGAGE } else { d + OFFSET }.min(NEW_DRIVE_MAX)
}

/// The modulation targets that are a band's drive (indices into the `dst` list).
fn drive_target_indices() -> Vec<usize> {
    crate::params::TARGETS.ids.iter().enumerate().filter(|(_, id)| is_drive(id)).map(|(i, _)| i).collect()
}

fn lift_snapshots(json: &str, drive_targets: &[usize]) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(json).ok()?;
    let last = (crate::params::TARGETS.names.len() - 1) as f64;
    for slot in v.get_mut("slots")?.as_array_mut()?.iter_mut() {
        let Some(values) = slot.as_object_mut() else { continue };
        let modulated: Vec<String> = values
            .iter()
            .filter(|(id, x)| id.starts_with('m') && id.ends_with("_dst") && x.as_f64().is_some_and(|n| drive_targets.contains(&((n * last).round() as usize))))
            .map(|(id, _)| id.replace("_dst", "_amt"))
            .collect();
        for (id, x) in values.iter_mut() {
            let Some(n) = x.as_f64() else { continue };
            if is_drive(id) {
                *x = serde_json::json!(lift_drive(n as f32 * OLD_DRIVE_MAX) / NEW_DRIVE_MAX);
            } else if modulated.contains(id) {
                // −100…100 % over 0…1: scaled about its centre.
                *x = serde_json::json!(0.5 + (n as f32 - 0.5) * OLD_DRIVE_MAX / NEW_DRIVE_MAX);
            }
        }
    }
    serde_json::to_string(&v).ok()
}

/// **9 → 10 (2026-12-19): Hard's and Fold's knees** (`mite_dsp::sat::knee_db`) moved 20 and
/// 12 dB nearer, to drive as Saturn 2's Heavy Saturation and Foldback do at the same dial
/// position (user: "nowhere near saturn, i have to crank up so much gain"). A Hard or Fold band
/// keeps its sound: its drive comes down by the shift, and where auto gain is off, the level the
/// drive above 24 dB added goes to the band's output. Under the shift plus the fade-in the drive
/// cannot come down by the whole shift; it goes into the fade-in where the band's first
/// distortion (the curve's cubic, times the fade-in's share) is what it was.
pub fn v9_to_v10(state: &mut PluginState) {
    let auto = !matches!(state.params.get("auto_gain"), Some(ParamValue::Bool(false)));
    for b in 1..=BANDS {
        let model = match state.params.get(&format!("b{b}_model")) {
            Some(ParamValue::I32(i)) => *i as usize,
            Some(ParamValue::F32(f)) => f.round() as usize,
            _ => continue,
        };
        let Some(ParamValue::F32(d)) = state.params.get(&format!("b{b}_drive")).cloned() else { continue };
        let (d2, lift) = knee_move(model, d);
        state.params.insert(format!("b{b}_drive"), ParamValue::F32(d2));
        if !auto && lift != 0.0 {
            if let Some(ParamValue::F32(o)) = state.params.get_mut(&format!("b{b}_out")) {
                *o = (*o + lift).min(OUT_MAX);
            }
        }
    }
    if let Some(json) = state.fields.get_mut(SNAPSHOTS_KEY) {
        if let Some(lifted) = knee_snapshots(json) {
            *json = lifted;
        }
    }
}

const BANDS: usize = 6;
const OUT_MAX: f32 = 24.0;

/// A band's drive (dB) of model `model` (its index) under the old knee, under the new one, and
/// the level (dB) the old drive added over the new (`mite_dsp::sat::LEVEL_DB`).
pub fn knee_move(model: usize, d: f32) -> (f32, f32) {
    use mite_dsp::sat::{knee_db, Model, ENGAGE_DB, LEVEL_DB};
    let Some(&m) = Model::ALL.get(model) else { return (d, 0.0) };
    let shift = knee_db(m);
    if shift == 0.0 {
        return (d, 0.0);
    }
    let d2 = if d >= shift + ENGAGE_DB {
        d - shift
    } else if d <= 0.0 {
        0.0
    } else {
        // Below, the push cannot come down by the whole shift: the drive goes into the fade-in
        // where the curve's first distortion is what the old band made: its cubic, share × push²
        // (the push cubed into the curve, once back off after it).
        use mite_dsp::sat::engagement;
        let made = |e: f32, db: f32| e.max(1e-9).log10() * 20.0 + 2.0 * db;
        let want = made(engagement(d), d);
        let (mut lo, mut hi) = (0.0f32, ENGAGE_DB);
        for _ in 0..40 {
            let mid = 0.5 * (lo + hi);
            if made(engagement(mid), mid + shift) < want { lo = mid } else { hi = mid }
        }
        0.5 * (lo + hi)
    };
    (d2, (d - LEVEL_DB).max(0.0) - (d2 - LEVEL_DB).max(0.0))
}

fn knee_snapshots(json: &str) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(json).ok()?;
    let last_model = (mite_dsp::sat::Model::ALL.len() - 1) as f64;
    for slot in v.get_mut("slots")?.as_array_mut()?.iter_mut() {
        let Some(values) = slot.as_object_mut() else { continue };
        let auto = values.get("auto_gain").and_then(serde_json::Value::as_f64).map_or(true, |n| n > 0.5);
        for b in 1..=BANDS {
            let model = values.get(&format!("b{b}_model")).and_then(serde_json::Value::as_f64).map_or(1, |n| (n * last_model).round() as usize);
            let Some(n) = values.get(&format!("b{b}_drive")).and_then(serde_json::Value::as_f64) else { continue };
            let (d2, lift) = knee_move(model, n as f32 * NEW_DRIVE_MAX);
            values.insert(format!("b{b}_drive"), serde_json::json!(d2 / NEW_DRIVE_MAX));
            if !auto && lift != 0.0 {
                if let Some(x) = values.get_mut(&format!("b{b}_out")) {
                    if let Some(o) = x.as_f64() {
                        let o = (o as f32 * 2.0 * OUT_MAX - OUT_MAX + lift).min(OUT_MAX);
                        *x = serde_json::json!((o + OUT_MAX) / (2.0 * OUT_MAX));
                    }
                }
            }
        }
    }
    serde_json::to_string(&v).ok()
}

/// A preset saved before state 10 (its values are plain), under today's drive law.
pub fn lift_preset(values: &mut mite_core::presets::PresetValues, from: u32) {
    if from < 10 {
        lift_preset_v5(values, from);
        let auto = values.get("auto_gain").map_or(true, |&v| v > 0.5);
        for b in 1..=BANDS {
            let model = values.get(&format!("b{b}_model")).map_or(1, |v| v.round() as usize);
            let Some(&d) = values.get(&format!("b{b}_drive")) else { continue };
            let (d2, lift) = knee_move(model, d);
            values.insert(format!("b{b}_drive"), d2);
            if !auto && lift != 0.0 {
                let o = values.get(&format!("b{b}_out")).copied().unwrap_or(0.0);
                values.insert(format!("b{b}_out"), (o + lift).min(OUT_MAX));
            }
        }
    }
}

/// A preset saved before state 5 (its values are plain), under the drive law of state 5.
fn lift_preset_v5(values: &mut mite_core::presets::PresetValues, from: u32) {
    if from >= 5 {
        return;
    }
    let drive_targets = drive_target_indices();
    let modulated: Vec<String> = values
        .iter()
        .filter(|(id, v)| id.starts_with('m') && id.ends_with("_dst") && drive_targets.contains(&(v.round() as usize)))
        .map(|(id, _)| id.replace("_dst", "_amt"))
        .collect();
    for (id, v) in values.iter_mut() {
        if is_drive(id) {
            *v = lift_drive(*v);
        } else if modulated.contains(id) {
            *v *= OLD_DRIVE_MAX / NEW_DRIVE_MAX;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshots_oversampling_keeps_its_factor() {
        // 4× (2 of 3) in a version 6 snapshot is 2 of 4.
        let old = r#"{"active":0,"slots":[{"oversampling":0.6666667,"b1_drive":0.5},null,null,null]}"#;
        let new: serde_json::Value = serde_json::from_str(&rescale_choice(old, "oversampling", 3.0, 4.0).expect("lifted")).expect("JSON");
        assert!((new["slots"][0]["oversampling"].as_f64().unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(new["slots"][0]["b1_drive"].as_f64(), Some(0.5));
    }

    #[test]
    fn a_snapshots_modulation_targets_keep_their_meaning() {
        // Band 1 Drive (1 of 43) and Output (43 of 43) in a version 5 snapshot.
        let old = r#"{"active":0,"slots":[{"m1_dst":0.023255814,"m2_dst":1.0,"b1_drive":0.5},null,null,null]}"#;
        let new: serde_json::Value = serde_json::from_str(&rescale_targets(old, 43.0, 55.0).expect("lifted")).expect("JSON");
        let slot = &new["slots"][0];
        let last = (crate::params::TARGETS.names.len() - 1) as f64;
        assert_eq!(crate::params::TARGETS.names[(slot["m1_dst"].as_f64().unwrap() * last).round() as usize], "Band 1 Drive");
        assert_eq!(crate::params::TARGETS.names[(slot["m2_dst"].as_f64().unwrap() * last).round() as usize], "Output");
        assert_eq!(slot["b1_drive"].as_f64(), Some(0.5), "the rest untouched");
    }

    #[test]
    fn the_drive_law_keeps_off_off_and_a_push_its_push() {
        assert_eq!(lift_drive(0.0), 0.0);
        assert_eq!(lift_drive(3.0), 15.0);
        assert_eq!(lift_drive(6.0), 30.0);
        assert_eq!(lift_drive(14.0), 38.0);
        assert_eq!(lift_drive(36.0), 60.0);
        let old = r#"{"active":0,"slots":[{"b1_drive":0.5,"b2_drive":0.0,"m1_dst":0.023255814,"m1_amt":1.0,"m2_dst":0.04651163,"m2_amt":1.0},null,null,null]}"#;
        let new: serde_json::Value = serde_json::from_str(&lift_snapshots(old, &drive_target_indices()).expect("lifted")).expect("JSON");
        let slot = &new["slots"][0];
        assert!((slot["b1_drive"].as_f64().unwrap() - 42.0 / 60.0).abs() < 1e-6, "18 dB → 42 dB");
        assert_eq!(slot["b2_drive"].as_f64(), Some(0.0));
        assert!((slot["m1_amt"].as_f64().unwrap() - 0.8).abs() < 1e-6, "+100 % on Band 1 Drive → +60 %");
        assert_eq!(slot["m2_amt"].as_f64(), Some(1.0), "Band 1 Bias untouched");
    }

    #[test]
    fn a_hard_or_fold_band_keeps_its_sound_under_the_new_knee() {
        use mite_dsp::sat::{curve, engagement, out_scale, transfer, Model, CALIBRATION, ENGAGE_DB};
        // The old band, by hand: the curve at CALIBRATION alone.
        let old = |m: Model, x: f32, d: f32| {
            let g = mite_dsp::db_to_gain(d);
            x + engagement(d) * (curve(m, CALIBRATION * g * x) / CALIBRATION * out_scale(d) - x)
        };
        for (m, i) in [(Model::Hard, 5), (Model::Fold, 6)] {
            for d in [26.0f32, 32.0, 38.0, 44.0, 60.0] {
                let (d2, lift) = knee_move(i, d);
                for x in [0.01f32, 0.05, 0.1, 0.3, 0.7, 1.0] {
                    let (a, b) = (old(m, x, d), transfer(m, x, d2, 0.0) * mite_dsp::db_to_gain(lift));
                    // Fold folds through `sin` of up to ~60 rad here: f32 rounding of the argument, no more.
                    assert!((a - b).abs() <= (1e-4 * a.abs()).max(2e-5), "{m:?} at {d} dB, x {x}: {a} → {b}");
                }
            }
        }
        // Under the shift: Fold's quiet distortion (sin's cubic) as it was.
        for d in [1.0f32, 3.0, 6.0, 9.0, 14.0] {
            let (d2, lift) = knee_move(6, d);
            assert!(d2 < ENGAGE_DB + 1e-3 && lift == 0.0);
            let x = 0.2f32; // loud enough for f32 to hold the distortion, quiet enough to be the cubic
            let (a, b) = (old(Model::Fold, x, d) - x, transfer(Model::Fold, x, d2, 0.0) - x);
            assert!((b / a - 1.0).abs() < 0.05, "Fold at {d} dB: {a} → {b} ({d2} dB)");
        }
        assert_eq!(knee_move(5, 0.0), (0.0, 0.0), "off stays off");
        assert_eq!(knee_move(1, 30.0), (30.0, 0.0), "Tube untouched");
        let snap = r#"{"active":0,"slots":[{"auto_gain":0.0,"b1_model":0.625,"b1_drive":0.7333333,"b1_out":0.5,"b2_model":0.125,"b2_drive":0.5},null,null,null]}"#;
        let new: serde_json::Value = serde_json::from_str(&knee_snapshots(snap).expect("lifted")).expect("JSON");
        let slot = &new["slots"][0];
        assert!((slot["b1_drive"].as_f64().unwrap() * 60.0 - 24.0).abs() < 1e-3, "Hard 44 → 24 dB");
        assert!((slot["b1_out"].as_f64().unwrap() * 48.0 - 24.0 - 20.0).abs() < 1e-3, "the 20 dB it added, to the output");
        assert!((slot["b2_drive"].as_f64().unwrap() - 0.5).abs() < 1e-6, "Tube untouched");
    }

    #[test]
    fn a_snapshots_stereo_modes_keep_their_meaning() {
        // Mid (1 of 3) and M/S (3 of 3) in a version 1 snapshot.
        let old = r#"{"active":0,"slots":[{"b1_stereo":0.33333334,"b2_stereo":1.0,"b1_drive":0.5},null,null,null]}"#;
        let new: serde_json::Value = serde_json::from_str(&rescale_stereo(old).expect("lifted")).expect("JSON");
        let slot = &new["slots"][0];
        assert!((slot["b1_stereo"].as_f64().unwrap() - 0.2).abs() < 1e-6, "Mid is 1 of 5");
        assert!((slot["b2_stereo"].as_f64().unwrap() - 0.6).abs() < 1e-6, "M/S is 3 of 5");
        assert_eq!(slot["b1_drive"].as_f64(), Some(0.5), "the rest untouched");
    }
}
