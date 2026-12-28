//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_denoise::editor::{memory_host, DenoiseView, ACCENT};
use mite_denoise::DenoiseShared;

mite_ui::ux_tests!(ACCENT, || (DenoiseView::new(Arc::new(DenoiseShared::new())), memory_host()));
