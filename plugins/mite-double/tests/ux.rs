//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_double::editor::{memory_host, DoubleView, ACCENT};
use mite_double::DoubleShared;

mite_ui::ux_tests!(ACCENT, || (DoubleView::new(Arc::new(DoubleShared::new())), memory_host()));
