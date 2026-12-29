//! Parameter contract: IDs and ranges are frozen once released (BLUEPRINT §5 rules 5–6).

use mite_organ::params::{ids, manifest, sound_ids, OrganParams};
use nih_plug::prelude::Params;

const GOLDEN: &str = include_str!("../../../tests/golden/mite_organ.params.txt");

#[test]
fn manifest_matches_golden() {
    assert_eq!(manifest(), GOLDEN.replace("\r\n", "\n"));
}

#[test]
fn host_ids_match_manifest() {
    let host_ids: Vec<String> = OrganParams::default().param_map().into_iter().map(|(id, _, _)| id).collect();
    assert_eq!(host_ids, ids());
}

#[test]
fn how_loud_it_plays_stays_out_of_presets() {
    let sound = sound_ids();
    assert!(!sound.iter().any(|i| i == "swell" || i == "out_gain"));
    assert_eq!(sound.len(), ids().len() - 2);
}

#[test]
fn the_defaults_are_the_engines() {
    let p = OrganParams::default();
    assert_eq!(p.settings(), mite_dsp::organ::OrganSettings::default());
    assert_eq!(p.output(), mite_organ::dsp::Output::default());
    assert_eq!(mite_organ::editor::settings(&mite_organ::editor::memory_host()), p.settings());
    assert_eq!(mite_organ::editor::speaker(&mite_organ::editor::memory_host()), p.speaker_settings());
}
