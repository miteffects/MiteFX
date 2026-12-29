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
| Leakage | Pickups hear neighbouring wheels | The wheels 4 and 2 octaves away and next door, only while keys are held (no idle hum) |
| Loudness robbing | Keys that share a wheel share its output | Each further contact on a wheel takes 15 % |
| Percussion | 2nd or 3rd harmonic, one decay for the manual, struck again only after all keys are up; mutes the 1′; normal volume lowers the drawbars | The same, with a 25 ms recharge. It joins after the vibrato |
| Vibrato / chorus | An 18-section delay line scanned there and back 6.9 times a second | The same line, 1.1 ms, −3 dB at 6 kHz; V1–V3 sweep 8, 12 and 18 sections, C1–C3 mix it with the dry sound |
| Preamp, amp | Tubes, swell pedal | **Slice 2**; now a plain swell |
| Rotating speaker | Horn and drum | **Slice 2**; until then Mite Mod's Rotary after it |

**Not measured on an organ.** The gears, wiring, drawbar steps and scanner speed are documented
facts. The amounts of leakage, robbing, click, percussion level and the wheels' unevenness are our
estimates, to be tuned by ear and against clean recordings.

## 2. The editor (1280×760)

- **The wheels**, across the top: 91 bars, each as loud as its wheel sounds now, in pitch order.
- **The manual**, under them at the same scale: a key stands under the wheel of its own pitch, so
  what a chord sets turning is seen above it. Keys light as they are played; a click plays one,
  dragging slides over them.
- **The drawbars**, large, left: pulled **down** is louder, as on the organ, with the number
  showing. A drag stops at whole numbers, Shift goes between; wheel; double-click puts one back.
  Brown (16′, 5⅓′) in the accent, white (8′, 4′, 2′, 1′) and black (the rest).
- **Right:** VIBRATO (OFF, V1–V3, C1–C3), PERCUSSION (ON, 2ND | 3RD, SOFT, FAST), and the dials
  CLICK, LEAKAGE and SWELL. OUTPUT in the footer, the output meter at the edge.
- No bypass: an instrument has no input to go back to.

## 3. Playing it

Notes on any channel, MIDI 36–96 (C2–C7); others are silent. Velocity never changes loudness, only
how close together the contacts close. CC 11 (expression) scales SWELL, CC 64 holds the notes,
CC 120/123 let every key go. Notes land within 0.17 ms (the engine's tick), the same at every block
size. No latency.

## 4. Parameters (`tests/golden/mite_organ.params.txt`)

`upper_16`, `upper_5_13`, `upper_8`, `upper_4`, `upper_2_23`, `upper_2`, `upper_1_35`,
`upper_1_13`, `upper_1` (0…8), `vibrato`, `percussion`, `perc_harmonic`, `perc_soft`, `perc_fast`,
`click`, `leakage`, `swell`, `out_gain`. The drawbars are the *upper* manual's: slice 3 adds
`lower_*` and `pedal_*` beside them.

## 5. Slices

1. **The organ:** engine, one manual, editor, presets, note input. *(built 2026-12-29, unheard)*
2. **The cabinet:** tube preamp and drive (Sat's oversampling), a better rotary (horn resonances,
   cabinet reflections, mic distance and angle), CC 1 or a switch for slow/fast. Mod gets the new
   rotary as an option of its own: existing sessions keep their sound.
3. **The console:** lower manual and pedals on MIDI channels 2 and 3, drawbars on MIDI controllers,
   preset keys.

Not yet released: `HELD_BACK` in `xtask/tests/practices.rs`, not on the site.
