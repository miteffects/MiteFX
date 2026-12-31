//! Mite Kit's ears on a made-up kit whose every hit is known. (Real takes: examples/strikes_probe.)

use mite_dsp::strikes::{Curve, Heard, Mic, listen};

const FS: f32 = 48_000.0;
const SECONDS: usize = 40;

/// A drum struck at `hits` (s, how hard): a tone that rings and a click.
fn drum(hz: f32, ring_s: f32, click: f32, hits: &[(f32, f32)], seed: u32) -> Vec<f32> {
    let mut out = vec![0.0f32; SECONDS * FS as usize];
    let mut noise = seed;
    for &(at, hard) in hits {
        let from = (at * FS) as usize;
        for (i, o) in out[from..].iter_mut().take((2.0 * FS) as usize).enumerate() {
            let t = i as f32 / FS;
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (noise >> 8) as f32 / 8_388_608.0 - 1.0;
            let tone = (std::f32::consts::TAU * hz * t).sin() + 0.4 * (std::f32::consts::TAU * hz * 1.6 * t).sin();
            *o += hard * (tone * (-t / ring_s).exp() * (1.0 - (-t * 900.0).exp()) + click * n * (-t * 70.0).exp());
        }
    }
    out
}

struct Kit {
    tracks: Vec<Vec<f32>>,
    toms: [Vec<(f32, f32)>; 2],
}

/// Kick, snare, two toms and an overhead; `low` whether the second tom is played.
fn kit(low: bool) -> Kit {
    let steps = |from: f32, every: f32| (0..).map(move |k| from + every * k as f32).take_while(|t| *t < SECONDS as f32 - 3.0);
    let kick: Vec<_> = steps(0.5, 1.0).map(|t| (t, 0.8)).collect();
    let snare: Vec<_> = steps(1.0, 1.0).enumerate().map(|(k, t)| (t, if k % 3 == 0 { 0.5 } else { 0.9 })).collect();
    let high: Vec<_> = steps(3.25, 4.0).enumerate().map(|(k, t)| (t, [0.8, 0.35, 0.6][k % 3])).collect();
    let deep: Vec<_> = if low { steps(4.75, 6.0).enumerate().map(|(k, t)| (t, [0.7, 0.4][k % 2])).collect() } else { Vec::new() };
    let s = [drum(55.0, 0.12, 0.3, &kick, 1), drum(190.0, 0.08, 1.0, &snare, 2), drum(130.0, 0.25, 0.25, &high, 3), drum(80.0, 0.35, 0.25, &deep, 4)];
    // What each mic hears of each drum: the toms' the snare as loud as a soft hit of their own.
    let heard = [[1.0, 0.05, 0.03, 0.05], [0.06, 1.0, 0.05, 0.03], [0.05, 0.35, 1.0, 0.06], [0.12, 0.2, 0.06, 1.0], [0.3, 0.5, 0.4, 0.4]];
    let tracks = heard.iter().map(|g| (0..s[0].len()).map(|i| (0..4).map(|d| g[d] * s[d][i]).sum::<f32>() * 0.5 + 1e-5 * ((i * 7919 % 101) as f32 / 50.0 - 1.0)).collect()).collect();
    Kit { tracks, toms: [high, deep] }
}

fn hear(k: &Kit) -> Heard {
    let mics: Vec<Mic<'_>> = k.tracks.iter().enumerate().map(|(i, x)| Mic { audio: x, drum: (i < 4).then_some(i) }).collect();
    listen(&mics, 4, &[], FS, &|| false)
}

fn kept(h: &Heard, drum: usize) -> Vec<usize> {
    h.strikes.iter().filter(|s| s.drum == drum && s.kept).map(|s| s.at).collect()
}

#[test]
fn every_tom_hit_is_found_where_it_begins_and_no_bleed() {
    let k = kit(true);
    let h = hear(&k);
    for (d, hits) in k.toms.iter().enumerate() {
        let got = kept(&h, d + 2);
        assert_eq!(got.len(), hits.len(), "tom {d}: {:?}", got.iter().map(|g| *g as f32 / FS).collect::<Vec<_>>());
        for ((at, _), got) in hits.iter().zip(&got) {
            let off = *got as f32 / FS - at;
            assert!((-0.012..0.004).contains(&off), "tom {d} at {at}: begins {off} s off");
        }
    }
}

#[test]
fn a_drum_nobody_struck_has_no_hits() {
    let k = kit(false);
    let h = hear(&k);
    assert_eq!(kept(&h, 3), Vec::<usize>::new());
    assert_eq!(kept(&h, 2).len(), k.toms[0].len());
}

#[test]
fn a_cut_track_keeps_its_hits_whole_and_nothing_else() {
    let k = kit(true);
    let h = hear(&k);
    let x = &k.tracks[2];
    let hits = kept(&h, 2);
    let c = h.curve(x, 2, &hits);
    let mut g = vec![0.0; x.len()];
    c.fill(0, &mut g);
    for (at, _) in &k.toms[0] {
        let from = (at * FS) as usize;
        assert!(g[from..from + (0.05 * FS) as usize].iter().all(|v| *v == 1.0), "the hit at {at} is not whole");
        // The snare lands a quarter second before each: cut.
        assert_eq!(g[from - (0.1 * FS) as usize], 0.0, "open before {at}");
    }
    assert!(g.iter().all(|v| (0.0..=1.0).contains(v)));
    // No step a click would come of: a whole swing takes 2 ms and more.
    let steepest = g.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(steepest < 1.0 / (0.0015 * FS), "{steepest}");
}

#[test]
fn a_snare_in_the_ring_is_turned_down() {
    // A snare 0.1 s into a long tom's ring.
    let toms: Vec<_> = (0..8).map(|k| (2.0 + 4.0 * k as f32, 0.8)).collect();
    let snare: Vec<_> = (0..8).map(|k| (2.12 + 4.0 * k as f32, 0.9)).chain((0..8).map(|k| (4.0 + 4.0 * k as f32, 0.9))).collect();
    let mut snare = snare;
    snare.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (t, s) = (drum(90.0, 0.2, 0.25, &toms, 5), drum(190.0, 0.08, 1.0, &snare, 6));
    let mix = |a: f32, b: f32| -> Vec<f32> { t.iter().zip(&s).map(|(t, s)| 0.5 * (a * t + b * s)).collect() };
    let (tom, top, over) = (mix(1.0, 0.9), mix(0.05, 1.0), mix(0.4, 0.5));
    let h = listen(&[Mic { audio: &tom, drum: Some(0) }, Mic { audio: &top, drum: Some(1) }, Mic { audio: &over, drum: None }], 2, &[], FS, &|| false);
    let hits = kept(&h, 0);
    assert_eq!(hits.len(), 8);
    let c = h.curve(&tom, 0, &hits);
    let mut g = vec![0.0; tom.len()];
    c.fill(0, &mut g);
    for (at, _) in &toms {
        let i = |t: f32| ((at + t) * FS) as usize;
        assert_eq!(g[i(0.05)], 1.0);
        let low = g[i(0.12)..i(0.15)].iter().copied().fold(1.0, f32::min);
        assert!(low < 0.8, "the snare at {} stays at {low}", at + 0.12);
    }
}

#[test]
fn the_curve_is_the_same_in_any_blocks() {
    let c = Curve { open: vec![[100, 200, 900, 1400], [2000, 2100, 2500, 3000]], dips: vec![(300, 1.0), (350, 0.3), (500, 0.6), (520, 1.0), (2200, 1.0), (2250, 0.2), (2300, 1.0)] };
    let mut whole = vec![0.0; 3300];
    c.fill(-50, &mut whole);
    assert_eq!((whole[50], whole[300], whole[400], whole[3200]), (0.0, 1.0, 0.3, 0.0));
    let mut parts = vec![0.0; 3300];
    let mut at = 0;
    for n in [1, 63, 512, 7, 1024].into_iter().cycle() {
        let end = (at + n).min(parts.len());
        c.fill(at as i64 - 50, &mut parts[at..end]);
        at = end;
        if at == parts.len() { break }
    }
    assert_eq!(whole, parts);
}

#[test]
fn nothing_to_hear_is_no_trouble() {
    let bad: Vec<f32> = (0..200_000).map(|i| if i % 1000 == 0 { f32::NAN } else { 0.0 }).collect();
    for x in [vec![], vec![0.0; 100], vec![0.0; 200_000], bad] {
        let h = listen(&[Mic { audio: &x, drum: Some(0) }, Mic { audio: &x, drum: Some(1) }, Mic { audio: &x, drum: None }], 2, &[], FS, &|| false);
        assert!(h.strikes.iter().all(|s| !s.kept));
        let mut g = [1.0; 64];
        h.curve(&x, 0, &[]).fill(0, &mut g);
        assert_eq!(g, [0.0; 64]);
    }
    assert!(listen(&[], 0, &[], FS, &|| false).strikes.is_empty());
}

#[test]
fn a_sidestick_is_the_snare_too() {
    let mut k = kit(true);
    // Between the beats the snare is played on its rim: 16 dB under a full hit, short, no body.
    let every = |from: f32, to: f32| (0..).map(move |i| from + 2.0 * i as f32).take_while(move |t| *t < to).map(|t| (t + 0.25, 0.14f32)).collect::<Vec<_>>();
    let sticks = every(4.0, 36.0);
    let stick = drum(1100.0, 0.02, 0.5, &sticks, 9);
    for (track, g) in k.tracks.iter_mut().zip([0.03, 1.0, 0.06, 0.03, 0.8]) {
        track.iter_mut().zip(&stick).for_each(|(o, v)| *o += 0.5 * g * v);
    }
    let mics: Vec<Mic<'_>> = k.tracks.iter().enumerate().map(|(i, x)| Mic { audio: x, drum: (i < 4).then_some(i) }).collect();
    let alone = |t: f32| k.toms.iter().flatten().all(|(at, _)| (at - t).abs() > 0.1);
    let missed = |h: &Heard| sticks.iter().filter(|(t, _)| alone(*t) && !kept(h, 1).iter().any(|g| (*g as f32 / FS - t).abs() < 0.01)).count();
    let h = listen(&mics, 4, &[1], FS, &|| false);
    let all: Vec<_> = h.strikes.iter().filter(|s| s.drum == 1 && sticks.iter().any(|(t, _)| (s.at as f32 / FS - t).abs() < 0.01)).map(|s| (s.level_db, s.own_db)).collect();
    assert_eq!(missed(&h), 0, "{all:?}");
    // One sound a drum is not enough for that.
    assert!(missed(&listen(&mics, 4, &[], FS, &|| false)) > 5);
    // The toms are none the worse.
    for (d, hits) in k.toms.iter().enumerate() {
        assert_eq!(kept(&h, d + 2).len(), hits.len(), "tom {d}");
    }
}

/// The soft first stroke of a flam, just before the loud one, belongs to the hit.
#[test]
fn a_flam_keeps_its_first_stroke() {
    let mut k = kit(true);
    let ahead = [0.035f32, 0.05, 0.07];
    // One snare (drum 1) and one high tom (drum 2) flam each, clear of the other drums.
    let snare: Vec<(f32, f32)> = ahead.iter().zip([6.0f32, 12.0, 16.0]).map(|(a, t)| (t - a, 0.25)).collect();
    let tom: Vec<(f32, f32)> = ahead.iter().zip([3.25f32, 11.25, 15.25]).map(|(a, t)| (t - a, 0.25)).collect();
    let first = [drum(190.0, 0.08, 1.0, &snare, 12), drum(130.0, 0.25, 0.25, &tom, 13)];
    for (x, g) in k.tracks.iter_mut().zip([[0.05, 0.03], [1.0, 0.05], [0.35, 1.0], [0.2, 0.06], [0.5, 0.4]]) {
        x.iter_mut().enumerate().for_each(|(i, v)| *v += 0.5 * (g[0] * first[0][i] + g[1] * first[1][i]));
    }
    let h = hear(&k);
    for d in 0..4 {
        assert!(kept(&h, d).windows(2).all(|w| w[1] - w[0] > (0.015 * FS) as usize), "drum {d}: one hit twice");
    }
    for (d, strokes) in [(1, &snare), (2, &tom)] {
        let c = h.curve(&k.tracks[d], d, &kept(&h, d));
        for (at, _) in strokes {
            let mut g = [0.0f32; 960];
            c.fill((at * FS) as i64 + 48, &mut g);
            assert!(g.iter().all(|g| *g > 0.5), "drum {d}, the first stroke at {at}: {:?}", h.strikes.iter().filter(|s| s.drum == d && (s.at as f32 / FS - at).abs() < 0.1).collect::<Vec<_>>());
        }
    }
}
