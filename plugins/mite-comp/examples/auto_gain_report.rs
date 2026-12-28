//! The measured auto makeup on real tracks, through the whole engine: 8 s play, a control is
//! moved, and the 10 s after it are compared with their input (K-weighted, gated).
//!
//! `cargo run --profile fasttest -p mite_comp --example auto_gain_report -- <folder of mono 44.1 kHz .f32> [cases]`

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mite_comp::auto_gain::AutoGain;
use mite_comp::dsp::{record, CompEngine, Output};
use mite_core::HistoryTap;
use mite_dsp::dynamics::{CompSettings, Detector, Quadrant, Smart, Stage, STAGES, STYLES};
use mite_dsp::loudness::KWeighting;

const FS: f32 = 44_100.0;

struct Rng(u32);
impl Rng {
    fn u(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
    fn r(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.u()
    }
    fn log(&mut self, a: f32, b: f32) -> f32 {
        self.r(a.ln(), b.ln()).exp()
    }
    fn n(&mut self, n: usize) -> usize {
        ((self.u() * n as f32) as usize).min(n - 1)
    }
}

type Stereo = [Vec<f32>; 2];

fn blocks(x: &[&[f32]; 2]) -> Vec<f64> {
    let mut out = vec![0.0; x[0].len() / 4410];
    for ch in x {
        let mut k = KWeighting::new(f64::from(FS));
        for (o, b) in out.iter_mut().zip(ch.chunks_exact(4410)) {
            *o += b.iter().map(|v| k.run(*v).powi(2)).sum::<f64>() / 4410.0;
        }
    }
    out
}

fn change(x: &[&[f32]; 2], y: &[&[f32]; 2]) -> f64 {
    let (i, o) = (blocks(x), blocks(y));
    let mean = i.iter().sum::<f64>() / i.len() as f64;
    let sum = |v: &[f64]| (0..i.len()).filter(|&k| i[k] > (mean * 0.1).max(1e-7)).map(|k| v[k]).sum::<f64>();
    10.0 * (sum(&o) / sum(&i)).log10()
}

fn run(e: &mut CompEngine, x: &[&[f32]; 2], key: Option<&[f32]>, s: impl Fn(usize) -> CompSettings) -> Stereo {
    let h = HistoryTap::<{ record::WIDTH }>::new(64);
    let mut y = [x[0].to_vec(), x[1].to_vec()];
    let mut at = 0;
    while at < y[0].len() {
        let end = (at + 512).min(y[0].len());
        let [a, b] = &mut y;
        let k = key.map(|k| [&k[at..end], &k[at..end]]);
        e.process(&mut [&mut a[at..end], &mut b[at..end]], k.as_ref().map(|k| &k[..]), &s(at), &Output::default(), &h);
        at = end;
    }
    y
}

fn settings(g: &mut Rng, level: f32) -> CompSettings {
    let mut stages = [Stage { on: false, ..Stage::default() }; STAGES];
    let n = if g.u() < 0.7 { 1 } else { 2 };
    for st in stages.iter_mut().take(n) {
        *st = Stage { on: true, quadrant: Quadrant::Compress, threshold_db: (level + g.r(-15.0, 12.0)).clamp(-60.0, 0.0), ratio: g.log(1.3, 100.0), knee_db: g.r(0.0, 24.0), attack_ms: g.log(0.05, 100.0), release_ms: g.log(5.0, 1000.0), detector: Detector::from_index(g.n(3)), auto_release: g.u() < 0.2, ..Stage::default() };
    }
    CompSettings { stages, style: STYLES[g.n(STYLES.len())], feedback: g.u() < 0.15, smart: Smart::from_index(if g.u() < 0.6 { 0 } else { g.n(4) }), auto_makeup: true, ..CompSettings::default() }
}

fn stat(name: &str, mut v: Vec<f64>) {
    if v.is_empty() {
        return;
    }
    v.iter_mut().for_each(|x| *x = x.abs());
    v.sort_by(f64::total_cmp);
    let q = |p: f64| v[((v.len() - 1) as f64 * p) as usize];
    println!("  {name:<44} avg {:4.2}  half under {:4.2}  95 % under {:5.2}  worst {:5.2}  ({})", v.iter().sum::<f64>() / v.len() as f64, q(0.5), q(0.95), q(1.0), v.len());
}

struct Case {
    what: &'static str,
    /// The music's own change of level after the move.
    shift: f64,
    law: f64,
    same: f64,
    next: f64,
    automated: f64,
    reopened: f64,
    text: usize,
    wait_ms: f64,
    about: String,
}

fn main() {
    let dir = std::env::args().nth(1).expect("folder");
    let cases: usize = std::env::args().nth(2).map_or(240, |v| v.parse().unwrap());
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "f32")).collect();
    files.sort();
    let tracks: Vec<(String, Vec<f32>)> = files.iter().map(|p| (p.file_stem().unwrap().to_string_lossy().into_owned(), std::fs::read(p).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())).collect();
    let next = AtomicUsize::new(0);
    let all = Mutex::new(Vec::<Case>::new());
    let sec = FS as usize;
    std::thread::scope(|sc| {
        for _ in 0..8 {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                if k >= cases {
                    return;
                }
                let (name, x) = &tracks[k % tracks.len()];
                let other = &tracks[(k + 1) % tracks.len()].1;
                let mut g = Rng(0x9e37 + 7919 * k as u32);
                (0..5).for_each(|_| { g.u(); });
                let p = |s: &[f32]| 10.0 * (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32 + 1e-12).log10();
                let (mut at, mut level) = (0, -99.0);
                for _ in 0..50 {
                    at = 8 * sec + g.n(x.len() - 18 * sec);
                    level = p(&x[at - 4 * sec..at]);
                    if level > -55.0 && p(&x[at..at + 10 * sec]) > -55.0 { break; }
                }
                let mut s = settings(&mut g, level);
                let what = ["mono", "stereo", "stereo, unlinked", "mid/side", "sidechain", "lookahead"][k / tracks.len() % 6];
                let from = at - 8 * sec;
                let l = &x[from..at + 10 * sec];
                let r: Vec<f32> = if matches!(what, "mono") { l.to_vec() } else { l.iter().enumerate().map(|(i, v)| 0.4 * v + 0.5 * other[(from + i) % other.len()]).collect() };
                let key: Option<Vec<f32>> = (what == "sidechain").then(|| (0..l.len()).map(|i| other[(from + i) % other.len()]).collect());
                match what {
                    "stereo, unlinked" => s.link = 0.0,
                    "mid/side" => (s.mid_side, s.link) = (true, g.u()),
                    "sidechain" => s.external_key = true,
                    "lookahead" => s.lookahead_ms = 10.0,
                    _ => {}
                }
                let cut = 8 * sec;
                let (heard, after) = ([&l[..cut], &r[..cut]], [&l[cut..], &r[cut..]]);
                let (k1, k2) = (key.as_ref().map(|k| &k[..cut]), key.as_ref().map(|k| &k[cut..]));
                let make = |auto: Option<Arc<AutoGain>>, s: &CompSettings| {
                    let mut e = CompEngine::new(FS, s);
                    if let Some(a) = auto { e.measure_auto(a); }
                    e.set_offline(true);
                    e.reset(s, &Output::default());
                    e
                };
                let late = |e: &CompEngine, x: &Stereo| -> Stereo { let d = e.latency(); std::array::from_fn(|c| x[c][d..].to_vec()) };
                let judge = |e: &CompEngine, x: &[&[f32]; 2], y: &Stereo| { let y = late(e, y); let n = y[0].len(); change(&[&x[0][..n], &x[1][..n]], &[&y[0], &y[1]]) };
                let mut plain = make(None, &s);
                let y = run(&mut plain, &after, k2, |_| s);
                let law = judge(&plain, &after, &y);
                let auto = Arc::new(AutoGain::default());
                let mut e = make(Some(auto.clone()), &s);
                run(&mut e, &heard, k1, |_| s);
                let t0 = Instant::now();
                let before = auto.offset_db();
                auto.touch();
                while (auto.offset_db() == before || !auto.exact()) && t0.elapsed() < Duration::from_millis(1500) { std::thread::sleep(Duration::from_millis(1)); }
                let wait_ms = t0.elapsed().as_secs_f64() * 1000.0;
                e.reset(&s, &Output::default());
                let y = run(&mut e, &heard, k1, |_| s);
                let last4 = [&heard[0][4 * sec..], &heard[1][4 * sec..]];
                let same = judge(&e, &last4, &[y[0][4 * sec..].to_vec(), y[1][4 * sec..].to_vec()]);
                e.reset(&s, &Output::default());
                let y = run(&mut e, &after, k2, |_| s);
                let nxt = judge(&e, &after, &y);
                // Reopened: another engine from the saved text plays exactly the same.
                let text = auto.save().unwrap_or_default();
                let b = Arc::new(AutoGain::default());
                b.load(Some(&text));
                let mut e2 = make(Some(b.clone()), &s);
                let y2 = run(&mut e2, &after, k2, |_| s);
                let reopened = y.iter().flatten().zip(y2.iter().flatten()).map(|(a, b)| f64::from((a - b).abs())).fold(0.0, f64::max);
                // The threshold automated 10 dB away, nobody touching anything.
                let mut m = s;
                let by = if k % 2 == 0 { -10.0 } else { 10.0 };
                m.stages.iter_mut().for_each(|st| st.threshold_db = (st.threshold_db + by).clamp(-60.0, 0.0));
                run(&mut e2, &[&after[0][..sec], &after[1][..sec]], k2.map(|k| &k[..sec]), |_| m);
                let y = run(&mut e2, &after, k2, |_| m);
                let automated = judge(&e2, &after, &y);
                let shift = { let (a, b) = (blocks(&after), blocks(&last4)); let lv = |v: &[f64]| { let m = v.iter().sum::<f64>() / v.len() as f64; let g: Vec<f64> = v.iter().copied().filter(|p| *p > m * 0.1).collect(); 10.0 * (g.iter().sum::<f64>() / g.len().max(1) as f64 + 1e-14).log10() }; lv(&a) - lv(&b) };
                let st = s.stages[0];
                all.lock().unwrap().push(Case { what, shift, law, same, next: nxt, automated, reopened, text: text.len(), wait_ms, about: format!("{name}: {:.0} dB {:.1}:1 at {:.1} rel {:.0} {:?} {:?} fb {} shift {shift:+.1}", st.threshold_db, st.ratio, st.attack_ms, st.release_ms, st.detector, s.smart, s.feedback) });
            });
        }
    });
    let all = all.into_inner().unwrap();
    println!("out against in, dB");
    stat("the law from the settings, next 10 s", all.iter().map(|c| c.law).collect());
    stat("measured, the same 4 s", all.iter().map(|c| c.same).collect());
    stat("measured, next 10 s", all.iter().map(|c| c.next).collect());
    stat("measured, next 10 s, level within 1 dB", all.iter().filter(|c| c.shift.abs() < 1.0).map(|c| c.next).collect());
    stat("measured, threshold automated 10 dB", all.iter().map(|c| c.automated).collect());
    for w in ["mono", "stereo", "stereo, unlinked", "mid/side", "sidechain", "lookahead"] {
        stat(&format!("{w}: same 4 s"), all.iter().filter(|c| c.what == w).map(|c| c.same).collect());
    }
    let max = |f: &dyn Fn(&Case) -> f64| all.iter().map(f).fold(0.0, f64::max);
    println!("reopened: largest difference {:e}; saved text at most {} kB; answer after a touch: worst {:.0} ms, average {:.0}", max(&|c| c.reopened), max(&|c| c.text as f64) / 1000.0, max(&|c| c.wait_ms), all.iter().map(|c| c.wait_ms).sum::<f64>() / all.len() as f64);
    let mut w: Vec<_> = all.iter().collect();
    w.sort_by(|a, b| b.same.abs().total_cmp(&a.same.abs()));
    println!("worst on the same 4 s");
    w.iter().take(8).for_each(|c| println!("  {:+.1} (next {:+.1}, law {:+.1}, {:.0} ms, {} kB) {} {}", c.same, c.next, c.law, c.wait_ms, c.text / 1000, c.what, c.about));
}
