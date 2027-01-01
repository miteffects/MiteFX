//! The decay plot's spectra: the input as a quiet filled shape, the reverb alone as a
//! brighter one, both in grey: the colours are the two EQs' (Multiband's, on the plot's own dB scale).

use std::time::Instant;

use mite_dsp::analyzer::{spectrum_point_freq, Analyzer, LogSpectrum, SPECTRUM_POINTS};
use mite_ui::kurbo::{Affine, Point, Rect, Stroke};
use mite_ui::peniko::Fill;
use mite_ui::DrawCx;

use super::{PLOT_W, PLOT_X0};
use mite_ui::widgets::history::smooth_path;
use crate::VerbShared;

pub use mite_dsp::analyzer::ANALYZER_SIZE;

/// The plot's levels at its top and bottom, dB on the analyzer's scale.
const TOP_DB: f32 = -6.0;
const BOTTOM_DB: f32 = -96.0;
const RISE_S: f64 = 0.06;
const FALL_S: f64 = 0.3;

pub fn freq_x(f: f64) -> f64 {
    PLOT_X0 + PLOT_W * (f / 20.0).ln() / 1000f64.ln()
}

pub struct Spectrum {
    analyzer: Analyzer,
    log: LogSpectrum,
    samples: Vec<f32>,
    power: Vec<f32>,
    targets: [Vec<f32>; 2],
    /// Input and output as drawn (eased: 60 ms up, 300 ms down).
    pub curves: [Vec<f32>; 2],
    last: Instant,
}

impl Spectrum {
    pub fn new() -> Self {
        let analyzer = Analyzer::new(ANALYZER_SIZE);
        let bins = analyzer.bins();
        Self {
            analyzer,
            log: LogSpectrum::new(ANALYZER_SIZE, 48_000.0),
            samples: vec![0.0; ANALYZER_SIZE],
            power: vec![0.0; bins],
            targets: [vec![-150.0; SPECTRUM_POINTS], vec![-150.0; SPECTRUM_POINTS]],
            curves: [vec![-150.0; SPECTRUM_POINTS], vec![-150.0; SPECTRUM_POINTS]],
            last: Instant::now(),
        }
    }

    /// Reads both taps (at most once per display refresh) and eases the curves towards them.
    /// Whether anything moved.
    pub fn update(&mut self, shared: &VerbShared, dt: f64) -> bool {
        let fs = f64::from(shared.sample_rate.load()).max(1.0);
        if fs != self.log.sample_rate() {
            self.log = LogSpectrum::new(ANALYZER_SIZE, fs);
        }
        if self.last.elapsed().as_secs_f64() >= 0.0155 {
            self.last = Instant::now();
            for (tap, target) in [&shared.spectrum, &shared.wet].into_iter().zip(self.targets.iter_mut()) {
                tap.read_latest(&mut self.samples);
                if self.samples.iter().all(|s| s.abs() < 1e-7) {
                    target.iter_mut().for_each(|t| *t = -150.0);
                } else {
                    self.analyzer.analyze_power(&self.samples, &mut self.power);
                    self.log.read(&self.power, target);
                }
            }
        }
        let rise = (1.0 - (-dt / RISE_S).exp()) as f32;
        let fall = (1.0 - (-dt / FALL_S).exp()) as f32;
        let mut moved = false;
        for (curve, target) in self.curves.iter_mut().zip(&self.targets) {
            for (v, &t) in curve.iter_mut().zip(target) {
                let next = *v + (t - *v) * if t > *v { rise } else { fall };
                moved |= (next - *v).abs() > 0.02;
                *v = next;
            }
        }
        moved
    }

    /// Draws the spectra in `area`.
    pub fn draw(&self, cx: &mut DrawCx<'_>, area: Rect) {
        let theme = cx.theme;
        let y = |db: f32| area.y0 + 4.0 + f64::from((TOP_DB - db.clamp(BOTTOM_DB, TOP_DB)) / (TOP_DB - BOTTOM_DB)) * (area.height() - 8.0);
        let [pre, post] = &self.curves;
        if !pre.iter().chain(post).any(|&v| v > BOTTOM_DB) {
            return;
        }
        // Only the points inside 20 Hz–20 kHz: the glow layer is not clipped by the plot.
        let inside: Vec<usize> = (0..SPECTRUM_POINTS).filter(|&i| (20.0..=20_000.0).contains(&spectrum_point_freq(i))).collect();
        let xs: Vec<f64> = inside.iter().map(|&i| freq_x(spectrum_point_freq(i))).collect();
        let at = |v: &[f32]| -> Vec<Point> { xs.iter().zip(&inside).map(|(&x, &i)| Point::new(x, y(v[i]))).collect() };
        cx.begin_clip(&area);
        // The input: a quiet filled shape.
        let pre_pts = at(pre);
        let pre_curve = smooth_path(&pre_pts);
        let mut fill = pre_curve.clone();
        fill.line_to((pre_pts[pre_pts.len() - 1].x, area.y1));
        fill.line_to((pre_pts[0].x, area.y1));
        fill.close_path();
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.spectrum_pre.multiply_alpha(0.06), None, &fill);
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.spectrum_pre.multiply_alpha(0.45), None, &pre_curve);
        if post.iter().any(|&v| v > BOTTOM_DB) {
            let pts = at(post);
            let curve = smooth_path(&pts);
            let mut fill = curve.clone();
            fill.line_to((pts[pts.len() - 1].x, area.y1));
            fill.line_to((pts[0].x, area.y1));
            fill.close_path();
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.spectrum_pre.multiply_alpha(0.12), None, &fill);
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.spectrum_pre.multiply_alpha(0.85), None, &curve);
        }
        cx.end_clip();
    }
}
