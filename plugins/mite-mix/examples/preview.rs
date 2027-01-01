//! Opens the Mite Mix editor in a standalone window over a made-up session.
//!
//!     cargo run -p mite_mix --example preview

#[path = "../tests/common/mod.rs"]
mod common;

use mite_mix::editor::{MixView, ACCENT, HEIGHT, WIDTH};
use mite_ui::{run_standalone, MemoryParamHost, ThemeKind, WindowOptions};

fn main() -> Result<(), String> {
    let options = WindowOptions { title: "Mite Mix — preview".into(), logical_size: (WIDTH, HEIGHT), fallback_scale: None, theme: ThemeKind::Dark, accent: ACCENT, on_resize: None, host_resize: None };
    run_standalone(options, Box::new(MixView::new(common::desk(&common::BARE).0)), Box::new(MemoryParamHost::new())).map_err(|e| format!("{e:?}"))
}
