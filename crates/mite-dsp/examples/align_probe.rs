//! Mite Align's answers on real takes: `cargo run --profile fasttest -p mite-dsp --example align_probe
//! -- <rate> <role>:<mono.f32> …`, the role `ref`, `stay` or a drum's number (mics of one drum share it).
use mite_dsp::align::{solve, Role};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fs: f64 = args[0].parse().expect("rate");
    let tracks: Vec<(String, Vec<f32>, Role)> = args[1..].iter().map(|a| {
        let (role, path) = a.split_once(':').expect("role:path");
        let x = std::fs::read(path).expect("audio").chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4"))).collect();
        let role = match role { "ref" => Role::Reference, "stay" => Role::Stay, n => Role::Close(n.parse().expect("a drum's number")) };
        (path.rsplit('/').next().unwrap_or(path).to_owned(), x, role)
    }).collect();
    let t = std::time::Instant::now();
    let p = solve(&tracks.iter().map(|(_, x, r)| (x.as_slice(), *r)).collect::<Vec<_>>(), fs);
    println!("{:.2} s for {:.0} s of {} tracks", t.elapsed().as_secs_f64(), tracks[0].1.len() as f64 / fs, tracks.len());
    for ((name, _, role), p) in tracks.iter().zip(p) {
        println!("{name:<12} {role:?}: {:5.2} ms {} match {:.2} hits {} {}", p.shift * 1e3, if p.inverted { '−' } else { '+' }, p.match_, p.hits, if p.sure { "" } else { "NOT SURE" });
    }
}
