//! Mite Sat's presets: which parameters are sound, and the factory presets (`presets/*.json`).
//! Files, folders and the list live in `mite_core::presets`; the header's preset controls in
//! `mite_ui::session`.

use mite_core::presets::{self as core, Preset};

pub use crate::params::sound_ids as preset_ids;

/// The plugin a preset file belongs to (also its folder's name).
pub const PLUGIN: &str = "Mite Sat";

/// The built-in presets, Init (drive 0: audio unchanged) first.
pub const FACTORY: &[&str] = &[
    include_str!("../../presets/init.json"),
    include_str!("../../presets/warm-tube.json"),
    include_str!("../../presets/vocal-air.json"),
    include_str!("../../presets/drum-crush.json"),
    include_str!("../../presets/bass-grit.json"),
    include_str!("../../presets/gentle-glue.json"),
    include_str!("../../presets/fold-fuzz.json"),
    include_str!("../../presets/octave-up.json"),
    include_str!("../../presets/tape-warmth.json"),
    include_str!("../../presets/iron-bass.json"),
    include_str!("../../presets/punch-back.json"),
    include_str!("../../presets/bus-glue.json"),
    include_str!("../../presets/wide-air.json"),
    include_str!("../../presets/mid-bite.json"),
    include_str!("../../presets/tamed-fuzz.json"),
];

pub fn factory() -> Vec<Preset> {
    FACTORY.iter().filter_map(|json| core::from_json(PLUGIN, json, true)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{is_monitoring, manifest};

    #[test]
    fn every_factory_preset_reads_and_names_only_real_sound_parameters() {
        let ids = preset_ids();
        let presets = factory();
        assert_eq!(presets.len(), FACTORY.len(), "a factory preset failed to parse");
        assert_eq!(presets[0].name, "Init");
        assert!(presets[0].values.is_empty());
        for p in &presets {
            for (id, v) in &p.values {
                assert!(ids.contains(id), "{}: unknown parameter {id}", p.name);
                let line = manifest().lines().find(|l| l.starts_with(&format!("{id} |"))).map(str::to_owned).unwrap_or_default();
                let fields: Vec<&str> = line.split(" | ").collect();
                // Continuous parameters: `id | unit | min | max | default | scale`.
                if let [_, _, min, max, _, _] = fields[..] {
                    let (min, max) = (min.parse::<f32>().unwrap_or(f32::MIN), max.parse::<f32>().unwrap_or(f32::MAX));
                    assert!((min..=max).contains(v), "{}: {id} = {v} outside {min}…{max}", p.name);
                }
            }
        }
    }

    #[test]
    fn presets_leave_monitoring_out() {
        assert!(preset_ids().iter().all(|id| !is_monitoring(id)));
        assert!(!preset_ids().iter().any(|id| id == "delta" || id == "bypass" || id.ends_with("_solo")));
    }
}
