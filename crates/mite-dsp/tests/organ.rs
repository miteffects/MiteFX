//! The tonewheel organ against what is known of the real one: its gears, its wiring, its
//! percussion and its vibrato, measured on the output.

use mite_dsp::organ::*;

const FS: f32 = 48_000.0;

fn pure() -> OrganSettings {
    OrganSettings { drawbars: [0.0; DRAWBARS], leakage: 0.0, click: 0.0, ..OrganSettings::default() }
}

fn bars(which: &[(usize, f32)]) -> OrganSettings {
    let mut s = pure();
    for &(b, v) in which {
        s.drawbars[b] = v;
    }
    s
}

fn play(o: &mut Organ, s: &OrganSettings, seconds: f32) -> Vec<f32> {
    let mut out = vec![0.0; (seconds * o.sample_rate()) as usize];
    o.process(&mut out, s);
    out
}

/// The amplitude of `hz` in `x` (Hann window).
fn tone(x: &[f32], hz: f64) -> f64 {
    let n = x.len() as f64;
    let (mut a, mut b, mut sum) = (0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n).cos();
        let p = std::f64::consts::TAU * hz * i as f64 / f64::from(FS);
        a += w * f64::from(v) * p.cos();
        b += w * f64::from(v) * p.sin();
        sum += w;
    }
    2.0 * a.hypot(b) / sum
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

#[test]
fn the_wheels_turn_at_the_real_pitches() {
    // C1, A4 (exactly 440: 88/64 × 16 teeth × 20), the top wheel (F♯8).
    assert!((wheel_hz(0) - 32.692).abs() < 0.001);
    assert!((wheel_hz(45) - 440.0).abs() < 1e-9);
    assert!((wheel_hz(90) - 5924.571).abs() < 0.001);
    let mut worst: f64 = 0.0;
    for w in 0..WHEELS {
        let tempered = 440.0 * 2f64.powf((w as f64 - 45.0) / 12.0);
        worst = worst.max((1200.0 * (wheel_hz(w) / tempered).log2()).abs());
    }
    println!("furthest from equal temperament: {worst:.2} cents");
    assert!(worst > 0.3 && worst < 2.0, "{worst}");
}

#[test]
fn the_wiring_folds_back_at_both_ends() {
    // The lowest C: its 16′ is the 8′'s wheel (the pedals' octave is not the manual's).
    assert_eq!(wheel_of(0, 0), 12);
    assert_eq!(wheel_of(0, 2), 12);
    assert_eq!(wheel_of(12, 0), 12);
    // The highest C: its 1′ would be wheel 109, two octaves past the end.
    assert_eq!(wheel_of(60, 8), 84);
    for key in 0..KEYS {
        for bar in 0..DRAWBARS {
            assert!((12..WHEELS).contains(&wheel_of(key, bar)));
        }
    }
}

#[test]
fn each_drawbar_sounds_its_own_pitch() {
    // Middle C: 16′ C3 … 1′ C7.
    for (bar, semitones) in [-12, 7, 0, 12, 19, 24, 28, 31, 36].into_iter().enumerate() {
        let mut o = Organ::new(FS);
        o.note_on(Part::Upper, 60, 0.8);
        let s = bars(&[(bar, 8.0)]);
        play(&mut o, &s, 0.1);
        let x = play(&mut o, &s, 0.5);
        let hz = wheel_hz((60 + semitones - 24) as usize);
        let level = db(tone(&x, hz) / (rms(&x) * 2f64.sqrt()));
        assert!(level > -0.1, "drawbar {bar}: {level:.2} dB of it at {hz:.1} Hz");
    }
}

#[test]
fn a_drawbar_step_is_three_decibels() {
    let level = |v: f32| {
        let mut o = Organ::new(FS);
        o.note_on(Part::Upper, 60, 0.8);
        play(&mut o, &bars(&[(2, v)]), 0.1);
        db(rms(&play(&mut o, &bars(&[(2, v)]), 0.5)))
    };
    for v in 1..8 {
        let step = level(v as f32 + 1.0) - level(v as f32);
        assert!((step - 3.0).abs() < 0.05, "{v} → {}: {step:.2} dB", v + 1);
    }
    assert!(level(0.0) < -200.0);
}

#[test]
fn a_released_key_goes_silent_and_silence_is_silent() {
    let mut o = Organ::new(FS);
    let s = OrganSettings { vibrato: 6, percussion: true, leakage: 1.0, ..OrganSettings::default() };
    assert!(play(&mut o, &s, 0.1).iter().all(|v| v.abs() < 1e-9));
    o.note_on(Part::Upper, 48, 0.5);
    assert!(rms(&play(&mut o, &s, 0.3)) > 0.01);
    o.note_off(Part::Upper, 48);
    // The vibrato line rings on for a moment.
    play(&mut o, &s, 0.05);
    let ring = play(&mut o, &s, 0.1).iter().fold(0.0f32, |m, v| m.max(v.abs()));
    println!("50 ms after the key: {:.0} dB", db(ring.into()));
    assert!(ring < 1e-5);
    play(&mut o, &s, 0.35);
    assert!(play(&mut o, &s, 0.1).iter().all(|v| v.abs() < 1e-9));
}

#[test]
fn percussion_strikes_once_until_every_key_is_up() {
    let s = OrganSettings { percussion: true, perc_third: true, ..pure() };
    let mut o = Organ::new(FS);
    o.note_on(Part::Upper, 60, 1.0);
    let first = play(&mut o, &s, 0.06);
    let third = wheel_hz(60 + 19 - 24);
    assert!(db(tone(&first, third) / (rms(&first) * 2f64.sqrt())) > -1.0, "not the 3rd harmonic");
    play(&mut o, &s, 0.94);
    // Fast: 60 dB down after a second.
    let late = db(rms(&play(&mut o, &s, 0.05)) / rms(&first));
    assert!((-66.0..-52.0).contains(&late), "{late:.1} dB after a second");
    // Legato: no new strike.
    o.note_on(Part::Upper, 64, 1.0);
    assert!(db(rms(&play(&mut o, &s, 0.06)) / rms(&first)) < -45.0);
    // All up, then a key: struck again.
    o.note_off(Part::Upper, 60);
    o.note_off(Part::Upper, 64);
    play(&mut o, &s, 0.2);
    o.note_on(Part::Upper, 60, 1.0);
    let again = db(rms(&play(&mut o, &s, 0.06)) / rms(&first));
    assert!(again.abs() < 1.0, "{again:.1} dB");
}

#[test]
fn percussion_silences_the_1_foot_drawbar() {
    let mut s = bars(&[(8, 8.0)]);
    let one = wheel_hz(60 + 36 - 24);
    let level = |s: &OrganSettings| {
        let mut o = Organ::new(FS);
        o.note_on(Part::Upper, 60, 1.0);
        play(&mut o, s, 0.1);
        tone(&play(&mut o, s, 0.3), one)
    };
    let open = level(&s);
    s.percussion = true;
    assert!(db(level(&s) / open) < -60.0);
}

/// Pitch over time from the phase of a tone against a steady reference: peak deviation in cents.
fn deviation(vibrato: usize) -> (f64, f64) {
    let mut s = bars(&[(2, 8.0)]);
    s.vibrato = vibrato;
    let mut o = Organ::new(FS);
    o.note_on(Part::Upper, 72, 1.0);
    play(&mut o, &s, 0.1);
    let x = play(&mut o, &s, 1.0);
    let hz = wheel_hz(72 - 24);
    let (win, hop) = (960, 240);
    let phases: Vec<f64> = (0..(x.len() - win) / hop)
        .map(|k| {
            let (mut a, mut b) = (0.0, 0.0);
            for i in 0..win {
                let t = (k * hop + i) as f64;
                let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / win as f64).cos();
                let p = std::f64::consts::TAU * hz * t / f64::from(FS);
                a += w * f64::from(x[k * hop + i]) * p.cos();
                b += w * f64::from(x[k * hop + i]) * p.sin();
            }
            (-b).atan2(a)
        })
        .collect();
    let cents: Vec<f64> = phases
        .windows(2)
        .map(|p| {
            let d = (p[1] - p[0] + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            1200.0 * (1.0 + d / std::f64::consts::TAU * f64::from(FS) / hop as f64 / hz).log2()
        })
        .collect();
    let peak = cents.iter().fold(0.0f64, |m, c| m.max(c.abs()));
    let turns = cents.windows(2).filter(|c| c[0] <= 0.0 && c[1] > 0.0).count() as f64;
    (peak, turns / (cents.len() as f64 * hop as f64 / f64::from(FS)))
}

#[test]
fn the_scanner_deepens_from_v1_to_v3_at_its_own_rate() {
    let off = deviation(0);
    let v: Vec<_> = (1..=3).map(deviation).collect();
    println!("off {:.2} ct; V1 {:.1}, V2 {:.1}, V3 {:.1} ct, {:.1} times a second", off.0, v[0].0, v[1].0, v[2].0, v[2].1);
    assert!(off.0 < 0.5);
    assert!(v[0].0 > 5.0 && v[1].0 > 1.25 * v[0].0 && v[2].0 > 1.25 * v[1].0 && v[2].0 < 80.0);
    assert!((v[2].1 - 6.9).abs() < 1.1);
}

/// Fourth-order high-pass at `hz`.
fn highpass(x: &[f32], hz: f64) -> Vec<f32> {
    let w = std::f64::consts::TAU * hz / f64::from(FS);
    let mut y: Vec<f64> = x.iter().map(|&v| f64::from(v)).collect();
    for q in [0.5412, 1.3066] {
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (b0, b1) = ((1.0 + w.cos()) / 2.0 / a0, -(1.0 + w.cos()) / a0);
        let (a1, a2) = (-2.0 * w.cos() / a0, (1.0 - alpha) / a0);
        let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
        for v in &mut y {
            let out = b0 * (*v + x2) + b1 * x1 - a1 * y1 - a2 * y2;
            (x2, x1, y2, y1) = (x1, *v, y1, out);
            *v = out;
        }
    }
    y.into_iter().map(|v| v as f32).collect()
}

#[test]
fn click_is_the_contacts_and_goes_from_none_to_plenty() {
    // What is above 1.5 kHz while the key goes down (888000000 on middle C has nothing there of
    // its own), its peak against the note's.
    let burst = |click: f32| {
        let s = OrganSettings { click, ..bars(&[(0, 8.0), (1, 8.0), (2, 8.0)]) };
        let peak = |x: &[f32]| x.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
        let mean: f64 = (0..12)
            .map(|k| {
                let mut o = Organ::new(FS);
                play(&mut o, &s, 0.0137 * k as f32);
                o.note_on(Part::Upper, 60, 0.8);
                let x = play(&mut o, &s, 0.2);
                db(peak(&highpass(&x, 1500.0)[..1440]) / peak(&x[4800..]))
            })
            .sum();
        mean / 12.0
    };
    let (none, half, full) = (burst(0.0), burst(0.45), burst(1.0));
    println!("click 0: {none:.1} dB under the note, 45: {half:.1}, 100: {full:.1}");
    // From nothing, to what recordings of real ones have, to worn contacts.
    assert!(none < -40.0 && half > none + 20.0 && full > half + 2.0);
}

#[test]
fn leakage_brings_in_the_neighbours() {
    let level = |leakage: f32| {
        let s = OrganSettings { leakage, ..bars(&[(2, 8.0)]) };
        let mut o = Organ::new(FS);
        o.note_on(Part::Upper, 60, 1.0);
        play(&mut o, &s, 0.1);
        let x = play(&mut o, &s, 0.5);
        db(tone(&x, wheel_hz(36 + 24)) / tone(&x, wheel_hz(36)))
    };
    let (none, some, full) = (level(0.0), level(0.25), level(1.0));
    println!("the wheel two octaves up: {none:.0} dB, {some:.0}, {full:.0}");
    assert!(none < -65.0 && some < -36.0 && some > -50.0 && (full - some - 12.0).abs() < 1.0);
}

#[test]
fn the_output_does_not_depend_on_the_blocks() {
    let s = OrganSettings { vibrato: 6, percussion: true, click: 1.0, ..OrganSettings::default() };
    let render = |block: usize| {
        let mut o = Organ::new(44_100.0);
        let mut out = vec![0.0f32; 20_000];
        // (sample, note, down)
        let notes = [(0, 48, true), (1003, 60, true), (1003, 64, true), (5555, 60, false), (9001, 60, true), (12_345, 48, false)];
        let mut at = 0;
        while at < out.len() {
            for &(_, n, on) in notes.iter().filter(|e| e.0 == at) {
                if on { o.note_on(Part::Upper, n, 0.6) } else { o.note_off(Part::Upper, n) }
            }
            let next = notes.iter().map(|e| e.0).filter(|&t| t > at).min().unwrap_or(usize::MAX);
            let end = (at + block).min(next).min(out.len());
            o.process(&mut out[at..end], &s);
            at = end;
        }
        out
    };
    let whole = render(20_000);
    for block in [1, 7, 64, 500] {
        assert_eq!(render(block), whole, "blocks of {block}");
    }
}

#[test]
fn a_reset_plays_like_a_fresh_organ() {
    let s = OrganSettings { vibrato: 3, percussion: true, ..OrganSettings::default() };
    let mut o = Organ::new(FS);
    let run = |o: &mut Organ| {
        o.note_on(Part::Upper, 55, 0.7);
        play(o, &s, 0.3)
    };
    let first = run(&mut o);
    o.reset();
    assert_eq!(run(&mut o), first);
}

#[test]
fn every_key_at_every_rate_stays_finite_and_the_line_keeps_its_length() {
    for fs in [44_100.0, 48_000.0, 96_000.0, 192_000.0, 384_000.0] {
        let mut o = Organ::new(fs);
        let s = OrganSettings { drawbars: [8.0; 9], vibrato: 3, percussion: true, leakage: 1.0, click: 1.0, ..OrganSettings::default() };
        for n in 0..=127 {
            o.note_on(Part::Upper, n, 1.0);
        }
        let start = std::time::Instant::now();
        let x = play(&mut o, &s, 0.5);
        let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        println!("{fs} Hz, all 61 keys: peak {peak:.1}, {:.1} % of a core", start.elapsed().as_secs_f64() / 0.5 * 100.0);
        assert!(x.iter().all(|v| v.is_finite()) && peak < 30.0);
    }
}

#[test]
fn a_chord_costs_little() {
    let mut o = Organ::new(FS);
    let s = OrganSettings { drawbars: [8.0; 9], vibrato: 6, percussion: true, ..OrganSettings::default() };
    for n in [48, 55, 60, 64, 67, 70, 72, 76] {
        o.note_on(Part::Upper, n, 0.8);
    }
    let start = std::time::Instant::now();
    let x = play(&mut o, &s, 4.0);
    let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    println!("8 keys, all drawbars out: peak {:.1} dBFS, {:.1} dBFS rms, {:.2} % of a core", db(peak.into()), db(rms(&x)), start.elapsed().as_secs_f64() / 4.0 * 100.0);
}

/// What a console gave through each of these contacts: key, drawbar, dB (medians of up to seven
/// charts; source in `organ_data.rs`).
const READINGS: [(u8, usize, f64); 79] = [
    (0, 0, -2.8), (1, 0, -3.1), (2, 0, -3.1), (3, 0, -3.9), (4, 0, -3.8), (5, 0, -3.5), (6, 0, -3.8), (7, 0, -3.5),
    (8, 0, -3.9), (9, 0, -3.3), (10, 0, -5.2), (11, 0, -5.9), (24, 0, 8.5), (25, 0, 8.0), (26, 0, 8.2), (27, 0, 7.7),
    (28, 0, 7.5), (29, 0, 7.6), (30, 0, 7.6), (31, 0, 7.4), (32, 0, 6.9), (33, 0, 6.3), (34, 0, 5.8), (35, 0, 5.5),
    (17, 1, 4.9), (18, 1, 4.9), (19, 1, 4.7), (20, 1, 5.1), (21, 1, 4.8), (22, 1, 4.5), (23, 1, 4.5), (24, 1, 3.9),
    (25, 1, 4.0), (26, 1, 4.0), (27, 1, 3.7), (28, 1, 3.7), (0, 8, 1.4), (1, 8, 1.3), (2, 8, 1.1), (3, 8, 0.8),
    (4, 8, 1.2), (5, 8, 1.0), (6, 8, 0.8), (7, 8, 0.5), (8, 8, 0.7), (9, 8, 0.1), (10, 8, 0.1), (11, 8, -0.2),
    (12, 8, 0.5), (13, 8, -0.4), (14, 8, 0.3), (15, 8, -0.1), (16, 8, -0.4), (17, 8, -1.1), (18, 8, -0.6), (19, 8, -1.3),
    (20, 8, -1.7), (21, 8, -1.8), (22, 8, -1.1), (23, 8, -1.9), (24, 8, -2.0), (25, 8, -2.3), (26, 8, -2.6), (27, 8, -3.2),
    (28, 8, -3.0), (29, 8, -3.2), (30, 8, -5.4), (31, 8, -5.7), (32, 8, -4.6), (33, 8, -4.9), (34, 8, -4.8), (35, 8, -4.7),
    (36, 8, -6.5), (37, 8, -6.4), (38, 8, -7.3), (39, 8, -7.6), (40, 8, -7.3), (41, 8, -7.6), (42, 8, -8.5),
];

/// The amplitude of one contact's wheel with nothing else sounding.
fn contact(key: u8, bar: usize) -> f64 {
    let mut o = Organ::new(FS);
    o.note_on(Part::Upper, FIRST_NOTE + key, 1.0);
    let s = bars(&[(bar, 8.0)]);
    play(&mut o, &s, 0.1);
    tone(&play(&mut o, &s, 0.2), wheel_hz(wheel_of(key.into(), bar)))
}

#[test]
fn every_contact_read_on_real_consoles_is_as_loud_as_it_was() {
    let off: Vec<f64> = READINGS.iter().map(|&(k, b, want)| db(contact(k, b)) - want).collect();
    let mean = off.iter().sum::<f64>() / off.len() as f64;
    let worst = off.iter().fold(0.0f64, |m, d| m.max((d - mean).abs()));
    println!("{} contacts, furthest from the readings: {worst:.2} dB", off.len());
    assert!(worst < 0.3, "{worst}");
}

#[test]
fn contacts_on_one_wheel_rob_each_other() {
    // One wheel through the 8′ of C4 and the 4′ of C3: less than the sum of the two.
    let (low, high) = (24u8, 36u8);
    assert_eq!(wheel_of(low.into(), 3), wheel_of(high.into(), 2));
    let hz = wheel_hz(wheel_of(high.into(), 2));
    let s = bars(&[(2, 8.0), (3, 8.0)]);
    let mut o = Organ::new(FS);
    o.note_on(Part::Upper, FIRST_NOTE + low, 1.0);
    o.note_on(Part::Upper, FIRST_NOTE + high, 1.0);
    play(&mut o, &s, 0.1);
    let both = tone(&play(&mut o, &s, 0.2), hz);
    let sum = contact(low, 3) + contact(high, 2);
    println!("two contacts on one wheel: {:.2} dB under their sum", db(sum / both));
    assert!(both < 0.95 * sum && both > contact(low, 3).max(contact(high, 2)));
}

#[test]
fn percussion_falls_as_its_capacitor_empties() {
    let mut times = Vec::new();
    for fast in [false, true] {
        let s = OrganSettings { percussion: true, perc_fast: fast, ..pure() };
        let hz = wheel_hz(wheel_of(24, 4));
        let mut o = Organ::new(FS);
        play(&mut o, &s, 0.05);
        o.note_on(Part::Upper, 60, 1.0);
        play(&mut o, &s, 0.012);
        let x = play(&mut o, &s, 4.0);
        let level = |at: f32| tone(&x[(at * FS) as usize..][..960], hz);
        let start = level(0.0);
        let falls = |d: f64| (0..390).map(|k| k as f32 / 100.0).find(|&t| db(level(t) / start) < -d).unwrap();
        println!("fast {fast}: starts {:.1} dB, −20 dB after {:.2} s, −40 after {:.2} s", db(start), falls(20.0), falls(40.0));
        times.push((db(start), falls(20.0)));
    }
    assert!((times[0].1 - 0.70).abs() < 0.06 && (times[1].1 - 0.17).abs() < 0.04, "{times:?}");
    // Half as loud again (3.5 dB), less what it has already lost in the first 20 ms.
    assert!(times[1].0 - times[0].0 > 0.5 && times[1].0 - times[0].0 < 3.5, "{times:?}");
}

fn part_level(part: Part, note: u8, s: &OrganSettings) -> f64 {
    let mut o = Organ::new(FS);
    o.note_on(part, note, 1.0);
    play(&mut o, s, 0.2);
    rms(&play(&mut o, s, 0.5))
}

#[test]
fn the_manuals_are_wired_alike_and_each_has_its_own_drawbars() {
    let mut s = bars(&[(2, 8.0)]);
    s.lower = [0.0; DRAWBARS];
    let upper = part_level(Part::Upper, 60, &s);
    assert!(part_level(Part::Lower, 60, &s) < 1e-9, "the lower manual hears the upper's drawbars");
    (s.drawbars, s.lower) = (s.lower, s.drawbars);
    assert!((db(part_level(Part::Lower, 60, &s) / upper)).abs() < 0.01);
    assert!(part_level(Part::Upper, 60, &s) < 1e-9);
}

#[test]
fn percussion_is_the_upper_manuals_alone() {
    let mut s = OrganSettings { percussion: true, lower: [0.0; DRAWBARS], ..pure() };
    s.lower[8] = 8.0;
    // The lower one's 1′ goes on sounding, its other drawbars do not step back, and a key held
    // there does not keep the upper from striking.
    let with = part_level(Part::Lower, 60, &s);
    let without = part_level(Part::Lower, 60, &OrganSettings { percussion: false, ..s });
    assert!(with > 0.001 && db(with / without).abs() < 0.01);
    s.lower = [0.0; DRAWBARS];
    let strike = |held: bool| {
        let mut o = Organ::new(FS);
        if held {
            o.note_on(Part::Lower, 48, 1.0);
        }
        play(&mut o, &s, 1.0);
        o.note_on(Part::Upper, 72, 1.0);
        rms(&play(&mut o, &s, 0.1))
    };
    assert!(db(strike(true) / strike(false)).abs() < 0.3);
}

#[test]
fn a_wheel_is_shared_by_both_manuals() {
    let mut s = bars(&[(2, 8.0)]);
    s.lower = s.drawbars;
    let mut o = Organ::new(FS);
    o.note_on(Part::Upper, 60, 1.0);
    o.note_on(Part::Lower, 60, 1.0);
    play(&mut o, &s, 0.1);
    let more = db(rms(&play(&mut o, &s, 0.5)) / part_level(Part::Upper, 60, &s));
    println!("the same key on both manuals: {more:.2} dB over one");
    // Less than 6 dB: every contact loads its wheel twice.
    assert!(more > 1.5 && more < 6.0, "{more}");
}

#[test]
fn each_manual_goes_through_the_scanner_or_past_it() {
    let hz = wheel_hz(wheel_of(36, 2));
    // How far the level at the pitch itself falls: vibrato spreads it into sidebands.
    let left = |part: Part, upper: bool, lower: bool| {
        let mut s = OrganSettings { vibrato: 3, vibrato_upper: upper, vibrato_lower: lower, ..bars(&[(2, 8.0)]) };
        s.lower = s.drawbars;
        s.pedals = [0.0, 8.0];
        let mut o = Organ::new(FS);
        o.note_on(part, if part == Part::Pedals { 60 } else { 72 }, 1.0);
        play(&mut o, &s, 0.2);
        tone(&play(&mut o, &s, 1.0), hz)
    };
    for part in Part::ALL {
        let (wet, dry) = (left(part, true, true), left(part, false, false));
        assert!(db(wet / dry) < -1.0, "{part:?}: {:.2} dB", db(wet / dry));
        let own = left(part, part == Part::Upper, part != Part::Upper);
        let other = left(part, part != Part::Upper, part == Part::Upper);
        assert!(db(own / wet).abs() < 0.01 && db(other / dry).abs() < 0.01, "{part:?} follows the wrong tablet");
    }
}

#[test]
fn the_pedals_two_drawbars_are_low_and_high() {
    let s = |p| OrganSettings { pedals: p, ..pure() };
    for note in [36u8, 48, 60] {
        let at = |p, harmonic: usize| {
            let mut o = Organ::new(FS);
            o.note_on(Part::Pedals, note, 1.0);
            play(&mut o, &s(p), 0.2);
            db(tone(&play(&mut o, &s(p), 1.0), wheel_hz(usize::from(note) - 36 + harmonic)))
        };
        let low: Vec<f64> = [0, 12, 19, 24, 31, 36].map(|h| at([8.0, 0.0], h)).to_vec();
        let high: Vec<f64> = [0, 12, 19, 24, 31, 36].map(|h| at([0.0, 8.0], h)).to_vec();
        println!("pedal {note}: 16′ {low:.1?}, 8′ {high:.1?} dB at harmonics 1 2 3 4 6 8");
        assert!(low[0] > low[1] && low[0] > low[4] + 9.0, "the 16′ is its fundamental first");
        // The 8′ has no fundamental at all but what leaks (nothing here).
        assert!(high[0] < high[1] - 60.0 && high[4] > low[4] + 12.0);
    }
    // Nothing past either end, and no holes in the board: it falls slowly towards the top.
    let levels: Vec<f64> = (36..=60).map(|n| db(part_level(Part::Pedals, n, &s([8.0, 8.0])))).collect();
    println!("both out, per pedal: {levels:.1?} dB rms; a manual's 888 at C3 {:.1}", db(part_level(Part::Upper, 48, &OrganSettings { leakage: 0.0, ..OrganSettings::default() })));
    let (lo, hi) = levels.iter().fold((0.0f64, -200.0f64), |(l, h), v| (l.min(*v), h.max(*v)));
    assert!(hi - lo < 7.0, "{lo:.1}…{hi:.1}");
    assert!(part_level(Part::Pedals, 61, &s([8.0, 8.0])) < 1e-9 && part_level(Part::Pedals, 35, &s([8.0, 8.0])) < 1e-9);
}

#[test]
fn the_whole_console_at_once_stays_cheap() {
    let mut o = Organ::new(FS);
    let s = OrganSettings { drawbars: [8.0; 9], lower: [8.0; 9], pedals: [8.0; 2], vibrato: 6, vibrato_lower: false, percussion: true, ..OrganSettings::default() };
    for n in [60, 64, 67, 70, 72] {
        o.note_on(Part::Upper, n, 0.8);
        o.note_on(Part::Lower, n - 12, 0.8);
    }
    o.note_on(Part::Pedals, 36, 0.8);
    let start = std::time::Instant::now();
    let x = play(&mut o, &s, 4.0);
    println!("11 keys on three keyboards: peak {:.1} dBFS, {:.2} % of a core", db(x.iter().fold(0.0f32, |m, v| m.max(v.abs())).into()), start.elapsed().as_secs_f64() / 4.0 * 100.0);
    assert!(x.iter().all(|v| v.is_finite()));
}
