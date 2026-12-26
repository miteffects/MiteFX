//! Mite Leveler's engine on a made-up take: a buzzing voice in phrases of known loudness, with
//! breaths before some, over a room. What it must find, where it must put the gains, and what
//! no setting may ever do.

use mite_dsp::leveler::{Analysis, Edits, Plan, Settings, analyse, loudness_of};

struct Rng(u32);
impl Rng {
    fn bi(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// (start, length, level dB) of the phrases, s; each is words of 0.4 s with 0.1 s between.
const PHRASES: [(f64, f64, f32); 5] = [(1.0, 2.4, -12.0), (4.5, 1.9, -24.0), (7.4, 2.4, -6.0), (11.0, 1.4, -30.0), (13.4, 2.9, -15.0)];
/// Breaths (start, length), s.
const BREATHS: [(f64, f64); 2] = [(4.05, 0.3), (10.55, 0.3)];
const SECONDS: f64 = 18.0;

fn take(fs: f64) -> Vec<f32> {
    let mut r = Rng(77);
    let n = (SECONDS * fs) as usize;
    // The room, 66 dB down.
    let mut x: Vec<f32> = (0..n).map(|_| 5e-4 * r.bi()).collect();
    for &(at, len, level) in &PHRASES {
        let g = 10f32.powf(level / 20.0);
        let mut t0 = 0.0;
        while t0 + 0.39 <= len {
            let s0 = ((at + t0) * fs) as usize;
            let m = (0.4 * fs) as usize;
            for i in 0..m {
                let t = i as f64 / fs;
                let env = (t / 0.02).min((0.4 - t) / 0.03).clamp(0.0, 1.0);
                let f = 160.0 * (1.0 + 0.02 * (std::f64::consts::TAU * 5.0 * t).sin());
                let v: f64 = (1..18).map(|h| (std::f64::consts::TAU * f * f64::from(h) * t).sin() / f64::from(h)).sum();
                x[s0 + i] += g * (0.4 * env * v) as f32;
            }
            t0 += 0.5;
        }
    }
    for &(at, len) in &BREATHS {
        let s0 = (at * fs) as usize;
        let m = (len * fs) as usize;
        for i in 0..m {
            let e = (std::f64::consts::PI * i as f64 / m as f64).sin() as f32;
            x[s0 + i] += 0.02 * e * r.bi();
        }
    }
    x
}

fn plan(a: &Analysis, s: &Settings, e: &Edits) -> Plan {
    let auto = loudness_of(&[(a, 0, a.len)]).expect("a voice");
    a.plan(s, e, s.target_db.unwrap_or(auto))
}

fn full() -> Settings {
    Settings { amount: 1.0, target_db: Some(-18.0), detail: 0.4, breaths_db: 0.0 }
}

#[test]
fn the_phrases_are_found_and_every_one_reaches_the_target_at_any_rate() {
    for fs in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let x = take(fs);
        let a = analyse(&x, None, fs);
        let p = plan(&a, &full(), &Edits::default());
        let voice: Vec<_> = p.phrases.iter().filter(|p| !p.breath).collect();
        assert_eq!(voice.len(), PHRASES.len(), "at {fs}: {voice:#?}");
        for (v, &(at, len, _)) in voice.iter().zip(&PHRASES) {
            let end = at + ((len - 0.39) / 0.5).floor() * 0.5 + 0.4;
            assert!((v.start as f64 / fs - at).abs() < 0.06 && (v.end as f64 / fs - end).abs() < 0.08, "at {fs}: {v:?} against {at}–{end}");
            // Measured again on what plays.
            let y: Vec<f32> = x.iter().enumerate().map(|(i, x)| x * p.curve.at(i as f64)).collect();
            let after = analyse(&y, None, fs).level(v.start, v.end);
            let want = if v.gain_db < 18.0 { -18.0 } else { v.level_db + 18.0 };
            assert!((after - want).abs() < 0.3, "at {fs}: {after} LUFS");
        }
        // The levels between phrases are the ones made.
        assert!((voice[0].level_db - voice[1].level_db - 12.0).abs() < 0.3, "{voice:?}");
        let breaths: Vec<_> = p.phrases.iter().filter(|p| p.breath).collect();
        assert_eq!(breaths.len(), BREATHS.len(), "at {fs}: {breaths:?}");
    }
}

#[test]
fn nothing_but_the_voice_is_ever_raised() {
    let fs = 48_000.0;
    let a = analyse(&take(fs), None, fs);
    for amount in [0.3, 1.0] {
        for detail in [0.0, 0.4, 1.0] {
            let p = plan(&a, &Settings { amount, detail, target_db: Some(-6.0), ..full() }, &Edits::default());
            for &(at, len) in &BREATHS {
                let g = p.curve.at((at + 0.5 * len) * fs);
                assert!(g <= 1.0 + 1e-4, "a breath raised {g}");
            }
            // The middle of the long pauses, and before and after everything.
            for t in [0.2, 3.7, 7.0, 10.2, 13.0, 17.5] {
                assert!(p.curve.at(t * fs) <= 1.0 + 1e-4, "the room at {t} s raised (amount {amount}, detail {detail})");
            }
        }
    }
}

#[test]
fn amount_zero_leaves_every_sample_alone() {
    let fs = 48_000.0;
    let a = analyse(&take(fs), None, fs);
    let p = plan(&a, &Settings { amount: 0.0, ..full() }, &Edits::default());
    assert!((0..a.len).step_by(7).all(|i| p.curve.at(i as f64) == 1.0));
}

#[test]
fn a_phrase_keeps_one_gain_and_the_gain_never_jumps() {
    let fs = 48_000.0;
    let a = analyse(&take(fs), None, fs);
    let edge_s = |i: usize| a.words.iter().any(|w| i >= w.start + 1440 && i + 1440 < w.end);
    for detail in [0.0, 0.4, 0.8, 1.0] {
        let e = Edits { trims: vec![((1.4 * fs) as usize, (2.4 * fs) as usize, 24.0)], splits: vec![(7.6 * fs) as usize], ..Edits::default() };
        let p = plan(&a, &Settings { detail, ..full() }, &e);
        for ph in p.phrases.iter().filter(|p| !p.breath) {
            let want = 10f32.powf(ph.gain_db / 20.0);
            let edge = (0.03 * fs) as usize;
            for i in (ph.start + edge..ph.end.saturating_sub(edge)).step_by(97) {
                // (Not in a long pause inside it, where the gain rests.)
                if !edge_s(i) {
                    continue;
                }
                assert!((p.curve.at(i as f64) / want - 1.0).abs() < 1e-3, "detail {detail}: {ph:?} at {i}");
            }
        }
        let worst = (1..a.len).map(|i| (20.0 * (p.curve.at(i as f64) / p.curve.at(i as f64 - 1.0)).log10()).abs()).fold(0.0, f32::max);
        assert!(worst < 0.06, "detail {detail}: {worst} dB from one sample to the next");
    }
}

#[test]
fn more_detail_only_splits() {
    let fs = 48_000.0;
    let a = analyse(&take(fs), None, fs);
    let mut before: Vec<usize> = Vec::new();
    for k in 0..=20 {
        let p = plan(&a, &Settings { detail: k as f32 / 20.0, ..full() }, &Edits::default());
        let starts: Vec<usize> = p.phrases.iter().filter(|p| !p.breath).map(|p| p.start).collect();
        assert!(before.iter().all(|s| starts.contains(s)), "detail {k}/20 lost a border");
        before = starts;
    }
    assert!(before.len() >= 20, "single words at full detail: {}", before.len());
}

#[test]
fn edits_by_hand_outlive_the_settings() {
    let fs = 48_000.0;
    let a = analyse(&take(fs), None, fs);
    // The second word of the first phrase, up 5 dB.
    let (from, to) = ((1.45 * fs) as usize, (1.95 * fs) as usize);
    let e = Edits { trims: vec![(from, to, 5.0)], ..Edits::default() };
    for detail in [0.0, 0.5, 1.0] {
        for amount in [0.0, 1.0] {
            let p = plan(&a, &Settings { detail, amount, ..full() }, &e);
            let ph = p.phrases.iter().find(|p| p.start < (1.7 * fs) as usize && p.end > (1.7 * fs) as usize).expect("the word");
            assert_eq!(ph.trim_db, 5.0, "detail {detail}");
            assert!(ph.start.abs_diff((1.5 * fs) as usize) < 3000 && ph.end.abs_diff((1.9 * fs) as usize) < 3000, "{ph:?}");
            let auto = (amount * (-18.0 - ph.level_db)).clamp(-24.0, 18.0);
            assert!((ph.gain_db - auto - 5.0).abs() < 1e-3);
        }
    }
    let count = |e: &Edits| plan(&a, &full(), e).phrases.iter().filter(|p| !p.breath).count();
    let n = PHRASES.len();
    assert_eq!(count(&Edits { splits: vec![(2.45 * fs) as usize], ..Edits::default() }), n + 1, "split between words");
    assert_eq!(count(&Edits { splits: vec![(1.2 * fs) as usize], ..Edits::default() }), n + 1, "split inside a word");
    assert_eq!(count(&Edits { joins: vec![(7.0 * fs) as usize], ..Edits::default() }), n - 1, "join over a pause");
    // A breath told to be voice is levelled; a phrase told to be a breath is not raised.
    let b = BREATHS[0];
    let e = Edits { kinds: vec![((b.0 * fs) as usize, ((b.0 + b.1) * fs) as usize, false)], ..Edits::default() };
    let p = plan(&a, &full(), &e);
    let ph = p.phrases.iter().find(|p| p.start < ((b.0 + 0.15) * fs) as usize && p.end > ((b.0 + 0.15) * fs) as usize).expect("the breath");
    assert!(!ph.breath && ph.gain_db > 3.0, "{ph:?}");
    let e = Edits { kinds: vec![((10.95 * fs) as usize, (12.5 * fs) as usize, true)], ..Edits::default() };
    let p = plan(&a, &full(), &e);
    assert!(p.curve.at(11.2 * fs) <= 1.0 + 1e-4);
}

#[test]
fn both_channels_count_and_empty_takes_are_fine() {
    let fs = 48_000.0;
    let x = take(fs);
    // Left alone: 3 dB under the same in both.
    let half: Vec<f32> = x.iter().map(|v| 0.5 * v).collect();
    let (both, left) = (analyse(&x, None, fs), analyse(&half, Some(&half), fs));
    let (b, l) = (both.level(48_000, 96_000), left.level(48_000, 96_000));
    assert!((b - l - 3.01).abs() < 0.02, "{b} {l}");
    for x in [vec![], vec![0.0; 100], vec![0.0; 96_000], vec![f32::MIN_POSITIVE; 9600]] {
        let a = analyse(&x, None, fs);
        let p = a.plan(&full(), &Edits::default(), -18.0);
        assert!(p.phrases.is_empty() && p.curve.at(50.0) == 1.0);
    }
}
