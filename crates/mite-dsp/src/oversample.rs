//! Oversampling by 2, 4, 8 or 16: cascaded polyphase half-band FIRs, linear phase, so the round trip is
//! a pure delay of a whole number of samples at the base rate (the plugin reports it, and the dry
//! path stays aligned for mix and bypass). Shared by every plugin that needs it (BLUEPRINT §4).
//!
//! Each 2× stage is a Kaiser-windowed half-band: everything below 0.9 × the base Nyquist passes
//! (flat within 0.001 dB), and what would fold back into that band is at least 100 dB down. The
//! first stage carries the steep transition; the second (2× → 4×), third (4× → 8×) and fourth
//! (8× → 16×) only have to clear the stage before's images, so they are short.
//!
//! A half-band's taps are zero at every even offset from the centre but the centre itself, so
//! each polyphase branch is either a pure delay or a symmetric FIR over the odd offsets: `K` tap
//! pairs per two high-rate samples. Allocation-free after construction.

/// The largest factor (the engines size their buffers for it).
pub const MAX_FACTOR: usize = 16;
/// Tap pairs of each stage.
const PAIRS: [usize; 4] = [35, 7, 5, 5];
/// Kaiser β of each stage (about 105 dB of stopband).
const BETA: [f64; 4] = [10.5, 10.5, 10.5, 10.5];

/// The modified Bessel function I₀ (for the Kaiser window).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

/// The side taps `a_j` (j = 0…pairs−1, at odd offsets ±(2j + 1) from the centre) of a half-band
/// with `pairs` tap pairs: a windowed `0.5 · sinc(n / 2)`, its centre tap 0.5.
fn half_band(pairs: usize, beta: f64) -> Vec<f32> {
    let half = (2 * pairs - 1) as f64;
    (0..pairs)
        .map(|j| {
            let n = (2 * j + 1) as f64;
            let sinc = (std::f64::consts::FRAC_PI_2 * n).sin() / (std::f64::consts::FRAC_PI_2 * n);
            let w = bessel_i0(beta * (1.0 - (n / (half + 1.0)).powi(2)).max(0.0).sqrt())
                / bessel_i0(beta);
            (0.5 * sinc * w) as f32
        })
        .collect()
}

/// The longest stretch the stages take at once, base-rate samples.
const BLOCK: usize = 32;
/// Outputs worked out side by side, one per vector lane.
const LANES: usize = 8;

/// The symmetric branch of a half-band over a stretch: `out[i] = Σ a_j (w[i+K+j] + w[i+K−1−j])`,
/// `w` oldest first and starting `2K − 1` samples before the stretch. The lanes run across
/// neighbouring outputs, so short half-bands gain as much as long ones, and the taps' symmetry
/// halves the products.
#[inline(always)]
fn symmetric(a: &[f32], w: &[f32], out: &mut [f32]) {
    let k = a.len();
    let w = &w[..2 * k - 1 + out.len()];
    let mut chunks = out.chunks_exact_mut(LANES);
    let mut i = 0;
    for o in &mut chunks {
        let mut acc = [0.0f32; LANES];
        for (j, &c) in a.iter().enumerate() {
            let (hi, lo) = (&w[i + k + j..][..LANES], &w[i + k - 1 - j..][..LANES]);
            for l in 0..LANES {
                acc[l] += c * (hi[l] + lo[l]);
            }
        }
        o.copy_from_slice(&acc);
        i += LANES;
    }
    for o in chunks.into_remainder() {
        *o = a.iter().enumerate().map(|(j, &c)| c * (w[i + k + j] + w[i + k - 1 - j])).sum();
        i += 1;
    }
}

/// A stage's input: the last `2K − 1` samples, then room for a stretch.
#[derive(Clone)]
struct Line {
    data: Vec<f32>,
    past: usize,
}

impl Line {
    fn new(past: usize, room: usize) -> Self {
        Self { data: vec![0.0; past + room], past }
    }

    /// Room for the next `n` samples.
    #[inline]
    fn room(&mut self, n: usize) -> &mut [f32] {
        &mut self.data[self.past..self.past + n]
    }

    /// The `n` samples just written become the past.
    #[inline]
    fn advance(&mut self, n: usize) {
        self.data.copy_within(n..n + self.past, 0);
    }
}

/// One 2× stage for one channel: an interpolator and a decimator sharing the taps.
#[derive(Clone)]
struct Stage {
    /// The half-band's taps for one side (`K` of them).
    taps: Vec<f32>,
    /// Interpolator input (base rate of this stage), and the decimator's even and odd inputs
    /// (the high rate's samples split by phase).
    up: Line,
    even: Line,
    odd: Line,
    /// The symmetric branch's output.
    sum: Vec<f32>,
}

impl Stage {
    /// `room`: the longest stretch at this stage's lower rate.
    fn new(pairs: usize, beta: f64, room: usize) -> Self {
        let line = Line::new(2 * pairs - 1, room);
        Self { taps: half_band(pairs, beta), up: line.clone(), even: line.clone(), odd: line, sum: vec![0.0; room] }
    }

    /// `input` into twice as many samples (gain 2 on the interpolation, so the level holds).
    #[inline(always)]
    fn interpolate(&mut self, input: &[f32], out: &mut [f32]) {
        let (n, k) = (input.len(), self.taps.len());
        self.up.room(n).copy_from_slice(input);
        symmetric(&self.taps, &self.up.data, &mut self.sum[..n]);
        for ((o, s), x) in out.chunks_exact_mut(2).zip(&self.sum[..n]).zip(&self.up.data[k..k + n]) {
            o[0] = 2.0 * s;
            o[1] = *x;
        }
        self.up.advance(n);
    }

    /// `input` into half as many samples: `y[i] = ½·odd[i−K] + Σ a_j (even[i−K+1+j] + even[i−K−j])`.
    #[inline(always)]
    fn decimate(&mut self, input: &[f32], out: &mut [f32]) {
        let (n, k) = (out.len(), self.taps.len());
        for ((x, e), o) in input.chunks_exact(2).zip(self.even.room(n)).zip(self.odd.room(n)) {
            (*e, *o) = (x[0], x[1]);
        }
        symmetric(&self.taps, &self.even.data, out);
        for (o, x) in out.iter_mut().zip(&self.odd.data[k - 1..k - 1 + n]) {
            *o += 0.5 * x;
        }
        self.even.advance(n);
        self.odd.advance(n);
    }

    fn clear(&mut self) {
        for l in [&mut self.up, &mut self.even, &mut self.odd] {
            l.data.fill(0.0);
        }
    }

    fn copy_from(&mut self, other: &Self) {
        for (a, b) in [(&mut self.up, &other.up), (&mut self.even, &other.even), (&mut self.odd, &other.odd)] {
            a.data[..a.past].copy_from_slice(&b.data[..b.past]);
        }
    }
}

/// Up to two channels oversampled by `factor` (1, 2, 4 or 8), round trip a pure delay of
/// [`Oversampler::latency`] base-rate samples.
/// The oversampler's filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// Linear-phase FIR half-bands: the round trip is a pure delay (69–79 base samples).
    #[default]
    LinearPhase,
    /// Minimum-phase allpass half-bands ([`crate::oversample_iir`]): a few samples of delay,
    /// phase shift near the top of the band.
    MinimumPhase,
}

pub struct Oversampler {
    factor: usize,
    filter: Filter,
    /// Per channel, the minimum-phase stages (2×, 4×, 8×, 16×).
    iir: [[crate::oversample_iir::IirStage; 4]; 2],
    /// Per channel, the 2× stage, the 4× one, the 8× one and the 16× one.
    stages: [[Stage; 4]; 2],
    /// Per channel, the half-sample pad that makes the latency whole: one sample at the 2× rate
    /// at 4×, one at the 4× rate at 8×, one at the 8× rate at 16×.
    pad: [f32; 2],
    /// Between the stages: a stretch at the high rate, twice.
    work: [Vec<f32>; 2],
}

impl Oversampler {
    /// Allocates; `factor` can change later without allocating.
    pub fn new(factor: usize) -> Self {
        let stage = |i: usize| Stage::new(PAIRS[i], BETA[i], BLOCK << i);
        let iir = std::array::from_fn(|i| {
            let (n, t) = crate::oversample_iir::STAGES[i];
            crate::oversample_iir::IirStage::new(&crate::oversample_iir::design(n, t))
        });
        let mut o = Self {
            factor: 1,
            filter: Filter::LinearPhase,
            iir: [iir, iir],
            stages: [
                [stage(0), stage(1), stage(2), stage(3)],
                [stage(0), stage(1), stage(2), stage(3)],
            ],
            pad: [0.0; 2],
            work: std::array::from_fn(|_| vec![0.0; BLOCK * MAX_FACTOR]),
        };
        o.set_factor(factor);
        o
    }

    /// 1, 2, 4, 8 or 16 (anything else is taken as the nearest below). Clears the state.
    pub fn set_factor(&mut self, factor: usize) {
        self.factor = match factor {
            0 | 1 => 1,
            2 | 3 => 2,
            4..=7 => 4,
            8..=15 => 8,
            _ => 16,
        };
        self.reset();
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Linear or minimum phase. Clears the state.
    pub fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.reset();
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    pub fn reset(&mut self) {
        for s in self.stages.iter_mut().flatten() {
            s.clear();
        }
        for s in self.iir.iter_mut().flatten() {
            s.clear();
        }
        self.pad = [0.0; 2];
    }

    /// Becomes a copy of `other`'s factor and state, without allocating.
    pub fn copy_from(&mut self, other: &Self) {
        self.factor = other.factor;
        self.filter = other.filter;
        self.iir = other.iir;
        for (a, b) in self
            .stages
            .iter_mut()
            .flatten()
            .zip(other.stages.iter().flatten())
        {
            a.copy_from(b);
        }
        self.pad = other.pad;
    }

    /// The round trip's delay, base-rate samples.
    pub fn latency(&self) -> usize {
        Self::latency_of(self.factor, self.filter)
    }

    /// The round trip's delay at `factor` with `filter`, base-rate samples: for minimum phase its
    /// group delay at low frequencies (measured once, rounded), what a host compensates.
    pub fn latency_of(factor: usize, filter: Filter) -> usize {
        match filter {
            Filter::LinearPhase => Self::latency_for(factor),
            Filter::MinimumPhase => {
                static TABLE: std::sync::OnceLock<[usize; 5]> = std::sync::OnceLock::new();
                let i = match factor {
                    0 | 1 => 0,
                    2 | 3 => 1,
                    4..=7 => 2,
                    8..=15 => 3,
                    _ => 4,
                };
                TABLE.get_or_init(|| std::array::from_fn(|i| Self::measured_delay(1 << i)))[i]
            }
        }
    }

    /// The minimum-phase round trip's group delay at 1 % of the base rate, from its impulse
    /// response (rounded to whole samples). Allocates.
    fn measured_delay(factor: usize) -> usize {
        if factor == 1 {
            return 0;
        }
        let mut o = Self::new(factor);
        o.set_filter(Filter::MinimumPhase);
        let n = 4096;
        let mut hi = vec![0.0f32; n * factor];
        let mut x = vec![0.0f32; n];
        x[0] = 1.0;
        o.up(0, &x, &mut hi);
        let mut y = vec![0.0f32; n];
        o.down(0, &hi, &mut y);
        let phase = |f: f64| {
            let w = std::f64::consts::TAU * f;
            let (re, im) = y.iter().enumerate().fold((0.0, 0.0), |(re, im), (k, &v)| {
                (
                    re + f64::from(v) * (w * k as f64).cos(),
                    im - f64::from(v) * (w * k as f64).sin(),
                )
            });
            im.atan2(re)
        };
        let (f0, df) = (0.01, 0.0005);
        let gd = -(phase(f0 + df) - phase(f0 - df)) / (std::f64::consts::TAU * 2.0 * df);
        gd.round().max(0.0) as usize
    }

    /// The round trip's delay at `factor`, base-rate samples: each stage's interpolator and
    /// decimator delay its centre tap, `2K − 1` samples at its high rate each; the second
    /// stage's `2K − 1` at the 2× rate is padded to `2K`; at 8× the second and third stages'
    /// `2K₂ − 1 + (2K₃ − 1)/2` at the 2× rate are padded by one sample at the 4× rate; at 16×
    /// the fourth stage's `2K₄ − 1` at the 8× rate is padded by one sample there, so the third
    /// stage sees a whole number of 4× samples, and the third's own `2K₃ − 1` plus that makes a
    /// whole number at the 2× rate.
    pub fn latency_for(factor: usize) -> usize {
        match factor {
            0 | 1 => 0,
            2 | 3 => 2 * PAIRS[0] - 1,
            4..=7 => 2 * PAIRS[0] - 1 + PAIRS[1],
            8..=15 => 2 * PAIRS[0] - 1 + (4 * PAIRS[1] + 2 * PAIRS[2]) / 4,
            _ => 2 * PAIRS[0] - 1 + (2 * PAIRS[1] - 1 + (2 * PAIRS[2] - 1 + PAIRS[3]) / 2) / 2,
        }
    }

    /// Channels `chs` (`W / 2` of them) up through the minimum-phase stages.
    #[inline(always)]
    fn up_iir<const W: usize>(&mut self, chs: [usize; 2], input: [&[f32]; 2], out: [&mut [f32]; 2]) {
        let f = self.factor;
        let count = f.trailing_zeros() as usize;
        let n = input[0].len();
        let (left, right) = self.iir.split_at_mut(1);
        let [o0, o1] = out;
        let (mut a, mut b) = ([[0.0f32; BLOCK * MAX_FACTOR]; 2], [[0.0f32; BLOCK * MAX_FACTOR]; 2]);
        for at in (0..n).step_by(BLOCK) {
            let mut len = BLOCK.min(n - at);
            let hi = at * f..(at + len) * f;
            for ch in 0..W / 2 {
                a[ch][..len].copy_from_slice(&input[ch][at..at + len]);
            }
            for s in 0..count {
                let (a0, a1) = (&a[0][..len], &a[1][..len]);
                let [b0, b1] = &mut b;
                let io = (&[a0, a1], &mut [&mut b0[..2 * len], &mut b1[..2 * len]]);
                if W == 4 {
                    crate::oversample_iir::interpolate::<W>(&mut [&mut left[0][s], &mut right[0][s]], io.0, io.1);
                } else {
                    let st = if chs[0] == 0 { &mut left[0][s] } else { &mut right[0][s] };
                    crate::oversample_iir::interpolate::<W>(&mut [st], io.0, io.1);
                }
                std::mem::swap(&mut a, &mut b);
                len *= 2;
            }
            o0[hi.clone()].copy_from_slice(&a[0][..len]);
            if W == 4 {
                o1[hi].copy_from_slice(&a[1][..len]);
            }
        }
    }

    /// Channels `chs` down through the minimum-phase stages, the last one first.
    #[inline(always)]
    fn down_iir<const W: usize>(&mut self, chs: [usize; 2], input: [&[f32]; 2], out: [&mut [f32]; 2]) {
        let f = self.factor;
        let count = f.trailing_zeros() as usize;
        let n = out[0].len();
        let (left, right) = self.iir.split_at_mut(1);
        let [o0, o1] = out;
        let mut a = [[0.0f32; BLOCK * MAX_FACTOR]; 2];
        for at in (0..n).step_by(BLOCK) {
            let mut len = BLOCK.min(n - at) * f;
            for ch in 0..W / 2 {
                a[ch][..len].copy_from_slice(&input[ch][at * f..at * f + len]);
            }
            for s in (0..count).rev() {
                let [a0, a1] = &mut a;
                let mut data = [&mut a0[..len], &mut a1[..len]];
                len /= 2;
                if W == 4 {
                    crate::oversample_iir::decimate::<W>(&mut [&mut left[0][s], &mut right[0][s]], &mut data, len);
                } else {
                    let st = if chs[0] == 0 { &mut left[0][s] } else { &mut right[0][s] };
                    crate::oversample_iir::decimate::<W>(&mut [st], &mut data, len);
                }
            }
            o0[at..at + len].copy_from_slice(&a[0][..len]);
            if W == 4 {
                o1[at..at + len].copy_from_slice(&a[1][..len]);
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn iir_wide<const W: usize>(&mut self, up: bool, chs: [usize; 2], input: [&[f32]; 2], out: [&mut [f32]; 2]) {
        if up { self.up_iir::<W>(chs, input, out) } else { self.down_iir::<W>(chs, input, out) }
    }

    fn iir<const W: usize>(&mut self, up: bool, chs: [usize; 2], input: [&[f32]; 2], out: [&mut [f32]; 2]) {
        #[cfg(target_arch = "x86_64")]
        if crate::wide() {
            // SAFETY: the processor has AVX2.
            return unsafe { self.iir_wide::<W>(up, chs, input, out) };
        }
        if up { self.up_iir::<W>(chs, input, out) } else { self.down_iir::<W>(chs, input, out) }
    }

    /// Both channels [`up`](Self::up) at once: the same samples, for little more than one's cost
    /// in minimum phase.
    pub fn up_both(&mut self, input: [&[f32]; 2], out: [&mut [f32]; 2]) {
        if self.filter == Filter::MinimumPhase && self.factor > 1 {
            return self.iir::<4>(true, [0, 1], input, out);
        }
        for (ch, (i, o)) in input.into_iter().zip(out).enumerate() {
            self.up(ch, i, o);
        }
    }

    /// Both channels [`down`](Self::down) at once.
    pub fn down_both(&mut self, input: [&[f32]; 2], out: [&mut [f32]; 2]) {
        if self.filter == Filter::MinimumPhase && self.factor > 1 {
            return self.iir::<4>(false, [0, 1], input, out);
        }
        for (ch, (i, o)) in input.into_iter().zip(out).enumerate() {
            self.down(ch, i, o);
        }
    }

    /// `input` (base rate) of channel `ch` into `out` (`factor` × as long).
    pub fn up(&mut self, ch: usize, input: &[f32], out: &mut [f32]) {
        if self.filter == Filter::MinimumPhase && self.factor > 1 {
            return self.iir::<2>(true, [ch; 2], [input; 2], [out, &mut []]);
        }
        #[cfg(target_arch = "x86_64")]
        if crate::wide() {
            // SAFETY: the processor has AVX2.
            return unsafe { self.up_wide(ch, input, out) };
        }
        self.up_fir(ch, input, out);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn up_wide(&mut self, ch: usize, input: &[f32], out: &mut [f32]) {
        self.up_fir(ch, input, out);
    }

    #[inline(always)]
    fn up_fir(&mut self, ch: usize, input: &[f32], out: &mut [f32]) {
        let f = self.factor;
        let count = f.trailing_zeros() as usize;
        let [a, b] = &mut self.work;
        for (x, o) in input.chunks(BLOCK).zip(out.chunks_mut(BLOCK * f)) {
            let mut len = x.len();
            a[..len].copy_from_slice(x);
            for st in &mut self.stages[ch][..count] {
                st.interpolate(&a[..len], &mut b[..2 * len]);
                std::mem::swap(a, b);
                len *= 2;
            }
            o[..len].copy_from_slice(&a[..len]);
        }
    }

    /// `input` (`factor` × the base rate) of channel `ch` into `out` (base rate).
    pub fn down(&mut self, ch: usize, input: &[f32], out: &mut [f32]) {
        if self.filter == Filter::MinimumPhase && self.factor > 1 {
            return self.iir::<2>(false, [ch; 2], [input; 2], [out, &mut []]);
        }
        #[cfg(target_arch = "x86_64")]
        if crate::wide() {
            // SAFETY: the processor has AVX2.
            return unsafe { self.down_wide(ch, input, out) };
        }
        self.down_fir(ch, input, out);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn down_wide(&mut self, ch: usize, input: &[f32], out: &mut [f32]) {
        self.down_fir(ch, input, out);
    }

    #[inline(always)]
    fn down_fir(&mut self, ch: usize, input: &[f32], out: &mut [f32]) {
        let f = self.factor;
        let count = f.trailing_zeros() as usize;
        let [a, b] = &mut self.work;
        for (o, x) in out.chunks_mut(BLOCK).zip(input.chunks(BLOCK * f)) {
            let mut len = x.len();
            a[..len].copy_from_slice(x);
            for (i, st) in self.stages[ch][..count].iter_mut().enumerate().rev() {
                len /= 2;
                st.decimate(&a[..2 * len], &mut b[..len]);
                if i + 1 == count && count > 1 {
                    // One sample of delay after the first decimation makes the latency whole.
                    let last = b[len - 1];
                    b.copy_within(..len - 1, 1);
                    b[0] = std::mem::replace(&mut self.pad[ch], last);
                }
                std::mem::swap(a, b);
            }
            let len = len.min(o.len());
            o[..len].copy_from_slice(&a[..len]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_phase_latency_is_where_a_low_burst_comes_out() {
        // Reported latency equals the measured delay (BLUEPRINT §5): a 10 ms Hann burst (its
        // energy under 200 Hz) through the round trip, its centroid within half a sample.
        for factor in [2usize, 4, 8, 16] {
            let mut o = Oversampler::new(factor);
            o.set_filter(Filter::MinimumPhase);
            let (n, len) = (4096, 480);
            let mut x = vec![0.0f32; n];
            for i in 0..len {
                x[1000 + i] = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / len as f32).cos();
            }
            let mut hi = vec![0.0f32; n * factor];
            o.up(0, &x, &mut hi);
            let mut y = vec![0.0f32; n];
            o.down(0, &hi, &mut y);
            let centroid = |v: &[f32]| {
                v.iter().enumerate().fold((0.0, 0.0), |(a, b), (i, s)| {
                    (a + f64::from(*s) * i as f64, b + f64::from(*s))
                })
            };
            let ((a, b), (c, d)) = (centroid(&y), centroid(&x));
            let measured = a / b - c / d;
            let reported = o.latency() as f64;
            assert!(
                (measured - reported).abs() <= 0.5,
                "{factor}×: reported {reported}, measured {measured:.2}"
            );
        }
    }

    #[test]
    fn both_channels_at_once_are_each_alone_bit_for_bit() {
        for filter in [Filter::MinimumPhase, Filter::LinearPhase] {
            for factor in [1, 2, 4, 8, 16] {
                let x: [Vec<f32>; 2] = std::array::from_fn(|c| (0..300).map(|i| ((i * i * (c + 3)) as f32 * 0.01).sin()).collect());
                let (mut one, mut two) = (Oversampler::new(factor), Oversampler::new(factor));
                one.set_filter(filter);
                two.set_filter(filter);
                let mut hi = [[vec![0.0f32; 300 * factor], vec![0.0; 300 * factor]], [vec![0.0; 300 * factor], vec![0.0; 300 * factor]]];
                let mut lo = [[vec![0.0f32; 300], vec![0.0; 300]], [vec![0.0; 300], vec![0.0; 300]]];
                for (from, to) in [(0, 7), (7, 100), (100, 300)] {
                    let up = from * factor..to * factor;
                    for c in 0..2 {
                        one.up(c, &x[c][from..to], &mut hi[0][c][up.clone()]);
                        one.down(c, &hi[0][c][up.clone()], &mut lo[0][c][from..to]);
                    }
                    let [a, b] = &mut hi[1];
                    two.up_both([&x[0][from..to], &x[1][from..to]], [&mut a[up.clone()], &mut b[up.clone()]]);
                    let [c, d] = &mut lo[1];
                    two.down_both([&a[up.clone()], &b[up.clone()]], [&mut c[from..to], &mut d[from..to]]);
                }
                assert_eq!(hi[0], hi[1], "{filter:?} {factor}×");
                assert_eq!(lo[0], lo[1], "{filter:?} {factor}×");
            }
        }
    }

    #[test]
    fn the_minimum_phase_round_trip_is_flat_quick_and_keeps_images_out() {
        // A sine through up and down at every factor: its level within 0.01 dB to 0.9 of the base
        // Nyquist; the delay a few samples; and a tone near the top, aliased by nothing above.
        for factor in [2usize, 4, 8, 16] {
            let lat = Oversampler::latency_of(factor, Filter::MinimumPhase);
            assert!(lat <= 8, "{factor}×: {lat} samples");
            for f in [0.01f64, 0.1, 0.2, 0.225] {
                let mut o = Oversampler::new(factor);
                o.set_filter(Filter::MinimumPhase);
                let n = 8192;
                let x: Vec<f32> = (0..n)
                    .map(|i| (std::f64::consts::TAU * f * i as f64).sin() as f32)
                    .collect();
                let mut hi = vec![0.0f32; n * factor];
                o.up(0, &x, &mut hi);
                let mut y = vec![0.0f32; n];
                o.down(0, &hi, &mut y);
                let rms = |v: &[f32]| {
                    (v.iter().map(|a| f64::from(*a).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
                };
                let db = 20.0 * (rms(&y[n / 2..]) / rms(&x[n / 2..])).log10();
                assert!(db.abs() < 0.01, "{factor}× at {f}: {db:.4} dB");
            }
        }
    }

    /// The round trip of a sine at `f` (fraction of the base rate) at `factor`: gain (dB) after
    /// the latency, and the worst sample error against the delayed sine.
    fn round_trip(factor: usize, f: f64) -> (f64, f64) {
        let mut o = Oversampler::new(factor);
        let n = 4096;
        let x: Vec<f32> = (0..n)
            .map(|i| (std::f64::consts::TAU * f * i as f64).sin() as f32 * 0.5)
            .collect();
        let mut hi = vec![0.0; n * factor];
        let mut y = vec![0.0; n];
        o.up(0, &x, &mut hi);
        o.down(0, &hi, &mut y);
        let lat = o.latency();
        let settled = 1024;
        let (mut err, mut px, mut py) = (0.0f64, 0.0f64, 0.0f64);
        for i in settled..n {
            err = err.max(f64::from((y[i] - x[i - lat]).abs()));
            px += f64::from(x[i - lat]).powi(2);
            py += f64::from(y[i]).powi(2);
        }
        (10.0 * (py / px).log10(), err)
    }

    #[test]
    fn the_round_trip_is_a_pure_delay_in_the_passband() {
        for factor in [2, 4, 8, 16] {
            for f in [0.001, 0.05, 0.2, 0.35, 0.405] {
                let (gain, err) = round_trip(factor, f);
                assert!(gain.abs() < 0.001, "{factor}× at {f}: {gain} dB");
                // Aligned to the reported latency: the error is the ripple, not a phase slip.
                assert!(err < 2e-4, "{factor}× at {f}: {err}");
            }
        }
        let (gain, err) = round_trip(1, 0.3);
        assert!(gain.abs() < 1e-9 && err == 0.0);
    }

    #[test]
    fn what_folds_back_is_more_than_100_db_down() {
        // A tone at the high rate above 1.1 × the base Nyquist (as a compressor's sidebands land),
        // decimated: whatever folds into the base band must be gone.
        for factor in [2, 4, 8, 16] {
            let mut o = Oversampler::new(factor);
            let n = 8192;
            let mut worst = f64::MIN;
            // Multiples of the base Nyquist, up to the high rate's Nyquist.
            for f_nyq in [
                1.12, 1.3, 1.6, 1.95, 2.5, 3.0, 3.6, 3.95, 4.5, 5.5, 6.4, 7.1, 7.9, 8.6, 10.2,
                12.5, 14.4, 15.9,
            ] {
                if f_nyq >= factor as f64 {
                    continue;
                }
                let f = f_nyq * 0.5 / factor as f64;
                o.reset();
                let hi: Vec<f32> = (0..n * factor)
                    .map(|i| (std::f64::consts::TAU * f * i as f64).sin() as f32)
                    .collect();
                let mut y = vec![0.0; n];
                o.down(0, &hi, &mut y);
                let rms = (y[2048..].iter().map(|v| f64::from(*v).powi(2)).sum::<f64>()
                    / (n - 2048) as f64)
                    .sqrt();
                worst = worst.max(20.0 * (rms * std::f64::consts::SQRT_2).log10());
            }
            assert!(worst < -100.0, "{factor}×: aliases at {worst:.1} dB");
        }
    }

    #[test]
    fn images_of_the_interpolation_are_more_than_100_db_down() {
        for factor in [2, 4, 8, 16] {
            let mut o = Oversampler::new(factor);
            let n = 8192;
            let f = 0.3; // of the base rate: 0.6 of the base Nyquist
            let x: Vec<f32> = (0..n)
                .map(|i| (std::f64::consts::TAU * f * i as f64).sin() as f32)
                .collect();
            let mut hi = vec![0.0; n * factor];
            o.up(0, &x, &mut hi);
            // Correlate with the image at (1 − f) of the base rate, and its 4× images.
            let images: Vec<f64> = match factor {
                2 => vec![1.0 - f],
                4 => vec![1.0 - f, 1.0 + f, 2.0 - f],
                8 => vec![
                    1.0 - f,
                    1.0 + f,
                    2.0 - f,
                    2.0 + f,
                    3.0 - f,
                    3.0 + f,
                    4.0 - f,
                ],
                _ => (1..8)
                    .flat_map(|k| [k as f64 - f, k as f64 + f])
                    .chain([8.0 - f])
                    .collect(),
            };
            for img in images {
                let w = std::f64::consts::TAU * img / factor as f64;
                // A Blackman-Harris window, so the tone itself does not leak into the image's bin.
                let tail = &hi[4096..];
                let m = tail.len() as f64;
                let win = |i: usize| {
                    let x = std::f64::consts::TAU * i as f64 / m;
                    0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos()
                        - 0.01168 * (3.0 * x).cos()
                };
                let (re, im) = tail
                    .iter()
                    .enumerate()
                    .fold((0.0, 0.0), |(re, im), (i, &v)| {
                        (
                            re + win(i) * f64::from(v) * (w * i as f64).cos(),
                            im + win(i) * f64::from(v) * (w * i as f64).sin(),
                        )
                    });
                let level = 20.0 * (2.0 * (re * re + im * im).sqrt() / (0.35875 * m)).log10();
                assert!(
                    level < -100.0,
                    "{factor}×: image at {img} of the base rate is {level:.1} dB"
                );
            }
        }
    }

    #[test]
    fn changing_the_factor_clears_and_keeps_the_latency_whole() {
        assert_eq!(Oversampler::latency_for(1), 0);
        assert_eq!(Oversampler::latency_for(2), 69);
        assert_eq!(Oversampler::latency_for(4), 76);
        assert_eq!(Oversampler::latency_for(8), 78);
        assert_eq!(Oversampler::latency_for(16), 79);
        let mut o = Oversampler::new(2);
        o.set_factor(4);
        assert_eq!((o.factor(), o.latency()), (4, 76));
        o.set_factor(8);
        assert_eq!((o.factor(), o.latency()), (8, 78));
    }
}
