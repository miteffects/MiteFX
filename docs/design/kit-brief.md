# Mite Kit: microphones of one source lined up

**Accepted (user, 2026-12-30), after hearing the right file:** "it centereed everything better, snare
sits purely in the center, at least more. everytrhing is cleaner. subtle but it is there" (the
verdicts before it were on an old file). That render: the same EQ, compression and mid-side
overheads in both, no gates, only the alignment different. Centre over sides on snare hits 7.5 →
9.8 dB, on kick hits 2.5 → 4.8.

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

**Phase rotation (prototype).** After the shift, each mic's remaining phase against its partner mic
and the overheads (third-octave, own hits), corrected where coherent up to 1.5 kHz, as a ±25 ms FIR.
On unseen hits, 50–100 Hz: kick +1.7, snare +1.5, rack 1 +1.5, rack 2 +0.3, floor +0.4 dB over the
shift alone; 100–250 Hz −0.1 to +1.0. Energy more than 2 ms before a hit: −25 to −30 dB (to be heard).

**Mid-side overheads (user, 2026-12-30).** OH L and OH R are matched cardioids back to back, L
flipped: a figure-8 for the side, an NT1 beside them for the mid. The renders of steps 1 and 2 took
them for a spaced pair and summed them, so they are void; steps 3 on use the NT1 as the reference
(snare 2.97 ms +, bottom 2.62 −, rack 1 2.31 −, rack 2 2.64 +, floor 3.36 +, kick in 2.09 −, sub
3.34 −; the pair is 0.13 to 0.24 ms earlier than the NT1). On unseen hits against the user's flips,
shift and rotation: 100–250 Hz kick +4.1, snare +6.4, rack 1 +3.0, rack 2 +4.2, floor +3.3 dB.
**For the plugin:** a figure-8 or side mic must never be the reference, and a pair must be asked
about (spaced, mid-side) rather than assumed.

**Step 1 in Rust (2026-12-30): `mite_dsp::align::solve`.** Same answers as the prototype within 0.12
ms, 0.62 s for 251 s of 10 tracks. The odd and even hits must agree within 0.3 ms: the floor tom does
not and says so. `--example align_probe` runs it on files.

## Steps 2 to 4: the plugin (2026-12-30), `plugins/mite-kit`

- **One FIR a mic** (`align::kernel`): shift, polarity and phase at once in `mite_dsp::conv`, so the
  latency is fixed (35.9 ms: the phase's 25, 8 of travel either way, one block) and every change is a
  20 ms crossfade. A mic that does not move is only late (tested to 1e-7).
- **Not parameters.** One ALIGN sets every instance, and a plugin cannot write another's parameters:
  each mic's place is in its own state (`mic`). Only Bypass is a parameter.
- **The kit** (`kit.rs`): the instances find each other through `mite_core::Registry` (one process
  only; two open projects would share one list). ALIGN arms a recorder in each, written against the
  song position; a worker hands out the memory 5 s at a time (180 s at most), looks every few seconds,
  and ends when every mic is sure after 10 s or more, when the song stops or jumps, or on a second press. Sure
  places are applied; an unsure one is kept beside the mic (amber) for a click. It never unseats a
  sure one, so toms can be aligned later on their own fill.
- **Roles** by the track's name, or said by hand. With a mic in the middle of the overheads (OH C,
  mid, mono) it alone is the reference and the others are left alone: right for a spaced pair with
  a centre and for a mid-side pair. Two plain overheads are both the reference. A pair whose names do
  not say it is mid-side has to be told by hand.
- **Compare** switches the whole kit to as recorded, never matched in loudness, and never in a render.
- **On the user's kit** (two minutes, through the plugin's engines): snare top 2.88 +, bottom 2.49 −,
  rack 1 2.32 −, rack 2 2.66 +, kick in 2.05 −, sub 3.31 −, all sure; the floor tom 3.16 + not sure.

## Reading the project (2026-12-30, user: "why do i have to play audio instead of background analysis?")

- **REAPER's own reader, not ARA.** REAPER hands a plugin its extension functions (VST3: the host
  context; CLAP: an extension): `CreateTrackAudioAccessor` gives a track's items just before its first
  effect. ARA was considered: one ARA plugin a track would shut out Mite Cut and Mite Pitch, and
  REAPER adds hidden player instances, which the kit would count as mics. `mite_plugin::reaper::TrackItems`.
- **On the main thread, 10 ms at a time**, passed there by the instance whose editor is open; the
  worker does the rest. The whole song (up to 120 M samples, all mics together: five minutes of
  eight). In REAPER, 8 mics of 238 s take about 15 s, the main thread never held over 67 ms.
- **One reader a track, kept open.** Opened anew for each slice it started up to 15 µs off where it
  stopped (44.1 kHz files in a 48 kHz project), and two runs gave different answers. Now two runs are
  the same to the bit.
- **The track's media playback offset** is added: the reader leaves it out, the effects hear it
  (+2 ms on the snare top: 2.89 → 0.90 ms).
- **Listening stays** for other hosts, and where a mic cannot be read (closed editor, a track without
  the host's answer).
- **The user's kit, trimmed as in their project:** rack 1, not sure from what was played, is sure with
  its 11 hits (2.31 −); rack 2 2.62 +, snare top 2.89 +, bottom 2.50 −, kick in 2.09 −, sub 3.34 −; the
  floor tom is still not sure.

**Open:** the user's ears in REAPER; the pictures are not saved with the project (a reload shows the
shifts only); PUNCH stays out (it is not alignment); released in 0.2.0 (user, 2027-01-01). Not wanted: saved waveforms, a warning about the tracks' own polarity buttons.

## Toms cut to their own hits (2026-12-30): the engine, `mite_dsp::strikes`

Asked for by the user in place of Mite Cut ("not a good one"): every mic of the kit is known, so tell a hit from bleed by what lands where, and by each drum's own character. The method is in the module's own words.

- **Judged against hand edits,** not made-up kits: the toms the user cut by hand in three songs (two kits), over the uncut takes. 123 of 133 pieces found, 3 hits more. Of the 10 not found, 8 are slices the user turned down (a snare in the tom's ring), one is the ring after such a slice, one (a floor tom piece) has no floor tom in it. The 3 more: a loud rack hit the edit leaves out and two soft floor hits. On the first song the old Cut engine found 42 of 60, with 27 more.
- **Where the user turned a slice down** (7 on one tom, 10 to 20 dB), the engine does by itself, 8 to 12 dB.
- **Ends** follow the user's: hold until the drum is 12 dB down, then a fade about as long again.
- **What went wrong on the way:** fingerprints refined on soft hits drift onto the snare; a crash makes a tom "sound" that its own mic did not hear (only what the mic held counts); a free fingerprint can become a copy of a drum; a drum nobody plays hides its neighbour. Each is a rule in the code, the last two are tests.
- **Not judged:** kick and snare (no hand edits to compare with).
- **In the plugin** (`cut.rs`, `toms.rs`): the user wants to tweak while listening, not to be handed files. ALIGN reads the song once; each hit keeps how far it is over the line, its length and its dips, so KEEP, LENGTH, DIPS and a click on a hit only build a new gain curve (faded in over 5 ms). The gain is applied before the filter, by song position; stopped, or outside what was read, the track passes. Where ALIGN could only listen, nothing is cut. What the user said of a hit survives the next ALIGN.
- **Fast** (2026-12-30): four minutes of 13 mics take 2.4 s instead of 19. The song is read at its files' own rate (44.1/48 kHz): REAPER converts at some 80 ns a sample and hands over as it is at 3. The places and the toms' hits are worked out at the same time.
- **Kick and snare** (2026-12-30, asked for by the user): one lane a drum, its mics cut as one. Off until switched on, and BLEED (what is left between hits) begins at −10 dB: they sound so often that hats and room would come and go with silence between. Toms: silence, as before.
- **By character** ("so we could capture sidesticks as well"): one fingerprint found 13 of 290 clear snare hits in Necu, whose verse is played on the rim. The snare now has up to five: hits its own mics stand out in and no other drum is loud in (learned from hits together with the kick, one took 12 kicks away), alike among themselves (0.93; 0.90 to 0.95 do the same), each judged loud or soft among its own kind. Clear hits found: Necu 289/290 with all 17 sidesticks, prozori_novi 317/317, blejo 135/135; kick 467/467, 295/295, 231/246 (the 15 are its softest). Toms and kick keep one: more of them brought false tom hits.
- The user, 2026-12-30: "feeling really great". Mite Cut is removed.

## Review (2026-12-31)

Each was shown by a failing test first (`tests/together.rs`, `mite-dsp/tests/strikes.rs`) or in a private REAPER, old plugin against new.

- **A project is a kit of its own.** Every open tab's instances are in one list: ALIGN in one tab re-aligned the mics of the other. REAPER says which project an instance is in (parent 3); undo keeps to it too.
- **The host is told there is something to save** (`MarkProjectDirty`): nothing here is a parameter, so REAPER closed an aligned project without asking.
- **One cut a drum, truly:** a mic that joined a cut drum later stayed uncut under a lane that said Cut. It takes the drum's cut, hits said by hand included. A mic picked to be something else drops its cut, which no lane showed any more. A drum whose first mic has nothing on its track has its lane.
- **A dial turned before the first ALIGN** no longer switches a kick's or snare's cut on, with silence between.
- **Flams:** a clear, softer stroke up to 80 ms before the loud one is kept (from 15 ms on; closer it is the same hit). On the three songs: 8 snare strokes more (3 + 5 + 0), every tom hit and score as before.
- **Smaller:** two mics of "Other" are two sources; a playback offset in samples counts at the song's rate, not the files' (0.09 ms on 48 samples); "07 Tom 1" is the first tom; undo skips clicks that changed nothing; a run that breaks lets ALIGN go.

**Open:** the waveforms are not saved with the project.

## Items that move (2026-12-31, user: "can't plugin follow item moves dynamically"; plan agreed)

- **What was found stays where it was read; the items say where that is now.** Each mic keeps what its track played at ALIGN (`Mic::read`: item, file, where in both, rate). `follow.rs` finds every stretch of today's items in it: the same item first, then what is where it was, then whatever had this sound. The gain is asked for at the old time, so a hit's ring, its dips and a split in the middle of it all go along. Move, split, trim, delete, copy, another play rate, loops, sections.
- **Never a guess.** A sound that was not read, an item reversed or with other stretch markers, a take recorded since: it passes whole, and the header says to press Align. A mic moved against the reference is named there. Nothing is aligned by itself.
- **A copy is the same hit:** a click on one turns both over, until the next ALIGN makes them two.
- **When it looks:** every 0.2 s it asks REAPER's edit counter; every 2 s it looks anyway (a script may leave no undo point). On the main thread.
- **Renders:** REAPER begins one with a reset only, no initialize: VST3 on the main thread, so it looks there and then; CLAP on the audio thread, where it cannot. Checked in a private REAPER, rendered files: VST3 right in the same instant as the edit; CLAP right 0.5 s after an edit with an undo point, 2.5 s after one without, wrong before that.
- **States from before** know no items: as they were, until the next ALIGN.

- **"As recorded" is not rendered:** the fork tells a plugin of an offline render that begins without an activation (`process_mode_changed`). REAPER did that to the CLAP: it rendered the kit unaligned and uncut with the switch on; the VST3 was right before too (REAPER with its dummy audio device, rendered files).

**Open:** a CLAP rendered in the same instant as an edit has the old places (REAPER sets a CLAP's render mode at the first render only, so that cannot be the moment to look).

## The crash (2026-12-31, user: "lciked as recorded and everything went to shit")

The Drums page moved over a song that begins at 12.73 s: `clamp(start, end - (end - start))`, and the difference rounds to just before `start`, on which `clamp` panics. The window's thread ended, the editor stood still, and closing it resumed the panic in REAPER, which aborted. "As recorded" was only the click after it. Reproduced in a private REAPER (items moved while the page is dragged): the old build takes it down, the new one does not; `mite-ui` now contains a view's panic in every editor (the last picture stays), and that alone kept REAPER up through 36 of them.

## Zero latency (2027-01-01, state 2)

Mite Mix puts Kit on every mic while the band still records, so it may not delay anything. The fixed 36 ms is for the phase filter and for mics that move earlier; on the user's kit every close mic moves 2 to 3.4 ms later. `zero_latency` therefore plays the shift from a line (32-tap sinc) and the polarity, without the phase; a mic that would have to come earlier stays. Switched while playing, the latency changes in silence (`dsp::Direct`, a gate found the click of a filter that starts empty). The host's `align` switch is ALIGN for who sets the plugin up from outside; it runs once, and again where a build was undone and redone.
ALIGN needs no window open: `mite_plugin::main_loop` is REAPER's own timer on its main thread (a VST3 plugin on Linux is otherwise called there only through its editor).
