//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_delay::editor::{memory_host, DelayView, ACCENT};
use mite_delay::DelayShared;

mite_ui::ux_tests!(ACCENT, || (DelayView::new(Arc::new(DelayShared::new())), memory_host()));
