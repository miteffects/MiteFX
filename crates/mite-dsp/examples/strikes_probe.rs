//! Mite Kit's ears on real takes: every hit of every tom, and the toms cut.
//! `cargo run --profile fasttest -p mite-dsp --example strikes_probe -- <fs> <out dir> <drum>=<mono f32>...`
//! (`_=<file>`: an overhead). Prints `drum,at,level,own,kept,sure` and `region`/`dip` lines, and
//! writes `<out dir>/<drum>.cut.f32`.

use mite_dsp::strikes::{Mic, listen};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let fs: f32 = a[0].parse().expect("fs");
    let takes: Vec<(&str, Vec<f32>)> = a[2..].iter().map(|s| {
        let (n, f) = s.split_once('=').expect("<drum>=<file>");
        (n, std::fs::read(f).expect(f).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
    }).collect();
    let mut names: Vec<&str> = Vec::new();
    for (n, _) in &takes {
        if *n != "_" && !names.contains(n) { names.push(n) }
    }
    let mics: Vec<Mic<'_>> = takes.iter().map(|(n, x)| Mic { audio: x, drum: names.iter().position(|m| m == n) }).collect();
    let t = std::time::Instant::now();
    let heard = listen(&mics, names.len(), &names.iter().enumerate().filter(|(_, n)| **n == "snare").map(|(k, _)| k).collect::<Vec<_>>(), fs, &|| false);
    eprintln!("{} events in {:?}", heard.events.len(), t.elapsed());
    for (d, n) in names.iter().enumerate() {
        let hits: Vec<_> = heard.strikes.iter().filter(|s| s.drum == d).collect();
        for s in &hits {
            println!("{n},{:.4},{:.1},{:.1},{},{}", s.at as f32 / fs, s.level_db, s.own_db, u8::from(s.kept), u8::from(s.sure));
        }
        let x = mics.iter().find(|m| m.drum == Some(d)).expect("its mic").audio;
        let c = heard.curve(x, d, &hits.iter().filter(|s| s.kept).map(|s| s.at).collect::<Vec<_>>());
        for o in &c.open {
            println!("region,{n},{:.4},{:.4},{:.4}", o[0] as f32 / fs, o[2] as f32 / fs, o[3] as f32 / fs);
        }
        for p in &c.dips {
            println!("dip,{n},{:.4},{:.3}", p.0 as f32 / fs, p.1);
        }
        let mut g = vec![0.0; x.len()];
        c.fill(0, &mut g);
        let out: Vec<u8> = x.iter().zip(&g).flat_map(|(x, g)| (x * g).to_le_bytes()).collect();
        std::fs::write(format!("{}/{n}.cut.f32", a[1]), out).expect("writes");
    }
}
