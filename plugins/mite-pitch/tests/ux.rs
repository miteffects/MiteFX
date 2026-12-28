//! The shared editor gates (`mite_ui::testing`), without a take: the notes' own are `editor.rs`.

use std::sync::Arc;

use mite_pitch::editor::{memory_host, PitchView, ACCENT};
use mite_pitch::session::Session;
use mite_pitch::PitchShared;

mite_ui::ux_tests!(
    ACCENT,
    || (PitchView::new(Arc::new(PitchShared { session: Session::new(), sample_rate: mite_core::AtomicF32::new(48_000.0) })), memory_host()));
