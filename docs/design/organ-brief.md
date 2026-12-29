# Mite Organ: design brief

A tonewheel organ (the B-3 family), computed, not sampled. MiteFX's first instrument.
User, 2026-12-29: "would we be able to replicate famous hammond?", then "write the brief and start
on slice 1, i like the name". Hammond and Leslie are trademarks: neither names the plugin or
anything in it.

## 1. What makes the sound

| Part | The real one | Ours (`mite_dsp::organ`) |
|---|---|---|
| Tonewheels | 91 steel wheels on one motor (20 turns a second), 12 gear pairs, 2–192 teeth | The same gears: A is 440 exactly, the rest up to 2 cents off equal temperament. Phases counted from the clock, so idle wheels cost nothing |
| Drawbars | 9 per manual, 8 steps of 3 dB | The same; between the steps too |
| Foldback | Past the top wheel, harmonics repeat an octave down; the lowest manual octave's 16′ repeats the next one's | The same |
| Key click | Nine contacts per key close at different moments, mid-wave, and bounce | Each contact has its own moment (a faster key: closer together), ramp and bounce. CLICK sets the ramp and the bounce |
| Leakage | Four wheels share a compartment between steel plates; a pickup hears the others | The wheel on the same shaft, the two beside it, and the neighbouring terminals, only while keys are held (no idle hum) |
| Levels, loudness robbing | Each wheel has its own voltage and impedance, and reaches each contact through its own resistance wire (10–145 Ω) | The same circuit with measured values: 91 voltages, 91 impedances, 549 wires. Robbing follows from it |
| Percussion | 2nd or 3rd harmonic, one capacitor for the manual, struck again only after all keys are up; takes over the 1′ contact; normal volume lowers the drawbars 6 dB | The capacitor's own time constants (1.55 s slow, 0.375 s fast, 34 ms to recharge) driving a tube to cut-off. It joins after the vibrato, as on the schematic |
| Vibrato / chorus | A line of 18 coils and capacitors, scanned there and back 412 times a minute; chorus lifts its ground end onto 22 kΩ | That circuit, solved per sample at 88 kHz or more, with its six tap dividers and the switch's real taps |
| Preamp, amp | Single-ended tubes, then push-pull | `mite_dsp::speaker`: a lopsided stage into an even one, 4× oversampled. SWELL comes before them, as the pedal does |
| Rotating speaker | Horn above 800 Hz, drum below, in a box | The measured response of a real horn at every 15° of its turn, its Doppler shift, a drum, three reflections off the box, two microphones |

### Where the numbers come from

User, 2026-12-29: "we should be more precise with this to achieve industry level quality". The first
version was written from memory and called facts what had not been looked up. Checked since:

| Number | Basis | Source |
|---|---|---|
| Gears, teeth, 1200 rpm | documented | [tonewheel specification](https://goodeveca.net/RotorOrgan/ToneWheelSpec.html) |
| Which contact plays which wheel | measured | all 549 contacts agree with five manuals' charts [K] |
| Wheel voltages and impedances, taper wires | measured | [K]: medians of up to seven consoles. Our contacts give the 79 readings taken through keys within 0.05 dB (the voltages are set from them). An independent set, each wheel straight on a busbar, predicts those readings to 2.3 dB rms; the curve we had guessed was 4.1 dB off |
| Compartments | documented | service manual [M]: four wheels of one speed in each |
| Vibrato line, taps, chorus resistor | documented | [M] figure 3-3; [Werner, Dunkel, Germain, DAFx-16](https://dafx16.vutbr.cz/dafxpapers/38-DAFx-16_paper_54-PN.pdf) table 1 |
| Rotor 412 rpm | published | [HammondWiki](https://www.dairiki.org/HammondWiki/ScannerVibrato) |
| Percussion's time constants | derived | [M] figure 3-3: C31 0.33 µF, R58 4.7 MΩ, R57 1.5 MΩ, R55 + R56 104 kΩ. The scan loses the decimal points; these are the readings that make sense |
| Percussion's curve (55 dB over the 10 V to cut-off) | derived | a 12AU7 model (Koren) at the manual's voltages. −20 dB after 0.71 s slow, 0.18 s fast |
| Fast half as loud again | documented | [M] |
| Drawbars −6 dB under normal percussion | second-hand | Hammond's documentation, as quoted by RF-Organ |
| Drawbar steps of 3 dB | **nominal** | not checked against the transformer's taps |
| Leakage | **borrowed** | the default 25 % is about setBfree's −40 dB; nobody seems to have published a measurement |
| Key click | matched | contacts snap shut between two samples and bounce. Its top (3.5–14 kHz) is within 5 dB of the recordings [R] at 45 %. The spread and the bounce times themselves are estimates: the study that measured them (Moro, McPherson, Sandler, JASA 2017) could not be fetched |
| Horn, by angle | measured | [Smith, Serafin, Abel, Berners, DAFx-02](https://ccrma.stanford.edu/~jos/doppler/) figure 7, a Model 600's horn |
| Rotor speeds 50/400 and 40/340 rpm | measured, second-hand | RF-Organ's survey of a 147 and a 122XB |
| Horn against woofer, the hollow at 430 Hz | matched | [R]: 36 tones of known pitch, 2.7 dB rms left |
| Drive at 50 % | matched | [R]: harmonics 4–8 of twelve notes, ours −32 −39 −43 −48 −54 dB, real −31 −42 −34 −40 −41 |
| Reflections, microphone places, drum | **estimate** | |
| Percussion's level, normal and soft | **estimate** | the schematic does not give the transformers |
| Third harmonic of the low wheels | **estimate** | |

[K]: Kon Zissis's compilation of owners' measurements (hammond-leslie.info), reduced to medians by
[RF-Organ](https://github.com/kalexis1994/RF-Organ) (GPL-2.0-or-later). [M]: the
[service manual](https://medias.audiofanzine.com/files/hammond-service-manual-a-a-100-ba-bc-bcv-bv-b2-b3-c-cv-c2-c2-text-470145.pdf).

The levels were read at the preamp's output, so its frequency response is already in them: the
amplifier adds only its bend, no tone of its own.

[R]: [hammondman's twelve notes](https://freesound.org/people/hammondman/packs/18844/) of a real organ
through a slow rotary speaker (888000000, CC0, the site's MP3 previews). One organ, one microphone.
`crates/mite-dsp/examples/organ_notes.rs` renders the same notes to compare.

## 2. The editor (1280×760)

- **The wheels**, across the top: 91 bars, each as loud as its wheel sounds now, in pitch order.
- **The manual**, under them at the same scale: a key stands under the wheel of its own pitch, so
  what a chord sets turning is seen above it. Keys light as they are played; a click plays one,
  dragging slides over them.
- **The drawbars**, large, left: pulled **down** is louder, as on the organ, with the number
  showing. A drag stops at whole numbers, Shift goes between; wheel; double-click puts one back.
  Brown (16′, 5⅓′) in the accent, white (8′, 4′, 2′, 1′) and black (the rest).
- **Right:** ROTATING SPEAKER (OFF, STOP, SLOW, FAST), VIBRATO (OFF, V1–V3, C1–C3), PERCUSSION (ON, 2ND | 3RD, SOFT, FAST), and the dials
  DRIVE, CLICK, LEAKAGE and SWELL. OUTPUT in the footer, the output meter at the edge.
- No bypass: an instrument has no input to go back to.

## 3. Playing it

Notes on any channel, MIDI 36–96 (C2–C7); others are silent. Velocity never changes loudness, only
how close together the contacts close. CC 11 (expression) scales SWELL, CC 1 switches the speaker between slow and fast, CC 64 holds the notes,
CC 120/123 let every key go. Notes land within 0.17 ms (the engine's tick), the same at every block
size. The oversampler's 5 samples of latency are reported.

## 4. Parameters (`tests/golden/mite_organ.params.txt`)

`upper_16`, `upper_5_13`, `upper_8`, `upper_4`, `upper_2_23`, `upper_2`, `upper_1_35`,
`upper_1_13`, `upper_1` (0…8), `vibrato`, `percussion`, `perc_harmonic`, `perc_soft`, `perc_fast`,
`speaker`, `drive`, `click`, `leakage`, `swell`, `out_gain`. The drawbars are the *upper* manual's: slice 3 adds
`lower_*` and `pedal_*` beside them.

## 5. Slices

1. **The organ:** engine, one manual, editor, presets, note input. *(built 2026-12-29, unheard; the model redone from sources the same day)*
2. **The cabinet:** tubes and the rotating speaker, on by default; CC 1 switches its speed.
   *(built 2026-12-29 after the user heard slice 1: "still low quality … nothing similar to real
   hammond sound. its top end is not good")*. Left: the same speaker as an option in Mod.
3. **The console:** lower manual and pedals on MIDI channels 2 and 3, drawbars on MIDI controllers,
   preset keys.

Not yet released: `HELD_BACK` in `xtask/tests/practices.rs`, not on the site.
