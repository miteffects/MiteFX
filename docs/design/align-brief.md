# Mite Align: microphones of one source lined up (dropped, 2026-12-30)

**Dropped after step 1.** At the same faders the aligned kit was 1.8 dB louder with 2.5 dB more at
100–800 Hz, and the user, switching between the two every 4 s: "kill me if i hear difference now".
The agreed test was hearing it, so no plugin was built.

User, 2026-12-30: "let's do microphone alignment but firstly, show the plan"; then "go ahead with step 1, overheads as reference".

**Shape.** An ordinary insert (not ARA: Cut and Pitch must be first on a track, two would clash), on
every mic, before gates and compressors. One ALIGN press, about 10 s played, one instance works out
all of them; then fixed and saved. A fixed latency of about 20 ms, so a track can move both ways.
Overheads are the reference and move together (the stereo image); rooms stay; an unsure answer is
said and not applied. The compare switch keeps the level as it comes. Steps: 1 detection on the user's drums and WAVs (**stop here if it is not
heard**), 2 plugin, 3 editor, 4 phase rotation only if needed.

## Step 1 (2026-12-30), a prototype outside the repository

On the user's kit (10 mics, one take). For each drum its own hits (loud there, not in the others),
80 ms windows; per half octave from 50 Hz to 6.4 kHz the normalised cross-spectrum with the
overheads; the shift (0 to 6 ms) and polarity whose mean over the bands is largest. The bottom snare
goes to the top one; kick in and sub are solved together with the overheads. Plain GCC-PHAT was not
enough: in the lows its neighbouring peaks are as high.

| Mic | Shift | Polarity | On the other half of the hits |
|---|---|---|---|
| Snare top | 2.71 ms | + | 2.69 + |
| Snare bottom | 2.36 | − | 2.35 − |
| Rack 1 | 2.21 | − | 2.21 − |
| Rack 2 | 2.51 | + | 2.34 + |
| Floor | 3.17 | + | 3.25 + (weak: 8.1 ms − scores as high without the 6 ms limit) |
| Kick in | 1.91 | − | 1.91 − |
| Kick sub | 3.16 | − | 3.18 − |

The summed kit on hits not fitted, every close mic as loud as the overheads on its own hits, against
the user's polarity flips alone: 100–250 Hz kick +3.8, snare +4.0, rack 1 +0.3, rack 2 +1.6, floor
+1.2 dB; 250–800 Hz +1.1, +2.5, +0.2, +1.9, +1.0. Not every band wins: 800 Hz–3 kHz rack 2 −0.7.

**Listening (2026-12-30).** Matched in loudness, the user heard their own version as the louder one:
aligned had +0.6 to +0.8 dB at 100–800 Hz and −1.8 dB above 3 kHz, the match having turned all of it
down. User: "dont align master volume, that is a positive artifact if it is louder". So the versions
are compared at the same faders and the same master, and the plugin's own compare switch does not
match loudness either.
