//! The version shown under a plugin's name ([`crate::widgets::brand::draw_title`]). The plugin
//! wrapper sets it; previews, pictures and hosts that link an editor themselves show none.

use std::sync::OnceLock;

static VERSION: OnceLock<String> = OnceLock::new();

/// Sets what every editor of this binary shows, e.g. "0.2.0". The first call counts.
pub fn set_version(version: impl Into<String>) {
    let _ = VERSION.set(version.into());
}

pub fn version() -> Option<&'static str> {
    VERSION.get().map(String::as_str)
}
