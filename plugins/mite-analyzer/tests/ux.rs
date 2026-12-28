//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_analyzer::editor::{memory_host, AnalyzerView, ACCENT};
use mite_analyzer::AnalyzerShared;

/// The Phase page has its own plots, menus and help line.
mod phase_page {
    use super::*;

    mite_ui::ux_tests!(ACCENT, || {
        let host = memory_host();
        host.set_plain("page", 1.0);
        (AnalyzerView::new(Arc::new(AnalyzerShared::new())), host)
    });
}

mite_ui::ux_tests!(ACCENT, || (AnalyzerView::new(Arc::new(AnalyzerShared::new())), memory_host()));
