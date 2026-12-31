//! Magnetic hysteresis for Mite Sat's Tape and Transformer (sat-brief §1.2): a Jiles–Atherton
//! core in normalised units, `h = H/a` and `m = M/Mₛ`:
//!
//! ```text
//! Q   = h + A·m                 m_an = L(Q) = coth Q − 1/Q   (Langevin)
//! dm/dh = [ (1−c)·δₘ·(m_an − m) / ((1−c)·δ·K − A·(m_an − m)) + c·L'(Q) ] / (1 − c·A·L'(Q))
//! ```
//!
//! `δ` is the sign of `dh`, `δₘ` drops the irreversible term where it would pull the wrong way
//! (non-physical negative susceptibility), `A` couples the domains, `K` pins them (the loop's
//! width) and `c` is the reversible share.
//!
//! The irreversible term relaxes `m` towards `m_an` over a field distance of about `K`: stiff,
//! so an explicit solver blows up once a sample moves the field further than that (a high tone,
//! hard driven). Each substep is instead solved exactly with its coefficients held and the target
//! moving linearly (an exponential integrator: unconditionally stable, it can only relax), once
//! with the coefficients at the start and again with those averaged with the predicted end's
//! (predictor-corrector, second order). Substeps are evenly spaced in `asinh(h / h_s)`: fine where
//! the curve bends, near 0, coarse where it is flat. A quiet or slow signal takes one. Against a
//! finely solved reference, the settled loop is within 0.005 for swings to ±400 at 12 samples a
//! cycle. The model is rate independent: the loop does not depend on
//! the frequency, only on how far the field swings. `dm/dt = dm/dh · dh/dt` is continuous
//! where the field turns (it is 0 there), so the output has no corners and oversampling does the
//! anti-aliasing as for the static curves.
//!
//! A high reversible share keeps quiet signals clean: an unbiased core's gain grows with level at
//! the bottom of the loop (the Rayleigh region), which tape machines hide with AC bias. At
//! `c ≥ 0.82` the gain stays within about 1 dB below the knee and the third harmonic of a
//! −26 dB sine stays under −45 dB, while a driven core still lags by a few degrees.

use crate::fast;
use std::sync::OnceLock;

/// One core's constants (normalised).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JaParams {
    /// Domain coupling `A = α·Mₛ/a`.
    pub coupling: f32,
    /// Pinning `K = k/a`: the loop's half width in `h`.
    pub pinning: f32,
    /// The reversible share `c`.
    pub reversible: f32,
    /// The field one unit of the band's driven signal makes.
    pub h_in: f32,
}

/// Tape: no loop at all. A machine's AC bias shakes the domains loose of it, and what stays on the
/// tape follows the anhysteretic curve (uncoupled, the Langevin function itself). A share of loop
/// was kept until 2026-12-30: at 3 % distortion and up it changed no harmonic, and under 1 % it
/// added the upper ones a biased machine does not have.
pub const TAPE: JaParams = JaParams {
    coupling: 0.0,
    pinning: 0.3,
    reversible: 1.0,
    // The slope at 0 it had with its coupling at 0.1 and 2.5 (`h_in / (3 − A)`): the same knee.
    h_in: 2.586,
};
/// Transformer: a narrow loop on a stiffer core. No bias, so more of its loop stays than tape's.
pub const TRANSFORMER: JaParams = JaParams {
    coupling: 0.1,
    pinning: 0.12,
    reversible: 0.95,
    h_in: 2.0,
};

/// Substeps: at most this far apart in `w = asinh(h / H_S)`, and at most this many a sample.
const MAX_DW: f32 = 0.35;
const H_S: f32 = 1.0;
const MAX_SUBSTEPS: usize = 64;

#[inline(always)]
pub fn langevin(x: f32) -> f32 {
    langevin_all(x).0
}

/// Cells per unit of the tables below.
const CELLS: usize = 16;

/// `e^x` at compile time.
const fn exp_const(x: f64) -> f64 {
    let y = x / 1024.0;
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while k < 8.0 {
        term *= y / k;
        sum += term;
        k += 1.0;
    }
    let mut i = 0;
    while i < 10 {
        sum *= sum;
        i += 1;
    }
    sum
}

/// `L` and `L'` at `x ≥ 0`.
const fn langevin_exact(x: f64) -> (f64, f64) {
    if x == 0.0 {
        return (0.0, 1.0 / 3.0);
    }
    let t = exp_const(-2.0 * x);
    let r = 1.0 / (1.0 - t);
    ((1.0 + t) * r - 1.0 / x, 1.0 / (x * x) - 4.0 * t * r * r)
}

/// `φ(x) = (1 − e^(−x)) / x` and its slope at `x ≥ 0`.
const fn phi_exact(x: f64) -> (f64, f64) {
    if x == 0.0 {
        return (1.0, -0.5);
    }
    let e = exp_const(-x);
    ((1.0 - e) / x, (e * (1.0 + x) - 1.0) / (x * x))
}

/// The cubic through both ends' values and slopes, in the cell's own `u` (0…1).
const fn cubic(a: (f64, f64), b: (f64, f64)) -> [f32; 4] {
    let h = 1.0 / CELLS as f64;
    let (da, db, rise) = (a.1 * h, b.1 * h, b.0 - a.0);
    [a.0 as f32, da as f32, (3.0 * rise - 2.0 * da - db) as f32, (da + db - 2.0 * rise) as f32]
}

/// Both curves as cubics, a cell each 1/16: within 1e-7, for a third of the exponentials' wait (a
/// core is one long chain, each sample waiting for the last; 2026-12-30).
const LANGEVIN_TO: usize = 16;
static LANGEVIN: [[f32; 4]; LANGEVIN_TO * CELLS] = {
    let mut t = [[0.0; 4]; LANGEVIN_TO * CELLS];
    let mut i = 0;
    while i < t.len() {
        let x = i as f64 / CELLS as f64;
        t[i] = cubic(langevin_exact(x), langevin_exact(x + 1.0 / CELLS as f64));
        i += 1;
    }
    t
};
const PHI_TO: usize = 16;
static PHI: [[f32; 4]; PHI_TO * CELLS] = {
    let mut t = [[0.0; 4]; PHI_TO * CELLS];
    let mut i = 0;
    while i < t.len() {
        let x = i as f64 / CELLS as f64;
        t[i] = cubic(phi_exact(x), phi_exact(x + 1.0 / CELLS as f64));
        i += 1;
    }
    t
};

/// The cell `at` (0 to 256) lies in and how far into it, without a checked conversion: added to
/// 1.5 × 2²³ a float's low bits are its whole part.
#[inline(always)]
fn cell(at: f32) -> (usize, f32) {
    const WHOLE: f32 = 12_582_912.0;
    let t = (at - 0.5) + WHOLE;
    ((t.to_bits() & 0xFF) as usize, at - (t - WHOLE))
}

/// `L(x)`, `L'(x)` and `L''(x)`. Past the table `coth` is 1 to the last bit.
#[inline(always)]
fn langevin_all(x: f32) -> (f32, f32, f32) {
    let a = x.abs();
    if a < LANGEVIN_TO as f32 {
        let (i, u) = cell(a * CELLS as f32);
        let c = &LANGEVIN[i];
        let u2 = u * u;
        let l = (c[0] + u * c[1]) + u2 * (c[2] + u * c[3]);
        let d = (c[1] + u * (2.0 * c[2]) + u2 * (3.0 * c[3])) * CELLS as f32;
        let e = (2.0 * c[2] + u * (6.0 * c[3])) * (CELLS * CELLS) as f32;
        (l.copysign(x), d, e.copysign(e * x))
    } else {
        let inv = 1.0 / a;
        ((1.0 - inv).copysign(x), inv * inv, (-2.0 * inv * inv * inv).copysign(-x))
    }
}

/// [`langevin`] over a stretch, the same bits: both sides of its branch worked out and one kept, so
/// the compiler takes several samples at once. Not a number reads as 0, as [`Ja::step`] has it.
#[inline(always)]
pub fn langevin_run(x: &mut [f32]) {
    for v in x {
        let x = if v.is_finite() { *v } else { 0.0 };
        let a = x.abs();
        let (i, u) = cell(a * CELLS as f32);
        let c = &LANGEVIN[i];
        let near = (c[0] + u * c[1]) + u * u * (c[2] + u * c[3]);
        let far = 1.0 - 1.0 / a;
        *v = (if a < LANGEVIN_TO as f32 { near } else { far }).copysign(x);
    }
}

/// `(1 − e^(−x)) / x` for `x ≥ 0`.
#[inline(always)]
fn phi(x: f32) -> f32 {
    if x < PHI_TO as f32 {
        let (i, u) = cell(x * CELLS as f32);
        let c = &PHI[i];
        (c[0] + u * c[1]) + u * u * (c[2] + u * c[3])
    } else {
        // e^(−16) and less: gone in f32.
        1.0 / x
    }
}

/// The anhysteretic magnetisation at field `h`: `m = L(h + A·m)`, solved by fixed point (it
/// contracts: `A·L' ≤ A/3`).
pub fn anhysteretic(p: &JaParams, h: f32) -> f32 {
    let mut m = langevin(h);
    for _ in 0..6 {
        m = langevin(h + p.coupling * m);
    }
    m
}

/// A core's state: the field it was last driven to and its magnetisation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ja {
    pub h: f32,
    pub m: f32,
    /// `L` and `L'` at `h + A·m`, from the end of the last step: the next one starts there.
    l: f32,
    lp: f32,
}

impl Default for Ja {
    fn default() -> Self {
        Self { h: 0.0, m: 0.0, l: 0.0, lp: 1.0 / 3.0 }
    }
}

impl Ja {
    /// At rest at field `h` (on the anhysteretic curve, as after a long fade).
    pub fn rest(p: &JaParams, h: f32) -> Self {
        let m = anhysteretic(p, h);
        let (l, lp, _) = langevin_all(h + p.coupling * m);
        Self { h, m, l, lp }
    }

    /// The equation `dm/dh = a·(m_an − m) + b` at magnetisation `m` moving in direction `d`, with
    /// `l` and `lp` the curve and its slope there: `a` (0 where `δₘ` drops it) and `b = c·L'`,
    /// both over `1 − c·A·L'`.
    #[inline(always)]
    fn parts(p: &JaParams, l: f32, lp: f32, m: f32, d: f32) -> (f32, f32) {
        let diff = l - m;
        let c = p.reversible;
        let den = 1.0 - c * p.coupling * lp;
        let a = if d * diff > 0.0 {
            // The denominator keeps the sign of δ (never through zero).
            let floor = 0.2 * (1.0 - c) * p.pinning;
            let pin = (1.0 - c) * d * p.pinning - p.coupling * diff;
            let pin = if d * pin < floor { d * floor } else { pin };
            (1.0 - c) / (pin * den)
        } else {
            0.0
        };
        (a, c * lp / den)
    }

    /// `m₁` for `dm/dh = a·(T − m) + b` with `a`, `b` held and `T` moving from `t0` at slope `s`,
    /// solved exactly: `m₁ = m + s·dh + (T₀ − m)(1 − e^(−a·dh)) + (b − s)(1 − e^(−a·dh))/a`.
    #[inline(always)]
    fn relax(m: f32, t0: f32, s: f32, a: f32, b: f32, dh: f32) -> f32 {
        // `a` has the sign of `dh`, so the exponent only ever decays.
        let ad = a * dh;
        let phi = phi(ad);
        let one = ad * phi;
        (m + s * dh + (t0 - m) * one + (b - s) * phi * dh).clamp(-1.0, 1.0)
    }

    /// One substep by `dh`: predicted with the coefficients at the start, then corrected with
    /// them averaged with the predicted end's. The curve at the corrected end follows from the
    /// predicted one's by its slopes (they are a hair apart), which saves the next step a lookup.
    #[inline(always)]
    fn substep(self, p: &JaParams, dh: f32, d: f32) -> Self {
        let Self { h, m, l: t0, lp: lp0 } = self;
        let over_dh = 1.0 / dh;
        let (a0, b0) = Self::parts(p, t0, lp0, m, d);
        let end = h + dh;
        let s0 = (langevin(end + p.coupling * m) - t0) * over_dh;
        let predicted = Self::relax(m, t0, s0, a0, b0, dh);
        let (t1, lp1, lpp1) = langevin_all(end + p.coupling * predicted);
        let (a1, b1) = Self::parts(p, t1, lp1, predicted, d);
        let s1 = (t1 - t0) * over_dh;
        let m = Self::relax(m, t0, 0.5 * (s0 + s1), 0.5 * (a0 + a1), 0.5 * (b0 + b1), dh);
        let off = p.coupling * (m - predicted);
        Self { h: end, m, l: t1 + off * (lp1 + 0.5 * off * lpp1), lp: lp1 + off * lpp1 }
    }

    /// Drives the core to field `h` and returns its magnetisation.
    #[inline(always)]
    pub fn step(&mut self, p: &JaParams, h: f32) -> f32 {
        if p.reversible >= 1.0 {
            // All reversible: no memory, the curve alone.
            self.h = if h.is_finite() { h } else { 0.0 };
            self.m = if p.coupling == 0.0 { langevin(self.h) } else { anhysteretic(p, self.h) };
            return self.m;
        }
        let total = h - self.h;
        // A move under the smallest normal number is none: its reciprocal would be infinite. (A
        // host that flushes denormals never shows one; a fading tail without that does.)
        if total.abs() < f32::MIN_POSITIVE {
            return self.m;
        }
        if !total.is_finite() || !self.m.is_finite() {
            *self = Self::rest(p, if h.is_finite() { h } else { 0.0 });
            return self.m;
        }
        let d = if total > 0.0 { 1.0 } else { -1.0 };
        // `|Δw| ≤ |Δh| / H_S`: a short step needs no `asinh` to know it is one substep.
        *self = if total.abs() <= MAX_DW * H_S { self.substep(p, total, d) } else { self.stride(p, h, d) };
        self.h = h;
        self.m
    }

    /// A long step, in several.
    fn stride(self, p: &JaParams, h: f32, d: f32) -> Self {
        let (w0, w1) = ((self.h / H_S).asinh(), (h / H_S).asinh());
        let n = (((w1 - w0).abs() / MAX_DW).ceil() as usize).clamp(1, MAX_SUBSTEPS);
        let mut core = self;
        for j in 1..=n {
            let next = if j == n { h } else { H_S * fast::sinh(w0 + (w1 - w0) * j as f32 / n as f32) };
            if next != core.h {
                core = core.substep(p, next - core.h, d);
                core.h = next;
            }
        }
        core
    }
}

/// The output scale that gives a core slope 1 for a quiet sine (its gain at 2 % of full field
/// swing, measured once per core): what makes `x + a·(F − x)` blend without a level step.
pub fn unity(p: &JaParams) -> f32 {
    static TAPE_UNITY: OnceLock<f32> = OnceLock::new();
    static TRANSFORMER_UNITY: OnceLock<f32> = OnceLock::new();
    let measure = || {
        let (n, amp) = (256usize, 0.02f32);
        let mut core = Ja::rest(p, 0.0);
        let mut c = 0.0f64;
        for i in 0..4 * n {
            let s = (std::f64::consts::TAU * i as f64 / n as f64).sin();
            let m = core.step(p, p.h_in * amp * s as f32);
            if i >= 3 * n {
                c += f64::from(m) * s;
            }
        }
        (1.0 / (c / n as f64 / (f64::from(amp) / 2.0))) as f32
    };
    if *p == TAPE {
        *TAPE_UNITY.get_or_init(measure)
    } else if *p == TRANSFORMER {
        *TRANSFORMER_UNITY.get_or_init(measure)
    } else {
        measure()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine of amplitude `amp` (in driven units) through a core, after three settling cycles:
    /// (gain of the fundamental, its phase in degrees, third harmonic re the fundamental in dB).
    fn sine(p: &JaParams, amp: f32) -> (f64, f64, f64) {
        let n = 512usize;
        let mut core = Ja::rest(p, 0.0);
        let (mut re1, mut im1, mut re3, mut im3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for i in 0..4 * n {
            let th = std::f64::consts::TAU * i as f64 / n as f64;
            let m = f64::from(core.step(p, p.h_in * amp * th.sin() as f32));
            if i >= 3 * n {
                re1 += m * th.sin();
                im1 += m * th.cos();
                re3 += m * (3.0 * th).sin();
                im3 += m * (3.0 * th).cos();
            }
        }
        let k = 2.0 / n as f64 / f64::from(amp) * f64::from(unity(p));
        let (g1, g3) = (re1.hypot(im1) * k, re3.hypot(im3) * k);
        (g1, im1.atan2(re1).to_degrees(), 20.0 * (g3 / g1).log10())
    }

    #[test]
    fn quiet_signals_pass_clean_at_unity() {
        for p in [TAPE, TRANSFORMER] {
            let (g, _, h3) = sine(&p, 0.02);
            assert!((g - 1.0).abs() < 1e-3, "{p:?}: {g}");
            // Below the knee the gain stays within 1.5 dB and the third harmonic low.
            for amp in [0.005f32, 0.05, 0.2] {
                let (g, _, h3) = sine(&p, amp);
                assert!((20.0 * g.log10()).abs() < 1.5, "{p:?} at {amp}: {g}");
                if amp <= 0.05 {
                    assert!(h3 < -40.0, "{p:?} at {amp}: H3 {h3:.1} dB");
                }
            }
            assert!(h3 < -45.0, "{p:?}: H3 {h3:.1} dB");
        }
    }

    #[test]
    fn a_driven_core_lags_and_saturates() {
        for p in [TAPE, TRANSFORMER] {
            let (g_mid, phase, _) = sine(&p, 0.3);
            // Biased tape has no loop to lag by; a transformer does.
            let lag = if p == TAPE { -1e-3..1e-3 } else { -15.0..-0.4 };
            assert!(lag.contains(&phase), "{p:?}: phase {phase:.2}°");
            let (g_hot, _, h3) = sine(&p, 3.0);
            assert!(g_hot < 0.7 * g_mid, "{p:?}: {g_mid} → {g_hot}");
            assert!(h3 > -30.0, "{p:?}: H3 {h3:.1} dB");
        }
        println!(
            "lag at 0.3: tape {:.2}°, transformer {:.2}°",
            sine(&TAPE, 0.3).1,
            sine(&TRANSFORMER, 0.3).1
        );
    }

    #[test]
    fn a_tail_fading_through_the_denormals_stays_finite() {
        for p in [TAPE, TRANSFORMER] {
            let mut core = Ja::rest(&p, 0.0);
            let mut h = 1.0f32;
            // 0.7^400 is 1e−62: well past the smallest f32 (which, times 0.7, rounds to itself).
            for _ in 0..400 {
                h *= -0.7;
                assert!(core.step(&p, h).is_finite(), "{p:?} at {h:e}");
            }
            assert!(core.m.abs() < 0.05, "{p:?}: {}", core.m);
        }
    }

    #[test]
    fn the_magnetisation_stays_bounded_and_recovers_from_nan() {
        let p = TAPE;
        let mut core = Ja::rest(&p, 0.0);
        // Huge jumps a sample apart (36 dB of drive at 1× on a high tone).
        for i in 0..10_000 {
            let h = if i % 2 == 0 { 400.0 } else { -400.0 };
            let m = core.step(&p, h);
            assert!(m.is_finite() && m.abs() <= 1.0);
        }
        core.step(&p, f32::NAN);
        assert!(core.step(&p, 0.1).is_finite());
    }

    #[test]
    fn langevin_matches_its_closed_form() {
        let mut worst = (0.0f64, 0.0f64);
        let mut x = -40.0f64;
        while x < 40.0 {
            let (l, d, _) = langevin_all(x as f32);
            let (wl, wd) = if x.abs() < 1e-3 {
                (x / 3.0, 1.0 / 3.0)
            } else {
                (
                    1.0 / x.tanh() - 1.0 / x,
                    1.0 / (x * x) - 1.0 / x.sinh().powi(2),
                )
            };
            worst = (
                worst.0.max((f64::from(l) - wl).abs()),
                worst.1.max((f64::from(d) - wd).abs()),
            );
            x += 0.000_731;
        }
        assert!(worst.0 < 1e-5 && worst.1 < 1e-5, "{worst:?}");
    }

    #[test]
    fn big_steps_stay_on_the_loop() {
        // Sines swinging the field to ±4, ±40 and ±400 in 12 and 48 samples a cycle (a high
        // tone, hard driven, without oversampling) against the same swing in 6144 samples: the
        // magnetisation within 0.005 everywhere on the settled cycle.
        for p in [TAPE, TRANSFORMER] {
            for amp in [4.0f64, 40.0, 400.0] {
                let run = |n: usize| -> Vec<f32> {
                    let mut core = Ja::rest(&p, 0.0);
                    (0..3 * n)
                        .map(|i| {
                            core.step(
                                &p,
                                (amp * (std::f64::consts::TAU * i as f64 / n as f64).sin()) as f32,
                            )
                        })
                        .skip(2 * n)
                        .collect()
                };
                let fine = run(6144);
                for n in [12usize, 48] {
                    let coarse = run(n);
                    let worst = coarse
                        .iter()
                        .enumerate()
                        .map(|(i, m)| (m - fine[i * (6144 / n)]).abs())
                        .fold(0.0f32, f32::max);
                    assert!(worst < 0.005, "{p:?} amp {amp}, {n} a cycle: {worst}");
                }
            }
        }
    }

    #[test]
    fn the_core_is_rate_independent() {
        // The same swing in 64 or 1024 steps per cycle lands on the same loop.
        let p = TRANSFORMER;
        let at = |n: usize| {
            let mut core = Ja::rest(&p, 0.0);
            let mut peak = 0.0f32;
            for i in 0..3 * n {
                let m = core.step(
                    &p,
                    2.0 * (std::f64::consts::TAU * i as f64 / n as f64).sin() as f32,
                );
                if i >= 2 * n && i % (n / 4) == 0 {
                    peak = peak.max(m.abs());
                }
            }
            peak
        };
        assert!((at(64) - at(1024)).abs() < 0.01, "{} {}", at(64), at(1024));
    }
}
