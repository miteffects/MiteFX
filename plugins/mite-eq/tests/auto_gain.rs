//! The measured auto gain's promises (`mite_plugin::auto_gain_checks`), and how it does on real music:
//! `MITEFX_MIXES=<folder> MITEFX_TRACKS=<folder> cargo test --profile fasttest -p mite_eq --test auto_gain -- --ignored --nocapture`

use std::sync::Arc;

use mite_dsp::auto_gain::AutoGain;
use mite_plugin::auto_gain_checks::{check, report, Rig, Rng, Stereo, FS};
use mite_dsp::eq::{BandSettings, BandType, Dynamics};
use mite_eq::dsp::{EqEngine, Output};
use mite_eq::params::BANDS;

type Bands = [BandSettings; BANDS];

struct Eq;
impl Rig for Eq {
    type Settings = Bands;
    type Engine = EqEngine;

    fn make(auto: Option<Arc<AutoGain>>, s: &Bands) -> EqEngine {
        let mut e = EqEngine::new(FS, s, 0.0);
        if let Some(a) = auto {
            e.measure_auto(a);
        }
        e.set_offline(true);
        e.set_output(Output { auto_gain: true, ..Output::default() });
        e.reset(s, 0.0);
        e
    }

    fn play(e: &mut EqEngine, x: &mut Stereo, s: &Bands) -> usize {
        let [l, r] = x;
        for (l, r) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            e.process(&mut [l, r], s, 0.0, None, None);
        }
        e.latency()
    }

    fn random(g: &mut Rng, _level: f32) -> Bands {
        let mut s = [BandSettings::default(); BANDS];
        s[0] = band(BandType::LowShelf, g.r(60.0, 250.0), g.r(-9.0, 9.0));
        s[1] = band(BandType::Bell, g.r(200.0, 900.0), g.r(-9.0, 9.0));
        s[2] = band(BandType::Bell, g.r(1000.0, 5000.0), g.r(-9.0, 9.0));
        s[3] = band(BandType::HighShelf, g.r(4000.0, 10_000.0), g.r(-9.0, 9.0));
        s
    }
}

fn band(kind: BandType, freq: f32, gain_db: f32) -> BandSettings {
    BandSettings { enabled: true, kind, freq: f64::from(freq), gain_db: f64::from(gain_db), q: 0.7, ..BandSettings::default() }
}

fn set(bands: &[BandSettings]) -> Bands {
    let mut s = [BandSettings::default(); BANDS];
    s[..bands.len()].copy_from_slice(bands);
    s
}

#[test]
fn the_level_holds_and_nothing_moves_by_itself() {
    let mut moving = band(BandType::Bell, 900.0, 0.0);
    moving.dynamics = Dynamics { enabled: true, ..Dynamics::default() };
    check::<Eq>(&[set(&[band(BandType::Bell, 900.0, 9.0)]), set(&[band(BandType::LowShelf, 150.0, 12.0)]), set(&[band(BandType::LowShelf, 150.0, -12.0), band(BandType::HighShelf, 3000.0, 6.0)]), set(&[moving]), set(&[])], 0.5);
}

#[test]
#[ignore = "needs folders of music"]
fn on_real_music() {
    report::<Eq>(80);
}
