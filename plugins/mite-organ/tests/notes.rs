//! Notes through the plugin's real CLAP entry: they sound where they are stamped, and stop.

use mite_organ::MiteOrgan;
use mite_plugin::testing::{ClapInstance, Note};
use nih_plug::prelude::ClapPlugin;

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

#[test]
fn it_is_an_instrument_notes_in_stereo_out() {
    let p = ClapInstance::new(&mite_organ::clap_entry, MiteOrgan::CLAP_ID);
    assert!(p.ports(true).is_empty());
    assert_eq!(p.ports(false), [2]);
}

#[test]
fn a_note_sounds_where_it_is_stamped_and_stops() {
    let mut p = ClapInstance::new(&mite_organ::clap_entry, MiteOrgan::CLAP_ID);
    p.activate(48_000.0, 4096);
    let mut b = vec![vec![0.5f32; 4096]; 2];
    p.play(&mut b, &[], &[Note { offset: 2000, key: 60, on: true }]);
    assert_eq!(peak(&b[0][..2000]), 0.0, "sound before the note");
    // The first contacts close within a few ms.
    assert!(peak(&b[0][2000..2480]) > 0.01);
    assert_eq!(b[0], b[1]);
    p.play(&mut b, &[], &[Note { offset: 100, key: 60, on: false }]);
    assert!(peak(&b[0][..100]) > 0.01);
    assert!(peak(&b[0][1500..]) < 1e-6, "it hangs");
}

#[test]
fn notes_off_the_manual_are_silent() {
    let mut p = ClapInstance::new(&mite_organ::clap_entry, MiteOrgan::CLAP_ID);
    p.activate(48_000.0, 4096);
    let mut b = vec![vec![0.0f32; 4096]; 2];
    p.play(&mut b, &[], &[Note { offset: 0, key: 35, on: true }, Note { offset: 0, key: 97, on: true }]);
    assert_eq!(peak(&b[0]), 0.0);
}
