//! Mite Mix has no parameters: what it moves are the project's own. Its state is what the user
//! said each track is, and what Build measured (the middle of each macro).

use std::collections::BTreeMap;
use std::sync::Arc;

use nih_plug::prelude::*;

use crate::desk::Desk;

/// The state format version (`mite_plugin::state`).
/// 2: what was built.
pub const STATE_VERSION: u32 = 2;
/// The state field with the parts said by hand: track id → part.
pub const PARTS_KEY: &str = "parts";
/// The state field with what was built: track id → macro → its first setting.
pub const BUILT_KEY: &str = "built";

pub fn manifest() -> String {
    String::new()
}

#[derive(Default)]
pub struct MixParams {
    pub desk: Arc<Desk>,
}

// SAFETY: there are no pointers in the map.
unsafe impl Params for MixParams {
    fn param_map(&self) -> Vec<(String, ParamPtr, String)> {
        Vec::new()
    }

    fn serialize_fields(&self) -> BTreeMap<String, String> {
        let mut out = mite_plugin::state::version_fields(STATE_VERSION);
        out.insert(PARTS_KEY.to_owned(), serde_json::to_string(&self.desk.said()).unwrap_or_default());
        out.insert(BUILT_KEY.to_owned(), serde_json::to_string(&self.desk.built()).unwrap_or_default());
        out
    }

    fn deserialize_fields(&self, fields: &BTreeMap<String, String>) {
        self.desk.set_built(fields.get(BUILT_KEY).and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default());
        self.desk.set_said(fields.get(PARTS_KEY).and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default());
    }
}
