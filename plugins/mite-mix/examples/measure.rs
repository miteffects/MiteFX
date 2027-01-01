//! What Mite Mix would set for a folder of recordings (one WAV a track, named as the track):
//!
//!     cargo run --profile fasttest -p mite_mix --example measure -- <folder> [out folder]
//!
//! With an out folder it writes each new bus as it comes in and goes out (32 bit float).

use mite_mix::measure::{measure, Sound};
use mite_session::{plan, recognise, Track};

fn wav(path: &std::path::Path) -> Option<Sound> {
    let b = std::fs::read(path).ok()?;
    let (mut at, mut rate, mut ch, mut bits, mut data) = (12, 0, 1, 16, &b[..0]);
    while at + 8 <= b.len() {
        let n = u32::from_le_bytes(b[at + 4..at + 8].try_into().ok()?) as usize;
        let body = b.get(at + 8..(at + 8 + n).min(b.len()))?;
        match &b[at..at + 4] {
            b"fmt " => (ch, rate, bits) = (usize::from(body[2]), u32::from_le_bytes(body[4..8].try_into().ok()?), body[14]),
            b"data" => data = body,
            _ => {}
        }
        at += 8 + n + n % 2;
    }
    let step = usize::from(bits / 8);
    let x: Vec<f32> = data.chunks_exact(step * ch).map(|c| match step { 2 => f32::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0, 3 => i32::from_le_bytes([0, c[0], c[1], c[2]]) as f32 / 2_147_483_648.0, _ => f32::from_le_bytes([c[0], c[1], c[2], c[3]]) }).collect();
    let (rate, two) = (rate as f32, 120.0 * rate as f32);
    let from = ((x.len() as f32 - two) / 2.0).max(0.0) as usize;
    let x = x[from..(from + two as usize).min(x.len())].to_vec();
    Some(Sound { rate, sides: [x.clone(), x] })
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder");
    let mut files: Vec<_> = std::fs::read_dir(&folder).expect("folder").filter_map(|f| Some(f.ok()?.path())).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    files.sort();
    let tracks: Vec<Track> = files.iter().map(|f| { let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned(); Track { is: recognise(&name, &[]), name, folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false } }).collect();
    let plan = plan(&tracks);
    let sounds: Vec<Option<Sound>> = files.iter().map(|f| wav(f)).collect();
    let t = std::time::Instant::now();
    let set = measure(&tracks, &plan, &sounds);
    println!("measured in {:.1} s", t.elapsed().as_secs_f32());
    println!("faders {} dB", set.down_db);
    for (n, e) in plan.new.iter().zip(&set.effects) {
        println!("{}", n.name);
        for e in e.iter().flatten() {
            println!("  {}{} {}", e.name, if e.on { "" } else { " (off)" }, e.set.iter().map(|(k, v)| format!("{k} {v:.3}")).collect::<Vec<_>>().join(", "));
        }
        if e.is_none() && !n.chain.effects().is_empty() {
            println!("  not known");
        }
    }
}
