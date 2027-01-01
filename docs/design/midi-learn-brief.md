# MIDI learn (every plugin)

Asked for by the user on 2027-01-01. Any control of any plugin can be moved by a hardware controller.

## Use

1. Click the MIDI socket beside the version, under the plugin's name. It lights up and a small panel opens.
2. Touch a control. The panel names it and waits.
3. Move a knob, fader or pedal on the controller. It moves the control from then on.

The panel lists the links; the cross removes one. Esc or the socket closes it, and so does closing the
window. The socket keeps the plugin's colour while there are links.

- **What was touched** is whatever parameter the gesture wrote. Where a gesture writes several (an EQ
  node: frequency and gain) it is the one that moved most, so drag across for frequency and up for
  gain. More than four at once is a preset or a reset and is ignored.
- **One to one.** A control follows one controller, a controller moves one control; learning again replaces.
- **The whole range**, lowest to highest, as the dial itself turns. Switches change at the middle.
- **Any channel.** Controllers 120–127 are not controllers but messages that hosts send on stop ("all
  notes off"), and never link.
- **Saved with the project**, not with presets or the A–D snapshots: a preset changes the sound, not the desk.

## How it is built

- `mite_core::MidiMap`: the links and the armed parameter, as atomics, so the audio thread can link and
  look up without a lock.
- `mite_plugin::midi`: `params()` wraps the plugin's parameters and adds the state field `mitefx_midi`
  (`"74=freq;1=gain"`, only when there are links, so older states and golden states are unchanged);
  `controllers()` answers the wrapper. Both are one line in the plugin.
- The fork's `Plugin::midi_controllers()`: the wrapper asks on the audio thread and then sets the
  parameter at the controller's own sample, like automation, and tells the host. It works with the
  window closed, and no `process()` knows of it. In VST3 controllers are parameters, so there are 128
  hidden ones after the plugin's own.
- `mite_ui::learn`: the socket, the panel and the host that watches what a view writes. At the window,
  so no editor has code for it; a view's `ParamHost::midi()` is `None` in previews and then there is no socket.
- Mite Organ already plays from controllers (drawbars, swell, speaker). A learned one goes to its control instead.
- Mite Gate also has a MIDI output (its trigger), and a host gives a plugin with both the track's MIDI
  to replace. So it passes on all it receives, except what a learned controller says; without that an
  instrument after it fell silent (found in REAPER before release).

## Tested

The gate `a_learned_controller_moves_its_parameter_like_the_host_does` runs in every plugin: the output
equals the host's own automation of that parameter, sample for sample. The whole gesture was done in a
private REAPER (VST3 and CLAP), with an instrument after the effect still getting its notes.

## Not built

A range per link, relative encoders, a link per channel, note-to-switch, sending values back to
motor faders.
