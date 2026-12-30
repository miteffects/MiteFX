//! The engine's audio path must not allocate or free (BLUEPRINT §5), whatever is played.

use assert_no_alloc::assert_no_alloc as process_wrapper;
use mite_dsp::speaker::{Speaker, SpeakerSettings};
use mite_dsp::organ::{OrganSettings, Part};
use mite_organ::dsp::{OrganEngine, Output};
use mite_organ::OrganShared;

#[test]
fn engine_process_never_allocates() {
    let shared = OrganShared::new();
    let mut engine = Box::new(OrganEngine::new(48_000.0));
    let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
    for i in 0..1500usize {
        let s = OrganSettings {
            drawbars: std::array::from_fn(|b| ((i / 20 + b) % 9) as f32),
            lower: std::array::from_fn(|b| ((i / 35 + b) % 9) as f32),
            pedals: [(i / 15 % 9) as f32, (i / 25 % 9) as f32],
            vibrato_upper: (i / 45) % 2 == 0,
            vibrato_lower: (i / 65) % 2 == 0,
            vibrato: (i / 30) % 7,
            percussion: (i / 50) % 2 == 0,
            perc_third: (i / 70) % 2 == 0,
            perc_soft: (i / 90) % 2 == 0,
            perc_fast: (i / 110) % 2 == 0,
            click: ((i / 40) % 3) as f32 / 2.0,
            leakage: ((i / 60) % 3) as f32 / 2.0,
        };
        let n = if i % 3 == 0 { 512 } else { 100 };
        let part = Part::ALL[i / 7 % 3];
        process_wrapper(|| {
            match i % 5 {
                0 => engine.note_on(part, (i * 7 % 128) as u8, (i % 128) as f32 / 127.0),
                1 => engine.note_off(part, (i * 7 % 128) as u8),
                2 => engine.control_change(part, [11, 64, 1, 123, 14, 25, 33][(i / 5) % 7], (i % 128) as f32 / 127.0),
                3 => shared.pointer_key.store((i * 3 % 384) as u32, std::sync::atomic::Ordering::Relaxed),
                _ => {}
            }
            engine.follow_pointer(&shared);
            engine.process(&mut [&mut l, &mut r], 0..n, &s, &SpeakerSettings { speaker: Speaker::from_index(i / 25 % 4), drive: (i % 40) as f32 / 40.0 }, &Output::default(), &shared);
            engine.publish(&shared);
            if i % 400 == 399 {
                engine.reset();
            }
        });
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    }
    assert!(shared.level.count() > 0);
}
