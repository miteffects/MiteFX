//! Plays the tune through a factory preset into a WAV, to hear the organ without a host (`rotary`
//! puts Mite Mod's rotary speaker after it):
//!
//!     cargo run --release -p mite_organ --example render -- out.wav "Jazz Trio" [rotary]

#[path = "common/tune.rs"]
mod tune;

use mite_dsp::modulation::{Mod, ModSettings, Mode, Rotor, Transport};
use mite_organ::dsp::{OrganEngine, Output};
use mite_organ::editor::{memory_host, settings};
use mite_organ::{presets, OrganShared};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "organ.wav".into());
    let name = args.next().unwrap_or_else(|| "Init".into());
    let rotary = args.next().is_some_and(|a| a == "rotary");
    let preset = presets::factory().into_iter().find(|p| p.name == name).ok_or("no such preset")?;
    let host = memory_host();
    for (id, v) in &preset.values {
        host.set_plain(id, *v);
    }
    let (s, shared) = (settings(&host), OrganShared::new());
    let mut engine = OrganEngine::new(48_000.0);
    let n = (8.5 * 48_000.0) as usize;
    let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
    let mut at = 0;
    for (t, note, on) in tune::tune() {
        let to = (t * 48_000.0) as usize;
        engine.process(&mut [&mut l, &mut r], at..to, &s, &Output::default(), &shared);
        if on { engine.note_on(note, 0.8) } else { engine.note_off(note) }
        at = to;
    }
    engine.process(&mut [&mut l, &mut r], at..n, &s, &Output::default(), &shared);
    if rotary {
        // Mod's preset Rotary Chorale; fast for the second half.
        let slow = ModSettings { mode: Mode::Rotary, depth: 0.7, mix: 1.0, ..ModSettings::default() };
        let fast = ModSettings { rotor: Rotor::Fast, ..slow };
        let mut speaker = Mod::new(48_000.0, &slow);
        let (a, b) = (l.clone(), r.clone());
        for k in (0..n).step_by(512) {
            let to = (k + 512).min(n);
            speaker.process([&a[k..to], &b[k..to]], [&mut l[k..to], &mut r[k..to]], true, if k < n / 2 { &slow } else { &fast }, &Transport::default());
        }
    }
    let mut wav = Vec::with_capacity(44 + n * 4);
    let bytes = (n * 4) as u32;
    wav.extend(b"RIFF");
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    for v in [1u16, 2] {
        wav.extend(v.to_le_bytes());
    }
    wav.extend(48_000u32.to_le_bytes());
    wav.extend(192_000u32.to_le_bytes());
    wav.extend(4u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    for (a, b) in l.iter().zip(&r) {
        for v in [a, b] {
            wav.extend(((v.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
        }
    }
    std::fs::write(&path, wav)?;
    println!("wrote {path}");
    Ok(())
}
