//! The measured auto gain's promises (`mite_plugin::auto_gain_checks`), and how it does on real music:
//! `MITEFX_MIXES=<folder> MITEFX_TRACKS=<folder> cargo test --profile fasttest -p mite_tape --test auto_gain -- --ignored --nocapture`

use std::sync::Arc;

use mite_dsp::auto_gain::AutoGain;
use mite_plugin::auto_gain_checks::{check, report, Rig, Rng, Stereo, FS};
use mite_dsp::tape::{Speed, Standard};
use mite_tape::dsp::TapeEngine;
use mite_tape::params::TapeSettings;

struct Tape;
impl Rig for Tape {
    type Settings = TapeSettings;
    type Engine = TapeEngine;

    fn make(auto: Option<Arc<AutoGain>>, s: &TapeSettings) -> TapeEngine {
        let mut e = TapeEngine::new(FS, s);
        if let Some(a) = auto {
            e.measure_auto(a);
        }
        e.set_offline(true);
        e.reset(s);
        e
    }

    fn play(e: &mut TapeEngine, x: &mut Stereo, s: &TapeSettings) -> usize {
        let [l, r] = x;
        for (l, r) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            e.process(&mut [l, r], s, None, None);
        }
        e.latency()
    }

    fn random(g: &mut Rng, _level: f32) -> TapeSettings {
        let mut s = set(g.r(-6.0, 18.0), g.r(-0.8, 0.8));
        s.machine.speed = Speed::from_index(g.r(0.0, 3.99) as usize);
        s.machine.standard = Standard::from_index(g.r(0.0, 1.99) as usize);
        s
    }
}

fn set(drive_db: f32, bias: f32) -> TapeSettings {
    let mut s = TapeSettings::default();
    // The transport off: it moves the sound, not its level.
    (s.machine.drive_db, s.machine.bias, s.machine.wow, s.machine.flutter, s.machine.hiss) = (drive_db, bias, 0.0, 0.0, 0.0);
    s
}

#[test]
fn the_level_holds_and_nothing_moves_by_itself() {
    check::<Tape>(&[set(0.0, 0.0), set(18.0, 0.0), set(12.0, -0.7), set(-6.0, 0.6)], 0.5);
}

#[test]
#[ignore = "needs folders of music"]
fn on_real_music() {
    report::<Tape>(60);
}
