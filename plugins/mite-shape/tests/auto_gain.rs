//! The measured auto gain's promises (`mite_plugin::auto_gain_checks`), and how it does on real music:
//! `MITEFX_MIXES=<folder> MITEFX_TRACKS=<folder> cargo test --profile fasttest -p mite_shape --test auto_gain -- --ignored --nocapture`

use std::sync::Arc;

use mite_dsp::auto_gain::AutoGain;
use mite_plugin::auto_gain_checks::{check, report, Rig, Rng, Stereo, FS};
use mite_core::HistoryTap;
use mite_dsp::shape::ShapeSettings;
use mite_shape::dsp::{record, Output, ShapeEngine};

const OUT: Output = Output { mix: 1.0, delta: false, bypass: false, gain_db: 0.0, pan: 0.0, clip: false, ceiling_db: -1.0, softness: 0.4, linear: false, auto_gain: true };

struct Shape;
impl Rig for Shape {
    type Settings = ShapeSettings;
    type Engine = ShapeEngine;

    fn make(auto: Option<Arc<AutoGain>>, s: &ShapeSettings) -> ShapeEngine {
        let mut e = ShapeEngine::new(FS, s);
        if let Some(a) = auto {
            e.measure_auto(a);
        }
        e.set_offline(true);
        e.reset(s, &OUT);
        e
    }

    fn play(e: &mut ShapeEngine, x: &mut Stereo, s: &ShapeSettings) -> usize {
        let h = HistoryTap::<{ record::WIDTH }>::new(64);
        let [l, r] = x;
        for (l, r) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            e.process(&mut [l, r], s, &OUT, &h, None);
        }
        e.latency()
    }

    fn random(g: &mut Rng, _level: f32) -> ShapeSettings {
        let mut s = ShapeSettings::default();
        if g.r(0.0, 1.0) < 0.5 {
            s.crossovers[0] = Some(g.r(100.0, 400.0));
        }
        for b in &mut s.bands {
            (b.attack_db, b.sustain_db) = (g.r(-10.0, 12.0), g.r(-14.0, 10.0));
        }
        s
    }
}

fn set(attack_db: f32, sustain_db: f32) -> ShapeSettings {
    let mut s = ShapeSettings::default();
    (s.bands[0].attack_db, s.bands[0].sustain_db) = (attack_db, sustain_db);
    s
}

#[test]
fn the_level_holds_and_nothing_moves_by_itself() {
    let mut two = set(6.0, -6.0);
    two.crossovers[0] = Some(300.0);
    two.bands[1].sustain_db = 8.0;
    two.lookahead_ms = 2.0;
    check::<Shape>(&[set(6.0, 0.0), set(12.0, -12.0), set(-8.0, 6.0), two, set(0.0, 0.0)], 0.5);
}

#[test]
#[ignore = "needs folders of music"]
fn on_real_music() {
    report::<Shape>(80);
}
