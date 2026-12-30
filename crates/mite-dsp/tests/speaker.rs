//! The organ's amplifier and rotating speaker, against the measured horn and recordings of a real
//! organ through a real one (docs/design/organ-brief.md).

use mite_dsp::organ::{wheel_hz, Organ, OrganSettings, Part};
use mite_dsp::speaker::*;

const FS: f32 = 48_000.0;

fn run(sp: &mut RotarySpeaker, x: &[f32], s: &SpeakerSettings) -> (Vec<f32>, Vec<f32>) {
    let (mut x, mut l, mut r) = (x.to_vec(), vec![0.0; x.len()], vec![0.0; x.len()]);
    sp.process(&mut x, &mut l, &mut r, s);
    (l, r)
}

fn sine(hz: f64, peak: f64, seconds: f64, fs: f32) -> Vec<f32> {
    (0..(seconds * f64::from(fs)) as usize).map(|i| (peak * (std::f64::consts::TAU * hz * i as f64 / f64::from(fs)).sin()) as f32).collect()
}

fn tone(x: &[f32], hz: f64) -> f64 {
    let (mut a, mut b, mut sum) = (0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
        let (s, c) = (std::f64::consts::TAU * hz * i as f64 / f64::from(FS)).sin_cos();
        (a, b, sum) = (a + w * f64::from(v) * c, b + w * f64::from(v) * s, sum + w);
    }
    2.0 * a.hypot(b) / sum
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// 888000000 on one key, bare.
fn note(key: u8, seconds: f32) -> Vec<f32> {
    let mut o = Organ::new(FS);
    let s = OrganSettings { leakage: 0.0, ..OrganSettings::default() };
    o.note_on(Part::Upper, key, 0.8);
    let mut x = vec![0.0; (seconds * FS) as usize];
    o.process(&mut x, &s);
    x
}

#[test]
fn a_note_bends_as_much_as_on_a_real_organ() {
    // Harmonics 4 to 8 of the 16', which no drawbar draws: medians of twelve recorded notes.
    let real = [-31.0, -42.0, -34.0, -40.0, -41.0];
    let keys = [55u8, 62, 64, 65, 67, 74, 76, 77, 79, 86, 88, 89];
    let mut got = vec![Vec::new(); real.len()];
    for key in keys {
        let (l, _) = run(&mut RotarySpeaker::new(FS), &note(key, 0.8), &SpeakerSettings::default());
        let f = wheel_hz(usize::from(key) - 36);
        let level = |k: usize| tone(&l[14_400..], f * k as f64);
        let top = level(1).max(level(2)).max(level(3));
        got.iter_mut().enumerate().for_each(|(i, g)| g.push(db(level(i + 4) / top)));
    }
    let medians: Vec<f64> = got.iter_mut().map(|g| { g.sort_by(f64::total_cmp); 0.5 * (g[5] + g[6]) }).collect();
    println!("harmonics 4–8: {medians:.0?} dB, real {real:?}");
    let mean = medians.iter().zip(real).map(|(a, b)| a - b).sum::<f64>() / 5.0;
    assert!(mean.abs() < 6.0, "{mean:.1} dB");
}

#[test]
fn off_and_undriven_is_the_input_a_latency_later() {
    let x = sine(1000.0, 0.05, 0.3, FS);
    let (l, r) = run(&mut RotarySpeaker::new(FS), &x, &SpeakerSettings { speaker: Speaker::Direct, drive: 0.0 });
    assert_eq!(l, r);
    let late = |d: usize| (9600..14_000).map(|i| (l[i] - x[i - d]).abs()).fold(0.0f32, f32::max);
    println!("latency {}, off by {:.1} dB", latency(), db(f64::from(late(latency()) / 0.05)));
    assert!(late(latency()) < 0.05 * 0.06);
    assert!((0..12).all(|d| late(d) >= late(latency())), "another delay fits better");
}

#[test]
fn the_rotors_reach_their_speeds_and_the_drum_is_slower() {
    let mut sp = RotarySpeaker::new(FS);
    let quiet = vec![0.0; 48_000];
    run(&mut sp, &quiet, &SpeakerSettings::default());
    let slow = sp.speeds();
    run(&mut sp, &quiet, &SpeakerSettings { speaker: Speaker::Fast, ..Default::default() });
    let one = sp.speeds();
    for _ in 0..20 {
        run(&mut sp, &quiet, &SpeakerSettings { speaker: Speaker::Fast, ..Default::default() });
    }
    let fast = sp.speeds();
    println!("slow {slow:.2?}, a second into fast {one:.2?}, fast {fast:.2?} turns a second");
    assert!((slow[0] * 60.0 - 48.0).abs() < 3.0 && (slow[1] * 60.0 - 40.0).abs() < 3.0);
    assert!((fast[0] * 60.0 - 400.0).abs() < 10.0 && (fast[1] * 60.0 - 340.0).abs() < 15.0);
    assert!(one[0] / fast[0] > 0.6 && one[1] / fast[1] < 0.5);
}

#[test]
fn the_horn_sways_in_pitch_and_loudness_and_the_sides_differ() {
    let x = sine(1600.0, 0.05, 2.0, FS);
    let (l, r) = run(&mut RotarySpeaker::new(FS), &x, &SpeakerSettings { speaker: Speaker::Fast, drive: 0.0 });
    let env: Vec<f64> = l[24_000..].chunks_exact(300).map(|c| c.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().sqrt()).collect();
    let (hi, lo) = env.iter().fold((0.0f64, f64::MAX), |(h, l), v| (h.max(*v), l.min(*v)));
    let apart = l[24_000..].iter().zip(&r[24_000..]).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt() / l[24_000..].iter().map(|v| v * v).sum::<f32>().sqrt();
    println!("1.6 kHz sways by {:.1} dB, the sides {apart:.2} apart", db(hi / lo));
    assert!(db(hi / lo) > 6.0 && apart > 0.3);
}

#[test]
fn the_blocks_do_not_matter_and_a_reset_starts_over() {
    let x = note(60, 0.5);
    let s = SpeakerSettings { speaker: Speaker::Fast, drive: 0.7 };
    let mut sp = RotarySpeaker::new(FS);
    let whole = run(&mut sp, &x, &s);
    sp.reset();
    let (mut l, mut r, mut at) = (Vec::new(), Vec::new(), 0);
    for n in [1usize, 7, 64, 333, 1000, 5].into_iter().cycle() {
        let end = (at + n).min(x.len());
        let part = run(&mut sp, &x[at..end], &s);
        l.extend(part.0);
        r.extend(part.1);
        at = end;
        if at == x.len() {
            break;
        }
    }
    assert!(whole == (l, r));
}

#[test]
fn switching_and_driving_do_not_click() {
    // A deep tone: whatever appears far above it is a click.
    let x = sine(110.0, 0.15, 1.2, FS);
    let edge = |change: &dyn Fn(usize) -> SpeakerSettings| {
        let mut sp = RotarySpeaker::new(FS);
        let mut y = Vec::new();
        for (k, c) in x.chunks(480).enumerate() {
            y.extend(run(&mut sp, c, &change(k)).0);
        }
        // Third differences stand out where a waveform jumps.
        y[19_200..].windows(4).map(|w| (w[3] - 3.0 * w[2] + 3.0 * w[1] - w[0]).abs()).fold(0.0f32, f32::max)
    };
    let still = edge(&|_| SpeakerSettings::default());
    let moved = edge(&|k| SpeakerSettings { speaker: Speaker::from_index(k / 10 % 4), drive: if k / 7 % 2 == 0 { 0.1 } else { 0.9 } });
    println!("steepest: still {still:.6}, switching {moved:.6}");
    assert!(moved < 6.0 * still + 2e-4);
}

#[test]
fn it_is_finite_at_every_rate_and_costs_little() {
    for fs in [44_100.0f32, 48_000.0, 96_000.0, 192_000.0] {
        let x = sine(700.0, 1.0, 1.0, fs);
        let mut sp = RotarySpeaker::new(fs);
        let at = std::time::Instant::now();
        let (l, r) = run(&mut sp, &x, &SpeakerSettings { speaker: Speaker::Fast, drive: 1.0 });
        let cost = at.elapsed().as_secs_f64() * 100.0;
        let peak = l.iter().chain(&r).fold(0.0f32, |m, v| m.max(v.abs()));
        println!("{fs} Hz: peak {peak:.2}, {cost:.1} % of a core");
        assert!(l.iter().chain(&r).all(|v| v.is_finite()) && peak < 8.0);
    }
}
