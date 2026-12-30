//! Single notes of the organ as raw mono f32, to hold against recordings:
//! `organ_notes <dir> <click 0..1> <drive 0..1, or - for the bare organ> <midi note>...`
//! (888000000, 1.5 s held, 48 kHz, slow rotary, left microphone).
use mite_dsp::organ::{Organ, OrganSettings, Part};
use mite_dsp::speaker::{RotarySpeaker, SpeakerSettings};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let s = OrganSettings { click: args[1].parse().unwrap(), ..OrganSettings::default() };
    for note in &args[3..] {
        let mut o = Organ::new(48_000.0);
        let mut x = vec![0.0f32; 86_400];
        o.process(&mut x[..4_800], &s);
        o.note_on(Part::Upper, note.parse().unwrap(), 0.8);
        o.process(&mut x[4_800..76_800], &s);
        o.note_off(Part::Upper, note.parse().unwrap());
        o.process(&mut x[76_800..], &s);
        if let Ok(drive) = args[2].parse() {
            let (mut l, mut r) = (vec![0.0; x.len()], vec![0.0; x.len()]);
            RotarySpeaker::new(48_000.0).process(&mut x, &mut l, &mut r, &SpeakerSettings { drive, ..SpeakerSettings::default() });
            x = l;
        }
        std::fs::write(format!("{}/{note}.f32", args[0]), x.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    }
}
