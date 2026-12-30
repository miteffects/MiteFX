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

/// -240 dB: only what keeps the filters off denormals.
const SILENT: f32 = 1e-12;

#[test]
fn a_note_sounds_where_it_is_stamped_and_stops() {
    let mut p = ClapInstance::new(&mite_organ::clap_entry, MiteOrgan::CLAP_ID);
    p.activate(48_000.0, 4096);
    let mut b = vec![vec![0.5f32; 4096]; 2];
    p.play(&mut b, &[], &[Note { offset: 2000, channel: 0, key: 60, on: true }]);
    assert!(peak(&b[0][..2000]) < SILENT, "sound before the note");
    // The first contacts close within a few ms.
    assert!(peak(&b[0][2000..2480]) > 0.01);
    assert_ne!(b[0], b[1], "the speaker has two sides");
    p.play(&mut b, &[], &[Note { offset: 100, channel: 0, key: 60, on: false }]);
    assert!(peak(&b[0][..100]) > 0.01);
    // Then only the speaker rings down: its box and the tubes' coupling, some 1 dB a ms.
    let mut tail = b[0][1500..].to_vec();
    for _ in 0..2 {
        p.play(&mut b, &[], &[]);
        tail.extend_from_slice(&b[0]);
    }
    let left: Vec<f32> = tail.chunks(1200).map(|c| 20.0 * peak(c).max(1e-12).log10()).collect();
    println!("every 25 ms after the note: {left:.0?} dB");
    assert!(left[0] < -40.0 && left[4] < -100.0 && left[7] < -140.0, "it hangs");
}

#[test]
fn notes_off_the_manual_are_silent() {
    let mut p = ClapInstance::new(&mite_organ::clap_entry, MiteOrgan::CLAP_ID);
    p.activate(48_000.0, 4096);
    let mut b = vec![vec![0.0f32; 4096]; 2];
    p.play(&mut b, &[], &[Note { offset: 0, channel: 0, key: 35, on: true }, Note { offset: 0, channel: 0, key: 97, on: true }]);
    assert!(peak(&b[0]) < SILENT);
}

#[test]
fn channels_two_and_three_are_the_lower_manual_and_the_pedals() {
    let mut p = ClapInstance::new(&mite_organ::clap_entry, MiteOrgan::CLAP_ID);
    let mut b = vec![vec![0.0f32; 4096]; 2];
    // A pedal reaches C4; the manuals go on above it.
    for (channel, key, sounds) in [(1, 72, true), (2, 36, true), (2, 72, false), (3, 72, true)] {
        p.activate(48_000.0, 4096);
        p.play(&mut b, &[], &[Note { offset: 0, channel, key, on: true }]);
        assert_eq!(peak(&b[0]) > 0.01, sounds, "channel {channel}, key {key}");
        p.deactivate();
    }
}
