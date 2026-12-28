//! The shared editor gates (`mite_ui::testing`).

use std::sync::Arc;

use mite_core::StereoMeter;
use mite_gain::editor::{GainView, ACCENT};
use mite_gain::params::GAIN;
use mite_ui::MemoryParamHost;

mite_ui::ux_tests!(ACCENT, || (GainView::new(Arc::new(StereoMeter::new(-150.0))), MemoryParamHost::new().with(GAIN)));
