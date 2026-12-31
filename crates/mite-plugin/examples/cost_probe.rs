//! What an installed CLAP plugin costs with a saved state: loading, memory and threads per instance,
//! the audio thread's time (mean, 99th percentile, worst block), in silence, and what its own
//! threads burn while nothing happens (and how often they wake). One process per plugin and state, so memory is its own.
//!
//! `cargo run --profile fasttest -p mite-plugin --example cost_probe -- <fs> <block> <bundle.clap> <clap id> [state.json]`

use std::time::{Duration, Instant};

use mite_plugin::testing::ClapInstance;

/// Private memory in MB, threads, CPU seconds of this process.
fn usage() -> (f64, usize, f64) {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let kb: f64 = read("/proc/self/smaps_rollup").lines().filter(|l| l.starts_with("Private_Dirty")).filter_map(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()).sum();
    let threads = std::fs::read_dir("/proc/self/task").map_or(0, Iterator::count);
    let sched: f64 = std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten().filter_map(|t| read(&format!("{}/schedstat", t.path().display())).split_whitespace().next()?.parse::<f64>().ok()).sum();
    (kb / 1024.0, threads, sched / 1e9)
}

/// How often this process's threads have gone to sleep so far, but for this one.
fn naps() -> u64 {
    let me = std::process::id().to_string();
    let of = |t: std::fs::DirEntry| -> Option<u64> { std::fs::read_to_string(t.path().join("status")).ok()?.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))?.trim().parse().ok() };
    std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten().filter(|t| t.file_name().to_string_lossy() != me).filter_map(of).sum()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fs: f64 = args[0].parse().expect("fs");
    let block: usize = args[1].parse().expect("block");
    let dir = std::path::Path::new(&args[2]);
    let so = if dir.is_dir() { std::fs::read_dir(dir).expect("bundle").flatten().map(|e| e.path()).find(|p| p.is_file()).expect("library") } else { dir.to_path_buf() };
    let state = args.get(4).map(|p| std::fs::read(p).expect("state"));
    let t0 = Instant::now();
    // SAFETY: a CLAP bundle built from this workspace; never unloaded.
    let lib = Box::leak(Box::new(unsafe { libloading::Library::new(&so) }.expect("load bundle")));
    // SAFETY: `clap_entry` is the CLAP entry point, a static in the library.
    let entry: &'static clap_sys::entry::clap_plugin_entry = unsafe { &**lib.get::<*const clap_sys::entry::clap_plugin_entry>(b"clap_entry\0").expect("clap_entry") };
    let load = t0.elapsed().as_secs_f64() * 1e3;
    let (m0, th0, _) = usage();
    let make = || {
        let mut p = ClapInstance::new(entry, &args[3]);
        if let Some(s) = &state {
            assert!(p.load(s), "state load failed");
        }
        p.activate(fs, block as u32);
        p
    };
    let t0 = Instant::now();
    let mut p = make();
    let create = t0.elapsed().as_secs_f64() * 1e3;
    let mut seed = 1u32;
    let mut low = 0.0f32;
    let mut sound = |i: usize, silent: bool| -> Vec<Vec<f32>> {
        let mut b = vec![vec![0.0f32; block]; 2];
        if !silent {
            for k in 0..block {
                let n = (i * block + k) as f64 / fs;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let w = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                low += 0.05 * (w - low);
                let hit = (-((n % 0.5) * 18.0)).exp() as f32;
                let v = low * 0.6 + hit * 0.5 * ((n % 0.5) * 180.0 * std::f64::consts::TAU).sin() as f32 + 0.08 * (n * 330.0 * std::f64::consts::TAU).sin() as f32;
                b[0][k] = v;
                b[1][k] = v * 0.8 + 0.05 * w;
            }
        }
        b
    };
    let budget = block as f64 / fs;
    let mut run = |p: &mut ClapInstance, seconds: f64, silent: bool| -> Vec<f64> {
        (0..(seconds / budget) as usize).map(|i| { let mut b = sound(i, silent); let t = Instant::now(); p.process(&mut b, &[]); t.elapsed().as_secs_f64() / budget * 100.0 }).collect()
    };
    run(&mut p, 2.0, false);
    std::thread::sleep(Duration::from_millis(300));
    let (m1, th1, _) = usage();
    let mut play = run(&mut p, 12.0, false);
    run(&mut p, f64::from(mite_plugin::rest::MEMORY_S) + 14.0, true);
    let quiet = run(&mut p, 3.0, true);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let avg = mean(&play);
    play.sort_by(f64::total_cmp);
    let more: Vec<ClapInstance> = (0..4).map(|_| { let mut q = make(); run(&mut q, 1.0, false); q }).collect();
    std::thread::sleep(Duration::from_millis(500));
    let (m5, th5, c0) = usage();
    let n0 = naps();
    std::thread::sleep(Duration::from_secs(2));
    let wakes = (naps() - n0) as f64 / 2.0 / 5.0;
    let idle = (usage().2 - c0) / 2.0 / 5.0 * 100.0;
    drop(more);
    std::thread::sleep(Duration::from_millis(500));
    let (_, th_after, _) = usage();
    let name = args.get(4).map_or("default".into(), |s| std::path::Path::new(s).file_stem().unwrap_or_default().to_string_lossy().into_owned());
    println!("{:26} {load:6.1} {create:7.1} | {:6.1} {:6.1} {:3} {:3} {:3} | {avg:6.2} {:6.2} {:6.2} {:6.2} | {idle:6.3} {wakes:5.0}/s", format!("{} {name}", so.file_stem().unwrap_or_default().to_string_lossy()), m1 - m0, (m5 - m1) / 4.0, th1 - th0, th5 - th0, th_after - th0, play[play.len() * 99 / 100], play[play.len() - 1], mean(&quiet));
}
