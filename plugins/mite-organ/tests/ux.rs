//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_organ::editor::{memory_host, OrganView, ACCENT};
use mite_organ::OrganShared;

mite_ui::ux_tests!(ACCENT, || (OrganView::new(Arc::new(OrganShared::new())), memory_host()));
