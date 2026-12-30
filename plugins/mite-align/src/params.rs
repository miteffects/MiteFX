//! Mite Align parameters: only bypass. A mic's place is not a parameter: one ALIGN sets every
//! mic's, and a plugin can write no other instance's parameters. It is saved with the instance's
//! state (the `mic` field).
//!
//! IDs are frozen once released (`tests/golden/mite_align.params.txt`).

use std::sync::Arc;

use mite_core::BoolSpec;
use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_plugin::bool_param;
use nih_plug::prelude::*;

use crate::kit::{Member, KIT};

/// The state format version (`mite_plugin::state`).
pub const STATE_VERSION: u32 = 1;
/// The state field with the mic's settings.
pub const MIC_KEY: &str = "mic";

pub const BYPASS: BoolSpec = BoolSpec { id: "bypass", name: "Bypass", default: false };

pub fn manifest() -> String {
    BYPASS.manifest_line() + "\n"
}

pub fn ids() -> Vec<String> {
    manifest().lines().filter_map(|l| l.split(" | ").next()).map(str::to_owned).collect()
}

/// Bypass is monitoring, not sound.
pub fn sound_ids() -> Vec<String> {
    Vec::new()
}

pub struct AlignParams {
    pub bypass: BoolParam,
    pub snapshots: Arc<Snapshots>,
    pub preset: Arc<CurrentPreset>,
    pub member: Arc<Member>,
}

impl Default for AlignParams {
    fn default() -> Self {
        Self {
            bypass: bool_param(&BYPASS, BYPASS.name.to_owned()),
            snapshots: Arc::new(Snapshots::new()),
            preset: Arc::new(CurrentPreset::default()),
            member: Arc::new(Member::new(&KIT)),
        }
    }
}

// SAFETY: every `ParamPtr` points into `self`, which nih-plug keeps alive (in an `Arc`) for as
// long as it uses the map. The ids match `manifest()` (checked by tests/params.rs).
unsafe impl Params for AlignParams {
    fn serialize_fields(&self) -> std::collections::BTreeMap<String, String> {
        let live = mite_plugin::state::live_values(self, &sound_ids());
        let mut out = mite_plugin::state::session_fields(STATE_VERSION, &self.snapshots, &self.preset, live);
        out.insert(MIC_KEY.to_owned(), self.member.save());
        out
    }

    fn deserialize_fields(&self, serialized: &std::collections::BTreeMap<String, String>) {
        mite_plugin::state::load_session_fields(serialized, &self.snapshots, &self.preset);
        if let Some(json) = serialized.get(MIC_KEY) {
            self.member.load(json);
        }
    }

    fn param_map(&self) -> Vec<(String, ParamPtr, String)> {
        vec![(BYPASS.id.to_owned(), self.bypass.as_ptr(), String::new())]
    }
}
