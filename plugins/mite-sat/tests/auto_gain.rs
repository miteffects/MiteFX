//! The measured auto gain's promises (`mite_plugin::auto_gain_checks`), and how it does on real music:
//! `MITEFX_MIXES=<folder> MITEFX_TRACKS=<folder> cargo test --profile fasttest -p mite_sat --test auto_gain -- --ignored --nocapture`

use std::sync::Arc;

use mite_dsp::auto_gain::AutoGain;
use mite_plugin::auto_gain_checks::{check, report, Rig, Rng, Stereo, FS};
use mite_core::HistoryTap;
use mite_dsp::sat::{Model, SatSettings};
use mite_sat::dsp::{record, Output, SatEngine};

struct Sat;
impl Rig for Sat {
    type Settings = SatSettings;
    type Engine = SatEngine;

    fn make(auto: Option<Arc<AutoGain>>, s: &SatSettings) -> SatEngine {
        let mut e = SatEngine::new(FS, 4, s);
        if let Some(a) = auto {
            e.measure_auto(a);
        }
        e.set_offline(true);
        e.reset(s, &Output::default());
        e
    }

    fn play(e: &mut SatEngine, x: &mut Stereo, s: &SatSettings) -> usize {
        let h = HistoryTap::<{ record::WIDTH }>::new(64);
        let [l, r] = x;
        for (l, r) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            e.follow_auto(&mut [l, r], s);
            e.process(&mut [l, r], s, 4, false, &Output::default(), &h, None);
        }
        e.latency()
    }

    fn random(g: &mut Rng, _level: f32) -> SatSettings {
        let mut s = SatSettings::default();
        if g.r(0.0, 1.0) < 0.6 {
            s.crossovers[0] = Some(g.r(100.0, 400.0));
            s.crossovers[1] = Some(g.r(1500.0, 5000.0));
        }
        for b in &mut s.bands {
            b.model = Model::ALL[g.r(0.0, Model::ALL.len() as f32 - 0.01) as usize];
            b.drive_db = g.r(3.0, 32.0);
            b.bias = g.r(-0.3, 0.3);
            b.mix = if g.r(0.0, 1.0) < 0.3 { g.r(0.3, 1.0) } else { 1.0 };
        }
        s
    }
}

fn set(model: Model, drive_db: f32) -> SatSettings {
    let mut s = SatSettings::default();
    (s.crossovers[0], s.crossovers[1]) = (Some(250.0), Some(3000.0));
    for b in &mut s.bands[..3] {
        (b.model, b.drive_db) = (model, drive_db);
    }
    s
}

#[test]
fn the_level_holds_and_nothing_moves_by_itself() {
    let mut mid = set(Model::Tube, 20.0);
    mid.bands[1].stereo = mite_dsp::sat::StereoMode::Mid;
    mid.bands[2].mix = 0.5;
    // Each band is matched by itself; driven hard, their distortion meets in the sum (0.84 dB here).
    check::<Sat>(&[set(Model::Tube, 12.0), set(Model::Tube, 30.0), set(Model::Hard, 30.0), set(Model::Tape, 18.0), set(Model::Fold, 24.0), mid], 1.0);
}

#[test]
fn a_modulated_drive_asks_nothing() {
    let auto = Arc::new(AutoGain::default());
    let (base, mut moved) = (set(Model::Tube, 12.0), set(Model::Tube, 12.0));
    let mut e = Sat::make(Some(auto.clone()), &base);
    let x: Vec<f32> = (0..176_400).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
    Sat::play(&mut e, &mut [x.clone(), x.clone()], &base);
    auto.touch();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(auto.exact());
    let kept = auto.offsets_db();
    let h = HistoryTap::<{ record::WIDTH }>::new(64);
    let (mut l, mut r) = (x.clone(), x);
    for (k, (l, r)) in l.chunks_mut(512).zip(r.chunks_mut(512)).enumerate() {
        moved.bands[0].drive_db = 12.0 + 10.0 * (k as f32 * 0.3).sin();
        e.follow_auto(&mut [l, r], &base);
        e.process(&mut [l, r], &moved, 4, false, &Output::default(), &h, None);
    }
    assert_eq!(auto.offsets_db(), kept);
}

#[test]
#[ignore = "needs folders of music"]
fn on_real_music() {
    report::<Sat>(80);
}
