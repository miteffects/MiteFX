//! What every plugin with a measured auto gain (`mite_dsp::auto_gain`) promises, as one test
//! ([`check`]), and how close it comes on real music ([`report`]).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mite_dsp::auto_gain::AutoGain;
use mite_dsp::loudness::KWeighting;

pub const FS: f32 = 44_100.0;
pub type Stereo = [Vec<f32>; 2];

/// A plugin's engine, as the checks drive it.
pub trait Rig {
    type Settings: Clone + Send;
    type Engine;

    /// An engine at [`FS`], offline, with auto gain on; measured with `auto`, else by its law.
    fn make(auto: Option<Arc<AutoGain>>, s: &Self::Settings) -> Self::Engine;
    /// `x` in place, in blocks; returns the latency.
    fn play(e: &mut Self::Engine, x: &mut Stereo, s: &Self::Settings) -> usize;
    /// Settings a user might have on music at `level` dBFS RMS.
    fn random(g: &mut Rng, level: f32) -> Self::Settings;
}

pub struct Rng(u32);
impl Rng {
    pub fn r(&mut self, a: f32, b: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        a + (b - a) * (self.0 as f32 / u32::MAX as f32)
    }
}

fn blocks(x: &[&[f32]; 2]) -> Vec<f64> {
    let n = FS as usize / 10;
    let mut out = vec![0.0; x[0].len() / n];
    for ch in x {
        let mut k = KWeighting::new(f64::from(FS));
        for (o, b) in out.iter_mut().zip(ch.chunks_exact(n)) {
            *o += b.iter().map(|v| k.run(*v).powi(2)).sum::<f64>() / n as f64;
        }
    }
    out
}

/// How much louder `y` (`late` samples late) is than `x`, dB (gated on `x`).
pub fn change(x: &Stereo, y: &Stereo, late: usize) -> f64 {
    let n = x[0].len() - late;
    let (i, o) = (blocks(&[&x[0][..n], &x[1][..n]]), blocks(&[&y[0][late..], &y[1][late..]]));
    let mean = i.iter().sum::<f64>() / i.len() as f64;
    let sum = |v: &[f64]| (3..i.len()).filter(|&k| i[k] > (mean * 0.1).max(1e-7)).map(|k| v[k]).sum::<f64>();
    10.0 * (sum(&o) / sum(&i)).log10()
}

fn played<R: Rig>(e: &mut R::Engine, x: &Stereo, s: &R::Settings) -> (Stereo, usize) {
    let mut y = x.clone();
    let late = R::play(e, &mut y, s);
    (y, late)
}

/// A control moved, and its answer waited for. False when there was too little sound to measure.
fn touch(auto: &AutoGain, answered: impl Fn() -> bool) -> f64 {
    let t = Instant::now();
    auto.touch();
    while !(auto.exact() && answered()) && t.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(1));
    }
    // The sample comes first, its answer after it: they are done when nothing changes any more.
    let (mut last, mut since) = (auto.offsets_db(), Instant::now());
    let mut done = t.elapsed();
    while since.elapsed() < Duration::from_millis(700) {
        std::thread::sleep(Duration::from_millis(5));
        if auto.offsets_db() != last {
            (last, since, done) = (auto.offsets_db(), Instant::now(), t.elapsed());
        }
    }
    done.as_secs_f64() * 1000.0
}

/// Notes in three registers, dying away.
fn music(seconds: f32, gain: f32) -> Stereo {
    let x = |side: f32| {
        (0..(seconds * FS) as usize)
            .map(|i| {
                let t = i as f32 / FS;
                let note = |f: f32, rate: f32, a: f32| a * ((t * rate).fract() * -4.0).exp() * (t * f * std::f32::consts::TAU).sin();
                gain * (note(80.0, 2.0, 0.6) + side * note(900.0, 3.1, 0.3) + note(5000.0, 5.3, 0.06))
            })
            .collect()
    };
    [x(1.0), x(0.6)]
}

/// The level holds at every one of `settings` within `within` dB, on quiet and loud music; nothing
/// but a moved control changes the gain; a reopened session plays the same.
pub fn check<R: Rig>(settings: &[R::Settings], within: f64) {
    let first = &settings[0];
    for gain in [0.08, 0.8] {
        let x = music(4.0, gain);
        let auto = Arc::new(AutoGain::default());
        let mut e = R::make(Some(auto.clone()), first);
        played::<R>(&mut e, &x, first);
        // Heard, not touched: the law still.
        assert!(!auto.exact(), "it measured by itself");
        touch(&auto, || true);
        assert!(auto.exact(), "no measurement");
        for (k, s) in settings.iter().enumerate() {
            // The glides and envelopes settle first.
            played::<R>(&mut e, &music(1.0, gain), s);
            let (y, late) = played::<R>(&mut e, &x, s);
            let off = change(&x, &y, late);
            assert!(off.abs() < within, "gain {gain}, settings {k}: {off:+.2} dB");
        }
        // Nothing moves by itself, and the same settings bring the same gain back.
        played::<R>(&mut e, &music(0.5, gain), first);
        let kept = (auto.offsets_db(), auto.save());
        for g in [1.0, 0.01, 0.0] {
            played::<R>(&mut e, &music(4.0, g), first);
        }
        assert_eq!((auto.offsets_db(), auto.save()), kept, "it moved by itself");
        // Reopened.
        let again = Arc::new(AutoGain::default());
        again.load(kept.1.as_deref());
        assert_eq!(again.offsets_db(), kept.0);
        let (mut a, mut b) = (R::make(Some(auto.clone()), first), R::make(Some(again), first));
        for s in settings {
            assert!(played::<R>(&mut a, &x, s).0 == played::<R>(&mut b, &x, s).0, "a reopened session plays differently");
        }
    }
}

fn read(dir: &str, channels: usize) -> Vec<(String, Stereo)> {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "f32")).collect();
    files.sort();
    let one = |p: &std::path::PathBuf| {
        let x: Vec<f32> = std::fs::read(p).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        (p.file_stem().unwrap().to_string_lossy().into_owned(), std::array::from_fn(|c| x.iter().skip(c % channels).step_by(channels).copied().collect()))
    };
    files.iter().map(one).collect()
}

fn stat(name: &str, v: impl Iterator<Item = f64>) {
    let mut v: Vec<f64> = v.map(f64::abs).collect();
    v.sort_by(f64::total_cmp);
    if let Some(worst) = v.last() {
        println!("  {name:<34} avg {:5.2}  95 % under {:5.2}  worst {worst:5.2}  ({})", v.iter().sum::<f64>() / v.len() as f64, v[(v.len() - 1) * 95 / 100], v.len());
    }
}

/// On real music: 6 s play, a control is moved, and the 8 s after it are compared with their
/// input. Folders of raw 44.1 kHz `.f32` in `MITEFX_MIXES` (stereo) and `MITEFX_TRACKS` (mono);
/// does nothing without them.
pub fn report<R: Rig>(cases: usize) {
    let (Ok(mixes), Ok(tracks)) = (std::env::var("MITEFX_MIXES"), std::env::var("MITEFX_TRACKS")) else {
        println!("set MITEFX_MIXES and MITEFX_TRACKS");
        return;
    };
    struct Case { mix: bool, exact: bool, law: f64, same: f64, next: f64, ms: f64, about: String }
    let (mixes, tracks) = (read(&mixes, 2), read(&tracks, 1));
    let (next, all) = (AtomicUsize::new(0), Mutex::new(Vec::<Case>::new()));
    let sec = FS as usize;
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                if k >= cases {
                    return;
                }
                let mix = k % 2 == 0;
                let from = if mix { &mixes } else { &tracks };
                let (name, x) = &from[k / 2 % from.len()];
                let mut g = Rng(0x9e37 + 7919 * k as u32);
                (0..5).for_each(|_| { g.r(0.0, 1.0); });
                let gain = 10f32.powf(g.r(-14.0, 0.0) / 20.0);
                let level = |at: usize, n: usize| 10.0 * (x[0][at..at + n].iter().map(|v| v * v * gain * gain).sum::<f32>() / n as f32 + 1e-12).log10();
                let (mut at, mut db) = (0, -99.0);
                for _ in 0..50 {
                    at = g.r(0.0, (x[0].len() - 14 * sec) as f32) as usize;
                    db = level(at + 2 * sec, 4 * sec);
                    if db > -50.0 && level(at + 6 * sec, 8 * sec) > -50.0 { break; }
                }
                let cut = |a: usize, b: usize| -> Stereo { std::array::from_fn(|c| x[c][at + a * sec..at + b * sec].iter().map(|v| v * gain).collect()) };
                let (heard, last4, after) = (cut(0, 6), cut(2, 6), cut(6, 14));
                let s = R::random(&mut g, db);
                let measure = |auto: Option<Arc<AutoGain>>, x: &Stereo| {
                    let mut e = R::make(auto, &s);
                    let (y, late) = played::<R>(&mut e, x, &s);
                    change(x, &y, late)
                };
                let auto = Arc::new(AutoGain::default());
                let mut e = R::make(Some(auto.clone()), &s);
                played::<R>(&mut e, &heard, &s);
                let before = auto.offsets_db();
                let ms = touch(&auto, || auto.offsets_db() != before);
                drop(e);
                let case = Case { mix, exact: auto.exact(), law: measure(None, &after), same: measure(Some(auto.clone()), &last4), next: measure(Some(auto.clone()), &after), ms, about: format!("{name} at {:.0} s, {db:.0} dB", at as f32 / FS) };
                all.lock().unwrap().push(case);
            });
        }
    });
    let mut all = all.into_inner().unwrap();
    println!("{} of {} heard too little to measure; the others, out against in, dB:", all.iter().filter(|c| !c.exact).count(), all.len());
    all.retain(|c| c.exact);
    for (what, mix) in [("mixes", true), ("tracks", false)] {
        let of = |f: fn(&Case) -> f64| all.iter().filter(|c| c.mix == mix).map(f).collect::<Vec<_>>().into_iter();
        stat(&format!("{what}: law, next 8 s"), of(|c| c.law));
        stat(&format!("{what}: measured, same 4 s"), of(|c| c.same));
        stat(&format!("{what}: measured, next 8 s"), of(|c| c.next));
    }
    println!("answer: average {:.0} ms, worst {:.0} (six at a time)", all.iter().map(|c| c.ms).sum::<f64>() / all.len().max(1) as f64, all.iter().map(|c| c.ms).fold(0.0, f64::max));
    all.sort_by(|a, b| b.same.abs().total_cmp(&a.same.abs()));
    all.iter().take(4).for_each(|c| println!("  {:+.1} (next {:+.1}, law {:+.1}) {}", c.same, c.next, c.law, c.about));
}
