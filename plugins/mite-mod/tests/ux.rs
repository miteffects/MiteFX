//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_mod::editor::{memory_host, ModView, ACCENT};
use mite_mod::ModShared;

mite_ui::ux_tests!(ACCENT, || (ModView::new(Arc::new(ModShared::new())), memory_host()));
