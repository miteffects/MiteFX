//! Parameter contract: there are none, and a host is told so.

use mite_mix::params::{manifest, MixParams};
use nih_plug::prelude::Params;

const GOLDEN: &str = include_str!("../../../tests/golden/mite_mix.params.txt");

#[test]
fn manifest_matches_golden() {
    assert_eq!(manifest(), GOLDEN.replace("\r\n", "\n"));
    assert!(MixParams::default().param_map().is_empty());
}
