//! Golden plugin states (BLUEPRINT §5), checked through the real CLAP entry point.

use std::path::Path;

use mite_mix::params::STATE_VERSION;
use mite_plugin::testing::{check_golden_states, ClapInstance};
use nih_plug::prelude::ClapPlugin;
use serde_json::Value;

#[test]
fn every_golden_state_loads_and_saves_back() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden");
    check_golden_states(&mite_mix::clap_entry, mite_mix::MiteMix::CLAP_ID, &dir, "mite_mix", STATE_VERSION, || {
        let plugin = ClapInstance::new(&mite_mix::clap_entry, mite_mix::MiteMix::CLAP_ID);
        let mut state: Value = serde_json::from_slice(&plugin.save()).expect("JSON");
        state["fields"]["parts"] = r#"{"{A}":"Snare","{B}":"-"}"#.into();
        state["fields"]["built"] = r#"{"{A}":{"body":0.55,"room":-6.0}}"#.into();
        assert!(plugin.load(&serde_json::to_vec(&state).expect("JSON")));
        plugin.save()
    });
}
