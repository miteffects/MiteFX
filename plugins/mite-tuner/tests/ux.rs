//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_tuner::editor::{memory_host, TunerView, ACCENT};
use mite_tuner::TunerShared;

mite_ui::ux_tests!(ACCENT, || (TunerView::new(Arc::new(TunerShared::new())), memory_host()));
