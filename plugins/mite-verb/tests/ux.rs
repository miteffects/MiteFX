//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_verb::editor::{memory_host, VerbView, ACCENT};
use mite_verb::VerbShared;

mite_ui::ux_tests!(ACCENT, || (VerbView::new(Arc::new(VerbShared::new())), memory_host()));
