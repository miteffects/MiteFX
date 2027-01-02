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
OH             Shape > EQ > Comp > Sat               beside the drums: what crushes them leaves the cymbals alone
DRUM FAT       EQ > Comp > Sat                parallel, sends from KICK, SNARE and TOMS
DRUM SHORT     Verb, 0.7 s room, all wet      sends from KICK, SNARE and TOMS
DRUM LONG      Verb, 2.4 s chamber, all wet   sends from SNARE and TOMS
```

## Macros

The snare first (user, 2027-01-01: "go for it, make macros"); `plugins/mite-mix/src/macros.rs`. Each dial's
first setting leads: where the dial stands is read from it, so a hand on the EQ moves the macro too, and
REAPER's undo as well. The others go along from wherever they are.

| | leads | goes along, for each dB |
|---|---|---|
| Body ±12 | EQ band 2, a bell at 190 Hz, Q 1.6 (user) | Shape sustain 0.25 dB |
| Box ±12 | EQ band 3, a bell at 650 Hz, Q 1.6 (user: at the loudest from 420 Hz it overlapped Ring) | Shape sustain 0.1 dB |
| Crack ±12 | EQ band 7, loudest third between 1.15 and 1.75 kHz | Shape attack 0.1 dB, Comp threshold −0.3 dB |
| Snap ±12 | EQ band 4, a bell between 3.4 and 4.8 kHz | Shape attack 0.35 dB, Comp attack longer |
| Sizzle ±12 (id `air`) | EQ band 5, a bell at 8 kHz, Q 1.4 | Sat tone 0.2 dB |
| Ring ±18 | the range of EQ band 6, spectral, over 200 to 400 Hz | Comp release shorter |
| Wires −24…+12 | the bottom mic's fader | Shape sustain 0.08 dB |
| Drive 0…36 | Sat's drive | Sat punch −0.5 dB (spares the hits) |
| Punch 0…100 % | Comp's ratio, 1:1 to 20:1 | Shape attack 0.02 dB, Comp attack longer |
| Smash 0…200 % | the send to DRUM FAT | Shape attack 0.01 dB, Comp threshold −0.01 dB |
| Room 0…200 % | the sends to DRUM SHORT and LONG | Shape sustain 0.01 dB |

**The kick** (user, 2027-01-01: "let's do kick in similar manner"), by the same rules; the page's name switches between the drums:

| Dial | Leads | Goes along |
|---|---|---|
| Weight ±12 | EQ band 2, 60 Hz | Shape sustain 0.25 dB |
| Thump ±12 | EQ band 6, 120 Hz | Shape sustain 0.1 dB |
| Box ±12 | EQ band 3, 400 Hz | Shape sustain 0.1 dB |
| Knock ±12 | EQ band 7, 1.8 kHz | Shape attack 0.1 dB, Comp threshold −0.3 dB |
| Click ±12 | EQ band 4, 4 kHz | Shape attack 0.35 dB, Comp attack longer |
| Edge ±12 | EQ band 5, 8 kHz | Sat tone 0.2 dB |
| Sub −24…+12 | the sub or outside mic's fader | Shape sustain 0.08 dB |
| Drive, Punch, Smash, Room | as the snare's | (Room: the kick goes to DRUM SHORT only) |

**The toms** (user, 2027-01-02: "then let's go for toms"), all of them in one: Weight 80 Hz, Body 150 Hz, Box 450 Hz, Knock 1.8 kHz, Stick 4.5 kHz,
Edge 8 kHz, Floor (the floor tom's mic), then Drive, Punch, Smash and Room; bands and what goes along as the kick's.

**The user's kick and snare are where Build starts** (2027-01-02: "i have set up sound on kick and snare … save those settings"): Weight 3, Thump −3.1,
Box −7.2, Knock 6.9, Click 5.4, Edge 6.4, ratio 9:1; Body 4.4, Box −6.8, Crack 1.3, Snap 4.2, Sizzle 6.7, Ring −3.8, ratio 7.9:1. What depends on the
recording's level (thresholds, drives, attack) is said against its hits and comes out as they had it on that kit. Sends +1 dB to FAT, −5 and −2
to the reverbs; FAT takes 22 dB off and lies 1.8 dB under the drums, SHORT 8, LONG 15. Their mic faders (sub +6, bottom −14) belong to
that recording and are not taken over.

**Rebuild keeps what a hand has set** (2027-01-02): a drum with a dial off where Build put it stays as it is, and with it all that is shared
(DRUMS, FAT, the reverbs; not OH, which has dials of its own), which would change its sound too. Shift and Rebuild sets everything anew.
Dials such a drum lacks (built before they were there) get their bands at 0. With nothing left to do the button is dim and says why (user:
"rebuild button doesnt seem to work": it had only said so in the corner).

**The overheads** (user, 2027-01-02: "let's finish with overheads … we are affecting overheads as a whole"; "doesn't have to have mid side measurements since
im also planning to have standard spaced pairs"): the bus only, never a microphone, so mid-side, a spaced pair or one mic are all the same to it.
Kit (a low cut that goes up and down in frequency, 20 Hz to 1 kHz, from 150 Hz; user: "not up and down in volume"; the first version's shelf goes out with its first turn), Box 450 Hz, Harsh (a spectral band at 3 kHz; cymbals are dense, so 0.4 of it is the band itself), Ping 6 kHz, Air (shelf over
11 kHz), Wash (sustain), Drive, Glue (the
ratio), Smash and Room. (Width was taken out again: user.) Build leaves Wash, Smash and Room at 0: the sends to DRUM FAT and DRUM SHORT are there, closed. Rebuild adds them too. The level is held under −4 dBFS at the end of the chain, behind the saturation.

**A drum built before it had macros** has no note of what Build did to it. Build sets whole tenths and whole-dB sends; anything else was a hand, and
Rebuild leaves it.

**Tape in the chains, tube beside them** (user, 2027-01-01): Sat on every drum and DRUMS is its Tape model; DRUM FAT got a Sat of its own, Tube,
after the compressor, driven until its hits come to +3 dBFS (crushed, they say nothing by their peaks). The kick's takes 1 dB off the hits, not 2: harder driven, it made the 400 Hz that Box takes out.

**0 is nothing** (user, 2027-01-01: "i dont like your 0 positions, they are already preworked. make them neutral for 0"). A dial shows the
setting itself, and Build's work is where the dials stand afterwards; with all of them at 0 the snare comes out as it went in, sample
for sample, but for the low cut (tested). What goes along with a dial (the attack Build gave, with Snap) goes back to nothing with it. Box
and Punch are there because the box cut and the compressor were work no dial showed.

**Ring is spectral** (user, twice: "let's solve it using spectral eq"). Mite EQ's spectral bands got a mode without delay for it ("Spectral
Zero Latency"): a fine detector judges what stands out only while the drum rings out (a hit smears its window for 190 ms), remembers it, and
bells turn it from the next hit's first sample on. On a real snare it finds 190, 230 and 285 to 320 Hz by itself.

**Auto gain on everything** (user): every effect Build sets has its own on, and no macro corrects a level. Auto gain measures on sound it has heard
when a hand moves a control in its own window, which here never happens, so Build hands each effect four seconds of what it is going to get, in
its state.

Two rules, both tested: what leads one macro is in no other (its dial would turn by itself), and what two macros move goes the same way
for both (they would undo each other). `examples/conflicts.rs` plays a real snare through the bus and prints what each dial does alone, and what
is left of it beside each other one. Nothing on the shared returns is moved: kick and toms go there too.

Third set (user, 2027-01-01): "differentiate 4k and 8k, not boost in the same way", "enrich macros so they do multiple things instead of mapping
1 to 1". Build keeps them apart too: a bell at the stick, and on the snare a bell at 8 kHz (user, 2027-01-01: "i wouldnt keep air for snare but bell on 8khz"), on the others a shelf with a lower target (on kick and toms at most 2.5 dB: up there their mics hear cymbals).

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

## Bass, guitars, keys and voices

(User, 2027-01-02: "let's continue with implementing other instrument type".) Built by the drums' rules: no delay, slow compressors in the chain
and fast ones beside it, Peak, auto gain on, 0 on a dial is nothing (tested). `mite_session::plan`, `plugins/mite-mix/src/band.rs`.

| Bus | Chain | Sends |
|---|---|---|
| BASS | EQ, Comp, Sat | BASS FAT (a distorted copy without lows) |
| GTR, LEAD GTR, ACOUSTIC | EQ, Comp, Sat | GTR VERB, GTR DELAY |
| KEYS | EQ, Comp, Sat | KEYS VERB |
| VOX, BV | DeEss, EQ, Comp | VOX FAT, VOX DOUBLE, VOX VERB, VOX DELAY |

Voices have no saturation in the chain: theirs is on VOX FAT. A return an instrument family already has is used; an instrument that is already in
a folder of its own is left alone.

**Dials** (what goes along is in `macros.rs`):

- Bass: Deep 45 Hz, Weight 95, Mud 250, Growl 800, Pick 2.4 kHz, String 5.5 kHz, Amp (its mic), Drive, Squeeze, Dirt.
- Gtr and Lead: Tight (low cut), Body, Mud, Honk, Bite, Fizz (spectral, 3 to 6 kHz), Air, Drive, Squeeze, Space, Echo.
- Ac gtr: Tight, Boom, Box, Wood, Harsh (spectral, 2 to 4 kHz), Pick, Air, Drive, Squeeze, Space, Echo.
- Keys: Low cut, Body, Mud, Nose, Harsh, Front, Air, Drive, Squeeze, Space.
- Vox and BV: Low cut, Chest, Box, Harsh, Front, Air, Ess, Squeeze, Fat, Double, Echo, Space.

**What Build cannot hear.** REAPER gives a track's audio before its effects, and a MIDI track has none. A guitar behind an amp plugin, or keys from an
instrument plugin, is set by a stand-in of a usual level, and the window names it. Its dials and fader want a look.

**A rough balance.** The new buses' faders put each instrument beside a kit of −22 LUFS (a real one measured −22.1): voice −1 dB, bass −3, guitars and
lead −4, acoustic and BV −7, keys −8. A fader goes up to +6 dB at most; the compressor makes up the rest. These are first guesses, not the user's.

**Rebuild goes by family** (drums, bass, guitars, keys, voices): a hand on one bus keeps that bus and its family's returns, and the others are set anew.
Faders stay.

Checked on copies of real takes in a private REAPER (drums, bass, guitars, a lead with another effect on, voices; 20 tracks added): 0 samples of delay
while playing, sends post-fader, master peak −3.4 dBFS, one undo and redo. `cargo run --profile fasttest -p mite_mix --example band -- <folder>`
prints what Build makes of a folder of takes.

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
    stands clear of the bleed; Comp takes 4 dB off the middle hit (2 dB on DRUMS, 3 on OH,
    12 on DRUM FAT). **Slow in the chain, fast beside it** (user, 2027-01-01: "it smashes faster than 10 ms which i would avoid for snare
    especially since we have parallel comp which should be fast attack"): 30 ms on every drum, OH and DRUMS, 0.5 ms on DRUM FAT, and no dial
    takes the snare's under 10 ms (tested); Sat is driven until the hits stand 1 to 3 dB less over the rest. Every effect leaves the level
    as it was, but the overheads are held under −4 dBFS: on a real kit the snare in them went 3 dB over. DRUM FAT lies 4 dB under the drums (behind its tube; 9 added only 1 dB to the kit, user: "doesnt come as loud as i would expect"; its EQ cuts under 150 Hz at 12 dB/oct and over 10 kHz at 18, user), DRUM SHORT 14, DRUM LONG 18. A 6 dB softer recording gets 6 dB lower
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

1. The user's ear on bass, guitars, keys and voices, and on their balance.
2. Hearing a track behind an amp or instrument plugin (while the song plays, or by a render).
3. Listening to what names leave open. Bleed.

## Kept sounds

User: "drums are wonderful now, you can save all settings so when i open another time it can load that setting". The header's button keeps
all that is set on what was built, as a file in the user's presets folder (`sounds.rs`), and loads it:

- **In it:** the whole state of every Mite effect on the buses and returns, in the effect's own words (so an old one goes through the
  effect's own migrations, and auto gain comes back with the sound it measured on), their faders, pans and sends, and the faders and pans of
  the microphones. Not Mite Kit: what it does belongs to the recording.
- **On drums that are built** it is set at once, in one undo step. **Before Build** it is only chosen: Build then adds the tracks with it.
- Microphones go by name within their bus, else by which one they are (bottom, sub, floor …); one that is neither stays as it is,
  and so do several of one name when there are not as many here (made-up sides of a mid-side pair).
- It is set exactly as it was kept, no matter how loud the new recording is: thresholds do not follow.
- A dot after the name: a dial has moved since.
