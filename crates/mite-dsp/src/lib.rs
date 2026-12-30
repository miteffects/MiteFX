//! MiteFX DSP primitives.
//!
//! Rules (BLUEPRINT §5): nothing here allocates, locks or does I/O in a `process`/`next`/`reset`
//! path, and nothing here knows about plugin frameworks or UI.

pub mod align;
pub mod analyzer;
pub mod auto_gain;
pub mod conv;
pub mod crossover;
pub mod deess;
pub mod delay;
pub mod denoise;
pub mod dither;
pub mod doubler;
pub mod dynamics;
pub mod eq;
pub mod fast;
pub mod filter;
pub mod gain;
pub mod gate;
pub mod hits;
pub mod hysteresis;
pub mod leveler;
pub mod limit;
pub mod linear_phase;
pub mod linear_split;
pub mod loudness;
pub mod matching;
pub mod melody;
pub mod meter;
pub mod min_phase;
pub mod modmatrix;
pub mod modulation;
pub mod multiband;
pub mod natural_phase;
pub mod organ;
mod organ_data;
pub mod speaker;
mod speaker_data;
pub mod output;
pub mod oversample;
pub mod oversample_iir;
pub mod pitch;
pub mod resample;
pub mod reverb;
pub mod reverb_quality;
pub mod sat;
pub mod shape;
pub mod shimmer;
pub mod smooth;
pub mod spectral;
pub mod stft;
pub mod strikes;
pub mod tape;
pub mod transfer;

pub use gain::{MINUS_INFINITY_DB, db_to_gain, gain_to_db};
pub use meter::PeakMeter;
pub use smooth::LinearSmoother;

/// Whether the processor has AVX2. The hot loops are compiled twice, for it and for the x86-64
/// every machine has, from the same code. Never with fused multiply-adds, which round
/// differently: a render has the same bits on every machine.
#[cfg(target_arch = "x86_64")]
#[inline]
pub(crate) fn wide() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
}
