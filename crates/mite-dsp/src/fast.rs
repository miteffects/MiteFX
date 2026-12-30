//! The exponential family inlined, in f32, for loops at an oversampled rate. A call into the
//! system's math library costs more than the arithmetic around it, and differs from one system to
//! the next (glibc, the Windows runtime), in speed and in the last bits. These are within a few
//! 1e-7 of the exact values and the same everywhere.

/// `2^k` and `e^r − 1` with `x = k·ln 2 + r`, `|r| ≤ ln 2 / 2`.
#[inline(always)]
fn split(x: f32) -> (f32, f32) {
    /// 1.5 × 2²³: adding it rounds to a whole number, left in the low bits.
    const ROUND: f32 = 12_582_912.0;
    let x = x.clamp(-87.0, 87.0);
    let t = x * std::f32::consts::LOG2_E + ROUND;
    let k = t - ROUND;
    // ln 2 in two parts, so the reduction loses nothing.
    let r = x - k * 0.693_359_4 + k * 2.121_944_4e-4;
    let scale = f32::from_bits((t.to_bits().wrapping_sub(ROUND.to_bits()).wrapping_add(127)) << 23);
    // In pairs, not nested: the chain of waits is half as long.
    let r2 = r * r;
    let q = (0.5 + r * (1.0 / 6.0)) + r2 * ((1.0 / 24.0 + r * (1.0 / 120.0)) + r2 * (1.0 / 720.0 + r * (1.0 / 5040.0)));
    (scale, r + r2 * q)
}

/// `e^x` (held at its value at ±87 beyond).
#[inline(always)]
pub fn exp(x: f32) -> f32 {
    let (s, p) = split(x);
    s * p + s
}

/// `e^x − 1`, exact near 0 too.
#[inline(always)]
pub fn exp_m1(x: f32) -> f32 {
    let (s, p) = split(x);
    s * p + (s - 1.0)
}

#[inline(always)]
pub fn sinh(x: f32) -> f32 {
    let p = exp_m1(x.abs());
    (0.5 * (p + p / (p + 1.0))).copysign(x)
}

#[inline(always)]
pub fn tanh(x: f32) -> f32 {
    let p = exp_m1(2.0 * x.abs());
    (p / (p + 2.0)).copysign(x)
}

#[cfg(test)]
mod tests {
    #[test]
    fn they_match_the_exact_functions() {
        let mut worst = [0.0f64; 4];
        for i in -400_000..=400_000 {
            // Dense near 0, out to ±80.
            let u = f64::from(i) / 400_000.0;
            let x = (80.0 * u * u * u) as f32;
            let d = f64::from(x);
            let rel = |a: f32, b: f64| if b == 0.0 { f64::from(a).abs() } else { ((f64::from(a) - b) / b).abs() };
            for (w, e) in worst.iter_mut().zip([
                rel(super::exp(x), d.exp()),
                rel(super::exp_m1(x), d.exp_m1()),
                rel(super::sinh(x), d.sinh()),
                rel(super::tanh(x), d.tanh()),
            ]) {
                *w = w.max(e);
            }
        }
        println!("worst relative errors: {worst:?}");
        assert!(worst.iter().all(|&w| w < 5e-7), "{worst:?}");
        assert_eq!(super::tanh(1e9), 1.0);
        assert_eq!(super::exp_m1(0.0), 0.0);
        assert!(super::tanh(f32::NAN).is_nan());
    }
}
