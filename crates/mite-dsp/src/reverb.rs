//! Mite Verb's algorithm (docs/design/verb-brief.md §1): a room.
//!
//! Pre-delay; an early field of 24 reflections a side (denser as they come later, as a room's
//! image sources), blurred by short allpasses and sent partly into the tail; input diffusion; a
//! 32-line feedback delay network under a Hadamard matrix in which every line carries two long
//! allpasses that wander (they add modes without a coarse echo, so a small room does not ring)
//! and two short ones (each pass round the loop is smeared, so the tail turns dense fast and does
//! not repeat), modulated by smoothed random motion, with per-line absorption: decay time per
//! frequency from the decay EQ's bands (each a bell, a shelf or a tilt, none by default). Then
//! width, ducking and the tone EQ (Mite EQ's bands, every shape) on the reverb. This makes the reverb only; the plugin mixes it with the dry signal.
//!
//! Everything is sized in [`Reverb::new`]; `process` and `reset` never allocate. Settings glide
//! (20 ms; Size over 200 ms) and the absorption is designed every [`CONTROL`] samples counted
//! across blocks, so the output is the same for every block size.

use crate::eq::{BandProcessor, BandSettings, BandType};
use crate::filter::Coeffs;
use crate::shimmer::{
    Allpass as PAllpass, DATTORRO_FS, DECAY_DIFF as PDECAY_DIFF, EXCURSION, IN_DIFF, Line as PLine,
    Shifter, TANK as PTANK, TAPS as PTAPS,
};
use crate::smooth::LinearSmoother;

pub const LINES: usize = 32;
pub const MAX_PREDELAY_MS: f32 = 500.0;
/// The decay EQ's bands.
pub const DECAY_BANDS: usize = 8;
/// The tone EQ's bands (on the reverb's output).
pub const TONE_BANDS: usize = 8;
/// The tone EQ's glide, ms.
const TONE_SMOOTH_MS: f32 = 20.0;
pub const ER_TAPS: usize = 24;
pub const MAX_EARLY_MS: f32 = 200.0;
/// Samples per control step (designs, glides, the ducking's target).
pub const CONTROL: usize = 32;
/// The lines' main delays at the largest size span this, ms (spread geometrically, jittered: see
/// [`Topology`]).
const MAIN_MS: (f32, f32) = (47.0, 123.0);
/// The smallest size's scale on the main delays (6…16 ms: a small room; the allpasses add 4–6 ms).
const MIN_SCALE: f32 = 0.13;
/// Each line's two short in-loop allpasses span these, ms. Not scaled with Size (they never
/// glide): they keep the build-up fast.
const LOOP_AP_MS: [(f32, f32); 2] = [(1.1, 2.3), (0.5, 0.9)];
/// Each line's two long, modulated in-loop allpasses span these at Size 0, ms (Zita-rev1 and Cloud
/// Seed's lesson). A loop's modes per Hz are its whole delay: at Size 0 the main delays alone
/// gave 3 Hz between modes, each 1 Hz wide at 2 s, and the small rooms rang. An allpass adds delay
/// (modes) without a coarse echo; modulated, it does not ring at its own length.
/// The long allpasses' coefficient (alternating in sign by line). Not DIFFUSION's: tied to it,
/// at 0.65 (DIFFUSION 100 %) a minute of noise under the fastest, deepest modulation grew. From
/// 0.45 a deep decay bell measured over 10 % long (an allpass's group delay swings with
/// frequency; the modes where it is longest decay slowest and outlast the rest); 0.5 rang a
/// little less at Size 0 (0.06 % peaky against 0.13).
const LONG_G: f32 = 0.35;
const LONG_AP_MS: [(f32, f32); 2] = [(5.0, 11.0), (2.0, 4.0)];
/// Modulation depth at MOD 100 %, ms (at most a fifth of the line's main delay).
const MOD_MS: f32 = 1.6;
/// The input diffusers' lengths per side, ms.
const DIFF_MS: [[f32; 4]; 2] = [[1.31, 2.07, 3.71, 5.29], [1.49, 2.33, 3.29, 4.87]];
/// Where along the lines' main delays the outputs read. Nearly their whole length: read at 30…75 %
/// only (until 2026-12-31), the first wave passed, nothing was heard until it came round again, and
/// the tail swelled back 6…9 dB up to 100 ms late (`examples/verb_onset.rs`): a slap, then a tail.
const OUT_SPAN: (f32, f32) = (0.04, 0.97);
/// The draw of the places: of 40, the shallowest worst hole over every size and network type.
const OUT_SEED: u32 = 102;
/// How far the lines the other side's input feeds are put back in a side's order of reading (0: at
/// random; 1: all after its own): a sound panned left is heard on the left first.
const OUT_OWN_FIRST: f32 = 0.5;
/// The early field's walls: its reflections in three groups by time, each through a one-pole
/// low-pass at this, Hz (a later one has met more walls and more air).
const ER_WALLS_HZ: [f32; 3] = [14_000.0, 8_000.0, 5_000.0];
/// How likely a reflection comes from the other side: the first and the last.
const ER_CROSS: (f32, f32) = (0.05, 0.5);
/// The largest input diffusion coefficient (DIFFUSION 100 %).
const DIFF_MAX: f32 = 0.75;
/// The early field's blurring allpasses per side, ms.
const ER_AP_MS: [[f32; 2]; 2] = [[0.53, 0.83], [0.61, 0.97]];
/// The tank's input and output gains, and the early field's.
/// (Scaled by √(16/N): the same level whatever the line count.)
const IN_GAIN: f32 = 0.35;
/// (+1.8 dB since the long in-loop allpasses: the room keeps its level.)
const OUT_GAIN: f32 = 2.40;
const GLIDE_MS: f32 = 20.0;
const SIZE_GLIDE_MS: f32 = 200.0;
/// A pre-delay change crossfades between two read heads over this long (a glide would be a
/// pitch sweep: 500 ms in 20 ms is 25 times the pitch).
const PREDELAY_FADE_MS: f32 = 30.0;
const FREEZE_MS: f32 = 50.0;
const DUCK_ATTACK_MS: f32 = 2.0;
/// The share of the power crossing between the plate's halves that is shifted at SHIMMER
/// AMOUNT 100 % (all of it climbed out of the top in 1.5 s; 70 % turned a late tail bright).
const SHIM_SHARE_MAX: f32 = 0.5;
/// The shifted input's gain (power-matching the grains' crossfade loss).
const SHIM_IN_GAIN: f32 = 1.15;
/// The shimmer's range dials' ends, Hz.
pub const SHIM_RANGE_HZ: (f32, f32) = (20.0, 20_000.0);
/// The interval glides with this time constant, ms.
const SHIM_GLIDE_MS: f32 = 15.0;
/// A type change fades the old tank out and the new one in, ms each way.
const KIND_FADE_MS: f32 = 25.0;
/// The plate's and the spring's output gains (level-matched to the room, measured).
const PLATE_OUT: f32 = 1.33;
const SPRING_OUT: f32 = 1.58;

/// The network's fixed random draws (deterministic): each line's main delay at the largest size
/// and its allpasses (ms), the input's signs (the left input feeds the even lines, the right the
/// odd ones), the outputs, and the mixing matrix's signs and permutation.
///
/// The outputs: each side reads every line once, inside its main delay (at `out_at` of it, spread
/// evenly from line to line: see [`OUT_SPAN`]), at uneven gains, the two vectors orthogonal. Reading the line ends would tie the output to the
/// matrix: a pass later each line end holds a row of it applied to them, an echo at each loop
/// length; read inside, a recurrence lands on N² lags (each pair of lines' offsets) instead of N.
/// Two reads of one line would echo at their gap.
///
/// The mixing matrix is P·H·D: signs, the Hadamard transform, then a permutation. Orthogonal
/// (lossless) and dense like H, but not its own inverse (H·H = I: a signal would come back to its
/// line after two passes).
#[derive(Debug, Clone, Copy)]
pub struct Topology {
    pub main_ms: [f32; LINES],
    pub ap_ms: [[f32; 2]; LINES],
    /// The long, modulated allpasses at Size 0, ms.
    pub long_ms: [[f32; 2]; LINES],
    pub in_sign: [f32; LINES],
    pub out: [[f32; LINES]; 2],
    pub out_at: [[f32; LINES]; 2],
    pub mix_sign: [f32; LINES],
    pub mix_perm: [usize; LINES],
}

impl Topology {
    pub fn new() -> Self {
        let mut rng = Rng(0x6A09_E667);
        let mut t = Self {
            main_ms: [0.0; LINES],
            ap_ms: [[0.0; 2]; LINES],
            long_ms: [[0.0; 2]; LINES],
            in_sign: [0.0; LINES],
            out: [[0.0; LINES]; 2],
            out_at: [[0.0; LINES]; 2],
            mix_sign: [0.0; LINES],
            mix_perm: [0; LINES],
        };
        let ratio = MAIN_MS.1 / MAIN_MS.0;
        for i in 0..LINES {
            let p = (i as f32 + 0.5 + 0.6 * (rng.next() - 0.5)) / LINES as f32;
            t.main_ms[i] = MAIN_MS.0 * ratio.powf(p);
            for (k, &(lo, hi)) in LOOP_AP_MS.iter().enumerate() {
                t.ap_ms[i][k] = lo + (hi - lo) * rng.next();
            }
            let sign = |r: &mut Rng| if r.next() < 0.5 { -1.0 } else { 1.0 };
            t.in_sign[i] = sign(&mut rng);
            t.mix_sign[i] = sign(&mut rng);
            for c in 0..2 {
                t.out[c][i] = sign(&mut rng) * (0.5 + 0.5 * rng.next());
                t.out_at[c][i] = 0.3 + 0.45 * rng.next();
            }
            t.mix_perm[i] = i;
        }
        // The long allpasses: their own draws, so the others stay as they were.
        let mut lr = Rng(0x3C6E_F372);
        for i in 0..LINES {
            for (k, &(lo, hi)) in LONG_AP_MS.iter().enumerate() {
                t.long_ms[i][k] = lo + (hi - lo) * lr.next();
            }
        }
        // Where the outputs read: evenly along the lines, one place in each of LINES slots per side.
        let mut at = Rng(OUT_SEED);
        let (lo, hi) = OUT_SPAN;
        for c in 0..2 {
            // A side reads the lines its own input feeds sooner than the other's.
            let order: [f32; LINES] = std::array::from_fn(|i| at.next() + if i & 1 == c { 0.0 } else { OUT_OWN_FIRST });
            for i in 0..LINES {
                let slot = order.iter().filter(|&&o| o < order[i]).count();
                t.out_at[c][i] = lo + (hi - lo) * (slot as f32 + at.next()) / LINES as f32;
            }
        }
        // Fisher–Yates.
        for i in (1..LINES).rev() {
            let j = ((rng.next() * (i + 1) as f32) as usize).min(i);
            t.mix_perm.swap(i, j);
        }
        // Gram–Schmidt: right orthogonal to left, both of unit length.
        let dot =
            |a: &[f32; LINES], b: &[f32; LINES]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        let norm = |a: &mut [f32; LINES]| {
            let n = dot(a, a).sqrt();
            a.iter_mut().for_each(|x| *x /= n);
        };
        norm(&mut t.out[0]);
        let k = dot(&t.out[1], &t.out[0]);
        let left = t.out[0];
        t.out[1]
            .iter_mut()
            .zip(&left)
            .for_each(|(r, l)| *r -= k * l);
        norm(&mut t.out[1]);
        t
    }

    fn main_len_scaled(&self, i: usize, size: f32, fs: f32, scale: f32) -> f32 {
        self.main_ms[i] * tank_scale(size) * scale * 0.001 * fs
    }

    fn ap_len(&self, i: usize, k: usize, fs: f32) -> usize {
        ((self.ap_ms[i][k] * 0.001 * fs).round() as usize).max(2)
    }

    /// Line `i`'s long allpass `k` at `size`, samples (before modulation).
    pub fn long_len_scaled(&self, i: usize, k: usize, size: f32, fs: f32, scale: f32) -> f32 {
        self.long_ms[i][k] * long_scale(size) * scale * 0.001 * fs
    }

    /// Line `i`'s whole loop at `size`, samples: its main delay and its allpasses' (whose mean
    /// group delay is their length).
    pub fn line_len(&self, i: usize, size: f32, fs: f32) -> f32 {
        self.line_len_scaled(i, size, fs, 1.0)
    }

    /// [`Self::line_len`] with the main delay scaled by `scale` (a type's voicing).
    pub fn line_len_scaled(&self, i: usize, size: f32, fs: f32, scale: f32) -> f32 {
        self.main_len_scaled(i, size, fs, scale)
            + (self.ap_len(i, 0, fs) + self.ap_len(i, 1, fs)) as f32
            + self.long_len_scaled(i, 0, size, fs, scale)
            + self.long_len_scaled(i, 1, size, fs, scale)
    }
}

impl Default for Topology {
    fn default() -> Self {
        Self::new()
    }
}

/// A decay band's shape, in its frozen parameter order (append only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecayShape {
    /// Around `freq` the decay is `mult` × what it would be without the band.
    #[default]
    Bell,
    /// Below `freq` (towards DC) the decay is `mult` ×.
    LowShelf,
    /// Above `freq` (towards Nyquist) the decay is `mult` ×.
    HighShelf,
    /// A first-order tilt pivoting on `freq`: half the band's rate change at the top, the
    /// opposite half at DC (`mult` > 1: the highs ring longer and the lows shorter).
    Tilt,
    /// Mite EQ's low cut at the band's slope inside every loop: each pass round loses its
    /// response, so below `freq` the tail dies within a few passes (and a little above it, the
    /// more the shorter the loops). `mult` and `q` play no part. A decay shape built of shelves
    /// could not be steep: a shelf changes by 12 dB an octave at most.
    LowCut,
    /// The same with a high cut, above `freq`.
    HighCut,
}

impl DecayShape {
    pub const ALL: [Self; 6] = [
        Self::Bell,
        Self::LowShelf,
        Self::HighShelf,
        Self::Tilt,
        Self::LowCut,
        Self::HighCut,
    ];
    pub const NAMES: [&'static str; 6] = [
        "Bell",
        "Low Shelf",
        "High Shelf",
        "Tilt",
        "Low Cut",
        "High Cut",
    ];

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    /// The EQ band type that makes it (`mite_dsp::eq`, one section).
    pub fn band_type(self) -> BandType {
        match self {
            Self::Bell => BandType::Bell,
            Self::LowShelf => BandType::LowShelf,
            Self::HighShelf => BandType::HighShelf,
            Self::Tilt => BandType::TiltShelf,
            Self::LowCut => BandType::LowCut,
            Self::HighCut => BandType::HighCut,
        }
    }

    /// A cut (its slope acts; `mult` and `q` do not).
    pub fn is_cut(self) -> bool {
        matches!(self, Self::LowCut | Self::HighCut)
    }
}

/// One band of the decay EQ: its shape multiplies the decay around (bell), below or above
/// (shelves) `freq` by `mult`, or shortens it past `freq` at `slope` (cuts).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecayBand {
    pub on: bool,
    pub shape: DecayShape,
    pub freq: f32,
    pub mult: f32,
    pub q: f32,
    /// A cut's slope: an index into [`crate::eq::SLOPES_DB`].
    pub slope: usize,
    /// How much of a cut sounds, 0…1 (the engine glides it in and out; not a parameter).
    pub amount: f32,
}

impl Default for DecayBand {
    fn default() -> Self {
        Self {
            on: false,
            shape: DecayShape::Bell,
            freq: 1000.0,
            mult: 1.0,
            q: 1.0,
            slope: crate::eq::DEFAULT_SLOPE,
            amount: 1.0,
        }
    }
}

impl DecayBand {
    pub fn bell(freq: f32, mult: f32, q: f32) -> Self {
        Self {
            on: true,
            shape: DecayShape::Bell,
            freq,
            mult,
            q,
            ..Self::default()
        }
    }

    /// A low cut (`low`) or a high cut at `freq`, `slope` an index into [`crate::eq::SLOPES_DB`].
    pub fn cut(low: bool, freq: f32, slope: usize) -> Self {
        Self {
            on: true,
            shape: if low {
                DecayShape::LowCut
            } else {
                DecayShape::HighCut
            },
            freq,
            slope,
            ..Self::default()
        }
    }

    pub fn low_shelf(freq: f32, mult: f32) -> Self {
        Self {
            on: true,
            shape: DecayShape::LowShelf,
            freq,
            mult,
            q: std::f32::consts::FRAC_1_SQRT_2,
            ..Self::default()
        }
    }

    pub fn high_shelf(freq: f32, mult: f32) -> Self {
        Self {
            on: true,
            shape: DecayShape::HighShelf,
            freq,
            mult,
            q: std::f32::consts::FRAC_1_SQRT_2,
            ..Self::default()
        }
    }
}

/// The reverb's type: three voicings of the 32-line network, a plate and a spring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReverbKind {
    #[default]
    Room,
    Hall,
    Plate,
    Chamber,
    Spring,
    /// The plate with pitch shifters where its tank's halves cross (`ReverbSettings::shimmer…`).
    Shimmer,
}

impl ReverbKind {
    pub const NAMES: [&'static str; 6] = ["Room", "Hall", "Plate", "Chamber", "Spring", "Shimmer"];

    pub fn from_index(i: usize) -> Self {
        [
            Self::Room,
            Self::Hall,
            Self::Plate,
            Self::Chamber,
            Self::Spring,
            Self::Shimmer,
        ][i.min(5)]
    }

    /// Whether it runs on the plate's tank.
    pub fn plate(self) -> bool {
        matches!(self, Self::Plate | Self::Shimmer)
    }

    pub fn index(self) -> usize {
        self as usize
    }

    /// Whether it runs on the 32-line network.
    pub fn network(self) -> bool {
        matches!(self, Self::Room | Self::Hall | Self::Chamber)
    }

    fn voicing(self) -> Voicing {
        match self {
            // A hall: lines nearly twice as long (a slower, smoother build), more drift, a wider
            // early field.
            Self::Hall => Voicing {
                scale: 1.9,
                modulation: 1.6,
                early: 1.8,
                loop_g: 0.05,
                diffusion: 1.0,
                gain: 1.29,
            },
            // A chamber: short lines, dense at once, a tight early field, little drift.
            Self::Chamber => Voicing {
                scale: 0.7,
                modulation: 0.6,
                early: 0.6,
                loop_g: 0.1,
                diffusion: 1.1,
                gain: 0.86,
            },
            _ => Voicing {
                scale: 1.0,
                modulation: 1.0,
                early: 1.0,
                loop_g: 0.0,
                diffusion: 1.0,
                gain: 1.0,
            },
        }
    }
}

/// How a network type differs from the room: its lines' length, modulation and early field
/// (factors), its in-loop allpasses' coefficient (added) and its input diffusion (factor).
#[derive(Debug, Clone, Copy)]
struct Voicing {
    scale: f32,
    modulation: f32,
    early: f32,
    loop_g: f32,
    diffusion: f32,
    /// Output gain, level-matched to the room (measured with `examples/verb_types.rs`).
    gain: f32,
}

/// The longest voicing's scale on the lines and its modulation (the buffers are sized for them).
const MAX_VOICE_SCALE: f32 = 1.9;
const MAX_VOICE_MOD: f32 = 1.6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbSettings {
    pub kind: ReverbKind,
    pub predelay_ms: f32,
    /// 0…1.
    pub size: f32,
    /// T60 where no decay band acts, s.
    pub decay_s: f32,
    pub bands: [DecayBand; DECAY_BANDS],
    /// The tone EQ on the reverb (Mite EQ's bands; placement and dynamics are not used).
    pub eq: [BandSettings; TONE_BANDS],
    /// 0…1.
    pub diffusion: f32,
    /// Early reflections' level, 0…1.
    pub early: f32,
    /// The early field's span, ms.
    pub early_size_ms: f32,
    /// How much of the early field feeds the tail, 0…1.
    pub early_send: f32,
    /// 0…1.
    pub mod_depth: f32,
    pub mod_rate: f32,
    /// 0…1.5 (1: as the tank makes it).
    pub width: f32,
    pub freeze: bool,
    /// Ducking depth, dB (≥ 0; 0: off).
    pub duck_db: f32,
    pub duck_thresh_db: f32,
    pub duck_release_ms: f32,
    /// The Shimmer type: how much of each pass round the tank is shifted (0…1), the two
    /// intervals (semitones) and the blend between them (0: the first alone), the sides' spread
    /// (cents either way), and the range of what is shifted (a low and a high cut, Hz).
    pub shimmer: f32,
    pub shimmer_pitch: f32,
    pub shimmer_pitch2: f32,
    pub shimmer_blend: f32,
    pub shimmer_detune: f32,
    pub shimmer_low_hz: f32,
    pub shimmer_high_hz: f32,
}

impl Default for ReverbSettings {
    fn default() -> Self {
        Self {
            kind: ReverbKind::Room,
            predelay_ms: 10.0,
            size: 0.5,
            decay_s: 2.0,
            bands: [DecayBand::default(); DECAY_BANDS],
            eq: [BandSettings::default(); TONE_BANDS],
            diffusion: 0.7,
            early: 0.5,
            early_size_ms: 35.0,
            early_send: 0.0,
            mod_depth: 0.3,
            mod_rate: 0.6,
            width: 1.0,
            freeze: false,
            duck_db: 0.0,
            duck_thresh_db: -30.0,
            duck_release_ms: 300.0,
            shimmer: 0.5,
            shimmer_pitch: 12.0,
            shimmer_pitch2: 19.0,
            shimmer_blend: 0.0,
            shimmer_detune: 6.0,
            shimmer_low_hz: 150.0,
            shimmer_high_hz: 6500.0,
        }
    }
}

/// Size's scale on the lines' main delays.
pub fn tank_scale(size: f32) -> f32 {
    MIN_SCALE * (1.0 / MIN_SCALE).powf(size.clamp(0.0, 1.0))
}

/// Size's scale on the long allpasses: 1 at Size 0, the square root of the main delays' growth
/// (×2.8 at Size 100), so they stay a fair share of a small loop and a modest one of a big one
/// (measured: 10…22 ms at Size 0 rang less early but more late, 4…8 ms rang more).
pub fn long_scale(size: f32) -> f32 {
    (tank_scale(size) / MIN_SCALE).sqrt()
}

/// Line `i`'s whole loop at `size`, samples (see [`Topology::line_len`]).
pub fn line_len(i: usize, size: f32, fs: f32) -> f32 {
    Topology::new().line_len(i, size, fs)
}

impl ReverbSettings {
    /// With a low shelf (decay × `lo.1` below `lo.0`) in band 1 and a high shelf in band 2: a
    /// room's usual absorption, for tests and presets.
    pub fn with_shelves(mut self, lo: (f32, f32), hi: (f32, f32)) -> Self {
        self.bands[0] = DecayBand::low_shelf(lo.0, lo.1);
        self.bands[1] = DecayBand::high_shelf(hi.0, hi.1);
        self
    }
}

/// A decay band's section for a loss of `db` (dB a pass) against the rest of the loop.
/// A decay cut's sections at `amount` (0…1): coming in (or freezing), its corner slides in
/// from outside the audio band (10 Hz for a low cut, 30 kHz for a high one) along a log line.
fn decay_cut(b: &DecayBand, amount: f64, fs: f64) -> crate::eq::Sections {
    let fc = f64::from(b.freq).clamp(crate::eq::FREQ_MIN, crate::eq::FREQ_MAX);
    let low = b.shape == DecayShape::LowCut;
    let far = if low {
        crate::eq::FREQ_MIN
    } else {
        crate::eq::FREQ_MAX
    };
    let settings = BandSettings {
        enabled: true,
        kind: b.shape.band_type(),
        freq: fc * (far / fc).powf(1.0 - amount),
        q: std::f64::consts::FRAC_1_SQRT_2,
        slope: b.slope.min(crate::eq::SLOPES_DB.len() - 1),
        ..BandSettings::default()
    };
    crate::eq::design(&settings, fs)
}

fn decay_section(b: &DecayBand, db: f64, fs: f64) -> Coeffs {
    let settings = BandSettings {
        enabled: true,
        kind: b.shape.band_type(),
        freq: f64::from(b.freq),
        gain_db: db,
        q: f64::from(b.q),
        ..BandSettings::default()
    };
    crate::eq::design(&settings, fs)
        .as_slice()
        .first()
        .copied()
        .unwrap_or(Coeffs::IDENTITY)
}

/// Sections per decay band: a bell, shelf or tilt uses the first, a cut as many as its slope
/// needs (96 dB/oct: eight).
pub const CUT_SECTIONS: usize = 8;
/// A line's absorption sections: [`CUT_SECTIONS`] per band, band `k`'s from `k × CUT_SECTIONS`.
pub const SECTIONS: usize = DECAY_BANDS * CUT_SECTIONS;

/// One line's absorption: a gain and the decay bands' sections.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Absorption {
    pub gain: f64,
    pub sections: [Coeffs; SECTIONS],
}

impl Absorption {
    /// The loop's gain through this absorption at `w`.
    pub fn magnitude(&self, w: f64) -> f64 {
        self.gain
            * self
                .sections
                .iter()
                .filter(|c| **c != Coeffs::IDENTITY)
                .map(|c| c.magnitude_sq(w))
                .product::<f64>()
                .sqrt()
    }
}

/// The grid the loop gain is checked on: DC, 64 log-spaced points, Nyquist, then each section's
/// own frequency (a sharp bell's peak can sit between grid points).
const GRID: usize = 66;
#[derive(Clone, Copy)]
struct CheckPoints {
    w: [f64; GRID + DECAY_BANDS],
    phi: [[f64; 3]; GRID + DECAY_BANDS],
}

impl CheckPoints {
    fn new(s: &ReverbSettings, fs: f64) -> Self {
        let mut p = [0.0; GRID + DECAY_BANDS];
        for (i, v) in p.iter_mut().enumerate().take(GRID) {
            *v = match i {
                0 => 0.0,
                i if i == GRID - 1 => std::f64::consts::PI,
                _ => std::f64::consts::PI * 10f64.powf(-3.5 + 3.5 * (i - 1) as f64 / (GRID - 3) as f64),
            };
        }
        let w = |f: f32| std::f64::consts::TAU * (f64::from(f) / fs).clamp(0.0, 0.5);
        for (k, b) in s.bands.iter().enumerate() {
            p[GRID + k] = w(b.freq);
        }
        p.sort_by(f64::total_cmp);
        Self { w: p, phi: p.map(phi) }
    }
}

/// What a section's magnitude needs of a frequency (as [`Coeffs::magnitude_sq`]).
fn phi(w: f64) -> [f64; 3] {
    let s = (w * 0.5).sin();
    let phi1 = s * s;
    let phi0 = 1.0 - phi1;
    [phi0, phi1, 4.0 * phi0 * phi1]
}

/// [`Coeffs::magnitude_sq`] with what does not depend on the frequency worked out: the numerator's
/// and the denominator's weights. The same bits.
fn weights(c: &Coeffs) -> [[f64; 3]; 2] {
    [
        [(c.b0 + c.b1 + c.b2).powi(2), (c.b0 - c.b1 + c.b2).powi(2), 4.0 * c.b0 * c.b2],
        [(1.0 + c.a1 + c.a2).powi(2), (1.0 - c.a1 + c.a2).powi(2), 4.0 * c.a2],
    ]
}

/// The absorption for a line of `len` samples: a pass loses −60 dB × len / (T60(f)·fs), with
/// T60 the decay; each band multiplies the decay where it acts by its `mult` (rates add: a
/// band's dB a pass is what turns the decay there from T to T × mult). `freeze` (0…1) fades
/// every loss to nothing. The loop gain is kept under 1 at every frequency.
pub fn design_absorption(len: f64, s: &ReverbSettings, fs: f64, freeze: f64) -> Absorption {
    design_checked(len, s, fs, freeze, &CheckPoints::new(s, fs), None)
}

/// [`design_absorption`] with the points its gain is checked on, which every line shares, and the
/// line's last design if only bands moved since: those that did not (`moved`) are taken from it.
fn design_checked(
    len: f64,
    s: &ReverbSettings,
    fs: f64,
    freeze: f64,
    pts: &CheckPoints,
    last: Option<(&Absorption, &[bool; DECAY_BANDS])>,
) -> Absorption {
    let keep = (1.0 - freeze).clamp(0.0, 1.0);
    let t = f64::from(s.decay_s.max(0.01));
    // At most 100 dB a pass: a decay shorter than a pass round the loop is gone after one anyway.
    let per_pass = |t60: f64| (-60.0 * len / (fs * t60.max(0.01))).max(-100.0) * keep;
    let mid = per_pass(t);
    let db = |d: f64| 10f64.powf(d / 20.0);
    let mut sections = [Coeffs::IDENTITY; SECTIONS];
    for (k, b) in s.bands.iter().enumerate() {
        if let Some((a, _)) = last.filter(|(_, moved)| !moved[k]) {
            let own = k * CUT_SECTIONS..(k + 1) * CUT_SECTIONS;
            sections[own.clone()].copy_from_slice(&a.sections[own]);
        } else if b.on && b.shape.is_cut() {
            let a = f64::from(b.amount.clamp(0.0, 1.0)) * keep;
            if a > 1e-6 {
                let cut = decay_cut(b, a, fs);
                for (j, c) in cut.as_slice().iter().take(CUT_SECTIONS).enumerate() {
                    sections[k * CUT_SECTIONS + j] = *c;
                }
            }
        } else if b.on && (b.mult - 1.0).abs() > 1e-6 {
            let d = per_pass(t * f64::from(b.mult)) - mid;
            // A tilt's gain is the swing from DC to the top: the band's rate change at the top.
            let d = if b.shape == DecayShape::Tilt {
                2.0 * d
            } else {
                d
            };
            sections[k * CUT_SECTIONS] = decay_section(b, d, fs);
        }
    }
    let mut a = Absorption {
        gain: db(mid),
        sections,
    };
    // Most of the slots are idle: the search asks only those that do something.
    let mut used = [[[0.0; 3]; 2]; SECTIONS];
    let mut count = 0;
    for c in a.sections.iter().filter(|c| **c != Coeffs::IDENTITY) {
        used[count] = weights(c);
        count += 1;
    }
    let used = &used[..count];
    // With none the loop is flat, and under 1 by its gain.
    if keep > 0.0 && count > 0 {
        let gain = a.gain;
        let magnitude = |p: [f64; 3]| {
            let at = |k: &[f64; 3]| k[0] * p[0] + k[1] * p[1] - k[2] * p[2];
            gain * used.iter().map(|[num, den]| at(num) / at(den)).product::<f64>().sqrt()
        };
        // The highest checked point, then refined between its neighbours (ternary search).
        // Section by section over the points, so that it runs as vectors.
        let mut at = [1.0; GRID + DECAY_BANDS];
        for [n, d] in used {
            for (v, p) in at.iter_mut().zip(&pts.phi) {
                *v *= (n[0] * p[0] + n[1] * p[1] - n[2] * p[2]) / (d[0] * p[0] + d[1] * p[1] - d[2] * p[2]);
            }
        }
        let at = at.map(|v: f64| gain * v.sqrt());
        let pts = &pts.w;
        let best = (0..pts.len()).max_by(|&i, &j| at[i].total_cmp(&at[j])).unwrap_or(0);
        let (mut lo, mut hi) = (
            pts[best.saturating_sub(1)],
            pts[(best + 1).min(pts.len() - 1)],
        );
        // To a thousandth of the grid's step: at a maximum that is far inside the margin below.
        for _ in 0..18 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if magnitude(phi(m1)) < magnitude(phi(m2)) {
                lo = m1;
            } else {
                hi = m2;
            }
        }
        let peak = at[best].max(magnitude(phi(0.5 * (lo + hi))));
        // A margin for a broad maximum the search lands just beside (bands overlapping).
        let limit = 1.0 - 1e-5;
        if peak > limit {
            a.gain *= limit / peak;
        }
    }
    a
}

/// The decay time (T60, s) the lines give at `freq`: the mean over the lines of what their
/// absorption, as designed, loses per second there. What the editor draws.
pub fn decay_at(s: &ReverbSettings, freq: f64, fs: f64) -> f64 {
    let mut out = [0.0];
    decay_curve(s, &[freq], fs, &mut out);
    out[0]
}

/// [`decay_at`] at many frequencies at once (each line designed once): `out[k]` for `freqs[k]`.
pub fn decay_curve(s: &ReverbSettings, freqs: &[f64], fs: f64, out: &mut [f64]) {
    out.iter_mut().for_each(|v| *v = 0.0);
    let topo = Topology::new();
    let scale = s.kind.voicing().scale;
    for i in 0..LINES {
        let len = f64::from(topo.line_len_scaled(i, s.size, fs as f32, scale));
        let a = design_absorption(len, s, fs, 0.0);
        for (o, &f) in out.iter_mut().zip(freqs) {
            let w = std::f64::consts::TAU * (f / fs).clamp(0.0, 0.5);
            let per_pass_db = 20.0 * a.magnitude(w).log10();
            *o += if per_pass_db < -1e-9 {
                -60.0 * len / fs / per_pass_db
            } else {
                1e6
            };
        }
    }
    out.iter_mut().for_each(|v| *v /= LINES as f64);
}

/// The network's mean loop length for `s`, samples (what the cuts are fitted for).
fn mean_line_len(topo: &Topology, s: &ReverbSettings, fs: f64) -> f64 {
    let scale = s.kind.voicing().scale;
    (0..LINES)
        .map(|i| f64::from(topo.line_len_scaled(i, s.size, fs as f32, scale)))
        .sum::<f64>()
        / LINES as f64
}

/// The decay EQ's T60 curve, cheaply: one line of the lines' mean loop length, designed once
/// (with the same loop-gain check). Every line's band sections scale with its length (a band's
/// dB a pass is proportional to it), so each line gives nearly the same T60(f) and the mean line
/// stands for them all: within a few % of [`decay_curve`] (tested), at a fraction of the cost.
/// What the editor draws and drags against, every frame.
#[derive(Debug, Clone, Copy)]
pub struct DecayModel {
    len: f64,
    fs: f64,
    a: Absorption,
}

impl DecayModel {
    pub fn new(s: &ReverbSettings, fs: f64) -> Self {
        let len = mean_line_len(&Topology::new(), s, fs);
        Self {
            len,
            fs,
            a: design_absorption(len, s, fs, 0.0),
        }
    }

    /// T60 at `freq`, s.
    pub fn at(&self, freq: f64) -> f64 {
        let w = std::f64::consts::TAU * (freq / self.fs).clamp(0.0, 0.5);
        let per_pass_db = 20.0 * self.a.magnitude(w).log10();
        if per_pass_db < -1e-9 {
            -60.0 * self.len / self.fs / per_pass_db
        } else {
            1e6
        }
    }
}

/// A delay line with a power-of-two buffer.
#[derive(Debug, Clone)]
pub(crate) struct Delay {
    buf: Vec<f32>,
    mask: usize,
    pos: usize,
}

impl Delay {
    pub(crate) fn new(max_delay: usize) -> Self {
        let len = (max_delay + 4).next_power_of_two();
        Self {
            buf: vec![0.0; len],
            mask: len - 1,
            pos: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
        self.pos = 0;
    }

    #[inline]
    pub(crate) fn write(&mut self, x: f32) {
        self.buf[self.pos] = x;
        self.pos = (self.pos + 1) & self.mask;
    }

    /// The sample written `d` samples ago (0: the last one).
    #[inline]
    pub(crate) fn tap(&self, d: usize) -> f32 {
        self.buf[(self.pos.wrapping_sub(1 + d)) & self.mask]
    }

    /// [`Self::tap`] as it will be (or was) at the `ahead`th sample of a block beginning at `start`
    /// ([`Self::pos`] then).
    #[inline(always)]
    fn tap_from(&self, start: usize, ahead: usize, d: usize) -> f32 {
        self.buf[start.wrapping_add(ahead).wrapping_sub(1 + d) & self.mask]
    }

    /// The `N` samples written `d` to `d + N − 1` samples ago, the newest last (in memory's order).
    #[inline(always)]
    pub(crate) fn run<const N: usize>(&self, d: usize) -> [f32; N] {
        let first = self.pos.wrapping_sub(d + N) & self.mask;
        match self.buf.get(first..first + N) {
            Some(run) => run.try_into().expect("N samples"),
            None => std::array::from_fn(|n| self.buf[(first + n) & self.mask]),
        }
    }

    /// The signal `d` (≥ 1) samples ago, cubic Lagrange through the four samples around it (the
    /// fraction always between the middle two, where it is passive).
    #[inline]
    pub(crate) fn read(&self, d: f32) -> f32 {
        let d = d.max(1.0);
        let k = d as usize;
        let f = d - k as f32;
        let (x0, x1, x2, x3) = (
            self.tap(k - 1),
            self.tap(k),
            self.tap(k + 1),
            self.tap(k + 2),
        );
        // Delay relative to x0: D = 1 + f.
        let dd = 1.0 + f;
        let (dm1, dm2, dm3) = (dd - 1.0, dd - 2.0, dd - 3.0);
        let h0 = -dm1 * dm2 * dm3 / 6.0;
        let h1 = dd * dm2 * dm3 * 0.5;
        let h2 = -dd * dm1 * dm3 * 0.5;
        let h3 = dd * dm1 * dm2 / 6.0;
        x0 * h0 + x1 * h1 + x2 * h2 + x3 * h3
    }

    /// The signal `d` (≥ 0) samples ago, linearly interpolated (outside any loop: the early taps).
    #[inline]
    pub(crate) fn read_linear(&self, d: f32) -> f32 {
        let d = d.max(0.0);
        let k = d as usize;
        let f = d - k as f32;
        let (a, b) = (self.tap(k), self.tap(k + 1));
        a + (b - a) * f
    }
}

/// A modulated line's read: first-order allpass interpolation (lossless at every frequency, so
/// the loop's decay is the absorption's alone; cubic interpolation would shorten the highs).
#[derive(Debug, Clone, Copy, Default)]
struct AllpassRead {
    y: f32,
}

impl AllpassRead {
    /// Where delays of `d` samples (≥ 1.5) read, a block at once: a whole part from the line, the
    /// rest (0.5…1.5) by an allpass `(a + z⁻¹) / (1 + a z⁻¹)`, `a = (1 − D) / (1 + D)`.
    fn places(d: &[f32; CONTROL]) -> ([i32; CONTROL], [f32; CONTROL]) {
        let mut at = ([0i32; CONTROL], [0.0f32; CONTROL]);
        for ((n, a), d) in at.0.iter_mut().zip(&mut at.1).zip(d) {
            let d = d.max(1.5);
            *n = (d - 0.5) as i32;
            let frac = d - *n as f32;
            *a = (1.0 - frac) / (1.0 + frac);
        }
        at
    }

    /// The `ahead`th sample of a block none of which is written to `line` yet (so `n` is over
    /// `ahead`), at a place from [`Self::places`].
    #[inline(always)]
    fn read_place(&mut self, line: &Delay, ahead: usize, n: usize, a: f32) -> f32 {
        let (x0, x1) = (line.tap_from(line.pos, ahead, n - 1), line.tap_from(line.pos, ahead, n));
        let y = a * x0 + x1 - a * self.y;
        self.y = y;
        y
    }
}

/// A Schroeder allpass of a fixed length.
#[derive(Debug, Clone)]
pub(crate) struct Allpass {
    pub(crate) line: Delay,
    len: usize,
}

impl Allpass {
    pub(crate) fn new(len: usize) -> Self {
        Self {
            line: Delay::new(len),
            len: len.max(1),
        }
    }

    #[inline]
    pub(crate) fn process(&mut self, x: f32, g: f32) -> f32 {
        let delayed = self.line.tap(self.len - 1);
        let w = x + g * delayed;
        self.line.write(w);
        delayed - g * w
    }
}

/// A Schroeder allpass whose length glides and wanders: read through [`AllpassRead`], so it stays
/// lossless at every frequency (an allpass inside an allpass is one).
#[derive(Debug, Clone)]
struct ModAllpass {
    line: Delay,
    read: AllpassRead,
}

impl ModAllpass {
    fn new(max_len: usize) -> Self {
        Self {
            line: Delay::new(max_len + 4),
            read: AllpassRead::default(),
        }
    }

    /// This sample's delay by its [`AllpassRead::places`] (of the length − 1).
    #[inline]
    fn process(&mut self, x: f32, g: f32, n: usize, a: f32) -> f32 {
        let delayed = self.read.read_place(&self.line, 0, n, a);
        let w = x + g * delayed;
        self.line.write(w);
        delayed - g * w
    }

    fn reset(&mut self) {
        self.line.reset();
        self.read = AllpassRead::default();
    }
}

/// What the absorption is designed from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DesignKey {
    size: f32,
    decay_s: f32,
    bands: [DecayBand; DECAY_BANDS],
    freeze: f32,
    kind: ReverbKind,
}

/// The lines designed in a control step while they take turns.
const TURN_LINES: usize = 8;
const _: () = assert!(LINES == 32 && LINES % TURN_LINES == 0);

/// A line's absorption in the audio path: the sections that do something (f32, transposed
/// direct form II) and a gain. A new design is reached along a straight line over one or more
/// control steps, every sample (a step every 32 samples is heard when the decay's tone moves fast). A
/// section that becomes identity stops running and forgets its state once it has glided there.
#[derive(Debug, Clone, Copy)]
struct LineFilter {
    gain: f32,
    c: [[f32; 5]; SECTIONS],
    /// Per sample towards the target, while `left` > 0.
    d_gain: f32,
    dc: [[f32; 5]; SECTIONS],
    left: u32,
    on: [bool; SECTIONS],
    off_after: [bool; SECTIONS],
    z: [[f32; 2]; SECTIONS],
    /// The sections that run, in order (the first `count`): a line's 64 slots are mostly idle.
    active: [u8; SECTIONS],
    count: usize,
}

impl Default for LineFilter {
    fn default() -> Self {
        Self {
            gain: 0.0,
            c: [[0.0; 5]; SECTIONS],
            d_gain: 0.0,
            dc: [[0.0; 5]; SECTIONS],
            left: 0,
            on: [false; SECTIONS],
            off_after: [false; SECTIONS],
            z: [[0.0; 2]; SECTIONS],
            active: [0; SECTIONS],
            count: 0,
        }
    }
}

impl LineFilter {
    fn reindex(&mut self) {
        self.count = 0;
        for k in 0..SECTIONS {
            if self.on[k] {
                self.active[self.count] = k as u8;
                self.count += 1;
            }
        }
    }

    /// Reaches `a` over `samples` (0: at once).
    fn set(&mut self, a: &Absorption, samples: usize) {
        let glide = samples > 0;
        let n = samples as f32;
        let gain = a.gain as f32;
        self.d_gain = if glide { (gain - self.gain) / n } else { 0.0 };
        if !glide {
            self.gain = gain;
        }
        for (k, s) in a.sections.iter().enumerate() {
            let target = [
                s.b0 as f32,
                s.b1 as f32,
                s.b2 as f32,
                s.a1 as f32,
                s.a2 as f32,
            ];
            let identity = *s == Coeffs::IDENTITY;
            if !self.on[k] && identity {
                continue;
            }
            if !self.on[k] {
                // Coming on: it starts from identity.
                self.c[k] = [1.0, 0.0, 0.0, 0.0, 0.0];
                self.z[k] = [0.0; 2];
                self.on[k] = true;
            }
            if glide {
                for (d, (t, c)) in self.dc[k].iter_mut().zip(target.iter().zip(&self.c[k])) {
                    *d = (t - c) / n;
                }
            } else {
                self.c[k] = target;
                self.dc[k] = [0.0; 5];
            }
            self.off_after[k] = identity;
            if identity && !glide {
                self.on[k] = false;
                self.z[k] = [0.0; 2];
            }
        }
        self.left = samples as u32;
        self.reindex();
    }

    #[inline]
    fn process(&mut self, mut x: f32) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.gain += self.d_gain;
            for &k in &self.active[..self.count] {
                let k = usize::from(k);
                for j in 0..5 {
                    self.c[k][j] += self.dc[k][j];
                }
            }
            if self.left == 0 {
                for k in 0..SECTIONS {
                    if self.on[k] && self.off_after[k] {
                        self.on[k] = false;
                        self.z[k] = [0.0; 2];
                    }
                }
                self.reindex();
            }
        }
        for &k in &self.active[..self.count] {
            let k = usize::from(k);
            let (c, z) = (&self.c[k], &mut self.z[k]);
            let y = c[0] * x + z[0];
            z[0] = c[1] * x - c[3] * y + z[1];
            z[1] = c[2] * x - c[4] * y;
            x = y;
        }
        x * self.gain
    }

    fn reset(&mut self) {
        self.z = [[0.0; 2]; SECTIONS];
        self.on = [false; SECTIONS];
        self.left = 0;
        self.count = 0;
    }
}

/// The long allpasses' motions (deterministic seeds, apart from the main delays').
fn long_wanders() -> [[Wander; 2]; LINES] {
    std::array::from_fn(|i| {
        std::array::from_fn(|k| Wander::new(0x85EB_CA6Bu32.wrapping_mul((2 * i + k) as u32 + 7)))
    })
}

/// A control step's samples per line.
type Lines = [[f32; CONTROL]; LINES];

/// In-place fast Walsh–Hadamard transform over the lines, scaled to be orthonormal, for the whole
/// step at once (a block shorter than it leaves nonsense in the rest).
fn hadamard(v: &mut Lines) {
    let mut h = 1;
    while h < LINES {
        for pair in v.chunks_exact_mut(2 * h) {
            let (a, b) = pair.split_at_mut(h);
            for (a, b) in a.iter_mut().zip(b) {
                for (a, b) in a.iter_mut().zip(b) {
                    (*a, *b) = (*a + *b, *a - *b);
                }
            }
        }
        h *= 2;
    }
    let k = 1.0 / (LINES as f32).sqrt();
    v.iter_mut().flatten().for_each(|x| *x *= k);
}

/// A small deterministic random source (xorshift32).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rng(pub(crate) u32);

impl Rng {
    #[inline]
    pub(crate) fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
}

/// Smoothed random motion: from one random value to the next along a smoothstep, each move
/// lasting 0.6…1.4 of the period. Never a corner, never periodic.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wander {
    seed: u32,
    rng: Rng,
    from: f32,
    to: f32,
    phase: f32,
    pub(crate) step: f32,
    jitter: f32,
}

impl Wander {
    pub(crate) fn new(seed: u32) -> Self {
        let mut rng = Rng(seed.max(1));
        let from = rng.next() * 2.0 - 1.0;
        let to = rng.next() * 2.0 - 1.0;
        let jitter = 1.0 / (0.6 + 0.8 * rng.next());
        Self {
            seed,
            rng,
            from,
            to,
            phase: rng.next(),
            step: 0.0,
            jitter,
        }
    }

    /// Back to where [`Wander::new`] started it (its rate kept): a reset plays as a fresh start.
    pub(crate) fn reset(&mut self) {
        let step = self.step;
        *self = Self::new(self.seed);
        self.step = step;
    }

    #[inline]
    pub(crate) fn next(&mut self) -> f32 {
        self.skip(1.0)
    }

    /// `samples` on at once: the network's 96 motions are read once a control step and glide in
    /// between (a move takes a tenth of a second at the very fastest).
    pub(crate) fn skip(&mut self, samples: f32) -> f32 {
        self.phase += self.step * self.jitter * samples;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.from = self.to;
            self.to = self.rng.next() * 2.0 - 1.0;
            self.jitter = 1.0 / (0.6 + 0.8 * self.rng.next());
        }
        let p = self.phase;
        self.from + (self.to - self.from) * p * p * (3.0 - 2.0 * p)
    }
}

/// The early field's taps, per side: time (0…1 of the span), gain, the side it reads.
#[derive(Debug, Clone, Copy)]
struct EarlyTaps {
    at: [[f32; ER_TAPS]; 2],
    gain: [[f32; ER_TAPS]; 2],
    from: [[usize; ER_TAPS]; 2],
}

impl EarlyTaps {
    /// As a room's image sources: their count grows with the square of the time (so the times
    /// follow the cube root of an even spread), each a little jittered, falling off with
    /// distance, random in sign; the later, the likelier from the other side. Each side's gains sum to unit power.
    fn new() -> Self {
        let mut rng = Rng(0x2545_F491);
        let mut t = Self {
            at: [[0.0; ER_TAPS]; 2],
            gain: [[0.0; ER_TAPS]; 2],
            from: [[0; ER_TAPS]; 2],
        };
        for c in 0..2 {
            let mut power = 0.0;
            for k in 0..ER_TAPS {
                let p = (k as f32 + 0.5 + 0.7 * (rng.next() - 0.5)) / ER_TAPS as f32;
                let at = p.cbrt();
                let sign = if rng.next() < 0.5 { -1.0 } else { 1.0 };
                let g = sign * (0.6 + 0.4 * rng.next()) / (0.25 + at);
                t.at[c][k] = at;
                t.gain[c][k] = g;
                t.from[c][k] = if rng.next() < ER_CROSS.0 + (ER_CROSS.1 - ER_CROSS.0) * at { 1 - c } else { c };
                power += g * g;
            }
            let norm = 1.0 / power.sqrt();
            t.gain[c].iter_mut().for_each(|g| *g *= norm);
        }
        t
    }
}

/// The settings that glide, in one array: the scalars, then each band's freq, mult (1 while off
/// or while its shape is changing, so switching glides) and Q.
const SCALARS: usize = 12;
const SMOOTHED: usize = SCALARS + 3 * DECAY_BANDS;

/// `shapes`: the shape each band is running (a band whose shape is to change glides to nothing
/// first).
fn pack(s: &ReverbSettings, shapes: &[DecayShape; DECAY_BANDS]) -> [f32; SMOOTHED] {
    let mut v = [0.0; SMOOTHED];
    v[..SCALARS].copy_from_slice(&[
        s.predelay_ms,
        s.size,
        s.decay_s,
        s.diffusion,
        s.early,
        s.mod_depth,
        s.mod_rate,
        s.width,
        s.duck_thresh_db,
        s.duck_db,
        s.early_size_ms,
        s.early_send,
    ]);
    for (k, b) in s.bands.iter().enumerate() {
        v[SCALARS + 3 * k] = b.freq;
        // A cut glides its amount here as 1 − amount (1: nothing, as a ×1 band).
        let live = b.on && b.shape == shapes[k];
        v[SCALARS + 3 * k + 1] = match (live, shapes[k].is_cut()) {
            (false, _) => 1.0,
            (true, true) => 0.0,
            (true, false) => b.mult,
        };
        v[SCALARS + 3 * k + 2] = b.q;
    }
    v
}

fn unpack(
    v: &[f32; SMOOTHED],
    s: &ReverbSettings,
    shapes: &[DecayShape; DECAY_BANDS],
) -> ReverbSettings {
    let mut bands = s.bands;
    for (k, b) in bands.iter_mut().enumerate() {
        b.freq = v[SCALARS + 3 * k];
        let slot = v[SCALARS + 3 * k + 1];
        b.q = v[SCALARS + 3 * k + 2];
        b.shape = shapes[k];
        if b.shape.is_cut() {
            b.amount = 1.0 - slot;
            b.mult = 1.0;
            b.on = b.amount > 1e-6;
        } else {
            b.mult = slot;
            b.amount = 1.0;
            // Still sounding while it glides back to nothing.
            b.on = (b.mult - 1.0).abs() > 1e-6;
        }
    }
    ReverbSettings {
        predelay_ms: v[0],
        size: v[1],
        decay_s: v[2],
        diffusion: v[3],
        early: v[4],
        mod_depth: v[5],
        mod_rate: v[6],
        width: v[7],
        duck_thresh_db: v[8],
        duck_db: v[9],
        early_size_ms: v[10],
        early_send: v[11],
        bands,
        // Read from the settings themselves (they never redesign the lines).
        shimmer: 0.0,
        shimmer_pitch: 0.0,
        shimmer_pitch2: 0.0,
        shimmer_blend: 0.0,
        shimmer_detune: 0.0,
        shimmer_low_hz: 0.0,
        shimmer_high_hz: 0.0,
        ..*s
    }
}

/// What the last block did, for the editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbTelemetry {
    /// The deepest ducking, dB (≤ 0).
    pub duck_db: f32,
    /// How frozen the tank is, 0…1.
    pub freeze: f32,
}

impl Default for ReverbTelemetry {
    fn default() -> Self {
        Self {
            duck_db: 0.0,
            freeze: 0.0,
        }
    }
}

pub struct Reverb {
    fs: f32,
    pre: [Delay; 2],
    diff: [[Allpass; 4]; 2],
    early_ap: [[Allpass; 2]; 2],
    taps: EarlyTaps,
    /// The early field's low-passes, per side and group, and their coefficients.
    er_lp: [[f32; 3]; 2],
    er_k: [f32; 3],
    topo: Topology,
    lines: [Delay; LINES],
    reads: [AllpassRead; LINES],
    loop_ap: [[Allpass; 2]; LINES],
    long_ap: [[ModAllpass; 2]; LINES],
    /// The long allpasses' motion.
    long_wander: [[Wander; 2]; LINES],
    filters: [LineFilter; LINES],
    /// The shape each decay band is running.
    shapes: [DecayShape; DECAY_BANDS],
    tone: [BandProcessor; TONE_BANDS],
    smooth: [LinearSmoother; SMOOTHED],
    freeze: LinearSmoother,
    /// The pre-delay's two read heads (samples) and the crossfade between them (0: all on the
    /// first; `None`: not fading).
    pd: [f32; 2],
    pd_fade: Option<f32>,
    pd_step: f32,
    /// The current control step's start and end: the early field's span (samples), each line's
    /// main delay (samples), the ducking gain.
    er: [f32; 2],
    len: [[f32; LINES]; 2],
    /// Each line's long allpasses' lengths, samples (as `len`).
    long_len: [[[f32; 2]; LINES]; 2],
    duck: [f32; 2],
    wander: [Wander; LINES],
    /// Each line's three motions (its main delay's, its long allpasses') at this control step's
    /// start and end.
    motion: [[[f32; 2]; 3]; LINES],
    /// Gains that glide per sample within a control step: start and end, as `er`.
    depth: [f32; 2],
    diff_g: [f32; 2],
    loop_g: [f32; 2],
    early: [f32; 2],
    send: [f32; 2],
    width: [f32; 2],
    env: f32,
    duck_g: f32,
    duck_k: f32,
    phase: usize,
    /// What the absorption was last designed for.
    designed: Option<DesignKey>,
    /// The network's lines: their last designs, those on an older one than `designed` (a bit
    /// each), and the line the next turn starts at.
    last: Box<[Absorption; LINES]>,
    stale: u32,
    next_line: usize,
    #[cfg(test)]
    designs: usize,
    /// The type running, the gain fading it out and in on a change (its step per sample), and
    /// the plate and spring tanks.
    kind: ReverbKind,
    kind_g: f32,
    kind_step: f32,
    plate_tank: PlateTank,
    spring: SpringTank,
    /// The Shimmer type's share (as `er`) and the intervals' glide coefficient.
    shim: [f32; 2],
    shim_glide: f32,
}

impl Reverb {
    /// Sizes every buffer for `fs`. Allocates.
    pub fn new(fs: f32, s: &ReverbSettings) -> Self {
        let ms = |m: f32| (m * 0.001 * fs).ceil() as usize;
        let topo = Topology::new();
        let mut r = Self {
            fs,
            pre: std::array::from_fn(|_| Delay::new(ms(MAX_PREDELAY_MS + MAX_EARLY_MS) + 8)),
            diff: std::array::from_fn(|c| std::array::from_fn(|k| Allpass::new(ms(DIFF_MS[c][k])))),
            early_ap: std::array::from_fn(|c| {
                std::array::from_fn(|k| Allpass::new(ms(ER_AP_MS[c][k])))
            }),
            taps: EarlyTaps::new(),
            er_lp: [[0.0; 3]; 2],
            er_k: ER_WALLS_HZ.map(|f| 1.0 - (-std::f32::consts::TAU * f / fs).exp()),
            topo,
            lines: std::array::from_fn(|i| {
                Delay::new(ms(topo.main_ms[i] * MAX_VOICE_SCALE + MOD_MS * MAX_VOICE_MOD) + 8 + CONTROL)
            }),
            reads: [AllpassRead::default(); LINES],
            loop_ap: std::array::from_fn(|i| {
                std::array::from_fn(|k| Allpass::new(topo.ap_len(i, k, fs)))
            }),
            long_ap: std::array::from_fn(|i| {
                std::array::from_fn(|k| {
                    ModAllpass::new(
                        (topo.long_len_scaled(i, k, 1.0, fs, MAX_VOICE_SCALE)
                            + MOD_MS * MAX_VOICE_MOD * 0.001 * fs)
                            .ceil() as usize
                            + 8,
                    )
                })
            }),
            long_wander: long_wanders(),
            filters: [LineFilter::default(); LINES],
            shapes: [DecayShape::Bell; DECAY_BANDS],
            tone: std::array::from_fn(|_| BandProcessor::new(f64::from(fs), TONE_SMOOTH_MS)),
            smooth: std::array::from_fn(|_| LinearSmoother::new(0.0)),
            freeze: LinearSmoother::new(0.0),
            pd: [0.0; 2],
            pd_fade: None,
            pd_step: 1.0 / (PREDELAY_FADE_MS * 0.001 * fs),
            er: [0.0; 2],
            len: [[0.0; LINES]; 2],
            long_len: [[[0.0; 2]; LINES]; 2],
            duck: [1.0; 2],
            wander: std::array::from_fn(|i| Wander::new(0x9E37_79B9u32.wrapping_mul(i as u32 + 1))),
            motion: [[[0.0; 2]; 3]; LINES],
            depth: [0.0; 2],
            diff_g: [0.0; 2],
            loop_g: [0.0; 2],
            early: [0.0; 2],
            send: [0.0; 2],
            width: [1.0; 2],
            env: 0.0,
            duck_g: 1.0,
            duck_k: 1.0 - (-1.0 / (0.003 * fs)).exp(),
            phase: 0,
            designed: None,
            last: Box::new([Absorption { gain: 0.0, sections: [Coeffs::IDENTITY; SECTIONS] }; LINES]),
            stale: 0,
            next_line: 0,
            #[cfg(test)]
            designs: 0,
            kind: s.kind,
            kind_g: 1.0,
            kind_step: 1.0 / (KIND_FADE_MS * 0.001 * fs),
            plate_tank: PlateTank::new(fs),
            spring: SpringTank::new(fs),
            shim: [0.0; 2],
            shim_glide: 1.0 - (-(CONTROL as f32) / (SHIM_GLIDE_MS * 0.001 * fs)).exp(),
        };
        let control_rate = fs / CONTROL as f32;
        for (k, sm) in r.smooth.iter_mut().enumerate() {
            sm.set_ramp(control_rate, if k == 1 { SIZE_GLIDE_MS } else { GLIDE_MS });
        }
        r.freeze.set_ramp(fs, FREEZE_MS);
        r.reset(s);
        r
    }

    pub fn sample_rate(&self) -> f32 {
        self.fs
    }

    /// Silences every line and jumps to `s`.
    pub fn reset(&mut self, s: &ReverbSettings) {
        for d in self.pre.iter_mut().chain(self.lines.iter_mut()) {
            d.reset();
        }
        for a in self
            .diff
            .iter_mut()
            .flatten()
            .chain(self.early_ap.iter_mut().flatten())
            .chain(self.loop_ap.iter_mut().flatten())
        {
            a.line.reset();
        }
        for a in self.long_ap.iter_mut().flatten() {
            a.reset();
        }
        for f in &mut self.filters {
            f.reset();
        }
        self.er_lp = [[0.0; 3]; 2];
        self.reads = [AllpassRead::default(); LINES];
        for (p, b) in self.tone.iter_mut().zip(&s.eq) {
            p.reset(b);
        }
        self.shapes = std::array::from_fn(|k| s.bands[k].shape);
        for (sm, v) in self.smooth.iter_mut().zip(pack(s, &self.shapes)) {
            sm.reset(v);
        }
        self.freeze.reset(if s.freeze { 1.0 } else { 0.0 });
        self.wander =
            std::array::from_fn(|i| Wander::new(0x9E37_79B9u32.wrapping_mul(i as u32 + 1)));
        self.long_wander = long_wanders();
        self.env = 0.0;
        self.phase = 0;
        self.duck_g = 1.0;
        self.designed = None;
        self.kind = s.kind;
        self.kind_g = 1.0;
        self.reset_tanks();
        self.control(s, true);
        self.control(s, true);
    }

    /// Silences every tank (the network's lines, the plate, the spring), as a type change does
    /// while faded out.
    fn reset_tanks(&mut self) {
        for d in &mut self.lines {
            d.reset();
        }
        for a in self.loop_ap.iter_mut().flatten() {
            a.line.reset();
        }
        for a in self.long_ap.iter_mut().flatten() {
            a.reset();
        }
        for f in &mut self.filters {
            f.reset();
        }
        self.reads = [AllpassRead::default(); LINES];
        self.plate_tank.reset();
        self.spring.reset();
    }

    /// Moves to the next control step: glides the settings, designs what moved, and sets each
    /// glide's start and end.
    #[allow(clippy::needless_range_loop)] // the lines' parallel arrays, by line
    fn control(&mut self, s: &ReverbSettings, jump: bool) {
        if jump {
            self.shapes = std::array::from_fn(|k| s.bands[k].shape);
        }
        for (sm, v) in self.smooth.iter_mut().zip(pack(s, &self.shapes)) {
            sm.set_target(v);
            if jump {
                sm.reset(v);
            } else {
                sm.next_value();
            }
        }
        // A band changing shape has glided to nothing: it takes its new shape and glides back.
        for k in 0..DECAY_BANDS {
            let mult = &self.smooth[SCALARS + 3 * k + 1];
            if self.shapes[k] != s.bands[k].shape && (mult.current() - 1.0).abs() < 1e-6 {
                self.shapes[k] = s.bands[k].shape;
            }
        }
        let v: [f32; SMOOTHED] = std::array::from_fn(|k| self.smooth[k].current());
        let g = unpack(&v, s, &self.shapes);
        let fs = self.fs;
        let freeze = self.freeze.current();
        let pd = (s.predelay_ms.clamp(0.0, MAX_PREDELAY_MS) * 0.001 * fs).max(1.0);
        if jump {
            self.pd = [pd; 2];
            self.pd_fade = None;
        } else if self.pd_fade.is_none() && (pd - self.pd[0]).abs() > 0.25 {
            self.pd[1] = pd;
            self.pd_fade = Some(0.0);
        }
        self.er[0] = self.er[1];
        let v = self.kind.voicing();
        self.er[1] = (g.early_size_ms * v.early).clamp(1.0, MAX_EARLY_MS) * 0.001 * fs;
        for i in 0..LINES {
            self.len[0][i] = self.len[1][i];
            self.len[1][i] = self.topo.main_len_scaled(i, g.size, fs, v.scale);
            self.long_len[0][i] = self.long_len[1][i];
            for k in 0..2 {
                self.long_len[1][i][k] = self.topo.long_len_scaled(i, k, g.size, fs, v.scale);
            }
        }
        if jump {
            self.er[0] = self.er[1];
            self.len[0] = self.len[1];
            self.long_len[0] = self.long_len[1];
        }
        // The absorption: designed again only when what it is made of moves (until 2027-01-01 when
        // any dial glided, the ducking's too, at twice the time a control step has: dropouts while
        // one turned).
        let key = DesignKey { size: g.size, decay_s: g.decay_s, bands: g.bands, freeze, kind: self.kind };
        let before = self.designed.replace(key);
        if before != Some(key) {
            #[cfg(test)]
            {
                self.designs += 1;
            }
            let pts = CheckPoints::new(&g, f64::from(fs));
            let design = |len: f32| {
                design_checked(f64::from(len), &g, f64::from(fs), f64::from(freeze), &pts, None)
            };
            match self.kind {
                ReverbKind::Plate | ReverbKind::Shimmer => {
                    self.plate_tank.size(g.size);
                    for h in 0..2 {
                        let a = design(self.plate_tank.half_len(h));
                        self.plate_tank.filt[h].set(&a, if jump { 0 } else { CONTROL });
                    }
                }
                ReverbKind::Spring => {
                    self.spring.size(g.size);
                    for c in 0..2 {
                        let a = design(self.spring.loop_len(c));
                        self.spring.filt[c].set(&a, if jump { 0 } else { CONTROL });
                    }
                }
                _ => {
                    // While the bands stand still (DECAY, SIZE, Freeze) the lines take turns below.
                    // A band that moves moves them all at once: reached over more steps, a fast
                    // turn of its frequency passes through filters that boost (the gates hear it).
                    let turns = !jump && before.is_some_and(|b| b.bands == key.bands && b.kind == key.kind);
                    if turns {
                        self.stale = u32::MAX;
                    } else {
                        // The bands that stood still keep their sections, if nothing else moved.
                        let moved = before
                            .filter(|b| self.stale == 0 && DesignKey { bands: key.bands, ..*b } == key)
                            .map(|b| std::array::from_fn(|k| b.bands[k] != key.bands[k]));
                        for i in 0..LINES {
                            let len = self.topo.line_len_scaled(i, g.size, fs, v.scale);
                            let last = moved.as_ref().map(|m| (&self.last[i], m));
                            let a = design_checked(f64::from(len), &g, f64::from(fs), f64::from(freeze), &pts, last);
                            self.filters[i].set(&a, if jump { 0 } else { CONTROL });
                            self.last[i] = a;
                        }
                        self.stale = 0;
                    }
                }
            }
        }
        if self.stale != 0 && self.kind.network() {
            let pts = CheckPoints::new(&g, f64::from(fs));
            for _ in 0..TURN_LINES {
                let i = self.next_line;
                self.next_line = (i + 1) % LINES;
                if self.stale & (1 << i) != 0 {
                    self.stale &= !(1 << i);
                    let len = self.topo.line_len_scaled(i, g.size, fs, v.scale);
                    let a = design_checked(f64::from(len), &g, f64::from(fs), f64::from(freeze), &pts, None);
                    // Until its next turn comes.
                    self.filters[i].set(&a, CONTROL * LINES / TURN_LINES);
                    self.last[i] = a;
                }
            }
        }
        let step = g.mod_rate.max(0.01) / fs;
        for w in self.wander.iter_mut().chain(self.long_wander.iter_mut().flatten()) {
            w.step = step;
        }
        for (i, m) in self.motion.iter_mut().enumerate() {
            let [a, b] = &mut self.long_wander[i];
            for (m, w) in m.iter_mut().zip([&mut self.wander[i], a, b]) {
                *m = [m[1], w.skip(CONTROL as f32)];
            }
        }
        // Shimmer: the intervals gliding, the voices' weights and the range.
        self.plate_tank
            .shimmer_control(s, fs, if jump { 1.0 } else { self.shim_glide });
        let d = g.diffusion.clamp(0.0, 1.0);
        let next = [
            g.mod_depth * v.modulation * (MOD_MS * 0.001 * fs).min(0.2 * self.len[1][0]),
            (d * DIFF_MAX * v.diffusion).min(0.8),
            (0.3 + 0.35 * d + v.loop_g).min(0.75),
            g.early,
            g.early_send.clamp(0.0, 1.0),
            g.width,
            if self.kind == ReverbKind::Shimmer {
                (SHIM_SHARE_MAX * s.shimmer.clamp(0.0, 1.0)).sqrt()
            } else {
                0.0
            },
        ];
        for (v, n) in [
            &mut self.depth,
            &mut self.diff_g,
            &mut self.loop_g,
            &mut self.early,
            &mut self.send,
            &mut self.width,
            &mut self.shim,
        ]
        .into_iter()
        .zip(next)
        {
            v[0] = if jump { n } else { v[1] };
            v[1] = n;
        }
        // Ducking: the input's envelope against the threshold, 1 dB per dB, at most the depth.
        self.duck[0] = self.duck[1];
        let over = crate::gain_to_db(self.env.max(1e-9)) - g.duck_thresh_db;
        self.duck[1] = crate::db_to_gain(-over.clamp(0.0, g.duck_db.max(0.0)));
        if jump {
            self.duck[0] = self.duck[1];
        }
    }

    /// The network's longest block, samples: at most a control step, and shorter than its shortest
    /// main delay (so what a block reads was written before it).
    fn network_block(&self) -> usize {
        let shortest = |k: usize| self.len[k].iter().copied().fold(f32::MAX, f32::min);
        let reach = shortest(0).min(shortest(1)) - self.depth[0].max(self.depth[1]) - 4.0;
        (reach as usize).clamp(1, CONTROL)
    }

    /// `n` samples (at most [`Self::network_block`]) of the 32-line network from the control step's
    /// sample `from` on: each line's main delay (modulated), then its allpasses; the mix; the
    /// absorption; the input; the outputs, read inside the lines. Line by line, not sample by
    /// sample: a line's memory is touched once a block, and the mix runs over the block's samples
    /// side by side.
    #[allow(clippy::needless_range_loop)] // the lines' parallel arrays, by line
    fn network(&mut self, into: &[[f32; 2]; CONTROL], from: usize, n: usize, out: &mut [[f32; 2]; CONTROL]) {
        let n = n.min(CONTROL);
        let t: [f32; CONTROL] = std::array::from_fn(|j| (from + j) as f32 / CONTROL as f32);
        let glide = |a: [f32; 2]| -> [f32; CONTROL] { std::array::from_fn(|j| a[0] + (a[1] - a[0]) * t[j]) };
        let (depth, loop_g) = (glide(self.depth), glide(self.loop_g));
        let mut v: Lines = [[0.0; CONTROL]; LINES];
        for i in 0..LINES {
            let len = glide([self.len[0][i], self.len[1][i]]);
            let d = &mut v[i][..n];
            let m = glide(self.motion[i][0]);
            let (at, a) = AllpassRead::places(&std::array::from_fn(|j| len[j] - 1.0 + depth[j] * m[j]));
            for (j, d) in d.iter_mut().enumerate() {
                *d = self.reads[i].read_place(&self.lines[i], j, at[j] as usize, a[j]);
            }
            // The long allpasses, alternating in sign by line (as Zita-rev1's), each wandering
            // by its own motion as far as the main delay does (at most a quarter of its length).
            let sign = if i & 1 == 0 { 1.0 } else { -1.0 };
            for k in 0..2 {
                let base = glide([self.long_len[0][i][k], self.long_len[1][i][k]]);
                let m = glide(self.motion[i][k + 1]);
                let (at, a) = AllpassRead::places(&std::array::from_fn(|j| base[j] + depth[j].min(0.25 * base[j]) * m[j] - 1.0));
                for (j, d) in d.iter_mut().enumerate() {
                    *d = self.long_ap[i][k].process(*d, sign * LONG_G, at[j] as usize, a[j]);
                }
            }
            let [a, b] = &mut self.loop_ap[i];
            for (d, g) in d.iter_mut().zip(loop_g) {
                *d = b.process(a.process(*d, g), -g) * self.topo.mix_sign[i];
            }
        }
        hadamard(&mut v);
        *out = [[0.0; 2]; CONTROL];
        for i in 0..LINES {
            let line = &mut self.lines[i];
            let start = line.pos;
            for (&h, x) in v[self.topo.mix_perm[i]][..n].iter().zip(into) {
                line.write(self.filters[i].process(h) + self.topo.in_sign[i] * x[i & 1]);
            }
            let len = glide([self.len[0][i], self.len[1][i]]);
            for c in 0..2 {
                let (g, at) = (self.topo.out[c][i], self.topo.out_at[c][i]);
                for (j, o) in out[..n].iter_mut().enumerate() {
                    let d = len[j] * at;
                    let k = d as usize;
                    let (a, b) = (line.tap_from(start, j, k), line.tap_from(start, j, k + 1));
                    o[c] += g * (a + (b - a) * (d - k as f32));
                }
            }
        }
    }

    /// Writes the reverb of `input` (one or two channels) into `wet` (as many). Never allocates.
    #[allow(clippy::needless_range_loop)] // the lines' parallel arrays, by line
    pub fn process(
        &mut self,
        input: [&[f32]; 2],
        wet: [&mut [f32]; 2],
        stereo: bool,
        s: &ReverbSettings,
    ) -> ReverbTelemetry {
        let [wl, wr] = wet;
        let n = input[0].len().min(wl.len()).min(if stereo {
            input[1].len().min(wr.len())
        } else {
            usize::MAX
        });
        self.freeze.set_target(if s.freeze { 1.0 } else { 0.0 });
        let fs = self.fs;
        let att = 1.0 - (-1.0 / (DUCK_ATTACK_MS * 0.001 * fs)).exp();
        let rel = 1.0 - (-1.0 / (s.duck_release_ms.max(1.0) * 0.001 * fs)).exp();
        let mut tel = ReverbTelemetry::default();
        let mut from = 0;
        while from < n {
            if self.phase == CONTROL {
                self.phase = 0;
                self.control(s, false);
            }
            // A stretch: to the control step's end at most, a sample at a time during a type change.
            let count = if self.kind != s.kind || self.kind_g < 1.0 {
                1
            } else {
                (n - from).min(CONTROL - self.phase).min(self.network_block())
            };
            let first = self.phase;
            let mut early_out = [[0.0f32; 2]; CONTROL];
            let mut into_tank = [[0.0f32; 2]; CONTROL];
            let mut raw = [[0.0f32; 2]; CONTROL];
            for j in 0..count {
                let t = self.phase as f32 / CONTROL as f32;
                self.phase += 1;
                let lerp = |a: [f32; 2]| a[0] + (a[1] - a[0]) * t;
                let xl = input[0][from + j];
                let xr = if stereo { input[1][from + j] } else { xl };
                let level = xl.abs().max(xr.abs());
                self.env += (level - self.env) * if level > self.env { att } else { rel };
                let feed = 1.0 - self.freeze.next_value();
                self.pre[0].write(xl);
                self.pre[1].write(xr);
                // The pre-delay's heads: one, or two crossfading (raised cosine).
                let (heads, fade) = match self.pd_fade {
                    Some(f) => {
                        let next = f + self.pd_step;
                        if next >= 1.0 {
                            self.pd[0] = self.pd[1];
                            self.pd_fade = None;
                        } else {
                            self.pd_fade = Some(next);
                        }
                        (2, 0.5 - 0.5 * (std::f32::consts::PI * f).cos())
                    }
                    None => (1, 0.0),
                };
                let er = lerp(self.er);
                let (diff_g, early_lv, send) = (lerp(self.diff_g), lerp(self.early), lerp(self.send));
                // The early field and the diffused input to the tank, per side.
                let mut early = [0.0f32; 2];
                let mut into = [0.0f32; 2];
                let mut into_raw = [0.0f32; 2];
                let sides = if stereo { 2 } else { 1 };
                let needs_early =
                    self.early[0].max(self.early[1]) > 0.0 || self.send[0].max(self.send[1]) > 0.0;
                for c in 0..sides {
                    let mut x = 0.0;
                    let mut e = 0.0;
                    let mut walls = [0.0f32; 3];
                    for h in 0..heads {
                        let w = if heads == 1 {
                            1.0
                        } else if h == 0 {
                            1.0 - fade
                        } else {
                            fade
                        };
                        let pd = self.pd[h];
                        if needs_early {
                            for k in 0..ER_TAPS {
                                let src = if stereo { self.taps.from[c][k] } else { 0 };
                                walls[k * 3 / ER_TAPS] += w * self.taps.gain[c][k]
                                    * self.pre[src].read_linear(pd + self.taps.at[c][k] * er);
                            }
                        }
                        x += w * self.pre[c].read(pd);
                    }
                    if needs_early {
                        for ((z, x), k) in self.er_lp[c].iter_mut().zip(walls).zip(self.er_k) {
                            *z += (x - *z) * k;
                            e += *z;
                        }
                        let g = 0.25 + 0.4 * (diff_g / DIFF_MAX);
                        for a in &mut self.early_ap[c] {
                            e = a.process(e, g);
                        }
                    }
                    x *= feed;
                    e *= feed;
                    into_raw[c] = x;
                    for a in &mut self.diff[c] {
                        x = a.process(x, diff_g);
                    }
                    early[c] = e * early_lv;
                    into[c] =
                        (x * (1.0 - 0.5 * send) + e * send) * IN_GAIN * (16.0 / LINES as f32).sqrt();
                }
                if !stereo {
                    early[1] = early[0];
                    into[1] = into[0];
                    into_raw[1] = into_raw[0];
                }
                (early_out[j], into_tank[j], raw[j]) = (early, into, into_raw);
                }
                // A type change: the tank fades out, the new one starts silent and fades in.
                if self.kind != s.kind {
                    self.kind_g -= self.kind_step;
                    if self.kind_g <= 0.0 {
                        self.kind_g = 0.0;
                        self.kind = s.kind;
                        self.reset_tanks();
                        self.designed = None;
                    }
                } else if self.kind_g < 1.0 {
                    self.kind_g = (self.kind_g + self.kind_step).min(1.0);
            }
            let mut tank = [[0.0f32; 2]; CONTROL];
            if self.kind.network() {
                self.network(&into_tank, first, count, &mut tank);
                let g = self.kind.voicing().gain;
                tank.iter_mut().flatten().for_each(|v| *v *= g);
            }
            for j in 0..count {
                let t = (first + j) as f32 / CONTROL as f32;
                let lerp = |a: [f32; 2]| a[0] + (a[1] - a[0]) * t;
                let (depth, diff_g, width) = (lerp(self.depth), lerp(self.diff_g), lerp(self.width));
                let (early, into_raw) = (early_out[j], raw[j]);
                let share = lerp(self.shim);
                let (ol, or) = match self.kind {
                    ReverbKind::Plate | ReverbKind::Shimmer => {
                        // MODULATION's default (30 %) is Dattorro's own excursion: his tank relies on it
                        // to smear the echo of its modulated allpasses (at a third of it the tail
                        // repeated at the 908-sample one, periodicity 0.16).
                        let m = depth / (MOD_MS * 0.001 * fs).max(1e-3) / 0.3;
                        // Fed the input before the room's diffusers (through them as well, the tail turned
                        // dense in 35 ms instead of 340 but peaky, 0.33 % against 0.044 %).
                        let p = self.plate_tank.process(
                            if stereo { (into_raw[0] + into_raw[1]) / 2.0 } else { into_raw[0] },
                            diff_g / DIFF_MAX,
                            m,
                            s.mod_rate,
                            fs,
                            share,
                        );
                        (p[0] * PLATE_OUT / OUT_GAIN, p[1] * PLATE_OUT / OUT_GAIN)
                    }
                    ReverbKind::Spring => {
                        let sway = depth * SPRING_MOD_MS / MOD_MS;
                        let p = self.spring.process(into_raw, sway, s.mod_rate.max(0.01) / fs);
                        (p[0] * SPRING_OUT / OUT_GAIN, p[1] * SPRING_OUT / OUT_GAIN)
                    }
                    _ => (tank[j][0], tank[j][1]),
                };
                let (ol, or) = (ol * self.kind_g, or * self.kind_g);
                let mut l = ol * OUT_GAIN + early[0];
                let mut r = or * OUT_GAIN + early[1];
                if stereo {
                    let m = 0.5 * (l + r);
                    let side = 0.5 * (l - r) * width;
                    l = m + side;
                    r = m - side;
                }
                // The ducking gain through a 3 ms one-pole, so its ramps have no corners.
                self.duck_g += (lerp(self.duck) - self.duck_g) * self.duck_k;
                let duck = self.duck_g;
                tel.duck_db = tel.duck_db.min(crate::gain_to_db(duck));
                wl[from + j] = l * duck;
                if stereo {
                    wr[from + j] = r * duck;
                }
            }
            from += count;
        }
        // The tone EQ: the same on both sides, so it commutes with the width.
        for (p, b) in self.tone.iter_mut().zip(&s.eq) {
            p.set_target(&BandSettings {
                placement: crate::eq::Placement::Stereo,
                dynamics: crate::eq::Dynamics::default(),
                ..*b
            });
            if stereo {
                p.process(&mut [&mut wl[..n], &mut wr[..n]]);
            } else {
                p.process(&mut [&mut wl[..n]]);
            }
        }
        tel.freeze = self.freeze.current();
        tel
    }
}

// ---- Plate and spring ----------------------------------------------------------------------------

/// The plate's size: Dattorro's delays times this at SIZE 0 and 100 %.
const PLATE_SCALE: (f32, f32) = (0.5, 1.5);
/// The plate's first decay diffusion: Dattorro's 0.70 rang at its modulated allpasses' length
/// (periodicity 0.09 with his modulation); 0.55 rang more (its first echo is stronger), 0.85
/// built slower; at 0.80, 0.064 (room: 0.028).
const PLATE_DD1: f32 = 0.80;
/// The Shimmer type's grain windows per half and voice, s (all different, so no two voices'
/// grains line up).
const SHIM_GRAIN_S: [[f32; 2]; 2] = [[0.093, 0.083], [0.107, 0.097]];
/// The plate's modulation at the most (a factor on Dattorro's excursion).
const PLATE_MOD_MAX: f32 = 2.0;

/// Jon Dattorro's plate (`crate::shimmer` has his constants), its damping and decay replaced by
/// the decay EQ's absorption designed for each half of the tank, so every type obeys the same
/// decay curve.
struct PlateTank {
    base: f32,
    k: f32,
    diff: [PAllpass; 4],
    ap1: [PAllpass; 2],
    d1: [PLine; 2],
    ap2: [PAllpass; 2],
    d2: [PLine; 2],
    filt: [LineFilter; 2],
    lfo: f32,
    cross: [f32; 2],
    /// Shimmer: per half, the two voices' shifters; the intervals as ratios (gliding) and the
    /// voices' weights; per half, the range's low cut and high cut states; their coefficients;
    /// the sides' spread as a ratio.
    shift: [[Shifter; 2]; 2],
    /// The input's own two voices (the octave from the first moment, not only after passes).
    in_shift: [Shifter; 2],
    in_range: [f32; 3],
    ratio: [f32; 2],
    weight: [f32; 2],
    range: [[f32; 3]; 2],
    range_k: (f32, f32),
    spread: f32,
}

impl PlateTank {
    /// The Shimmer type's settings, once a control step: the intervals glide by `glide`.
    fn shimmer_control(&mut self, s: &ReverbSettings, fs: f32, glide: f32) {
        let blend = s.shimmer_blend.clamp(0.0, 1.0);
        for (v, (st, w)) in [(s.shimmer_pitch, 1.0 - blend), (s.shimmer_pitch2, blend)]
            .into_iter()
            .enumerate()
        {
            let st = st.clamp(-24.0, 24.0);
            let to = (st / 12.0).exp2();
            self.ratio[v] += (to - self.ratio[v]) * glide;
            // Within two semitones of unison a voice fades out: unshifted, it lands on the tank's
            // own resonances (a held note built up).
            self.weight[v] = w.sqrt() * (st.abs() / 2.0).min(1.0);
        }
        let lo = s.shimmer_low_hz.clamp(SHIM_RANGE_HZ.0, SHIM_RANGE_HZ.1);
        let hi = s
            .shimmer_high_hz
            .clamp(SHIM_RANGE_HZ.0, SHIM_RANGE_HZ.1)
            .min(0.45 * fs);
        let k = |f: f32| 1.0 - (-std::f32::consts::TAU * f / fs).exp();
        self.range_k = (k(lo), k(hi));
        self.spread = (s.shimmer_detune.clamp(0.0, 100.0) / 1200.0).exp2();
    }

    fn new(fs: f32) -> Self {
        let base = fs / DATTORRO_FS;
        let km = base * PLATE_SCALE.1;
        let exc = EXCURSION * km * PLATE_MOD_MAX;
        let mut t = Self {
            base,
            k: base,
            diff: IN_DIFF.map(|(len, _)| PAllpass::new(len * km, 0.0)),
            ap1: [
                PAllpass::new(PTANK[0][0] * km, exc),
                PAllpass::new(PTANK[1][0] * km, exc),
            ],
            d1: [
                PLine::new((PTANK[0][1] * km) as usize + 2),
                PLine::new((PTANK[1][1] * km) as usize + 2),
            ],
            ap2: [
                PAllpass::new(PTANK[0][2] * km, exc),
                PAllpass::new(PTANK[1][2] * km, exc),
            ],
            d2: [
                PLine::new((PTANK[0][3] * km) as usize + 2),
                PLine::new((PTANK[1][3] * km) as usize + 2),
            ],
            filt: [LineFilter::default(); 2],
            lfo: 0.0,
            cross: [0.0; 2],
            shift: std::array::from_fn(|h| {
                std::array::from_fn(|v| Shifter::new(fs, SHIM_GRAIN_S[h][v]))
            }),
            in_shift: [Shifter::new(fs, 0.089), Shifter::new(fs, 0.101)],
            in_range: [0.0; 3],
            ratio: [2.0; 2],
            weight: [1.0, 0.0],
            range: [[0.0; 3]; 2],
            range_k: (0.0, 1.0),
            spread: 1.0,
        };
        t.size(0.5);
        t
    }

    fn reset(&mut self) {
        for a in self
            .diff
            .iter_mut()
            .chain(self.ap1.iter_mut())
            .chain(self.ap2.iter_mut())
        {
            a.line.reset();
        }
        for l in self.d1.iter_mut().chain(self.d2.iter_mut()) {
            l.reset();
        }
        for f in &mut self.filt {
            f.reset();
        }
        self.lfo = 0.0;
        self.cross = [0.0; 2];
        for sh in self
            .shift
            .iter_mut()
            .flatten()
            .chain(self.in_shift.iter_mut())
        {
            sh.reset();
        }
        self.in_range = [0.0; 3];
        self.range = [[0.0; 3]; 2];
    }

    /// Scales the delays for SIZE (0…1).
    fn size(&mut self, size: f32) {
        self.k =
            self.base * (PLATE_SCALE.0 + (PLATE_SCALE.1 - PLATE_SCALE.0) * size.clamp(0.0, 1.0));
        let k = self.k;
        for (a, &(len, _)) in self.diff.iter_mut().zip(&IN_DIFF) {
            a.len = len * k;
        }
        for ((a1, a2), lens) in self.ap1.iter_mut().zip(self.ap2.iter_mut()).zip(&PTANK) {
            a1.len = lens[0] * k;
            a2.len = lens[2] * k;
        }
    }

    /// A half of the tank, samples (what its absorption is designed for).
    fn half_len(&self, h: usize) -> f32 {
        PTANK[h].iter().sum::<f32>() * self.k
    }

    /// One (mono) sample in; left and right out. `diffusion` 0…1, `modulation` 0…~2; `share`:
    /// sin θ of the crossing that is shifted (0: a plate).
    #[allow(clippy::too_many_arguments)]
    fn process(
        &mut self,
        x: f32,
        diffusion: f32,
        modulation: f32,
        rate: f32,
        fs: f32,
        share: f32,
    ) -> [f32; 2] {
        let k = self.k;
        let gd = 0.5 + 0.5 * diffusion.clamp(0.0, 1.0);
        let mut u = x;
        // Shimmer: the input itself shifted as it comes in (equal power with it as it is), so the
        // interval sounds at once; the passes round the tank carry it further.
        if share > 0.0 {
            let mut y = 0.0;
            for v in 0..2 {
                if self.weight[v] > 0.0 {
                    y += self.weight[v] * self.in_shift[v].process(x, self.ratio[v]);
                }
            }
            let r = &mut self.in_range;
            r[0] += (y - r[0]) * self.range_k.0;
            let y = y - r[0];
            r[1] += (y - r[1]) * self.range_k.1;
            r[2] += (r[1] - r[2]) * self.range_k.1;
            let keep = (1.0 - share * share).max(0.0).sqrt();
            u = keep * x + share * r[2] * SHIM_IN_GAIN;
        }
        for (a, &(_, g)) in self.diff.iter_mut().zip(&IN_DIFF) {
            u = a.process(u, g * gd, 0.0);
        }
        self.lfo = (self.lfo + rate.max(0.01) / fs).fract();
        let lfo = (std::f32::consts::TAU * self.lfo).sin();
        let exc = EXCURSION * k * modulation.clamp(0.0, PLATE_MOD_MAX);
        let mut out = [0.0f32; 2];
        let keep = (1.0 - share * share).max(0.0).sqrt();
        for h in 0..2 {
            let c = self.cross[1 - h];
            // Shimmer: part of what crosses comes over shifted (two voices, this half a few cents
            // up or down), bounded by the range; equal power with what crosses as it is.
            let c = if share > 0.0 {
                let spread = if h == 0 {
                    self.spread
                } else {
                    1.0 / self.spread
                };
                let mut y = 0.0;
                for v in 0..2 {
                    if self.weight[v] > 0.0 {
                        y += self.weight[v] * self.shift[h][v].process(c, self.ratio[v] * spread);
                    }
                }
                let r = &mut self.range[h];
                r[0] += (y - r[0]) * self.range_k.0;
                let y = y - r[0];
                // The high cut twice (12 dB/oct): once, at AMOUNT 100 % a third of a late tail sat
                // over 6 kHz.
                r[1] += (y - r[1]) * self.range_k.1;
                r[2] += (r[1] - r[2]) * self.range_k.1;
                keep * c + share * r[2]
            } else {
                c
            };
            let v = u + c;
            let v = self.ap1[h].process(v, -PLATE_DD1, exc * if h == 0 { lfo } else { -lfo });
            self.d1[h].write(v);
            let t = self.filt[h].process(self.d1[h].at((PTANK[h][1] * k) as usize));
            let lfo2 = (std::f32::consts::TAU * (self.lfo + 0.25 + 0.37 * h as f32)).sin();
            let t = self.ap2[h].process(t, PDECAY_DIFF.1, 0.7 * exc * lfo2);
            self.d2[h].write(t);
            out[h] = self.d2[h].at((PTANK[h][3] * k) as usize);
        }
        self.cross = out;
        let node = |n: usize, d: f32| -> f32 {
            let d = (d * k) as usize;
            match n {
                0 => self.d1[0].at(d),
                1 => self.ap2[0].line.at(d),
                2 => self.d2[0].at(d),
                3 => self.d1[1].at(d),
                4 => self.ap2[1].line.at(d),
                _ => self.d2[1].at(d),
            }
        };
        let mut y = [0.0f32; 2];
        for (side, taps) in PTAPS.iter().enumerate() {
            y[side] = 0.6
                * taps
                    .iter()
                    .map(|&(n, d, sign)| sign * node(n, d))
                    .sum::<f32>();
        }
        y
    }
}

/// The spring's dispersion: this many stretched allpasses, their coefficient (negative: the
/// highs arrive first and the lows after, the falling "pew" of a spring), and the frequency their
/// stretch is set by (the chirps live under it; a lowpass at it keeps what is over it out).
const SPRING_STAGES: usize = 40;
const SPRING_A: f32 = -0.62;
const SPRING_FC: f32 = 4400.0;
/// The two springs' delays (left, right), ms at SIZE 50 %, and the factor at SIZE 0 and 100 %.
const SPRING_MS: [f32; 2] = [38.0, 44.3];
const SPRING_SCALE: (f32, f32) = (0.6, 1.6);
/// How much of the other side's input drives a spring (a real tank has one driver for all of them;
/// a hard-panned sound was heard on its own side only until 2026-12-31).
const SPRING_CROSS: f32 = 0.35;
/// The springs' sway at MODULATION 100 %, ms.
const SPRING_MOD_MS: f32 = 0.5;

/// A spring tank (after Välimäki, Parker & Abel, "Parametric Spring Reverberation Effect",
/// JAES 2010, simplified): per side, a loop of a cascade of stretched allpasses
/// (a + z⁻ᴷ)/(1 + a·z⁻ᴷ), a delay, a lowpass and the decay EQ's absorption.
struct SpringTank {
    fs: f32,
    k: usize,
    /// Per side: each stage's last K inputs and outputs (stage-major), the shared position.
    xs: [Vec<f32>; 2],
    ys: [Vec<f32>; 2],
    pos: usize,
    delay: [PLine; 2],
    len: [f32; 2],
    sway: [Wander; 2],
    lp: [f32; 5],
    lp_z: [[f32; 2]; 2],
    dc: [f32; 2],
    filt: [LineFilter; 2],
    fb: [f32; 2],
}

impl SpringTank {
    fn new(fs: f32) -> Self {
        let k = ((fs / (2.0 * SPRING_FC)).round() as usize).max(1);
        let max = SPRING_MS.map(|ms| ((ms * SPRING_SCALE.1 + SPRING_MOD_MS) * 0.001 * fs) as usize + 6);
        // Butterworth lowpass at the chirps' top.
        let w = std::f32::consts::TAU * SPRING_FC / fs;
        let (sn, cs) = w.sin_cos();
        let alpha = sn / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        let b = (1.0 - cs) / 2.0 / a0;
        let mut t = Self {
            fs,
            k,
            xs: [vec![0.0; SPRING_STAGES * k], vec![0.0; SPRING_STAGES * k]],
            ys: [vec![0.0; SPRING_STAGES * k], vec![0.0; SPRING_STAGES * k]],
            pos: 0,
            delay: [PLine::new(max[0]), PLine::new(max[1])],
            len: [0.0; 2],
            sway: [Wander::new(0x1F83_D9AB), Wander::new(0x5BE0_CD19)],
            lp: [b, 2.0 * b, b, -2.0 * cs / a0, (1.0 - alpha) / a0],
            lp_z: [[0.0; 2]; 2],
            dc: [0.0; 2],
            filt: [LineFilter::default(); 2],
            fb: [0.0; 2],
        };
        t.size(0.5);
        t
    }

    fn reset(&mut self) {
        for v in self.xs.iter_mut().chain(self.ys.iter_mut()) {
            v.fill(0.0);
        }
        self.pos = 0;
        for d in &mut self.delay {
            d.reset();
        }
        self.sway.iter_mut().for_each(Wander::reset);
        self.lp_z = [[0.0; 2]; 2];
        self.dc = [0.0; 2];
        for f in &mut self.filt {
            f.reset();
        }
        self.fb = [0.0; 2];
    }

    fn size(&mut self, size: f32) {
        let f = SPRING_SCALE.0 + (SPRING_SCALE.1 - SPRING_SCALE.0) * size.clamp(0.0, 1.0);
        self.len = SPRING_MS.map(|ms| ms * f * 0.001 * self.fs);
    }

    /// A side's loop, samples: its delay and the cascade's group delay at 1.5 kHz
    /// (K(1 − a²)/(1 + 2a·cos Kω + a²) a stage). Measured: at 500 Hz the T60 came out 15 % short,
    /// with no cascade delay at all 10 % long.
    fn loop_len(&self, c: usize) -> f32 {
        let (a, k) = (SPRING_A, self.k as f32);
        let kw = k * std::f32::consts::TAU * 1500.0 / self.fs;
        let stage = k * (1.0 - a * a) / (1.0 + 2.0 * a * kw.cos() + a * a);
        self.len[c] + SPRING_STAGES as f32 * stage
    }

    /// `depth` samples of sway, moving `step` of its way a sample.
    fn process(&mut self, x: [f32; 2], depth: f32, step: f32) -> [f32; 2] {
        let (k, pos) = (self.k, self.pos);
        let x = [x[0] + (x[1] - x[0]) * SPRING_CROSS, x[1] + (x[0] - x[1]) * SPRING_CROSS];
        let [b0, b1, b2, a1, a2] = self.lp;
        let dc_k = 1.0 - (-std::f32::consts::TAU * 40.0 / self.fs).exp();
        let mut out = [0.0f32; 2];
        for c in 0..2 {
            let mut v = x[c] + self.fb[c];
            let (xs, ys) = (&mut self.xs[c], &mut self.ys[c]);
            for st in 0..SPRING_STAGES {
                let at = st * k + pos;
                let y = SPRING_A * v + xs[at] - SPRING_A * ys[at];
                xs[at] = v;
                ys[at] = y;
                v = y;
            }
            self.delay[c].write(v);
            self.sway[c].step = step;
            let mut y = self.delay[c].at_between(self.len[c] + depth * self.sway[c].next());
            let z = &mut self.lp_z[c];
            let o = b0 * y + z[0];
            z[0] = b1 * y - a1 * o + z[1];
            z[1] = b2 * y - a2 * o;
            y = o;
            self.dc[c] += (y - self.dc[c]) * dc_k;
            y -= self.dc[c];
            y = self.filt[c].process(y);
            self.fb[c] = y;
            out[c] = y;
        }
        self.pos = (pos + 1) % k;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hadamard_is_orthonormal() {
        for k in 0..LINES {
            let mut v = [0.0f32; LINES];
            v[k] = 1.0;
            let mut wide: Lines = std::array::from_fn(|i| [v[i]; CONTROL]);
            hadamard(&mut wide);
            v = std::array::from_fn(|i| wide[i][CONTROL - 1]);
            let e: f32 = v.iter().map(|x| x * x).sum();
            assert!((e - 1.0).abs() < 1e-6);
        }
        let topo = Topology::new();
        let vs = topo.out;
        for (a, x) in vs.iter().enumerate() {
            for (b, y) in vs.iter().enumerate() {
                let dot: f32 = x.iter().zip(y).map(|(p, q)| p * q).sum();
                assert!(
                    (dot - if a == b { 1.0 } else { 0.0 }).abs() < 0.01,
                    "{a}·{b} = {dot}"
                );
            }
        }
        let mut seen = [false; LINES];
        assert!(topo.main_ms.windows(2).all(|w| w[1] > w[0]));
        topo.mix_perm.iter().for_each(|&p| seen[p] = true);
        assert!(seen.iter().all(|&s| s));
    }

    /// Only what the absorption is made of designs it.
    #[test]
    fn turning_a_dial_designs_no_more_than_it_must() {
        let s = ReverbSettings::default();
        let n = 64 * CONTROL;
        let x = vec![0.0f32; n];
        let (mut l, mut r) = (x.clone(), x.clone());
        let mut run = |v: &mut Reverb, s: &ReverbSettings| {
            let before = v.designs;
            v.process([&x, &x], [&mut l, &mut r], true, s);
            v.designs - before
        };
        for other in [
            ReverbSettings { duck_db: 24.0, duck_thresh_db: -50.0, ..s },
            ReverbSettings { width: 0.2, early: 1.0, early_send: 0.7, early_size_ms: 80.0, ..s },
            ReverbSettings { mod_depth: 1.0, mod_rate: 3.0, diffusion: 0.1, predelay_ms: 90.0, ..s },
        ] {
            let mut v = Reverb::new(48_000.0, &s);
            assert_eq!(run(&mut v, &other), 0);
        }
        let mut v = Reverb::new(48_000.0, &s);
        assert!(run(&mut v, &ReverbSettings { decay_s: 5.0, ..s }) > 0);
        assert_eq!(run(&mut v, &ReverbSettings { decay_s: 5.0, ..s }), 0, "settled");
        // Taken in turns (DECAY) or band by band (the rest standing still), every line ends on
        // the design a fresh start gives.
        let mut bands = s.bands;
        for (k, b) in bands.iter_mut().enumerate() {
            *b = DecayBand { on: true, freq: 100.0 * 2f32.powi(k as i32), mult: 0.5, ..*b };
        }
        let mut to = ReverbSettings { decay_s: 5.0, bands, ..s };
        run(&mut v, &to);
        to.decay_s = 1.0;
        run(&mut v, &to);
        to.bands[3].freq = 1500.0;
        to.bands[5].shape = DecayShape::HighCut;
        run(&mut v, &to);
        assert_eq!(v.stale, 0);
        let fresh = Reverb::new(48_000.0, &to);
        for (a, b) in v.last.iter().zip(fresh.last.iter()) {
            assert!((a.gain - b.gain).abs() < 1e-6, "{} {}", a.gain, b.gain);
            for (p, q) in a.sections.iter().zip(&b.sections) {
                assert!((p.b0 - q.b0).abs() < 1e-5 && (p.a2 - q.a2).abs() < 1e-5, "{p:?} {q:?}");
            }
        }
    }

    /// The magnitude with its weights worked out is the plain one, bit for bit.
    #[test]
    fn weighted_magnitudes_are_the_same_bits() {
        let band = DecayBand { on: true, freq: 900.0, mult: 0.4, q: 3.0, ..DecayBand::default() };
        let cut = DecayBand { on: true, shape: DecayShape::HighCut, freq: 7000.0, slope: 8, ..DecayBand::default() };
        let mut sections = vec![decay_section(&band, -3.0, 48_000.0)];
        sections.extend_from_slice(decay_cut(&cut, 1.0, 48_000.0).as_slice());
        for c in sections {
            let [num, den] = weights(&c);
            for k in 0..=100 {
                let w = std::f64::consts::PI * f64::from(k) / 100.0;
                let p = phi(w);
                let at = |k: [f64; 3]| k[0] * p[0] + k[1] * p[1] - k[2] * p[2];
                assert_eq!(at(num) / at(den), c.magnitude_sq(w));
            }
        }
    }

    #[test]
    fn lagrange_read_is_exact_on_whole_delays() {
        let mut d = Delay::new(64);
        for i in 0..40 {
            d.write(i as f32);
        }
        assert_eq!(d.read(5.0), 34.0);
        // Linear ramps are interpolated exactly.
        assert!((d.read(5.25) - 33.75).abs() < 1e-4);
        assert!((d.read_linear(5.25) - 33.75).abs() < 1e-4);
    }

    #[test]
    fn decay_at_matches_the_settings_at_the_ends_and_at_a_bell() {
        let fs = 48000.0;
        let s = ReverbSettings {
            decay_s: 3.0,
            ..ReverbSettings::default()
        }
        .with_shelves((250.0, 2.0), (5000.0, 0.4));
        assert!((decay_at(&s, 0.0, fs) - 6.0).abs() < 0.01);
        assert!((decay_at(&s, 24000.0, fs) - 1.2).abs() < 0.01);
        let mid = decay_at(&s, 1500.0, fs);
        assert!((mid - 3.0).abs() < 0.3, "{mid}");
        // A bell at 1.5 kHz halving the decay there.
        let mut b = s;
        b.bands[2] = DecayBand::bell(1500.0, 0.5, 1.0);
        let at = decay_at(&b, 1500.0, fs);
        assert!(
            (at / (mid * 0.5) - 1.0).abs() < 0.02,
            "{at} against {}",
            mid * 0.5
        );
    }

    #[test]
    fn the_decay_model_follows_the_lines_mean() {
        let fs = 48000.0;
        let mut s = ReverbSettings {
            decay_s: 2.5,
            ..ReverbSettings::default()
        }
        .with_shelves((200.0, 1.8), (4000.0, 0.3));
        s.bands[2] = DecayBand::bell(800.0, 0.4, 3.0);
        s.bands[3] = DecayBand {
            shape: DecayShape::Tilt,
            ..DecayBand::bell(2000.0, 1.5, 1.0)
        };
        for size in [0.0, 0.5, 1.0] {
            s.size = size;
            let m = DecayModel::new(&s, fs);
            for f in [30.0, 200.0, 800.0, 2000.0, 6000.0, 18000.0] {
                let (exact, model) = (decay_at(&s, f, fs), m.at(f));
                assert!(
                    (model / exact - 1.0).abs() < 0.03,
                    "size {size}, {f} Hz: {model} against {exact}"
                );
            }
        }
    }

    #[test]
    fn wander_is_smooth_and_bounded() {
        let mut w = Wander::new(7);
        w.step = 1.0 / 4800.0;
        let mut last = w.next();
        for _ in 0..200_000 {
            let v = w.next();
            assert!((-1.0..=1.0).contains(&v));
            assert!((v - last).abs() < 0.002);
            last = v;
        }
    }
}

#[cfg(test)]
mod shimmer_tests {
    use super::*;

    const FS: f32 = 48_000.0;

    /// The left wet output of `x` (mono in, stereo out) at `s`.
    fn render(s: &ReverbSettings, x: &[f32]) -> Vec<f32> {
        let mut r = Reverb::new(FS, s);
        let (mut l, mut rr) = (vec![0.0; x.len()], vec![0.0; x.len()]);
        for (i, ch) in x.chunks(256).enumerate() {
            let (a, b) = (i * 256, i * 256 + ch.len());
            r.process([ch, ch], [&mut l[a..b], &mut rr[a..b]], true, s);
        }
        l
    }

    fn tone(f: f32, len: usize, on: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                if i < on {
                    0.3 * (std::f32::consts::TAU * f * i as f32 / FS).sin()
                } else {
                    0.0
                }
            })
            .collect()
    }

    fn level(v: &[f32], f: f32) -> f32 {
        let (mut c, mut s) = (0.0f64, 0.0f64);
        for (i, &x) in v.iter().enumerate() {
            let w = std::f64::consts::TAU * f64::from(f) * i as f64 / f64::from(FS);
            c += f64::from(x) * w.cos();
            s += f64::from(x) * w.sin();
        }
        (2.0 * (c * c + s * s).sqrt() / v.len() as f64) as f32
    }

    fn peak(v: &[f32]) -> f32 {
        v.iter().fold(0.0, |m, x| m.max(x.abs()))
    }

    #[test]
    fn shimmer_puts_the_interval_in_the_tail() {
        let x = tone(440.0, 4 * 48_000, 24_000);
        for (pitch, f) in [(12.0, 880.0), (7.0, 659.26), (-12.0, 220.0)] {
            let dry = render(
                &ReverbSettings {
                    kind: ReverbKind::Plate,
                    decay_s: 6.0,
                    ..ReverbSettings::default()
                },
                &x,
            );
            let shim = render(
                &ReverbSettings {
                    kind: ReverbKind::Shimmer,
                    decay_s: 6.0,
                    shimmer: 0.6,
                    shimmer_pitch: pitch,
                    ..ReverbSettings::default()
                },
                &x,
            );
            let tail = 48_000..96_000;
            let gain = 20.0 * (level(&shim[tail.clone()], f) / level(&dry[tail], f)).log10();
            assert!(gain > 15.0, "{pitch}: {gain:.1} dB");
        }
    }

    #[test]
    fn shimmer_never_runs_away_even_frozen_on_a_held_tone() {
        for pitch in [0.0, 0.3, 7.0, 12.0, -12.0, 24.0] {
            let x = tone(220.0, 20 * 48_000, 20 * 48_000);
            let s = ReverbSettings {
                kind: ReverbKind::Shimmer,
                decay_s: 30.0,
                shimmer: 1.0,
                shimmer_pitch: pitch,
                shimmer_pitch2: pitch + 7.0,
                shimmer_blend: 0.5,
                ..ReverbSettings::default()
            };
            let y = render(&s, &x);
            let early = peak(&y[48_000..3 * 48_000]);
            let late = peak(&y[17 * 48_000..]);
            assert!(
                late < 4.0 * early && late < 4.0,
                "{pitch}: {early} → {late}"
            );
            // Frozen with the tone gone.
            let mut r = Reverb::new(FS, &s);
            let (mut l, mut rr) = (vec![0.0; 256], vec![0.0; 256]);
            let mut held = 0.0f32;
            for b in 0..(16 * 48_000 / 256) {
                let frozen = b >= 2 * 48_000 / 256;
                let s = ReverbSettings {
                    freeze: frozen,
                    ..s
                };
                let input = if frozen {
                    vec![0.0; 256]
                } else {
                    tone(220.0, 256, 256)
                };
                r.process([&input, &input], [&mut l, &mut rr], true, &s);
                if b == 3 * 48_000 / 256 {
                    held = peak(&l);
                }
                if b > 14 * 48_000 / 256 {
                    assert!(
                        peak(&l) < 4.0 * held.max(1e-3),
                        "{pitch} frozen: {held} → {}",
                        peak(&l)
                    );
                }
            }
        }
    }

    #[test]
    fn the_other_types_ignore_the_shimmer_dials() {
        let x = tone(330.0, 48_000, 4800);
        let a = render(
            &ReverbSettings {
                shimmer: 0.0,
                ..ReverbSettings::default()
            },
            &x,
        );
        let b = render(
            &ReverbSettings {
                shimmer: 1.0,
                shimmer_pitch: -7.0,
                shimmer_blend: 0.7,
                ..ReverbSettings::default()
            },
            &x,
        );
        assert_eq!(a, b);
    }
}

#[cfg(test)]
mod types_tests {
    use super::*;

    const FS: f32 = 48_000.0;

    fn ir(s: &ReverbSettings, seconds: f32) -> Vec<f32> {
        let n = (FS * seconds) as usize;
        let mut r = Reverb::new(FS, s);
        let mut x = vec![0.0f32; n];
        x[0] = 1.0;
        let (mut l, mut rr) = (vec![0.0f32; n], vec![0.0f32; n]);
        for ((a, b), c) in l.chunks_mut(512).zip(rr.chunks_mut(512)).zip(x.chunks(512)) {
            r.process([c, c], [a, b], true, s);
        }
        l
    }

    /// T60 from the energy decay (Schroeder), its −5…−35 dB slope.
    fn t60(v: &[f32]) -> f32 {
        let mut e: Vec<f64> = v.iter().map(|x| f64::from(*x).powi(2)).collect();
        for i in (0..e.len() - 1).rev() {
            e[i] += e[i + 1];
        }
        let at = |lvl: f64| {
            e.iter()
                .position(|&d| 10.0 * (d / e[0]).max(1e-30).log10() < lvl)
                .unwrap_or(e.len()) as f32
                / FS
        };
        2.0 * (at(-35.0) - at(-5.0))
    }

    #[test]
    fn every_type_rings_for_the_decay_at_the_rooms_level() {
        let room: f64 = ir(
            &ReverbSettings {
                early: 0.0,
                ..ReverbSettings::default()
            },
            5.0,
        )
        .iter()
        .map(|x| f64::from(*x).powi(2))
        .sum();
        for k in 0..ReverbKind::NAMES.len() {
            let kind = ReverbKind::from_index(k);
            let s = ReverbSettings {
                kind,
                early: 0.0,
                ..ReverbSettings::default()
            };
            let y = ir(&s, 5.0);
            let t = t60(&y);
            assert!((t - 2.0).abs() < 0.15, "{kind:?}: T60 {t:.2} s");
            let e: f64 = y.iter().map(|x| f64::from(*x).powi(2)).sum();
            let db = 10.0 * (e / room).log10();
            assert!(db.abs() < 1.5, "{kind:?}: {db:+.1} dB against the room");
        }
    }

    #[test]
    fn a_spring_chirps_highs_first() {
        let y = ir(
            &ReverbSettings {
                kind: ReverbKind::Spring,
                early: 0.0,
                ..ReverbSettings::default()
            },
            0.2,
        );
        // When the first pass's energy arrives in a band (its centroid in time over 0…80 ms, the
        // second pass coming at about 85).
        let arrival = |f: f64| {
            let (mut num, mut den) = (0.0, 0.0);
            let n = (0.08 * FS) as usize;
            let w = std::f64::consts::TAU * f / f64::from(FS);
            // A narrow band: the signal heterodyned to DC and smoothed over 2 ms.
            let (mut c, mut s) = (0.0f64, 0.0f64);
            let k = 1.0 / (0.002 * f64::from(FS));
            for (i, &x) in y.iter().take(n).enumerate() {
                c += (f64::from(x) * (w * i as f64).cos() - c) * k;
                s += (f64::from(x) * (w * i as f64).sin() - s) * k;
                let e = c * c + s * s;
                num += e * i as f64;
                den += e;
            }
            num / den / f64::from(FS) * 1000.0
        };
        let (hi, lo) = (arrival(3500.0), arrival(400.0));
        assert!(hi + 3.0 < lo, "3.5 kHz at {hi:.1} ms, 400 Hz at {lo:.1} ms");
    }

    #[test]
    fn switching_type_fades_without_a_jump() {
        let s0 = ReverbSettings::default();
        let mut r = Reverb::new(FS, &s0);
        let mut prev = 0.0f32;
        let mut worst = 0.0f32;
        let mut seed = 1u32;
        for b in 0..400 {
            let kind = ReverbKind::from_index((b / 80) % 5);
            let s = ReverbSettings { kind, ..s0 };
            let x: Vec<f32> = (0..128)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed as f32 / u32::MAX as f32 - 0.5) * 0.2
                })
                .collect();
            let (mut l, mut rr) = (vec![0.0; 128], vec![0.0; 128]);
            r.process([&x, &x], [&mut l, &mut rr], true, &s);
            for &v in &l {
                worst = worst.max((v - prev).abs());
                prev = v;
            }
        }
        // A noise-fed tail moves sample to sample by well under this; a hard switch would jump.
        assert!(worst < 0.5, "largest step {worst}");
    }
}
