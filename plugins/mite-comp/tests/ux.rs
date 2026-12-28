//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_comp::editor::{memory_host, CompView, ACCENT};
use mite_comp::CompShared;

mite_ui::ux_tests!(ACCENT, || (CompView::new(Arc::new(CompShared::new())), memory_host()));
