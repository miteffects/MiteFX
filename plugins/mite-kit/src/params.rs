//! Mite Kit parameters: bypass, zero latency, and ALIGN for who sets the plugin up from outside. A mic's place is not a parameter: one ALIGN sets every
//! mic's, and a plugin can write no other instance's parameters. It is saved with the instance's
//! state (the `mic` field).
//!
//! IDs are frozen once released (`tests/golden/mite_kit.params.txt`).

use std::sync::Arc;

use mite_core::BoolSpec;
use mite_core::presets::CurrentPreset;
use mite_core::snapshots::Snapshots;
use mite_plugin::bool_param;
use nih_plug::prelude::*;

use crate::kit::{Member, KIT};

/// The state format version (`mite_plugin::state`).
pub const STATE_VERSION: u32 = 2;
/// The state field with the mic's settings.
pub const MIC_KEY: &str = "mic";

pub const BYPASS: BoolSpec = BoolSpec { id: "bypass", name: "Bypass", default: false };
/// Time and polarity only, at no latency: for while the band still records. (The phase needs the
/// sound ahead, and so does a mic that plays earlier.)
pub const LIVE: BoolSpec = BoolSpec { id: "zero_latency", name: "Zero Latency", default: false };
/// Switched on, the kit is aligned, once: as ALIGN pressed, for Mite Mix.
pub const ALIGN: BoolSpec = BoolSpec { id: "align", name: "Align", default: false };

pub fn manifest() -> String {
    [BYPASS, LIVE, ALIGN].map(|s| s.manifest_line() + "\n").concat()
}

pub fn ids() -> Vec<String> {
    manifest().lines().filter_map(|l| l.split(" | ").next()).map(str::to_owned).collect()
}

/// None of these is a setting to keep in a preset.
pub fn sound_ids() -> Vec<String> {
    Vec::new()
}

pub struct AlignParams {
    pub bypass: BoolParam,
    pub live: BoolParam,
    pub align: BoolParam,
    pub snapshots: Arc<Snapshots>,
    pub preset: Arc<CurrentPreset>,
    pub member: Arc<Member>,
}

impl Default for AlignParams {
    fn default() -> Self {
        Self {
            bypass: bool_param(&BYPASS, BYPASS.name.to_owned()),
            live: bool_param(&LIVE, LIVE.name.to_owned()),
            align: bool_param(&ALIGN, ALIGN.name.to_owned()),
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
        [(BYPASS, &self.bypass), (LIVE, &self.live), (ALIGN, &self.align)].map(|(s, p)| (s.id.to_owned(), p.as_ptr(), String::new())).to_vec()
    }
}
