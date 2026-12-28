//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_limit::editor::{memory_host, LimitView, ACCENT};
use mite_limit::LimitShared;

mite_ui::ux_tests!(ACCENT, || (LimitView::new(Arc::new(LimitShared::new())), memory_host()));
