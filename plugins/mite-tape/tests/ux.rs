//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_tape::editor::{memory_host, TapeView, ACCENT};
use mite_tape::TapeShared;

mite_ui::ux_tests!(ACCENT, || (TapeView::new(Arc::new(TapeShared::new())), memory_host()));
