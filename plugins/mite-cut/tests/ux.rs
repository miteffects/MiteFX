//! The shared editor gates (`mite_ui::testing`), without a document: ARA's own is `ara.rs`.

use std::sync::Arc;

use mite_cut::editor::{memory_host, CutView, ACCENT};
use mite_cut::session::Session;
use mite_cut::CutShared;

mite_ui::ux_tests!(ACCENT, || (CutView::new(Arc::new(CutShared { session: Session::new() })), memory_host()));
