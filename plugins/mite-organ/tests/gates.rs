//! The quality gates (BLUEPRINT §10) through the real CLAP entry, on the newest golden state,
//! with a chord held (`mite_plugin::gates`).

mite_plugin::gate_tests!(mite_organ, MiteOrgan, "mite_organ", block_tolerance = 0.0, skip = [], hold = [], keys = [48, 60, 64, 67]);
