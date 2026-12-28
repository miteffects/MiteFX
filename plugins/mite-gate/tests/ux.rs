//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_gate::editor::{memory_host, GateView, ACCENT};
use mite_gate::GateShared;

mite_ui::ux_tests!(ACCENT, || (GateView::new(Arc::new(GateShared::new())), memory_host()));
