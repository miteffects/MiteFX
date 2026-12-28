//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_shape::editor::{memory_host, ShapeView, ACCENT};
use mite_shape::ShapeShared;

mite_ui::ux_tests!(ACCENT, || (ShapeView::new(Arc::new(ShapeShared::new())), memory_host()));
