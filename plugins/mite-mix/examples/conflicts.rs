//! Whether a drum's macros get in each other's way, on a real recording (a folder as `measure`'s):
//!
//!     cargo run --profile fasttest -p mite_mix --example conflicts -- <folder> [kick|toms|oh|mono]
//!
//! Every dial both ways: what it does to each part of the sound; then every pair, for how much of
//! what a dial does is left with the other one turned up or down.

use mite_mix::macros::{self, Levels, COUNT, KINDS};
use mite_mix::measure::{hits, lined_up, through_bus};
use mite_plugin::session::Handle;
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


/// What is listened for, in the snare and in the kick.
const SNARE: [&str; 12] = ["body", "ring", "box", "crack", "snap", "sizzle", "attack", "tail", "crest", "drive", "peak", "loud"];
const KICK: [&str; 12] = ["weight", "thump", "box", "knock", "click", "edge", "attack", "tail", "crest", "drive", "peak", "loud"];

const TOMS: [&str; 12] = ["weight", "body", "box", "knock", "stick", "edge", "attack", "tail", "crest", "drive", "peak", "loud"];

const OVER: [&str; 12] = ["kit", "box", "harsh", "ping", "air", "width", "attack", "tail", "crest", "drive", "peak", "loud"];

/// The overheads: `oh` with the pair panned left and right, `mono` all in the middle.
fn over() -> bool {
    std::env::args().nth(2).is_some_and(|a| a == "oh" || a == "mono")
}

/// The kick, or the toms, which are laid out like it.
fn kick() -> bool {
    std::env::args().nth(2).is_some()
}

fn toms() -> bool {
    std::env::args().nth(2).is_some_and(|a| a == "toms")
}

fn band(x: &Sound, hits: &[usize], lo: f32, hi: f32, ms: (f32, f32)) -> f32 {
    use mite_dsp::eq::{design, BandSettings, BandType};
    let cut = |kind, hz: f32| design(&BandSettings { enabled: true, kind, freq: f64::from(hz), slope: 3, ..BandSettings::default() }, f64::from(x.rate));
    let mut y: Vec<f64> = x.sides[0].iter().map(|v| f64::from(*v)).collect();
    for s in [cut(BandType::LowCut, lo), cut(BandType::HighCut, hi)] {
        for c in s.as_slice() {
            let (mut a, mut b) = (0.0, 0.0);
            for v in &mut y {
                let o = c.b0 * *v + a;
                a = c.b1 * *v - c.a1 * o + b;
                b = c.b2 * *v - c.a2 * o;
                *v = o;
            }
        }
    }
    let at = |ms: f32| (ms * 0.001 * x.rate) as usize;
    let e: f64 = hits.iter().map(|h| y[(h + at(ms.0)).min(y.len())..(h + at(ms.1)).min(y.len())].iter().map(|v| v * v).sum::<f64>()).sum();
    (10.0 * (e / hits.len() as f64 / (at(ms.1) - at(ms.0)) as f64).max(1e-12).log10()) as f32
}

/// The power of one note, from 20 to 320 ms after the hits. (A window, so that the drum's own note
/// beside it is not heard too.)
fn tone(x: &Sound, hits: &[usize], hz: f32) -> f32 {
    let n = (0.3 * x.rate) as usize;
    let turn = std::f64::consts::TAU;
    let all: f64 = hits.iter().filter_map(|h| x.sides[0].get(h + (0.02 * x.rate) as usize..)?.get(..n)).map(|x| {
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
            let v = f64::from(*v) * (0.5 - 0.5 * (turn * i as f64 / n as f64).cos());
            let (s, c) = (turn * f64::from(hz) * i as f64 / f64::from(1.0f32.max(n as f32 / 0.3))).sin_cos();
            (re + v * c, im + v * s)
        });
        (re * re + im * im) * 8.0 / (n as f64 * n as f64)
    }).sum();
    (all / hits.len() as f64) as f32
}

fn hear(x: &Sound, hits: &[usize], now: &Levels, rings: &[f32]) -> [f32; 12] {
    let get = |e: &str, n: &str| now.iter().find(|(h, _)| matches!(h, Handle::Param { effect, name, .. } if *effect == e && *name == n)).map(|h| *h.1);
    listen(&through_bus(x, get), hits, rings)
}

fn listen(y: &Sound, hits: &[usize], rings: &[f32]) -> [f32; 12] {
    let all = (0.0, 200.0);
    let (loud, peak) = (y.loudness(), 20.0 * y.sides[0].iter().fold(0.0f32, |m, v| m.max(v.abs())).log10());
    let b = |lo, hi| band(y, hits, lo, hi, all) - loud;
    let ring = rings.iter().map(|r| tone(y, hits, *r)).sum::<f32>().log10() * 10.0 - loud;
    let (front, body, tail) = (band(y, hits, 30.0, 20_000.0, (0.0, 8.0)), band(y, hits, 30.0, 20_000.0, (15.0, 60.0)), band(y, hits, 30.0, 20_000.0, (100.0, 250.0)));
    if over() {
        let part = |way: f32| Sound { rate: y.rate, sides: std::array::from_fn(|_| y.sides[0].iter().zip(&y.sides[1]).map(|(l, r)| 0.5 * (l + way * r)).collect()) };
        let width = part(-1.0).loudness() - part(1.0).loudness();
        return [b(60.0, 150.0), b(380.0, 530.0), b(2400.0, 3700.0), b(5000.0, 7200.0), b(11_000.0, 16_000.0), width, front - body, tail - body, peak - loud, 0.0, peak, loud];
    }
    if toms() {
        return [b(68.0, 92.0), b(128.0, 175.0), b(380.0, 530.0), b(1500.0, 2150.0), b(3800.0, 5400.0), b(7000.0, 9200.0), front - body, tail - body, peak - loud, 0.0, peak, loud];
    }
    if kick() {
        return [b(50.0, 72.0), b(102.0, 142.0), b(340.0, 470.0), b(1500.0, 2150.0), b(3400.0, 4800.0), b(7000.0, 9200.0), front - body, tail - body, peak - loud, 0.0, peak, loud];
    }
    [b(165.0, 218.0), ring, b(550.0, 770.0), b(1000.0, 1700.0), b(3400.0, 5400.0), b(7000.0, 9200.0), front - body, tail - body, peak - loud, 0.0, peak, loud]
}

fn hear_raw(x: &Sound, hits: &[usize], rings: &[f32]) -> [f32; 12] {
    listen(x, hits, rings)
}

fn main() {
    let (kind, parts) = if over() { (3, OVER) } else if toms() { (2, TOMS) } else if kick() { (0, KICK) } else { (1, SNARE) };
    let dials = &KINDS[kind].dials;
    let folder = std::env::args().nth(1).expect("a folder");
    let mut files: Vec<_> = std::fs::read_dir(&folder).expect("folder").filter_map(|f| Some(f.ok()?.path())).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    files.sort();
    let tracks: Vec<Track> = files.iter().map(|f| { let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned(); Track { is: recognise(&name, &[]), name, folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false } }).collect();
    let plan = plan(&tracks);
    let sounds: Vec<Option<Sound>> = files.iter().map(|f| wav(f)).collect();
    // A pair, left and right.
    let sounds: Vec<Option<Sound>> = sounds.into_iter().zip(&tracks).map(|(x, t)| {
        let way = if std::env::args().nth(2).is_some_and(|a| a == "oh") { match t.name.as_str() { "OH L" => [1.0, 0.0], "OH R" => [0.0, 1.0], _ => return x } } else { return x };
        let x = x?;
        Some(Sound { rate: x.rate, sides: [x.sides[0].iter().map(|v| v * way[0]).collect(), x.sides[1].iter().map(|v| v * way[1]).collect()] })
    }).collect();
    let set = measure(&tracks, &plan, &sounds);
    for (n, e) in plan.new.iter().zip(&set.effects) {
        for e in e.iter().flatten().filter(|e| e.name == "Mite Sat") {
            println!("{} {}", n.name, e.set.iter().map(|(n, v)| format!("{n} {v:.3}")).collect::<Vec<_>>().join(", "));
        }
    }
    let sounds = lined_up(&tracks, &sounds);
    let mine: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].is.is_some_and(|g| g.part == KINDS[kind].part)).collect();
    let bottom = |i: usize| tracks[i].is.is_some_and(|g| matches!(g.mic, Some(mite_session::Mic::Bottom | mite_session::Mic::Sub))) || tracks[i].name.to_lowercase().contains("floor") && !over();
    // 12 s from its middle (6 of the overheads); the bottom mic by itself, for Wires.
    let cut = |x: &Sound| { let n = (if over() { 6.0 } else { 12.0 } * x.rate) as usize; let a = (x.len() - n) / 2; Sound { rate: x.rate, sides: [x.sides[0][a..a + n].to_vec(), x.sides[1][a..a + n].to_vec()] } };
    let sum = |b: bool| { let mut all: Option<Sound> = None; for &i in mine.iter().filter(|&&i| bottom(i) == b) { let y = cut(sounds[i].as_ref().expect("sound")); match &mut all { Some(a) => a.add(&y, 1.0), None => all = Some(y) } } all.expect("a mic") };
    let (top, bot) = (sum(false), if over() { let x = sum(false); Sound::silent(x.rate, x.len()) } else { sum(true) });
    let mix = |g: f32| { let mut a = top.clone(); a.add(&bot, g); a };
    let hits = hits(&mix(1.0));

    let snare = plan.new.iter().position(|n| n.name == if over() { "OH" } else if toms() { "TOMS" } else if kick() { "KICK" } else { "SNARE" }).expect("bus");
    let bus_tracks = [(if over() { "OH" } else if toms() { "TOMS" } else if kick() { "KICK" } else { "SNARE" }, None, true, false), (if over() { "OH L" } else if toms() { "Floor" } else if kick() { "Kick Sub" } else { "SN Bot" }, Some(0), false, false), ("DRUM FAT", None, false, true), ("DRUM SHORT", None, false, true), ("DRUM LONG", None, false, true)]
        .map(|(n, folder, is_folder, is_return)| Track { name: n.into(), folder, is_folder, is_return, is: recognise(n, &[]), has_kit: false, effects: if is_folder { vec!["Mite EQ".into(), "Mite Sat".into()] } else { Vec::new() } });
    let bus = macros::bus(kind, &bus_tracks, &["s", "b", "f", "h", "l"]).expect("bus");
    let mut start: Levels = bus.handles().into_iter().map(|h| (h.clone(), match h { Handle::Param { name, .. } => if name.ends_with(" On") { 0.0 } else { 0.5 }, _ => 1.0 })).collect();
    for e in set.effects[snare].as_ref().expect("measured") {
        for (name, v) in &e.set {
            start.insert(Handle::Param { track: "s".into(), effect: e.name, name }, *v);
        }
    }
    for (n, e) in plan.new.iter().zip(&set.effects).filter(|(n, _)| over() && n.name == "OH") {
        let v = |fx: &str, name: &str| e.iter().flatten().find(|e| e.name == fx).and_then(|e| e.set.iter().find(|s| s.0 == name)).map_or(f64::NAN, |s| s.1);
        println!("{}: mono {}, threshold {:.1}, out {:.1}, drive {:.1}, whole mix down {}", n.name, set.mono, v("Mite Comp", "Stage 1 Threshold") * 60.0 - 60.0, v("Mite Sat", "Output") * 48.0 - 24.0, v("Mite Sat", "Band 1 Drive") * 60.0, set.down_db);
    }
    // The three notes that stand out most between 200 and 400 Hz.
    let notes: Vec<(f32, f32)> = (195..=405).map(|hz| (hz as f32, 10.0 * tone(&mix(1.0), &hits, hz as f32).max(1e-12).log10())).collect();
    let mut tops: Vec<(f32, f32)> = notes.windows(3).filter(|w| w[1].1 > w[0].1 && w[1].1 > w[2].1).map(|w| w[1]).collect();
    tops.sort_by(|a, b| b.1.total_cmp(&a.1));
    let rings: Vec<f32> = tops.iter().take(3).map(|t| t.0).collect();
    let base = bus.learn(&start);
    let stand: [f64; COUNT] = std::array::from_fn(|i| bus.stands(i, &start).unwrap_or(0.0));
    let play = |turns: &[(usize, f64)]| {
        let mut now = start.clone();
        for (i, to) in turns {
            let m = bus.moved(*i, &now, *to, &base);
            now.extend(m);
        }
        let g = now.get(&Handle::Fader("b".into())).map_or(1.0, |v| *v as f32);
        let mut out = hear(&mix(g), &hits, &now, &rings);
        // What the saturation adds: how far from the same without it, level for level.
        out[9] = { let mut dry = now.clone(); dry.iter_mut().filter(|(h, _)| matches!(h, Handle::Param { effect: "Mite Sat", name, .. } if name.ends_with("Drive"))).for_each(|(_, v)| *v = 0.0); hear(&mix(g), &hits, &dry, &rings)[8] - out[8] };
        (out, now)
    };
    let (zero, _) = play(&[]);
    // What the compressor does to a hit, and what one of 8 ms would: against none, by the time after it.
    let held = |ms: f32, ratio: Option<f64>| {
        let now: Levels = start.iter().map(|(h, v)| (h.clone(), match h { Handle::Param { name: "Stage 1 Attack", .. } => mite_plugin::log_position(0.05, 250.0, ms), Handle::Param { name: "Stage 1 Ratio", .. } => ratio.unwrap_or(*v), _ => *v })).collect();
        let y = through_bus(&mix(1.0), |e, n| now.iter().find(|(h, _)| matches!(h, Handle::Param { effect, name, .. } if *effect == e && *name == n)).map(|h| *h.1));
        [(0.0, 5.0), (5.0, 10.0), (10.0, 20.0), (20.0, 40.0), (40.0, 80.0), (80.0, 150.0)].map(|(a, b)| {
            let at = |ms: f32| (ms * 1e-3 * y.rate) as usize;
            10.0 * hits.iter().map(|h| y.sides[0][(h + at(a)).min(y.len())..(h + at(b)).min(y.len())].iter().map(|v| v * v).sum::<f32>()).sum::<f32>().max(1e-12).log10()
        })
    };
    let none = held(30.0, Some(0.0));
    for ms in [8.0, 30.0] {
        println!("attack {ms:>2} ms, 0-5 5-10 10-20 20-40 40-80 80-150 ms after the hit: {}", held(ms, None).iter().zip(none).map(|(a, b)| format!("{:+.1}", a - b)).collect::<Vec<_>>().join(" "));
    }
    println!("{} hits, rings {rings:?}", hits.len());
    println!("{:>10} {}", "", parts.map(|p| format!("{p:>6}")).join(" "));
    println!("{:>10} {}", "as built", zero.map(|v| format!("{v:>6.1}")).join(" "));
    println!("{:>10} {}", "stands at", dials.iter().zip(stand).map(|(s, v)| format!("{} {v:.1}{}", s.name, s.unit)).collect::<Vec<_>>().join(", "));
    // Nothing at 0: what comes out is what went in, but for the low cut.
    let (none, at0) = play(&(0..COUNT).map(|i| (i, 0.0)).collect::<Vec<_>>());
    let raw = hear_raw(&mix(1.0), &hits, &rings);
    println!("{:>10} {}", "all at 0", (0..12).map(|p| format!("{:>+6.1}", none[p] - raw[p])).collect::<Vec<_>>().join(" "));
    let (dry, out) = (mix(1.0), through_bus(&mix(1.0), |e, n| if n == "Band 1 On" { Some(0.0) } else { at0.iter().find(|(h, _)| matches!(h, Handle::Param { effect, name, .. } if *effect == e && *name == n)).map(|h| *h.1) }));
    println!("{:>10} {:.2e}", "off by", dry.sides[0].iter().zip(&out.sides[0]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max));
    // A third of the dial either way from where it stands, as far as it goes.
    let far = |i: usize| { let (min, max) = (f64::from(dials[i].min), f64::from(dials[i].max)); let by = if min < 0.0 { 6.0 } else { max / 4.0 }; ((stand[i] - by).max(min), (stand[i] + by).min(max)) };
    let turned: Vec<[[f32; 12]; 2]> = std::thread::scope(|s| {
        let work: Vec<_> = (0..COUNT).map(|i| { let play = &play; s.spawn(move || [play(&[(i, far(i).0)]).0, play(&[(i, far(i).1)]).0]) }).collect();
        work.into_iter().map(|w| w.join().expect("play")).collect()
    });
    for (i, t) in turned.iter().enumerate() {
        for (k, t) in t.iter().enumerate() {
            println!("{:>6} {} {}", dials[i].name, if k == 0 { " - " } else { " + " }, (0..12).map(|p| format!("{:>+6.1}", t[p] - zero[p])).collect::<Vec<_>>().join(" "));
        }
    }
    if std::env::args().nth(2).is_some_and(|a| a == "mono") {
        return;
    }
    // What each is there for.
    if !kick() && !over() {
    // Ring, note by note.
    let at = |to: f64| {
        let now = play(&[(5, to)]).1;
        through_bus(&mix(1.0), |e, n| now.iter().find(|(h, _)| matches!(h, Handle::Param { effect, name, .. } if *effect == e && *name == n)).map(|h| *h.1))
    };
    let (none, down, up) = (at(0.0), at(-12.0), at(12.0));
    println!("\n{:>10} {}", "Ring at", (0..24).map(|k| format!("{:>5}", 190 + 10 * k)).collect::<Vec<_>>().join(" "));
    for (name, y) in [("-12", &down), ("+12", &up)] {
        println!("{name:>10} {}", (0..24).map(|k| 190.0 + 10.0 * k as f32).map(|hz| format!("{:>+5.1}", 10.0 * (tone(y, &hits, hz) / tone(&none, &hits, hz)).log10())).collect::<Vec<_>>().join(" "));
    }
    }
    let own = if over() { [0, 1, 2, 3, 4, 5, 7, 9, usize::MAX, usize::MAX, usize::MAX] } else if kick() { [0, 1, 2, 3, 4, 5, usize::MAX, 9, usize::MAX, usize::MAX, usize::MAX] } else { [0, 2, 3, 4, 5, 1, usize::MAX, 9, usize::MAX, usize::MAX, usize::MAX] };
    println!("\nwhat is left of each (row) with another (column) up / down, %");
    println!("{:>8} {}", "", dials.map(|s| format!("{:>11}", s.name)).join(" "));
    for i in (0..COUNT).filter(|&i| own[i] != usize::MAX) {
        let p = own[i];
        let alone = turned[i][1][p] - turned[i][0][p];
        let row: Vec<String> = std::thread::scope(|s| {
            let work: Vec<_> = (0..COUNT).map(|k| { let play = &play; s.spawn(move || if k == i { "-".to_owned() } else { let with = |by: f64| { let d = play(&[(k, by), (i, far(i).1)]).0[p] - play(&[(k, by), (i, far(i).0)]).0[p]; (100.0 * d / alone).round() }; format!("{} / {}", with(far(k).1), with(far(k).0)) }) }).collect();
            work.into_iter().map(|w| w.join().expect("play")).collect()
        });
        println!("{:>8} {}", dials[i].name, row.iter().map(|r| format!("{r:>11}")).collect::<Vec<_>>().join(" "));
    }
    // All the way, together: where the settings end up.
    for (what, turns) in [("all up", (0..COUNT).map(|i| (i, f64::from(dials[i].max))).collect::<Vec<_>>()), ("all down", (0..COUNT).map(|i| (i, f64::from(dials[i].min))).collect())] {
        let (out, now) = play(&turns);
        println!("\n{what}: {}", (0..12).map(|p| format!("{} {:+.1}", parts[p], out[p] - zero[p])).collect::<Vec<_>>().join(", "));
        let mut all: Vec<String> = now.iter().filter(|(h, v)| start[*h] != **v).filter_map(|(h, v)| if let Handle::Param { effect, name, .. } = h { Some(format!("{effect} {name} {:.3} -> {v:.3}{}", start[h], if *v <= 0.0 || *v >= 1.0 { "  AT ITS END" } else { "" })) } else { None }).collect();
        all.sort();
        println!("  {}", all.join("\n  "));
    }
}
