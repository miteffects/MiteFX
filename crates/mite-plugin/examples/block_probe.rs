//! Times every block of installed CLAP plugins with saved states (JSON, e.g. decoded from a REAPER
//! project), because an average hides the one late block that pops. Each block's time is the lowest
//! of three passes, which leaves the plugin's own spikes and drops most of the system's. The audio is
//! followed by two seconds of silence (tails, denormals). Figures are % of the block's real time.
//!
//! `DUMP=<dir>` writes each output (raw stereo f32) to compare builds sample by sample. With
//! `OFFLINE=1` as in a render: worker threads are waited for, so a build always gives the same
//! output (and the times mean nothing).
//!
//! `cargo run --profile fasttest -p mite-plugin --example block_probe -- <fs> <block> <stereo.f32> <bundle.clap> <clap id> <state.json> [...]`

use std::time::Instant;

use mite_plugin::testing::ClapInstance;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fs: f64 = args[0].parse().expect("fs");
    let block: usize = args[1].parse().expect("block");
    let bytes = std::fs::read(&args[2]).expect("audio");
    let mut audio: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4 bytes"))).collect();
    let music = audio.len() / 2 / block;
    audio.resize(audio.len() + 4 * fs as usize, 0.0);
    let budget = block as f64 / fs;
    println!("{:34} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8} {:>7}", "state", "mean", "median", "p99", "worst", "at", "silence", "first");
    for t in args[3..].chunks(3) {
        let dir = std::path::Path::new(&t[0]);
        let so = if dir.is_dir() { std::fs::read_dir(dir).expect("bundle").flatten().map(|e| e.path()).find(|p| p.is_file()).expect("library") } else { dir.to_path_buf() };
        // SAFETY: a CLAP bundle built from this workspace; the library outlives its plugin.
        let lib = unsafe { libloading::Library::new(&so) }.expect("load bundle");
        // SAFETY: `clap_entry` is the CLAP entry point, a static in the library.
        let entry: &'static clap_sys::entry::clap_plugin_entry = unsafe { &**lib.get::<*const clap_sys::entry::clap_plugin_entry>(b"clap_entry\0").expect("clap_entry") };
        let state = std::fs::read(&t[2]).expect("state");
        let mut times: Vec<f64> = Vec::new();
        let mut played: Vec<u8> = Vec::new();
        for pass in 0..3 {
            let mut p = ClapInstance::new(entry, &t[1]);
            assert!(p.load(&state), "state load failed for {}", t[2]);
            if std::env::var("OFFLINE").is_ok() {
                p.set_render_offline(true);
            }
            p.activate(fs, block as u32);
            for (i, frames) in audio.chunks_exact(2 * block).enumerate() {
                let mut b = vec![frames.iter().step_by(2).copied().collect::<Vec<f32>>(), frames.iter().skip(1).step_by(2).copied().collect()];
                let t0 = Instant::now();
                p.process(&mut b, &[]);
                let took = t0.elapsed().as_secs_f64() / budget * 100.0;
                if pass == 0 {
                    played.extend(b[0].iter().zip(&b[1]).flat_map(|(l, r)| [l.to_le_bytes(), r.to_le_bytes()]).flatten());
                }
                match times.get_mut(i) {
                    Some(v) => *v = v.min(took),
                    None => times.push(took),
                }
            }
        }
        let body = &times[1..music];
        let mut sorted = body.to_vec();
        sorted.sort_by(f64::total_cmp);
        let at = body.iter().position(|v| v == &sorted[sorted.len() - 1]).unwrap_or(0) + 1;
        let silence = times[music..].iter().copied().fold(0.0, f64::max);
        let name = std::path::Path::new(&t[2]).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if let Ok(dir) = std::env::var("DUMP") {
            std::fs::write(format!("{dir}/{name}.f32"), &played).expect("dump");
        }
        println!("{name:34} {:7.2} {:7.2} {:7.2} {:7.2} {at:7} {silence:8.2} {:7.2}", body.iter().sum::<f64>() / body.len() as f64, sorted[sorted.len() / 2], sorted[sorted.len() * 99 / 100], sorted[sorted.len() - 1], times[0]);
        std::mem::forget(lib);
    }
}
