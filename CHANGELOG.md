# Changelog

What each MiteFX release changed, by plugin. All plugins share one version.

- **0.x.0**: new plugins or features, or a change to how existing projects sound.
- **0.x.y**: fixes only. Projects sound the same, unless the bug itself was heard.
- A line that starts with **Sound:** changes what an existing project sounds like.
- Plugins that are not in the downloads yet are left out.

## 0.3.0 (unreleased)

### Every plugin
- MIDI learn: click the MIDI socket under the plugin's name, touch a control, move a knob on your controller. Links are saved with the project.

### Mite Comp
- New instances listen to peaks instead of RMS. Existing projects keep what they have.

### Mite EQ
- Spectral bands can work without delay: the bolt in the band's dynamics. What sticks out is found while the sound rings out and turned from the next hit on, and low frequencies are told apart far better. Existing projects keep what they have.

### Mite Kit
- Zero Latency switch in the footer, for while you still record: mics are lined up in time and polarity, and the phase correction waits until you switch it off.

### Mite Multiband
- New instances listen to peaks instead of RMS. Existing projects keep what they have.

## 0.2.0 (2027-01-01)

### Every plugin
- The window shows the plugin's version under its name.
- Plugins sleep in silence, and their background work no longer wakes up for nothing: less CPU in big projects.
- The power button is lit while the plugin works, and amber and struck through while it is bypassed.
- A fault while drawing a plugin's window no longer takes the host down with it.
- A render that REAPER starts on a CLAP plugin is treated as a render: it waits for filters that are still being designed.

### Mite Kit
- New plugin. It lines up the microphones of a drum kit against the overheads with one press: time, polarity and phase. In REAPER it reads the whole song, in other hosts it listens while the song plays.
- Cuts toms, kick and snare to their own hits, told apart by what every mic heard (REAPER only). Kick and snare are off until switched on.
- Put it first on every drum track.

### Auto gain (EQ, Comp, Multiband, Shape, Sat, Tape)
- A sudden move and its makeup arrive together: no loud moment after a big drive move.
- A control moved right after the plugin was added is not missed.

### Lookahead (Comp, Gate, Shape, Multiband, Limit)
- A turned lookahead knob counts once it rests, so dragging it no longer makes the sound drop out.

### Mite Verb
- **Sound:** the tail follows the first reflections without a hole, and no longer swells back after them.
- **Sound:** panned sounds are heard on their side first, late reflections are duller, Spring crosses sides and follows MOD, and Vocal Plate is a plate.
- The tone and decay EQs look and work like Mite EQ: suggested bands under the pointer, shaded areas, a panel for the picked band. Tone is orange, decay is blue.
- A double-click on a band now resets it, and a right-click deletes it.
- No dropouts while a dial turns, the ducking dials included.
- Less CPU.

### Mite Sat
- **Sound:** the Tape model follows biased tape, without the harshness in the highs.
- Less CPU, most of all with oversampling.

### Mite Pitch
- Fixed: the first edit could crash REAPER on Windows.
- Fixed: on Windows, REAPER did not mark the project as changed after an edit, and a second save could leave edits out.
- A take cut into many clips is analysed once, not once for every clip.

### Mite EQ
- A third of the memory, and a removed instance leaves memory.

### Mite Limit
- About half the CPU at its defaults.

### Mite Tape
- Less CPU.

## 0.1.0 (2026-11-24)

The first public release: 18 plugins, VST3 and CLAP, for Windows, macOS and Linux. Its downloads were
replaced several times under the same number, last on 2026-12-20 (macOS) and 2026-12-29 (Windows and Linux).
