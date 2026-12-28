//! The shared editor gates (`mite_ui::testing`), without a document: ARA's own is `ara.rs`.

use std::sync::Arc;

use mite_leveler::editor::{memory_host, LevelerView, ACCENT};
use mite_leveler::session::Session;
use mite_leveler::LevelerShared;

mite_ui::ux_tests!(ACCENT, || (LevelerView::new(Arc::new(LevelerShared { session: Session::new() })), memory_host()));
