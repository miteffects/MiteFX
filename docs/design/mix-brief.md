# MiteMix

Decided with the user on 2027-01-01. The initial setup of a mix, as close to done as it can be with the
least effort: it finds out what each track is, builds the folders, sends and chains a mixer would, and
then works the real tracks from one window. Drums first, then the other parts of a rock session.

## What it is not

- **Not a channel strip.** An instrument's effects in one insert put the room in the insert and the
  smash in series (user). Parallel things are parallel tracks in the DAW.
- **Not in the sound.** It passes audio through. Take it away and the mix is as it was: all of it is
  tracks, sends and ordinary Mite plugins.
- **Not a mix.** It balances and cleans up. It cannot know that the chorus should be huge.

## Use

1. **Scan.** Names first, and the folder a track is in; then the sound, for what the names leave open.
2. **Confirm.** Every track with what it is taken for. Unsure ones are marked. Nothing has changed yet.
3. **Build.** Folders, sends and chains in one undo step, with settings measured from the recording.
4. **Mix.** One window: macros per instrument, over real faders, sends and plugin settings.

## Rules

- It only adds. Existing effects, sends, folders and faders are never changed; a track in a folder stays there.
- Nothing is created without Build, and one undo takes all of it back.
- A macro moves from where the setting is now, so a change made by hand survives it.
- Automation goes on the real tracks, not on the macros.
- REAPER only: it is the host that lets a plugin do this.

## Drums

```
DRUMS          Comp > EQ > Sat
  KICK         Shape > Comp > Sat > Limit     in, out, sub
  SNARE        Shape > Comp > Sat > Limit     top, bottom, side
  TOMS         Shape > Comp > Sat > Limit
  hat, rooms, percussion
OH             Comp > EQ                      beside the drums: what crushes them leaves the cymbals alone
DRUM FAT       EQ > Comp                      parallel, sends from KICK, SNARE and TOMS
DRUM ROOM      Verb, all wet                  sends from KICK, SNARE and TOMS
```

Macros for the snare, to be judged by ear before a window is drawn: Body, Crack, Wires, Ring, Bleed on
the bus; Smash and Room are the two sends.

## Built

- **`crates/mite-session`** (2027-01-01), no host in it: `recognise` (English and Croatian names, microphones,
  the folder's word; says when it is unsure) and `plan` (what is missing). On a real mixed session it adds
  nothing; on the same session's bare recordings it gives back the drum layout its owner had made by hand.
  Try it on a project file, which it only reads: `cargo run -p mite-session --example rpp -- song.rpp [bare]`.

- **`plugins/mite-mix`** (2027-01-01, "Mite Mix", held back from releases), on any track or the master:
  the tracks with what each is taken for (a menu corrects it, kept with the project), the project as
  Build would leave it, and Build. REAPER's side is `mite_plugin::session`. If the project has changed
  since it was drawn, nothing is done.
  - The chains on the buses are there but switched off, until their settings are measured: an effect at
    its defaults would change the sound for no reason. DRUM FAT (−34 dB, 8:1, 3 ms, 80 ms) and DRUM
    ROOM (1.2 s, all wet) are on. Sends start at −3 to −12 dB, least from the kick.
  - The undo step stays open until the new effects have their settings (an effect that plays takes them
    with its next audio block): closed at once, a later undo would bring back their defaults.
  - Checked in REAPER with VST3 and CLAP: effects, sends, folders and selection that were there stay,
    one undo gives back the project as it was, redo the built one.

## Next

1. Listening to what names leave open. Measured settings and a rough balance.
2. The window with macros.
3. Bass, guitars, vocals, keys, each with its sends.
