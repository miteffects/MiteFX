//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_deess::editor::{memory_host, DeEssView, ACCENT};
use mite_deess::DeEssShared;

mite_ui::ux_tests!(ACCENT, || (DeEssView::new(Arc::new(DeEssShared::new())), memory_host()));
