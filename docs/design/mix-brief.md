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
- **Nothing it adds delays the sound** (user, 2027-01-01: these mixes are needed while still recording): no
  limiter, no lookahead, no linear phase, Sat at 1×. Even 5 samples can cost a whole buffer in REAPER.
- REAPER only: it is the host that lets a plugin do this.

## Drums

```
DRUMS          Comp > EQ > Sat
  KICK         Shape > EQ > Comp > Sat        in, out, sub
  SNARE        Shape > EQ > Comp > Sat        top, bottom, side
  TOMS         Shape > EQ > Comp > Sat
  hat, rooms, percussion
OH             Comp > EQ                      beside the drums: what crushes them leaves the cymbals alone
DRUM FAT       EQ > Comp                      parallel, sends from KICK, SNARE and TOMS
DRUM SHORT     Verb, 0.7 s room, all wet      sends from KICK, SNARE and TOMS
DRUM LONG      Verb, 2.4 s chamber, all wet   sends from SNARE and TOMS
```

## Macros

The snare first (user, 2027-01-01: "go for it, make macros"); `plugins/mite-mix/src/macros.rs`. Each dial is dB from what Build
measured, and its first setting leads: where the dial stands is read from it, so a hand on the EQ moves the macro too, and
REAPER's undo as well. The others go along from wherever they are.

| | leads | goes along, for each dB |
|---|---|---|
| Body ±9 | EQ band 2 (the note) | Shape sustain 0.25 dB, box (band 3) −0.15 dB, low cut lower, EQ output −0.3 dB |
| Crack ±9 | EQ band 7, loudest third between 1.15 and 1.75 kHz | Comp threshold −0.4 dB, makeup 0.2 dB, box −0.15 dB, EQ output −0.1 dB |
| Snap ±9 | EQ band 4, a bell between 3.4 and 4.8 kHz | Shape attack 0.35 dB, Comp attack 9 % longer, EQ output −0.2 dB |
| Air ±9 | EQ band 5, a shelf from 10 kHz | the shelf begins higher, Sat tone 0.2 dB |
| Ring ±12 | EQ bands 6, 8, 9, 10, Q 12, one on each ring | all alike; Shape sustain 0.1 dB, Comp release 9 % shorter, EQ output −0.1 dB |
| Wires −24…+12 | the bottom mic's fader | Shape sustain 0.08 dB, box −0.1 dB, EQ output −0.2 dB |
| Drive ±12 | Sat's drive | Sat punch −0.5 dB (spares the hits), output −0.2 dB over the middle only |
| Smash ±12 | the send to DRUM FAT | Comp threshold −0.2 dB, makeup 0.1 dB, Shape attack 0.1 dB |
| Room ±12 | the send to DRUM SHORT | the send to DRUM LONG 0.7 dB, Shape sustain 0.08 dB, attack 0.1 dB |

Two rules, both tested: what leads one macro is in no other (its dial would turn by itself), and what two macros move goes the same way
for both (they would undo each other). What a dial adds in level is taken back at the EQ's output, before the compressor and the saturation answer it.
`examples/conflicts.rs` plays a real snare through the bus and prints what each dial does alone, and what is left of it beside each other one. Nothing
on the shared returns is moved: kick and toms go there too.

Third set (user, 2027-01-01): "differentiate 4k and 8k, not boost in the same way", "enrich macros so they do multiple things instead of mapping
1 to 1". Build keeps them apart too: a bell at the stick, and a shelf from 10 kHz with a lower target (on kick and toms at most 2.5 dB: up there their mics hear cymbals).

Second set (user, 2027-01-01): "saturation is not used at all. wires is just air … wires should be blend of bottom mic. crack should be
1.4 khz or something there. 8k or 4k is just snap"; and no EQ picture on the page, dials only. Sat had been on but took 1 to 1.5 dB
off the hits; it takes 3 on the snare, 2 on kick and toms, 1 on DRUMS.

**Ring** was asked for as a spectral EQ on 200 to 400 Hz. Mite EQ's spectral mode delays by its frame, and nothing here may delay, so
Build finds the notes themselves (up to four, in all the hits there are, 20 to 320 ms after each) and gives each a very narrow band. What stands more
than 12 dB over its surroundings is turned down by half of the rest, never the drum's own note.

A turn is one undo step (held open while it is turned, or REAPER makes one of every effect touched), closed 0.4 s after the hand let go (turns of the wheel are one).
What Build set is kept with the project
(state 2). Bleed waits: it needs a gate, and a badly set one eats ghost notes.

**Rebuild** gives the tracks an earlier build made new effects, measured again, in the place of the old ones. They are known by
name and by having the chain's effects, beside a DRUM FAT. Faders, sends, folders and other effects stay. Only where all
faders are still at 0 dB, as the first builds left them, they come down for the headroom.

## Built

- **`crates/mite-session`** (2027-01-01), no host in it: `recognise` (English and Croatian names, microphones,
  the folder's word; says when it is unsure) and `plan` (what is missing). On a real mixed session it adds
  nothing; on the same session's bare recordings it gives back the drum layout its owner had made by hand.
  Try it on a project file, which it only reads: `cargo run -p mite-session --example rpp -- song.rpp [bare]`.

- **`plugins/mite-mix`** (2027-01-01, "Mite Mix", held back from releases), on any track or the master:
  the tracks with what each is taken for (a menu corrects it, kept with the project), the project as
  Build would leave it, and Build. REAPER's side is `mite_plugin::session`. If the project has changed
  since it was drawn, nothing is done.
  - **Build listens first** (2027-01-01, `measure`): two minutes from the song's middle, each bus through
    the plugins' own engines on its busiest 12 s. Shape brings the attack up to a punch per drum (19, 25,
    24 dB over what follows; +6.6, +4.4, +4.0 dB on the recording it was tuned by) and the ring where it
    stands clear of the bleed; Comp takes 4 dB off the middle hit (2 dB on DRUMS, 6 on OH,
    caught in 0.3 ms, 12 on DRUM FAT); Sat is driven until the hits stand 1 to 3 dB less over the rest. Every effect leaves the level
    as it was, but the overheads are held under −4 dBFS: on a real kit the snare in them went 3 dB over. DRUM FAT lies 9 dB under the drums, DRUM SHORT 14, DRUM LONG 18. A 6 dB softer recording gets 6 dB lower
    thresholds (tested).
  - **Nothing is added switched off** (user, 2027-01-01: "every instrument fx chain is muted … verb has 0 eq"):
    Both reverbs have a low cut, a dip at the box and a high cut.
    All detectors are Peak.
  - **A fair amount of EQ** (user, 2027-01-01: "you are using minimal amount of eq which i dont think is a good practice for
    drums"): kick, snare, toms and OH each have an EQ of 4 or 5 bands before the compressor, from the spectrum of
    their own hits: the note up, the middle down (4 to 9 dB), click or crack and top up (to 9 dB). Cuts go
    where it is loudest; amounts go toward a target for that drum, never under a least. DRUMS and FAT have four fixed bands.
  - **Headroom in place of a limiter:** lined up, a kit's hits add up. All that goes to the master (DRUMS, OH,
    FAT, both reverbs) has its fader down by the same dB, so that the loudest hit of what was listened to comes to −3 dBFS.
  - **Mite Kit first on every mic** (user, 2027-01-01), at zero latency; Build starts its ALIGN. What is measured here is
    measured on the mics lined up the same way (`align::solve`): apart, snare top and bottom take 14 dB from each
    other at 160 Hz, and an EQ would answer that.
  - **A recording that is there twice** (2027-01-01): a take had the kick's input on an overhead track too,
    so a whole kick went through the cymbals' chain. Build compares what it reads; a track that repeats
    another drum's recording is set to leave alone, and the window names it.
  - A bus whose tracks have other effects
    on, or too few hits, is built with its chain off, and the window says so.
  - The undo step stays open until the new effects have their settings (an effect that plays takes them
    with its next audio block): closed at once, a later undo would bring back their defaults.
  - Checked in REAPER with VST3 and CLAP: effects, sends, folders and selection that were there stay,
    one undo gives back the project as it was, redo the built one.

## Next

1. Listening to what names leave open. A rough balance of the faders.
2. Macros for kick, toms and overheads, once the snare's are judged by ear.
3. Bass, guitars, vocals, keys, each with its sends.
