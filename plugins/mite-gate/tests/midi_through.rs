//! MIDI that reaches the gate goes on to the instrument after it, in order, asleep or not; a learned
//! controller moves its parameter and goes no further.

use mite_plugin::testing::{ClapInstance, Controller, Note, Sent};
use nih_plug::prelude::ClapPlugin;

#[test]
fn notes_and_controllers_pass_through() {
    let mut p = ClapInstance::new(&mite_gate::clap_entry, mite_gate::MiteGate::CLAP_ID);
    let mut state: serde_json::Value = serde_json::from_slice(&p.save()).unwrap();
    state["fields"]["mitefx_midi"] = "20=threshold".into();
    assert!(state["params"]["threshold"].is_object(), "the gate has a threshold");
    assert!(p.load(&serde_json::to_vec(&state).unwrap()));
    p.activate(48_000.0, 512);
    let notes = [Note { offset: 10, channel: 0, key: 60, on: true }, Note { offset: 300, channel: 0, key: 60, on: false }];
    let controllers = [Controller { offset: 50, channel: 0, cc: 20, value: 9 }, Controller { offset: 200, channel: 0, cc: 1, value: 64 }];
    let expected = [Sent::Note { offset: 10, key: 60, on: true }, Sent::Controller { offset: 200, cc: 1, value: 64 }, Sent::Note { offset: 300, key: 60, on: false }];
    // The first with sound, then a silence long enough to sleep in.
    for block in 0..2000 {
        let level = if block == 0 { 0.5 } else { 0.0 };
        let mut b = vec![vec![level; 512]; 2];
        if block == 0 || block == 1999 {
            p.run(&mut b, &[], &notes, &controllers);
            assert_eq!(p.sent, expected, "block {block}");
        } else {
            p.process(&mut b, &[]);
            assert!(p.sent.is_empty());
        }
    }
}
