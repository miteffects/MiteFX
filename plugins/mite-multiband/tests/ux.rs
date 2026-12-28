//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_multiband::editor::{memory_host, MbView, ACCENT};
use mite_multiband::MbShared;

mite_ui::ux_tests!(ACCENT, || (MbView::new(Arc::new(MbShared::new())), memory_host()));
