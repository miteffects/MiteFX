//! A render (the host offline) through the real CLAP entry: switched to Natural or Linear Phase
//! with the first block, the EQ waits for its kernels instead of playing the muted wait, and two
//! renders come out the same sample for sample (2026-12-19 sweep: 0.25–2 s of silence, and every
//! render different).

use mite_eq::params::MODE;
use mite_plugin::testing::{ClapInstance, ParamChange};
use nih_plug::prelude::ClapPlugin;

fn render(mode: f64, pause_us: u64) -> Vec<f32> {
    let mut p = ClapInstance::new(&mite_eq::clap_entry, mite_eq::MiteEq::CLAP_ID);
    assert!(p.set_render_offline(true));
    p.activate(48_000.0, 512);
    let ps = p.params();
    let id = |name: &str| ps.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no {name}")).id;
    let norm = |name: &str, v: f64| {
        let i = ps.iter().find(|i| i.name == name).expect("param");
        if i.stepped { v } else { (v - i.min) / (i.max - i.min) }
    };
    let changes = [
        ParamChange { offset: 0, id: id(MODE.name), value: mode },
        ParamChange { offset: 0, id: id("Band 1 Gain"), value: norm("Band 1 Gain", 0.75) },
        ParamChange { offset: 0, id: id("Band 1 On"), value: 1.0 },
    ];
    let mut seed = 5u32;
    let mut out = Vec::new();
    for k in 0..150 {
        let block: Vec<f32> = (0..512)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.5
            })
            .collect();
        let mut main = vec![block.clone(), block];
        p.process(&mut main, if k == 0 { &changes } else { &[] });
        out.extend_from_slice(&main[0]);
        std::thread::sleep(std::time::Duration::from_micros(pause_us));
    }
    out
}

#[test]
fn a_render_waits_for_its_kernels_and_is_the_same_every_time() {
    for mode in [1.0, 2.0] {
        let (a, b) = (render(mode, 0), render(mode, 1500));
        assert_eq!(a, b, "mode {mode}");
        // Sound back within 200 ms of the switch (the dip and the kernel's delay), none muted after.
        let quiet = a[9600..].chunks(480).map(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs()))).fold(f32::MAX, f32::min);
        assert!(quiet > 0.05, "mode {mode}: a 10 ms window peaks at {quiet}");
    }
}
