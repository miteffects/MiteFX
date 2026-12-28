//! What a transport stop and play does to a plugin's sound, measured as a host would see it: each
//! installed CLAP bundle, loaded with a saved state (JSON, e.g. decoded from a REAPER project),
//! plays a stereo f32 file (interleaved) three ways: straight through; stopped halfway
//! (a short silence, then `reset()`, which is what nih-plug runs on start_processing) and played
//! on from the same sample; and fresh, loaded and played from that sample (a first play). Blocks
//! after the restart are paced in real time, so designs on worker threads arrive when they would
//! in a DAW. Prints, per span after the restart, the low (<200 Hz), mid and high (>5 kHz) energy of
//! the restarted and the fresh run against the straight one, in dB: a restart that sounds the
//! same at once reads near 0 everywhere (the first spans read silence for a plugin's latency).
//!
//! `cargo run --profile fasttest -p mite-plugin --example reset_probe -- <fs> <audio.f32> <bundle.clap> <clap id> <state.json> [...]`

use std::time::{Duration, Instant};

use mite_plugin::testing::ClapInstance;

const BLOCK: usize = 512;

/// An RBJ biquad (low or high pass, Q 0.707), enough to split bands for a measurement.
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(fs: f64, f: f64, high: bool) -> Self {
        let w = std::f64::consts::TAU * f / fs;
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let c = w.cos();
        let a0 = 1.0 + alpha;
        let b = if high { [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0] } else { [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0] };
        Self { b: b.map(|v| v / a0), a: [-2.0 * c / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Per-sample band powers (low, mid, high) of a stereo signal's mid channel.
fn bands(l: &[f32], r: &[f32], fs: f64) -> Vec<[f64; 3]> {
    let (mut lp, mut lp2) = (Biquad::new(fs, 200.0, false), Biquad::new(fs, 200.0, false));
    let (mut hp, mut hp2) = (Biquad::new(fs, 5000.0, true), Biquad::new(fs, 5000.0, true));
    l.iter()
        .zip(r)
        .map(|(a, b)| {
            let x = f64::from(a + b) * 0.5;
            let lo = lp2.run(lp.run(x));
            let hi = hp2.run(hp.run(x));
            let mid = x - lo - hi;
            [lo * lo, mid * mid, hi * hi]
        })
        .collect()
}

fn run(p: &mut ClapInstance, l: &[f32], r: &[f32], pace: bool, out: &mut [Vec<f32>; 2]) {
    let start = Instant::now();
    for (k, (bl, br)) in l.chunks(BLOCK).zip(r.chunks(BLOCK)).enumerate() {
        let mut b = vec![bl.to_vec(), br.to_vec()];
        p.process(&mut b, &[]);
        out[0].extend_from_slice(&b[0]);
        out[1].extend_from_slice(&b[1]);
        if pace {
            let due = start + Duration::from_secs_f64(((k + 1) * BLOCK) as f64 / 44100.0);
            if let Some(d) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fs: f64 = args[0].parse().expect("fs");
    let bytes = std::fs::read(&args[1]).expect("audio");
    let inter: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4 bytes"))).collect();
    let l: Vec<f32> = inter.iter().step_by(2).copied().collect();
    let r: Vec<f32> = inter.iter().skip(1).step_by(2).copied().collect();
    let half = (l.len() / 2) / BLOCK * BLOCK;
    let spans: [(f64, f64); 10] = [(0.0, 0.025), (0.025, 0.05), (0.05, 0.1), (0.1, 0.2), (0.2, 0.5), (0.5, 1.0), (1.0, 2.0), (2.0, 4.0), (4.0, 8.0), (8.0, 16.0)];
    print!("{:<34}", "plugin  [low/mid/high dB, restarted - straight]");
    for (a, b) in spans {
        print!(" {:>17}", format!("{}-{} s", a, b));
    }
    println!();
    for t in args[2..].chunks(3) {
        let dir = std::path::Path::new(&t[0]);
        let so = if dir.is_dir() { std::fs::read_dir(dir).expect("bundle").flatten().map(|e| e.path()).find(|p| p.is_file()).expect("library") } else { dir.to_path_buf() };
        // SAFETY: a CLAP bundle built from this workspace; the library outlives its plugin.
        let lib = unsafe { libloading::Library::new(&so) }.expect("load bundle");
        // SAFETY: `clap_entry` is the CLAP entry point, a static in the library.
        let entry: &'static clap_sys::entry::clap_plugin_entry = unsafe { &**lib.get::<*const clap_sys::entry::clap_plugin_entry>(b"clap_entry\0").expect("clap_entry") };
        let state = std::fs::read(&t[2]).expect("state");
        let mut straight = [Vec::new(), Vec::new()];
        let mut restarted = [Vec::new(), Vec::new()];
        {
            let mut p = ClapInstance::new(entry, &t[1]);
            assert!(p.load(&state), "state load failed for {}", t[1]);
            p.activate(fs, BLOCK as u32);
            // Let worker designs land before the straight run, as a song playing for a while has.
            run(&mut p, &l[..half], &r[..half], true, &mut [Vec::new(), Vec::new()]);
            run(&mut p, &l[..half], &r[..half], false, &mut [Vec::new(), Vec::new()]);
            run(&mut p, &l, &r, false, &mut straight);
            for c in &mut straight {
                c.drain(..half);
            }
        }
        {
            let mut p = ClapInstance::new(entry, &t[1]);
            assert!(p.load(&state), "state load failed for {}", t[1]);
            p.activate(fs, BLOCK as u32);
            run(&mut p, &l[..half], &r[..half], true, &mut [Vec::new(), Vec::new()]);
            run(&mut p, &l[..half], &r[..half], false, &mut [Vec::new(), Vec::new()]);
            run(&mut p, &l[..half], &r[..half], false, &mut [Vec::new(), Vec::new()]);
            // Stopped: REAPER keeps running FX on silence, then play resets.
            let silence = vec![0.0f32; (fs * 0.5) as usize / BLOCK * BLOCK];
            run(&mut p, &silence, &silence, true, &mut [Vec::new(), Vec::new()]);
            p.reset();
            run(&mut p, &l[half..], &r[half..], true, &mut restarted);
        }
        // Fresh: loaded and played from the same sample, as the first play after opening a project.
        let mut fresh = [Vec::new(), Vec::new()];
        {
            let mut p = ClapInstance::new(entry, &t[1]);
            assert!(p.load(&state), "state load failed for {}", t[1]);
            p.activate(fs, BLOCK as u32);
            run(&mut p, &l[half..], &r[half..], true, &mut fresh);
        }
        let a = bands(&straight[0], &straight[1], fs);
        let stem = std::path::Path::new(&t[2]).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
        for (label, other) in [("restart", &restarted), ("fresh", &fresh)] {
            let b = bands(&other[0], &other[1], fs);
            print!("{:<34}", format!("{} {} {label}", p_name(&t[1]), stem));
            for (s0, s1) in spans {
                let (i0, i1) = ((s0 * fs) as usize, ((s1 * fs) as usize).min(a.len()));
                let mut d = [0.0; 3];
                for (k, dk) in d.iter_mut().enumerate() {
                    let ea: f64 = a[i0..i1].iter().map(|v| v[k]).sum::<f64>() + 1e-12;
                    let eb: f64 = b[i0..i1].iter().map(|v| v[k]).sum::<f64>() + 1e-12;
                    *dk = 10.0 * (eb / ea).log10();
                }
                print!(" {:>17}", format!("{:+.1}/{:+.1}/{:+.1}", d[0], d[1], d[2]));
            }
            println!();
        }
        drop(lib);
    }
}

fn p_name(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or(id)
}
