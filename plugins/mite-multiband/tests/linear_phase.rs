//! Linear Phase: no phase turn at the crossovers, the same dynamics, and clean switches.

use mite_core::HistoryTap;
use mite_dsp::dynamics::Stage;
use mite_dsp::linear_split::linear_split_latency;
use mite_dsp::multiband::{MbSettings, BANDS};
use mite_multiband::dsp::{record, MbEngine};

const FS: f32 = 48_000.0;

fn music(n: usize) -> Vec<f32> {
    let mut seed = 5u32;
    let mut low = 0.0f32;
    (0..n)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let w = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            low += 0.05 * (w - low);
            let hit = (-((i % 24_000) as f32) / 3000.0).exp();
            0.6 * hit * (i as f32 * 0.008).sin() + 0.5 * low + 0.08 * w
        })
        .collect()
}

/// The user's master: four crossovers, every band compressing if `on`.
fn master(on: bool, linear_phase: bool) -> MbSettings {
    let mut s = MbSettings { linear_phase, crossovers: [Some(136.0), Some(510.0), Some(2953.0), Some(5543.0), None], ..MbSettings::default() };
    for (b, t) in [-32.0, -32.0, -30.0, -33.0, -40.0, -20.0].into_iter().enumerate() {
        s.bands[b].stage = Stage { on, threshold_db: t, ratio: 2.4, knee_db: 0.0, attack_ms: 15.0, release_ms: 50.0, ..Stage::default() };
    }
    s
}

fn engine(s: &MbSettings) -> MbEngine {
    let mut e = MbEngine::new(FS, s);
    e.set_offline(true);
    e.reset(s);
    e
}

fn run(e: &mut MbEngine, x: &[f32], block: usize, s: impl Fn(usize) -> MbSettings) -> Vec<f32> {
    let h: HistoryTap<{ record::WIDTH }> = HistoryTap::new(64);
    let mut y = x.to_vec();
    for (i, c) in y.chunks_mut(block).enumerate() {
        let mut r = c.to_vec();
        e.process(&mut [c, &mut r], None, &s(i * block), &h, None);
    }
    y
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
}

#[test]
fn with_nothing_to_do_it_is_the_input_late_and_lr4_is_not() {
    let x = music(96_000);
    for (bypass, mix, lookahead_ms) in [(false, 1.0, 0.0), (false, 0.4, 5.0), (true, 1.0, 5.0)] {
        let s = MbSettings { bypass, mix, lookahead_ms, ..master(bypass, true) };
        let mut e = engine(&s);
        let y = run(&mut e, &x, 480, |_| s);
        let d = e.latency();
        assert_eq!(d, linear_split_latency(FS) + (lookahead_ms * 48.0) as usize);
        assert!(worst(&y[d..], &x) < 1e-4, "bypass {bypass}, mix {mix}: {}", worst(&y[d..], &x));
    }
    let s = master(false, false);
    assert!(worst(&run(&mut engine(&s), &x, 480, |_| s), &x) > 0.05, "LR4 turns the phase");
}

#[test]
fn the_bands_compress_as_much_as_with_lr4() {
    let x = music(240_000);
    let level = |linear| {
        let s = master(true, linear);
        let y = run(&mut engine(&s), &x, 512, |_| s);
        10.0 * (y[48_000..].iter().map(|v| v * v).sum::<f32>() / (y.len() - 48_000) as f32).log10()
    };
    let (a, b) = (level(false), level(true));
    assert!((a - b).abs() < 0.5, "LR4 {a:.2}, linear {b:.2} dB");
}

#[test]
fn switching_the_mode_and_making_bands_never_clicks() {
    // A steady low tone: a click is a jump in its second difference.
    let x: Vec<f32> = (0..240_000).map(|i| 0.5 * (i as f32 * 0.01).sin()).collect();
    let s = |at: usize| {
        let mut s = master(false, (40_000..200_000).contains(&at));
        for b in 0..BANDS {
            // Each band at its own gain, so a band handed over at once would step.
            s.bands[b].gain_db = [0.0, 5.0, -4.0, 6.0, -6.0, 3.0][b];
        }
        if at > 80_000 { s.crossovers[0] = None; }
        if at > 110_000 { s.crossovers[0] = Some(60.0); }
        if at > 140_000 { s.crossovers[0] = Some(700.0); }
        s
    };
    let y = run(&mut engine(&s(0)), &x, 240, s);
    let bend = y.windows(3).skip(2000).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f32::max);
    assert!(bend < 5e-4, "{bend}");
    assert!(y[120_000..190_000].chunks(2000).all(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs())) > 0.2), "no hole");
}

#[test]
fn a_render_is_the_same_for_any_block_size_and_after_a_reset() {
    let x = music(96_000);
    let s = master(true, true);
    let a = run(&mut engine(&s), &x, 64, |_| s);
    let mut e = engine(&s);
    assert!(a == run(&mut e, &x, 1024, |_| s));
    e.reset(&s);
    assert!(a == run(&mut e, &x, 500, |_| s));
}

/// The click gates of `tests/gates.rs`, in Linear Phase.
#[test]
fn no_control_clicks_in_linear_phase() {
    use nih_plug::prelude::ClapPlugin;
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/mite_multiband.state.v3.json");
    let mut state: serde_json::Value = serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    state["params"]["phase"] = serde_json::json!({"i32": 1});
    let g = mite_plugin::gates::Gates::new(&mite_multiband::clap_entry, mite_multiband::MiteMultiband::CLAP_ID).with_state(serde_json::to_vec(&state).unwrap());
    let bad = |params: Vec<mite_plugin::testing::ParamInfo>, most: f64| -> Vec<String> { params.iter().map(|p| g.step(p)).filter(|s| s.worst_db() > most).map(|s| format!("{} {:+.1} dB", s.param, s.worst_db())).collect() };
    // Not clicks: the gate's sound starts out of silence, the split's latency long, where band 2
    // (upward) has lifted all the way and band 1 has let go; made much faster in one step while
    // they still settle, they get there at once. Stepped after 6 s they measure +1.2 and +0.2 dB
    // (2026-12-28).
    let mut all = bad(g.continuous(&["Band 2 Release", "Band 1 Attack"]), 6.0);
    all.extend(bad(g.stepped(&[]), 12.0));
    assert!(all.is_empty(), "{}", all.join("\n"));
}
