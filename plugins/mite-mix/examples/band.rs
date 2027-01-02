//! What Mite Mix makes of bass, guitars, keys and voices (a folder as `measure`'s):
//!
//!     cargo run --profile fasttest -p mite_mix --example band -- <folder>
//!
//! For each bus: how loud each part of it is before and after, against all of it, and its fader.

use mite_mix::measure::{measure, through_bus, Sound};
use mite_session::{plan, recognise, Place, Track};

fn wav(path: &std::path::Path) -> Option<Sound> {
    let b = std::fs::read(path).ok()?;
    let rate = u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as f32;
    let x: Vec<f32> = b.get(44..)?.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(Sound { rate, sides: [x.clone(), x] })
}

/// Octaves from 40 Hz up, dB against the whole.
fn octaves(x: &Sound) -> Vec<f32> {
    let n = 1 << 15;
    let fft = realfft::RealFftPlanner::<f32>::new().plan_fft_forward(n);
    let (mut a, mut b, mut p) = (fft.make_input_vec(), fft.make_output_vec(), vec![0.0f64; n / 2 + 1]);
    for c in x.sides[0].chunks_exact(n) {
        a.iter_mut().zip(c).enumerate().for_each(|(i, (a, c))| *a = c * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()));
        fft.process(&mut a, &mut b).expect("fft");
        p.iter_mut().zip(&b).for_each(|(p, b)| *p += f64::from(b.norm_sqr()));
    }
    let bin = |hz: f32| ((hz / x.rate * n as f32) as usize).min(n / 2);
    let all: f64 = p.iter().sum();
    (0..9).map(|k| 40.0 * 2f32.powi(k)).map(|hz| (10.0 * (p[bin(hz)..bin(2.0 * hz)].iter().sum::<f64>() / all).max(1e-12).log10()) as f32).collect()
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder");
    let mut files: Vec<_> = std::fs::read_dir(&folder).expect("folder").filter_map(|f| Some(f.ok()?.path())).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    files.sort();
    let tracks: Vec<Track> = files.iter().map(|f| { let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned(); Track { is: recognise(&name, &[]), name, folder: None, is_folder: false, has_kit: false, effects: Vec::new(), is_return: false } }).collect();
    let plan = plan(&tracks);
    let sounds: Vec<Option<Sound>> = files.iter().map(|f| wav(f)).collect();
    let set = measure(&tracks, &plan, &sounds);
    println!("{:>12}     40    80   160   320   640  1280  2560  5120 10240   peak  loud", "");
    for (i, n) in plan.new.iter().enumerate() {
        let Some(effects) = &set.effects[i] else { continue };
        let v = |fx: &str, name: &str| effects.iter().find(|e| e.name == fx).and_then(|e| e.set.iter().find(|s| s.0 == name)).map(|s| s.1);
        if n.chain.is_bus() && !n.holds.is_empty() {
            let mut x = Sound::silent(sounds[n.holds[0]].as_ref().expect("sound").rate, n.holds.iter().map(|h| sounds[*h].as_ref().expect("sound").len()).max().unwrap_or(0));
            n.holds.iter().for_each(|h| x.add(sounds[*h].as_ref().expect("sound"), 1.0));
            let y = through_bus(&x, v);
            for (name, x) in [("before", &x), ("after", &y)] {
                let peak = 20.0 * x.sides[0].iter().fold(0.0f32, |m, v| m.max(v.abs())).log10();
                println!("{:>5} {name:>6} {} {peak:>6.1} {:>6.1}", n.name.chars().take(5).collect::<String>(), octaves(x).iter().map(|v| format!("{v:>5.1}")).collect::<Vec<_>>().join(" "), x.loudness());
            }
        }
        let gains: Vec<String> = (1..=7).filter_map(|b| v("Mite EQ", ["Band 1 Gain", "Band 2 Gain", "Band 3 Gain", "Band 4 Gain", "Band 5 Gain", "Band 6 Gain", "Band 7 Gain"][b - 1])).map(|g| format!("{:.1}", g * 60.0 - 30.0)).collect();
        println!("{:>12} threshold {:.1}, makeup {:.1}, drive {:.1}, fader {:?}, eq {}{}", n.name, v("Mite Comp", "Stage 1 Threshold").unwrap_or(f64::NAN) * 60.0 - 60.0, v("Mite Comp", "Makeup").map_or(f64::NAN, |v| f64::from(mite_comp_core::params::MAKEUP.min) + v * f64::from(mite_comp_core::params::MAKEUP.max - mite_comp_core::params::MAKEUP.min)), v("Mite Sat", "Band 1 Drive").unwrap_or(f64::NAN) * 60.0, set.faders.iter().find(|f| f.0 == i).map(|f| f.1), gains.join(" "), if set.usual.contains(&i) { " (usual)" } else { "" });
    }
    println!("drums down {} dB, {} sends", set.down_db, plan.sends.iter().filter(|s| matches!(s.to, Place::New(_))).count());
}
