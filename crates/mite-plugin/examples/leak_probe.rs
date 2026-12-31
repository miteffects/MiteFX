//! Does an installed CLAP plugin hold on to memory while it plays and its knobs move? Plays noise
//! and hits (and notes' worth of silence) as fast as it can while the parameters jump about, and
//! prints this process's memory every so often: a leak keeps climbing, a cache levels off. Then
//! instances come and go. One process per plugin.
//!
//! `cargo run --profile fasttest -p mite-plugin --example leak_probe -- <seconds> <bundle.clap> <clap id> [state.json]`

use std::time::{Duration, Instant};

use mite_plugin::testing::{ClapInstance, ParamChange};

/// Anonymous memory in KB.
fn memory() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find_map(|l| l.strip_prefix("RssAnon:")?.split_whitespace().next()?.parse().ok()).unwrap_or(0.0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds: f64 = args[0].parse().expect("seconds");
    let so = std::fs::read_dir(&args[1]).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.is_file())).unwrap_or_else(|| args[1].clone().into());
    let state = args.get(3).map(|p| std::fs::read(p).expect("state"));
    // SAFETY: a CLAP bundle built from this workspace; never unloaded.
    let lib = Box::leak(Box::new(unsafe { libloading::Library::new(&so) }.expect("load bundle")));
    // SAFETY: `clap_entry` is the CLAP entry point, a static in the library.
    let entry: &'static clap_sys::entry::clap_plugin_entry = unsafe { &**lib.get::<*const clap_sys::entry::clap_plugin_entry>(b"clap_entry\0").expect("clap_entry") };
    let (fs, block) = (48_000.0, 512usize);
    let make = || {
        let mut p = ClapInstance::new(entry, &args[2]);
        if let Some(s) = &state {
            assert!(p.load(s), "state load failed");
        }
        p.activate(fs, block as u32);
        p
    };
    let mut seed = 1u32;
    let mut rand = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(seed >> 8) / f64::from(1u32 << 24)
    };
    let mut p = make();
    let params = p.params();
    let mut play = |p: &mut ClapInstance, i: usize, moves: usize| {
        let t = (i * block) as f64 / fs;
        let level = (-((t % 0.5) * 12.0)).exp() as f32;
        let mut b: Vec<Vec<f32>> = (0..2).map(|_| (0..block).map(|_| (rand() as f32 - 0.5) * level).collect()).collect();
        let changes: Vec<ParamChange> = (0..moves).map(|_| {
            let q = &params[(rand() * params.len() as f64) as usize % params.len()];
            ParamChange { offset: 0, id: q.id, value: q.min + (q.max - q.min) * rand() }
        }).collect();
        p.process(&mut b, &changes);
    };
    let mut marks = Vec::new();
    let t0 = Instant::now();
    let mut i = 0;
    for mark in 1..=10 {
        while t0.elapsed().as_secs_f64() < seconds * f64::from(mark) / 10.0 {
            play(&mut p, i, usize::from(i % 4 == 0) * 3);
            i += 1;
            // Time for the worker threads to answer, as when it plays live.
            std::thread::sleep(Duration::from_micros(200));
        }
        marks.push(memory());
    }
    drop(p);
    let mut rounds = Vec::new();
    for round in 0..40 {
        let mut q = make();
        (0..40).for_each(|k| play(&mut q, k, 3));
        drop(q);
        if round % 8 == 7 {
            rounds.push(memory());
        }
    }
    let show = |v: &[f64]| v.iter().map(|m| format!("{:6.1}", m / 1024.0)).collect::<Vec<_>>().join(" ");
    println!("{:15} {:5.0} s of audio | playing, MB: {} | 8 instances each: {}", so.file_stem().unwrap_or_default().to_string_lossy(), (i * block) as f64 / fs, show(&marks), show(&rounds));
}
