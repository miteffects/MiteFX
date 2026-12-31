//! Golden plugin states (BLUEPRINT §5), checked through the real CLAP entry point.

use std::path::Path;

use mite_kit::params::STATE_VERSION;
use mite_plugin::testing::{ClapInstance, check_golden_states, normalized_state_json};
use nih_plug::prelude::ClapPlugin;
use serde_json::{Value, json};

fn instance() -> ClapInstance {
    ClapInstance::new(&mite_kit::clap_entry, mite_kit::MiteKit::CLAP_ID)
}

/// Bypassed, a mic moved and flipped, with a snapshot and a preset name.
fn configured_state() -> Vec<u8> {
    let plugin = instance();
    let mut state: Value = serde_json::from_slice(&plugin.save()).expect("JSON");
    let params = state["params"].as_object_mut().expect("params");
    assert!(params.contains_key("bypass"), "no parameter bypass");
    params.insert("bypass".into(), json!({"bool": true}));
    let fields = state["fields"].as_object_mut().expect("fields");
    fields.insert("mic".into(), json!(r#"{"role":"Snare","shift_ms":2.5,"inverted":true,"turned":true,"phase":[],"found":{"shift_ms":2.625,"inverted":true,"phase":[],"sure":false,"hits":7}}"#));
    fields.insert("preset".into(), json!("Init"));
    fields.insert(
        "snapshots".into(),
        json!(r#"{"active":0,"slots":[null,{"bypass":1.0},null,null]}"#),
    );
    let bytes = serde_json::to_vec(&state).expect("JSON");
    assert!(plugin.load(&bytes));
    plugin.save()
}

#[test]
fn every_golden_state_loads_and_saves_back() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden");
    check_golden_states(
        &mite_kit::clap_entry,
        mite_kit::MiteKit::CLAP_ID,
        &dir,
        "mite_kit",
        STATE_VERSION,
        configured_state,
    );
}

#[test]
fn a_saved_state_carries_the_current_version() {
    let state = normalized_state_json(&instance().save());
    assert_eq!(
        state["fields"]["mitefx_state"],
        json!(STATE_VERSION.to_string())
    );
}

/// REAPER begins a render without activating the plugin again: it hears of it all the same, and
/// "As recorded" is not rendered.
#[test]
fn a_render_begun_without_an_activation_is_aligned() {
    let mut plugin = instance();
    let mut state: Value = serde_json::from_slice(&plugin.save()).expect("JSON");
    state["fields"]["mic"] = json!(r#"{"role":"Leave","inverted":true}"#);
    assert!(plugin.load(&serde_json::to_vec(&state).expect("JSON")));
    plugin.activate(48_000.0, 4096);
    mite_kit::kit::KIT.as_recorded.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut play = |plugin: &mut ClapInstance| {
        let mut x = vec![vec![0.5f32; 4096]; 2];
        plugin.process(&mut x, &[]);
        x[0][4095]
    };
    let live = play(&mut plugin);
    plugin.set_render_offline(true);
    let unprompted = play(&mut plugin);
    plugin.reset();
    let rendered = play(&mut plugin);
    plugin.set_render_offline(false);
    plugin.reset();
    let after = play(&mut plugin);
    mite_kit::kit::KIT.as_recorded.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!([(live, 0.5), (unprompted, -0.5), (rendered, -0.5), (after, 0.5)].iter().all(|(a, b)| (a - b).abs() < 1e-3), "{live} {unprompted} {rendered} {after}");
}
