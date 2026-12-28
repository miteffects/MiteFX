//! Auto makeup measured on the sound itself (`mite_dsp::auto_gain`), as Comp uses it.

pub use mite_dsp::auto_gain::{AutoGain, AutoLink};

/// Whether moving the parameter `id` asks for the makeup again.
pub fn matters(id: &str) -> bool {
    !matches!(id, "makeup" | "mix" | "out_pan" | "out_gain" | "delta" | "bypass" | "listen" | "oversampling") && !id.ends_with("_solo")
}
