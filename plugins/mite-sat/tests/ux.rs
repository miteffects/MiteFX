//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_sat::editor::{memory_host, SatView, ACCENT};
use mite_sat::SatShared;

mite_ui::ux_tests!(ACCENT, || (SatView::new(Arc::new(SatShared::new())), memory_host()));
