//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_eq::editor::{memory_host, EqView, ACCENT};
use mite_eq::EqShared;

mite_ui::ux_tests!(ACCENT, || (EqView::new(Arc::new(EqShared::new())), memory_host()));
