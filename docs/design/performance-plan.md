# Performance and memory plan (2026-12-31)

User: "let' review our plugins for performance and memory optimizations potentials", then "write a plan and hit the road".

Measured with `crates/mite-plugin/examples/cost_probe.rs` on 45 saved states from the user's project (44.1 kHz, blocks of 256, Ryzen 5800X): 62 % of a core playing, 47 % in silence. The sound may not change in any step.

## 1. Mite Pitch: one analysis per recording, not per clip

REAPER binds one instance to every clip. Each analysed its whole source again and kept copies: 14 s of audio cost 1.6 s of CPU as one clip, 43.6 s cut into 40, and 220 MB more.

- Sources with the same audio share one buffer (found when the host's audio is read).
- One analysis per buffer for the whole process: whoever comes first works it out, the others wait for it.
- A clip without edits keeps no copy of the analysis or of its render.
- Done when: 40 clips cost at most twice the CPU of one, and the extra memory is mostly gone; edits, undo, save and reopen pass as before. Leveler is checked for the same.

## 2. Sleep in silence

No plugin stops working when nothing comes in or goes out.

- One helper in `mite-plugin`: asleep once the input is exactly zero, the output is silent, no parameter moves and this has lasted longer than the plugin's memory (its latency, releases, tails: each plugin says how long). Asleep it writes silence.
- Awake at the first non-zero sample, parameter change, note or open editor (its history keeps moving). Never asleep offline: a render stays the same every time.
- Plugins that sound by themselves (Organ's leakage, Tape's hiss) stay awake by the same rule.
- A gate for every plugin: sound, long silence, sound again gives what the plugin gives without sleeping, and asleep it costs next to nothing.

## 3. Mite Limit: the true-peak filter

41 % of its CPU: the detector and two meters interpolate every sample at 4× or more.

- Skip a sample when its neighbourhood is too quiet to matter: for the detector, when even the filter's largest possible gain stays under the ceiling; for a meter, when it cannot beat the peak already held. Exact, by the filter's own bound.
- Phases that mirror each other are computed together (half the multiplications).
- Done when: the output is unchanged sample for sample where the skip alone is used, and within rounding otherwise.

## Later

Sat's shaper (half its CPU), workers that sleep until called instead of polling every 2–3 ms, Mite EQ's 7 MB an instance, Verb's loop, Tape's machine. Ruled out: building for newer processors (0–19 %).

## Results

**1, done (2026-12-31).** In REAPER, the same 14 s of audio: one clip 0.7 s of CPU, forty clips 0.8 s (was 43.6 s); memory beyond one clip's 6 MB (was 222 MB). Sources of equal sound share a buffer (`mite-ara`, so Leveler too), `level::Readings` keeps one reading per buffer, a clip's instances share its render when a project opens. Saving, editing and reopening checked in REAPER.

**2, done (2026-12-31).** `mite_plugin::rest`: 15 effects sleep after 20 s of silence in and out, wake on the first sound, a parameter or their editor, and never sleep offline. The 45 states in silence: 46.9 % of a core before, 6.0 % after (what is left is Kit, which follows the transport, and Organ, which hums). Gate `sleep_in_silence_is_not_heard`: sound after a sleep equals sound without one (within 1e-3, the end of a long release; what runs freely, as LFOs, is elsewhere either way).

**3, done (2026-12-31).** Mirrored phases together, and no interpolation where the filter's largest gain cannot reach the ceiling (detector) or the slice's peak so far (meters). Limit's default 3.24 → 1.81 %, the user's three 13.4 → 9.5 %; on loud music all the way through 12 to 25 % less. Skipping is bit-identical (tested); the new order of additions moves the output by at most −101 dBFS.

**4, Sat's shaper, done (2026-12-31).** Every model but Transformer has no memory (Tape lost its loop on 2026-12-30), so where nothing ties one sample to the next (feedback, a moving bias, a model fade) the curve now runs a stretch at a time, several samples at once. Same arithmetic, same bits: tested for every model, and the user's four instances render byte for byte as before (`OFFLINE=1`, `block_probe`). On loud music their CPU: Sat-1 7.2 → 4.9 %, Sat-2 6.4 → 5.8 % (a Transformer band, which has to be stepped), Sat-3 1.44 → 0.83 %, Sat-4 1.62 → 1.50 % (feedback).

**5, Tape's machine, done (2026-12-31).** Left and right go through every step together, the head loss takes the stretch a tap at a time instead of dividing for each tap's place in a ring, and the squash meter takes one logarithm a block instead of one for every high-rate sample. The user's instance 4.26 → 3.31 %, byte for byte the same in six settings. What is left is the tape's loop itself, where each sample does wait for the last. The moving read it shares with Mod and Double takes its 32 samples in one piece: Mod 1.13 → 1.03 %, the others as before.

**6, workers that sleep until called, done (2026-12-31).** `mite_core::worker`: a `Worker` does a turn each time its `Bell` rings; request lines, kernels given back, a touched control and a loaded state ring it. All five kinds use it (auto gain; the designers of EQ, Sat, Shape and `LinearSplit`). The user's 38 instances with one: 26,120 wake-ups a second before, none after, and their threads' idle CPU 5.05 → 0.47 % of a core. Offline renders of all 38 are byte for byte the same. Ringing is an atomic swap, and a system call only when the worker sleeps.

**Found on the way: Mite EQ was never freed (2026-12-31).** Once its window had been opened, a removed EQ stayed in memory with its two threads (about 5 MB each): it keeps its `GuiContext` for the other EQs, and that held the wrapper. Weak in our nih-plug fork now. In REAPER, ten EQs were added and removed: the five whose window had been opened stayed before, none after; all 21 plugins come and go without a thread left.

**Leak check of all 21 plugins (2026-12-31).** Three ways of losing memory, each looked for by itself:

- *Playing, with random parameters jumping about* (`leak_probe` example, 49 to 595 s of audio each): flat for all 21. EQ, Sat and Shape move by a megabyte or two while they design filters, and come back.
- *Coming and going in REAPER, window closed:* REAPER grows by about 58 KB per plugin added and removed, its own ReaEQ too. EQ (184), Sat (103) and Shape (77) looked worse; an allocation trace of those three found nothing of ours in it. It is REAPER's undo history, which keeps each plugin's saved state: with undo off, EQ leaves 0.0 KB.
- *Opening the window:* 34 KB stay each time, traced in EQ, Sat, Tape, Comp and Shape and the same in each: baseview 0.4.1 never releases the keymap it makes (`wrappers/xkbcommon.rs`, no `xkb_keymap_unref`). Linux only; not worth a fork of baseview, worth a report. The rest of what grows at first is caches that fill once.

**7, EQ's memory, done (2026-12-31).** Each further instance, playing, release build: 14 of 20 saved EQs 3.8 → about 1 to 2 MB, those with a saved auto gain sample about 8 to 9 → 3.6 MB. What it was, most of it not the EQ:

- *Auto gain's ring* (3 MB, four channels of 4 s): the right channel is kept only where it differs from the left, the key only where there is one.
- *Auto gain's sample* (1.8 MB unpacked, all the time): kept packed, unpacked while the worker is busy and let go after 3 s of quiet.
- *Linear and Natural Phase's convolvers, the spectral stage's detector, the sidechain delay:* untouched until they run (`mite_core::Pages`).
- *The spectrum map* (0.5 MB): one for all instances (`LogSpectrum`), the editors' too.

The shared parts help others: Shape 3.6 → 1.4, Sat 5.4 → 3.6, Tape 1.7 → 1.0, Multiband 6.2 → 5.5, Comp 1.8 → 1.6 MB. 85 offline renders (every saved state, 12 plugins' golden ones) are the same bit for bit. The price: while memory is touched for the first time (the first 4 s), EQ's 99th percentile block is 0.1 to 0.2 % of real time dearer at 128 samples, its first block 0.2 to 1.6 %. Ordinary allocations do not work for this: the allocator clears reused blocks by writing them, a worker's freed memory stays with its thread, and Linux backs neighbouring buffers with 2 MB pages (hence `NoHugePage`). Measure with release builds: the debug allocator writes every zeroed block.
