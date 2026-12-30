# MiteFX — Blueprint

> The backbone document for MiteFX. Every design and implementation decision either
> follows this file or changes this file first. Audience: Claude Design (visual
> system), implementation sessions, and future contributors.

**Status:** Phase 0 (not started) · design first pass in · **License:** GPL-3.0-or-later · **Last revised:** 2026-11-04

---

## 1. Vision

MiteFX is a free, open-source suite of studio effects (and, since 2026-12-29, a
first instrument, Mite Organ) that aims to be **better than FabFilter**:
better sound, more features, and a better-looking, faster-to-use interface. It should
never become something people pirate, because it costs nothing and nobody can lock it up.

### Principles

1. **Sound first, measured.** Every DSP claim (aliasing, THD, phase, latency) has a test that measures it. "It sounds good" is not a test.
2. **Real-time is sacred.** No allocation, locks, I/O, or unbounded work on the audio thread, ever. This is enforced by tooling, not by reviewers remembering.
3. **Null-test honesty.** Bypass, mix at 0 %, and neutral settings must null to the dry signal (aside from reported latency). Every dynamics or colour plugin has **Delta** listen.
4. **Every pixel is information.** Visuals show what the DSP is actually doing (real curves, real gain reduction, real spectra) at 60–120 fps. There is no decoration that lies.
5. **One gesture, one result.** Direct manipulation over panels of knobs. Everything is reachable with the mouse, the keyboard, and a screen reader.
6. **One system, many plugins.** All plugins share the same widgets, tokens, interactions, preset and undo model. Learn one, know all.
7. **Professional in every host.** CLAP, VST3, AU, sample-accurate automation, correct latency reporting, state that loads in 20 years.

---

## 2. Tech stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust (stable, edition 2024)** | Memory safety, and the compiler plus `assert_no_alloc` catch whole classes of real-time bugs that hurt Nova. Modern tooling and a straightforward cross-compile story. |
| Plugin formats | **nih-plug** (pinned git rev) → **CLAP + VST3** | Mature Rust plugin framework, ISC licence, sample-accurate params, sidechain and bus layouts. VST3 SDK is MIT since 3.8, so licensing is clean under GPL. |
| AU (macOS) | **clap-wrapper** (CLAP → AUv2) | Official CLAP project. Also the path to AUv3 and standalone later. |
| Framework isolation | Our own **`mite-plugin`** adapter crate | DSP and UI crates **never import nih-plug**. If nih-plug stalls, we swap the adapter (for example to Coupler or raw `clap-sys` + `vst3`) without touching DSP. |
| Windowing | **baseview** | Parented plugin windows on Win32, Cocoa and X11. |
| GPU | **wgpu** (Vulkan / Metal / DX12, GL fallback) | One renderer on every platform. |
| 2D renderer | **Vello** | GPU compute vector renderer: analytic anti-aliasing, gradients, clipping, huge path counts (spectra, curves) at high refresh rates. |
| Effects | Custom **WGSL** passes | Bloom and glow, frosted blur, spectrum heat fills, noise and grain. This is how we beat FabFilter visually. |
| Fallback renderer | `vello_hybrid` / `vello_cpu` | For VMs, old iGPUs and remote desktops. Same scene code, so the UI is identical. |
| Text | `parley` + `skrifa` (Linebender stack) | Proper shaping and hinting; we ship our own fonts. |
| Accessibility | **AccessKit** | Screen readers on all three OSes. |
| FFT | `realfft` / `rustfft` | One wrapper in `mite-dsp`; no hand-rolled FFTs. |
| SIMD | `std::simd` once stable, `wide` until then | Biquad and SVF banks, convolution. |
| RT safety | `assert_no_alloc` (debug and CI), `rtrb` / `triple_buffer` for lock-free hand-off | Allocation on the audio thread **panics in debug builds**. |
| Build | `cargo xtask` | Bundle, sign, notarize, universal2 macOS, install to user plugin folders. |
| Validation | `clap-validator`, `pluginval` (VST3/AU), `auval` | Runs in CI on every pull request. |
| Testing | `cargo test`, golden files, `criterion` benchmarks, `proptest` for parameter fuzzing | |

**Platforms:** Windows 10+ (x64, arm64), macOS 11+ (universal2), Linux (x64, arm64; X11 and XWayland).

**Formats now:** CLAP, VST3, AUv2.

**Formats with an architectural slot but not built yet:**
- **AAX:** through clap-wrapper's AAX work or a dedicated adapter. It needs the Avid SDK and PACE signing.
- **AUv3 for iOS/iPadOS:** the UI must stay touch-capable; see §7.
- **Standalone:** via the clap-wrapper standalone target.
- **LV2:** optional, for Linux distros.
- **Native Nova host integration:** load the CLAP builds directly.

Nothing in `mite-dsp`, `mite-core` or `mite-ui` may assume a particular format or host.

### Why not C++/JUCE, and why not a WebView UI

- **JUCE:** its GPL path is fine, but we would inherit Nova's class of real-time bugs and gain nothing visually. JUCE's renderer is the bottleneck for a FabFilter-beating look.
- **WebView:** the design hand-off would be 1:1, but WebKitGTK embedding in Linux hosts is fragile, it costs a browser runtime per instance, and feeding 120 fps meters across IPC is wasteful. We keep HTML for **design mockups only** (see §7.4).

---

## 3. Repository layout

```
MiteFX/
├── BLUEPRINT.md            ← this file
├── CLAUDE.md               ← build commands + hard rules (short)
├── LICENSE                 ← GPL-3.0-or-later
├── Cargo.toml              ← workspace
├── crates/
│   ├── mite-dsp/           ← pure DSP primitives. No I/O, no framework, no alloc in process()
│   │   └── src/{filter/, dynamics/, oversample/, fft/, conv/, loudness/, delay/, mod/, util/}
│   ├── mite-core/          ← param model, smoothing, versioned state, telemetry rings,
│   │                         undo model, A/B/C/D snapshots, preset format
│   ├── mite-ui/            ← design tokens, Vello scene kit, widget library, shaders/,
│   │                         interaction model, AccessKit bridge, fonts/
│   ├── mite-plugin/        ← THE ONLY crate that imports nih-plug. Adapts MiteProcessor
│   │                         + MiteEditor to CLAP/VST3. clap-wrapper glue for AU.
│   └── mite-test/          ← offline render harness, null/THD/aliasing measurements, golden IO
├── plugins/
│   ├── mite-eq/            ← one crate per product: dsp.rs, params.rs, editor.rs, presets/
│   └── …
├── xtask/                  ← bundle / sign / notarize / install / validate
├── docs/
│   ├── design/             ← Claude Design deliverables: tokens.json, mockups/*.html, specs
│   └── dsp/                ← algorithm notes, measurement reports
└── tests/golden/           ← parameter golden files, reference renders
```

**What a new plugin reuses (as of 2026-10-22, extracted from Mite EQ before plugin 2):**

| Need | Where |
|---|---|
| Presets: file format, user folder per OS, factory + user list | `mite_core::presets` (`PresetLibrary`, `CurrentPreset`) |
| Snapshots A–D store | `mite_core::snapshots` |
| Undo/redo steps | `mite_core::History` |
| Header: ‹ preset ›, preset list with Save as…, undo/redo, A–D, their help | `mite_ui::session::Session` (the plugin gives `SessionConfig`: name, factory files, sound ids, snapshot ids) |
| Recording the editor's own edits for undo | `mite_ui::RecordingHost`, `Session::begin`/`end`/`follow` |
| Help strip, dropdown lists, icon buttons, glass panels, glow | `mite_ui::widgets::{Help, Dropdown}`, `mite_ui::paint::{icon_button, glass_panel, glow_stroke}` |
| Footer: toggles (bypass is a power button: lit while the plugin works, amber and struck through while bypassed), dials with name and value, latency, dropdown buttons | `mite_ui::widgets::Footer`, `widgets::footer::draw_dropdown_button` |
| Per-slice history telemetry (levels, GR) | `mite_core::HistoryTap` (Comp records one per 5 ms) |
| Drawing that history: columns, grid, level lanes, GR from the top | `mite_ui::widgets::history` (`HistoryLane`; Comp and Limit, 2026-11-03) |
| Loudness (BS.1770-4 / R128: M, S, I, LRA) and true peak | `mite_dsp::loudness` (Limit, 2026-11-03) |
| Neural amp captures (NAM `.nam` 0.5–0.7: A1, A2, LSTM, containers), allocation-free | `mite_nam::NamModel` (no plugin uses it now) |
| Dynamics: stages, detectors, Characters, Smart | `mite_dsp::dynamics` (Limit, Multiband, Gate and DeEss can build on it) |
| Reverb: modulated 32-line FDN with per-line absorption (decay time per frequency from free decay bands: bell, shelves, tilt), a tone EQ of `mite_dsp::eq` bands on its output, its T60 curve for drawing | `mite_dsp::reverb` (`Reverb`, `decay_at`, `decay_curve`; Verb, 2026-11-04; Delay's diffusion can build on it) |
| Delay: up to four echo lines with feedback, a loop EQ of `mite_dsp::eq` bands, Digital/Tape/BBD machines (saturation, losses, crossfade or glide on a time change), diffusion, ping-pong, width and ducking; each echo's level and the loop's gain for drawing | `mite_dsp::delay` (`DelayLine`, `loop_gain`, `echoes`; Delay, 2026-11-04) |
| Pitch detection (McLeod pitch method, sub-cent), notes and cents against a reference | `mite_dsp::pitch` (`PitchDetector`, `note_of`, `note_hz`; Tuner, 2026-11-04) |
| Doubling: per-note timing, detune, level and tone from an onset detector, switched before each note arrives; chorus; placement | `mite_dsp::doubler` (`Doubler`; Double, 2026-11-04) |
| Modulation matrix: two LFOs (seven shapes, sync locked to the song, phase), an envelope follower, eight slots each moving a target by a share of its knob's travel, in 32-sample control steps counted from the start (block-size invariant), sources smoothed 2 ms | `mite_dsp::modmatrix` (`Matrix::steps`, `lfo_at`); parameters `mite_core::modmatrix` (`manifest_lines`, `modulate`, `MatrixTap`); host glue and per-block plumbing `mite_plugin::matrix` (`MatrixParams`, `MatrixRunner`); the panel `mite_ui::widgets::matrix` (`MatrixPanel`, `knob_modulation`, `Knob::draw_modulation`). Delay, Sat, Mod; 2026-11-05 |
| Tonewheel organ: 91 wheels on the real gears, two manuals of nine drawbars with foldback, pedals, contacts that click, leakage, percussion, the scanner's vibrato and chorus; ticks on its own clock (block-size invariant) | `mite_dsp::organ` (`Organ`, `Part`, `wheel_hz`, `wheel_of`; Organ, 2026-12-29) |
| An instrument's gates: keys held throughout every check | `mite_plugin::gate_tests!(…, keys = [48, 60])`; notes at any offset in a test: `ClapInstance::play` (2026-12-29) |
| Modulation: one smooth LFO (six shapes, sync locked to the song), chorus, ensemble, flanger (through zero), phaser (2–24 stages), vibrato, rotary speaker (horn and drum with their own inertia), micro pitch shift (correlation-matched splices), their responses for drawing; the doubler's sinc reads | `mite_dsp::modulation` (`Mod`, `shape_at`, `flanger_response`, `phaser_response`, `rotor_time_s`; Mod, 2026-11-05) |
| Spectral noise reduction: learned or tracked noise floor (minimum statistics), a gate per bin with knee, smoothing across frequency, attack/release, the profile as a density per Hz at log points (portable across rates) | `mite_dsp::denoise` (`Denoiser`; DeNoise, 2026-11-09; Gate's spectral mode can build on it) |
| De-essing: relative (band against the whole) or absolute detection, dynamic shelf / three-bell band / wide reduction exactly the identity at rest, lookahead, smart release | `mite_dsp::deess` (`DeEsser`, `response_db`; DeEss, 2026-11-05) |
| Band split: LR4 crossover cascade with allpass compensation (bands sum to an allpass), the slot scheme (crossover slot k owns band k + 1), carrying states across a band made or an L/R ↔ M/S switch | `mite_dsp::crossover` (`Layout<B>`, `Split<B>`, `Cross`; Shape splits into 5, Sat into 6; 2026-10-26) |
| Oversampling 1/2/4/8× (half-band FIR cascade, linear phase, whole-sample latency 0/69/76/78) | `mite_dsp::oversample` |
| Crossover rail: band regions, grips, ghost grips to pull a band in, merging onto a neighbour or off an end, badges with S/M tags, funnels to the cards, the band menu (solo, mute, copy, paste, reset, merge, remove), split/merge/remove/solo on the host's parameters, its help | `mite_ui::widgets::rail` (`Rail<B>`, `RailParams`, `BandMenu`; Shape and Sat, 2026-10-26) |
| State version, migrations, snapshot/preset fields | `mite_plugin::state` (`migrate` from `Plugin::filter_state`; `session_fields`/`load_session_fields` from `Params::serialize_fields`/`deserialize_fields`) |
| Golden state test through the real CLAP entry point | `mite_plugin::testing::check_golden_states` (`tests/golden/<plugin>.state.v<N>.json`) |
| Parameter golden manifest | `mite_core::manifest` (`tests/golden/<plugin>.params.txt`) |
| Accent colours, checked: every accent clears the ramp and the semantics by CIEDE2000 15 except the pairs in `rules.accentExceptions` | `docs/design/tokens.json`, test `accents_clear_the_ramp_and_semantics` in `mite_ui::tokens` |
| CI bundling and validation | add the package to `PACKAGES` and its bundle name to `BUNDLES` in `.github/workflows/ci.yml` |

| A plugin another plugin embeds (or the Nova DAW) | split it: `plugins/mite-<name>/core` (`mite_<name>_core`: engine, params, editor, presets, `*Shared`) and the plugin crate (the nih-plug struct and exports, re-exporting the core); Comp, Delay, Verb, Mod, Double, Tuner are split (2026-11-11) |

`mite-test` does not exist yet; measurement helpers live in the crates' tests and examples.

**Dependency direction (enforced by the crate graph):**

```
plugins/* → mite-plugin → mite-ui → mite-core → mite-dsp
                                     ↑
                         mite-test ──┘
```

`mite-dsp` depends on nothing but `std`, `realfft` and SIMD helpers.

---

## 4. Reuse from Nova (`~/Nova`)

Nova's engine is C++20. We **port algorithms and philosophy, not code**. Every port gets
re-derived, re-tested in Rust, and improved where Nova was weak.

### 4.1 Port (strong in Nova)

| What | Nova source | Notes for the port |
|---|---|---|
| 4-node series compressor curve: never inverts; compress, expand, up-compress and up-expand quadrants | `engine/src/plugin/native/dsp/CompCurve.h`, `NovaComp.h` | Also port the 7 Characters table, the Smart modes (adaptive release, auto-threshold, sibilance guard), M/S with continuous link, Delta, and curve-aware auto-makeup. Vectorise the per-sample `log`/`pow`. |
| Overshoot-proof brickwall limiter: sliding-min, then boxcar, with attack equal to lookahead | `dsp/Limiter.h`, `NovaLimiter.h` | Keep the provable no-overshoot property and the 5 styles plus program-dependent release. Replace its oversampler. |
| True-peak detector, 4× polyphase sinc | `dsp/Limiter.h` (`TruePeak`) | Upgrade to a BS.1770-4-compliant interpolator; test it against the ITU test vectors. |
| Level-independent transient detector (envelope comparison, no threshold) | `NovaShaper.h` | Becomes Mite Shape, plus the Transient band mode in the EQ and multiband plugins. |
| LR4 crossover with allpass compensation, which sums flat | `dsp/Crossover.h` | Add a linear-phase and dynamic-phase variant (see Multiband). |
| `RtHandover<T>`: lock-free swap with retire slots | `dsp/NamSlot.h` | Becomes the `mite-core::handover` crate module, used for IRs, FIR kernels and models. |
| Parameter definition table: id, range, log scaling, step names, smoothing ms | `NativePluginInstance.h` | Becomes declarative `ParamSpec`, with **stable string IDs that never change**. |
| Versioned state with migration hooks | `NativePluginInstance.h`, `NovaComp.h` (v1→v2) | Becomes a binary or CBOR state with `version` and migration chain, plus a golden round-trip test per version. |
| Delta / listen / sidechain-listen everywhere | Comp, Limiter, Shaper, Gate | Required feature on every dynamics plugin. |
| Latency reported to the host | EQ, Limiter, Gate, Shaper, Amp | Latency changes are **signalled** to the host, not polled. |
| Test philosophy: 85 DSP tests, NaN/Inf recovery for every effect, parameter-ramp click tests, parameter golden file | `engine/test/NativeDspTest.cpp`, `engine/test/data/native_params.json` | Carry over as the minimum bar for every plugin (§10). |
| NAM neural amp hosting | `NovaAmp.h`, `dsp/NamSlot.h` | Done (2026-11-11, for the dropped Mite Rig): a pure-Rust NAM implementation (`crates/mite-nam`). |

### 4.2 Fix or replace (weak in Nova)

| Nova weakness | MiteFX replacement |
|---|---|
| `Oversampler2x` is a single 2nd-order Butterworth, roughly 12 dB/oct, so it barely suppresses aliasing | Polyphase **half-band FIR** (linear phase) and **elliptic IIR half-band** (min phase, low latency) cascades at 2/4/8/16×. Requirement: ≥ 100 dB stopband in HQ. |
| Naive radix-2 FFT copy-pasted in 5 places | One `mite-dsp::fft` wrapper over `realfft`, with plans cached at `prepare()`. |
| Linear-phase EQ as a direct 2049-tap FIR, redesigned **on the audio thread**, with a hard cut on mode switch | Uniformly partitioned **FFT convolution**. Kernels are designed on a worker thread and swapped via handover with a crossfade. Selectable latency: Low / Medium / High / Max. |
| RBJ biquads, which cramp near Nyquist | **ZDF/TPT state-variable filters** (stable under fast modulation) plus **Vicanek matched** magnitude designs, so analog-matched curves hold up to 20 kHz at 44.1 kHz with zero latency. |
| Momentary LUFS only | Full **EBU R128 / BS.1770-4**: momentary, short-term, integrated (gated) and LRA, plus true-peak and PLR. |
| NaN recovery calls `prepare()`, which allocates and for Amp does file I/O, on the audio thread | `reset()` is a separate, alloc-free method. Recovery calls only `reset()`. Allocation in `process` or `reset` panics in debug builds. |
| Block-rate parameter smoothing; linear parameter lookup by id | **Sample-accurate parameter events** with per-parameter smoothing curves (linear, log or exponential), and an O(1) index. |
| Telemetry as JSON strings polled at 30 Hz | Lock-free **typed telemetry rings** (`triple_buffer` for spectra, `rtrb` for meter and history events) read by the GUI each frame. |
| Stereo-only process | Bus-layout aware: mono, stereo and sidechain now. Surround and Atmos (7.1.4) have an architectural slot (channel-agnostic DSP kernels). |
| Multiband dry/wet comb filtering at Mix < 1 | Dry path runs through the same allpass network, or Mix is applied per band. Always tested by a null test. |
| Time-domain cab IR (≤ 4096 taps) | Non-uniform partitioned convolution: zero latency and long IRs. |

---

## 5. Real-time and quality rules (hard rules)

1. **The audio thread never allocates, locks, does I/O, logs or panics.** `assert_no_alloc` wraps `process()` and `reset()` in debug and CI builds.
2. `prepare(sample_rate, max_block, layout)` is the **only** place buffers are sized. It runs off the audio thread.
3. Anything expensive (FIR design, IR load, model load, preset parse) runs on a worker thread and arrives via `handover`, with a click-free crossfade. Design requests go through `mite_core::request_line`: when the host renders offline (`ProcessMode` other than Realtime at `initialize`), each request waits for its design, so a render plays every kernel from the block it asked for, never the muted wait, and comes out the same on every run (2026-12-19 sweep: EQ Natural/Linear Phase renders were silent 0.25–2 s and differed between runs; EQ, Sat and Shape use it). The fork's VST3 wrapper now hands `initialize` the mode `setupProcessing` just set (it gave the previous one); CLAP's render mode reaches `initialize` only if the host sets it before activating.
4. **Every parameter change is click-free.** Smoothing is specified per parameter, and a ramp test exists for every continuous parameter.
5. **Stable parameter IDs.** Once released, a param ID and its meaning are frozen. Renames are UI-only.
6. **State is versioned and migrated.** Never reinterpret old state silently. Every version has a golden blob test. **Done (2026-10-22):** every plugin saves `mitefx_state` (its `STATE_VERSION`; states without it are version 1) and migrates in `Plugin::filter_state` through `mite_plugin::state::migrate` (one step per version). `tests/golden/<plugin>.state.v<N>.json` holds a non-default state of every version; the test loads each through the plugin's real `clap_entry` (a minimal CLAP host in `mite_plugin::testing`), saves it again and compares with the file, or with its `.expected.json` once it is an old version. Mite Gain and Mite EQ are at version 1.
7. **Latency is honest.** The reported value equals the measured group delay (tested). Latency changes are signalled to the host.
8. **Denormals:** set FTZ/DAZ per process call (x86 and ARM), plus DC-safe feedback paths.
9. **NaN/Inf guard:** output is scrubbed. Recovery is alloc-free `reset()`, tested per plugin.
10. **DSP crates are framework-free.** Nothing in `mite-dsp` or `mite-core` imports nih-plug, baseview or wgpu.
11. **The UI never owns DSP state.** It reads parameters and telemetry, and writes parameters through gestures (begin, set, end) for correct host undo and automation.
16. **A knob that moves the latency counts when it rests (2026-12-30, user: "on some lookaheads, i hear some weird artifacts while gliding").** Every lookahead change is a dip and a new latency for the host; dragging it for a second made 55 to 177 of them in Comp, Gate, Shape, Multiband and Limit. All take it through `mite_dsp::smooth::Settled` now, 150 ms after its last move (DeEss did already). Gate: `dragging_a_knob_moves_the_latency_once`, in every plugin.
15. **No thread outlives the plugin's code (2026-12-28).** A worker is joined when its owner goes, or starts through `mite_core::background::spawn`, which keeps the library loaded on Windows. Mite Tape measured its auto gain on a loose thread and crashed Windows hosts on every scan.
12. **Mono, stereo and sidechain must all work**, and every plugin must handle `max_block` = 1…8192, plus variable block sizes. The output does not depend on the block size: anything worked out once per block runs on the engine's own clock instead (Comp: a 64-sample control step since 2026-12-19, as Smart Adaptive's release scale moved with the host's blocks).
14. **A reset plays as a fresh start, and the same section sounds the same every time** (2026-12-19 sweep, after the user: "dynamics is not always ensured to be the same"). `reset()` puts back every state a fresh engine starts with, random walks included (`crates/mite-dsp/tests/reset.rs`: Delay's tape wander carried on, 2.4 dB). Nothing levels by measuring program over seconds unless the user asked for exactly that: auto gain is a function of the settings (Comp, Multiband, Sat, Tape, Limit's Unity Gain); Comp's Smart Master no longer slides thresholds; DeEss and Shape have none. What must be measured (Sat's automatic dynamics threshold, user 2026-11-03) learns its first second as the plain mean of what it heard, so a fresh start, and so every stop and play, is right at once: seeded from its first reading, taken while Linear Phase's latency faded the music in, it read 33 dB low and the lifted bands came back 10 dB louder for 3 s after every play (user, 2026-12-20: "first more treble, which fades into the full sound"). `crates/mite-plugin/examples/reset_probe.rs` replays a project's saved states across a stop and play, against straight playback, per band over time: on the user's song every Mite plugin is within 0.2 dB after 0.2 s.
13. **CPU budget:** every plugin documents its cost in §8-style tables, and CI fails on a >10 % regression in the `criterion` benchmarks. **What pops is one late block, not the average** (2026-12-30, user: a project popped on a Windows machine at "4 % CPU", less with Sat at 2×): `mite-plugin/examples/block_probe` times every block of installed plugins on the states of a real project. Hot loops at an oversampled rate call no system math library (`mite_dsp::fast`, tables in `hysteresis`), are compiled for AVX2 too and picked at run time, without fused multiply-adds (same bits on every machine), and Sat skips a signal of exact zeros (a mono track's side).

---

## 6. Plugin roster

Working names are placeholders; Claude Design may propose the brand naming.
"Rival" is the plugin we must beat.

### 1. Mite EQ (flagship, MVP). Rival: FabFilter Pro-Q 4

Full specification in §8. Measured against Pro-Q 4 feature by feature in
[`docs/compare/pro-q-4.md`](docs/compare/pro-q-4.md) (`cargo xtask compare eq`).

**Headline features beyond Pro-Q 4:**
- Per-band **resonance suppression** (soothe-style) as the spectral compressor's relative threshold (decided 2026-10-16: no separate band type).
- **Phase-rotation / allpass** bands.
- **Transient-aware dynamic bands**: the band can respond to attacks only or to sustain only.
- **Snapshots** A, B, C and D (switch and copy). Morph between them was dropped (2026-10-16).
- **Cross-instance masking map** with one-click "carve" suggestions.

### 2. Mite Comp. Rival: FabFilter Pro-C 3

Measured against Pro-C 3 feature by feature in [`docs/compare/pro-c-3.md`](docs/compare/pro-c-3.md)
(`cargo xtask compare comp`).

- Starts from Nova's 4-node series curve.
- 7 Characters (Clean, Punch, FET, Opto, Bus, Vari-Mu, Custom).
- Smart modes: Adaptive, Vocal and Master.
- Upward and downward compression and expansion in one curve.
- Feed-forward and feedback.
- M/S with continuous link.
- External sidechain with a sidechain EQ (a full Mite EQ band set).
- Lookahead and Delta.
- **Beyond:** a "Character morph" between models; a per-node detector (peak, RMS or loudness); and stateful analog-style saturation in the gain cell, oversampled.

**Status (2026-10-22): first version built** to the pass-4 design (`docs/design/mockups/comp-main.dc.html`, interaction.md "Mite Comp"). DSP in `mite_dsp::dynamics`: up to four stages in series in threshold order, each in one quadrant, with a soft range cap (no corner). **Thresholds and knees are on the input (2026-10-23, user decision: a higher stage must never change a lower one):** a stage starts where the input reaches its threshold, whatever the stages below it do, and its knee spans its width of input (in the level it works on it is scaled by their slope, so a knee behind a hard stage no longer reaches far below its threshold). The curve below a stage's knee, and the curve a stage and those below it make (where its node sits), are never touched by the stages above (tested in the DSP and through the editor). A stage acting below its threshold (expander, upward compressor) still moves everything under it, by nature. State version 2 migrates version 1 (thresholds and knees in the level the stages below left) to the same curve, in the parameters and every snapshot (`plugins/mite-comp/src/migrate.rs`); Snare Snap's second stage was converted. The level thresholds are worked out per sample only while something glides: 1.01 % of a core with four stages (1.23 % gliding), against 0.90 % (0.96 %). A fixed-node model (each node a fixed point, ratio derived from the segments) was tried the same day and dropped: it let a higher stage reshape the stretch below it; per-stage Peak (instant attack, 10 ms release, so a gate does not chatter on zero crossings; tested), RMS and K-weighted loudness detectors; the six Characters plus Custom shape the motion only (attack/release scale, drive, program dependence, slow tail, Vari-Mu ratio bend); feed-forward or feedback; L/R or M/S with continuous link; lookahead to 20 ms (latency reported, a dip around changes); hold; makeup with curve-aware auto makeup; Smart (crest-adaptive release; Master slides every threshold to hold a target GR; Vocal as Pro-C 2's Vocal style since 2026-11-05, below; Vocal's sibilance guard); external key through a 3-band detector EQ; Listen; stage solo. `curve_db`, `partial_curve_db` and `level_before` are what the editor draws: a stage's diamond sits where it starts on the curve the stages below make, and its node on the curve it and those below make, so the stages above never move it (when one starts before the node, the stage's own continuation to it is drawn dashed). Every parameter glides over 20 ms (click test). Engine (`plugins/mite-comp/src/dsp.rs`): latency-aligned dry path (bypass and mix 0 null exactly, delta + dry = wet), output identical for every block size, one history record per 5 ms (`mite_core::HistoryTap`). Editor: the history (IN, OUT, GR from the top, lift from the bottom; it scrolls with the clock between host blocks), threshold lines and grips, the transfer square (shading, nodes, diamonds, live dot and trail, ghost grips when empty), stages made by pulling the line (quadrant from the pull; 4:1 at 48 px, ∞ at 160 px; a fifth refused), the stage strip, IN/GR/OUT meters, the docked stage panel (envelope scope through the stage's real ballistics with attack/release handles, quadrant radio, detector, dials, bin), Custom, Sidechain (mini EQ), Detector & output, stereo popover, Character and Smart footer menus (hovering a Character auditions it through `CompShared::audition`, never the parameter). Deviations from the boards: no words in the display (the Δ and Listen pills are glowing icons; the empty-state hint is the help strip); host parameter slots never swap (stage numbers re-rank by threshold instead). Measured: 120 fps steady in the preview at 2× DPI; frame GPU+render 1.7 ms median (2.6 ms with the stage panel open) at 2560×1520; clap-validator 34/0 and pluginval strictness 10 with GUI tests pass. **Later:** Character saturation, the compact layout (with the EQ's), help mode, right-click menus, a key spectrum behind the sidechain EQ. **One compressor by default (2026-11-03, user):** a fresh Comp has stage 1 on (−18 dB, 4:1; `S1_ON`, only the default moves, saved states and presets keep their own) and the editor is a single compressor: no stage strip, the stage's controls under the knee display (quadrant icons, detector, auto release, THRESHOLD RATIO KNEE / ATTACK RELEASE RANGE), selection always on it, pulling the line makes no second stage and Delete keeps it. The header's multiple stages switch (saved as the session field `multi_stage`, only while on) shows the strip and the stage panel as before; it is held on while two or more stages exist, and deleting down to one switches it off by itself. **One scale (as Pro-C's):** the knee display and the IN/GR/OUT meters follow the history's range (24/36/48/60 dB or Auto) instead of a fixed 60 dB; GR on the meter at the same dB per pixel as the levels (it was 14 px/dB). GR on the history at the levels' scale too, at its true depth: it was capped at 250 px, so past about 20 dB of reduction (a threshold of −35 dB or lower on typical material) its edge went flat; its fill is lighter and fades with depth so the levels stay readable. A range picked by hand is never narrower than the deepest stage needs: it widens to the next range that shows it (24 picked with a −35 dB threshold draws at 48), since a threshold under the scale sat on its floor and every deeper setting looked the same (user report, 2026-11-03; tested through the real grip). **Auto makeup matches loudness:** it cancelled the curve at −12 dB, so on music below that it added more than the compression took (at −24 dB 4:1, a flat +9 dB); now it predicts the curve's gain at the music's level (instant as settings move) and trims it, over 3 s, to the measured loudness in against out (held in silence), worked out every 64 samples so the output stays block-size invariant: within 0.3 dB of the input on hits and on steady noise across 2:1…8:1 (tested). **Auto release (2026-11-03, state 3):** per stage (`s{N}_auto_rel`, appended after every older id; off in older states, which sound as before, so `migrate::v2_to_v3` has nothing to do; golden v1/v2 expected files and a v3 state). With it on, a slow second envelope follows the stage's target, building over 300 ms and letting go 5× slower than the release (0.3–5 s); the stage plays whichever moves the level more. A 10 ms peak at ∞:1 recovers to 37 % in 105 ms as without it; after 2 s of compression, 502 ms, smoothly; switching it off mid-recovery never steps (tested). `simulate_stage` runs the same code, so the stage panel's scope draws it; the switch sits under the detector dropdown (the auto glyph). CPU unchanged with it off. While it is on, the RELEASE dial reads 0–100 % of its travel, as Pro-C's (user, 2026-11-03; `Knob::percent`, display only: the parameter stays in ms). **Oversampling done (2026-10-25):** `mite_dsp::oversample` (shared with Limit and Sat): cascaded polyphase half-band FIRs, Kaiser-windowed, linear phase; flat within 0.001 dB below 0.9 × Nyquist, images and aliases at least 100 dB down (tested), round trip a pure delay of 69 samples at 2× and 76 at 4× (the second stage padded half a sample to stay whole). The `oversampling` parameter (1×/2×/4×, frozen since v1, unused until now) runs the whole compressor at the high rate (detectors, filters, time constants, lookahead in whole host samples); the latency is the lookahead plus the round trip, switched behind the same dip as a lookahead change, and the dry path stays aligned (mix 0 and bypass still null exactly). Choosing it: three buttons in Detector & output, the help strip says the latency each adds. **CPU (2026-10-25):** the per-sample loop works out each detector's level in dB once (not once per stage), skips stages that are off and have let go, runs the sibilance guard's filters only while it listens or acts, recomputes the makeup gain only when it moves, works the stages out once per call once nothing glides, lets the second of two linked channels copy the first's envelopes, level and gain when both hear the same level from the same state, and leaves Smart's trackers alone while Smart is off: output bit-identical, one stage 0.44 % of a core (was 1.01 %), four 0.56 % (`examples/bench`). **Peak between samples (2026-10-25):** the Peak detector reads a parabola through each local maximum and its neighbours, so a tone's reading no longer wobbles with where the samples fall on each cycle (that wobble was most of the non-harmonic energy on a fast compressor: a 5 kHz tone at 44.1 kHz, −72.9 → −82.6 dB without oversampling, −91.3 dB at 4×). **Vocal like Pro-C's, and auto makeup that holds (2026-11-05, user: "vocal mode … sometimes too loud and sometimes too quiet … as similar as possible to fab filter's vocal type"):** Pro-C 2's manual: Vocal "works with automatic knee and ratio settings, so compressing your lead vocal is as easy as choosing the right threshold" (reviews: a very soft knee at 100:1). Ours slid every threshold up to ±24 dB to hold a target reduction, a leveler that rode the voice; now Smart · Vocal plays every compressing stage at ∞:1 over a 36 dB knee (`VOCAL_KNEE_DB`, our choice: FabFilter publishes no numbers; 1:1 18 dB under the threshold, 2:1 at it, ∞:1 from 18 dB over), through `CompSettings::played` / `Stage::played` (engine and editor alike, so the curve drawn is the one heard); RATIO and KNEE show AUTO and nothing turns them (a 1:1 stage stays off); the sibilance guard stays; Target GR is Master's only. No crest-adaptive release in Vocal either (same day, user: "i move attack from 0 to 250 and i hear no difference in vocal mode"): a voice is sustained, so its release was stretched up to 3×, the reduction never let go between syllables (still −2.2 of −4.6 dB at the next one's start) and ATTACK only shaped the rest; Pro-C's Vocal releases at RELEASE. The bigger cause of the swings was auto makeup: its meters followed the music within 0.4–3 s, so every phrase came back to the loudness it went in at, undoing the compression between phrases (`crates/mite-dsp/examples/vocal_comp`: phrases 21.5 dB apart stayed 21 dB apart at 4:1, 13.9 dB without auto makeup). Its times now grow with the seconds of sound heard: as quick as before at first, then up to 10 s for the level and meters and 30 s for the trim (the song's loudness, not the phrase's): 14.6 dB at 4:1. Tested: a quiet and a loud section come out as far apart with auto makeup as without (within 1 dB), loudness still matched within 0.5 dB, Vocal's static gain on its curve.

**Characters, readouts, detector line (2026-12-09, user: "more styles", "add in out and compped values", the detector line "not smooth"; state 4):** Characters are Clean, Mastering, Smooth, Punch, FET, Opto, Bus, Vari-Mu, Custom. Smooth (heaviest slow tail, no program dependence) and Mastering (slow tail with a fast attack: catches transients as Clean, ≥ 6 dB less distortion) come from Pro-C 3's styles. They are appended after Custom (indices 7, 8; table in `mite_comp_core::characters`; v3→v4 rescales snapshot slots), and the menu lists them after Clean. Versatile, Pumping and Op-El wait on engine work (an attack-dependent blend, a release shape, Character saturation); Classic is the Feedback topology, Upward the stage quadrants, Vocal Smart·Vocal, TTM is multiband. The IN/GR/OUT meters carry held numeric readouts (1.5 s hold, click resets; user request: level amounts on meters are allowed, unlike readouts in controls). Detector lines on the history are solid, never dashed (dashes crawl while scrolling).

**Auto makeup measured on the sound itself (2026-12-28, user: "can't we think of something better"; `plugins/mite-comp/core/src/auto_gain.rs`):** no law from the settings holds the level, because the same threshold takes 2 dB off a quiet vocal and 12 off a loud one. The engine keeps the last 4 s of sound (silence and room noise left out). When a control is moved **in the editor**, a worker plays those seconds through a second compressor with the settings as they are, and the makeup is what that takes (K-weighted, gated, −24 to +36 dB). Nothing else changes it: no riding, no learning while it plays; automation recomputes on the same saved sound, and a render waits for it. The sound (22 kHz, 4 bits, up to about 180 kB) and the correction go into the state (`auto_gain` field), so a reopened session is bit-identical. Before 2 s of sound were heard it is the law below, and playing does not change that; old sessions stay on the law until a control is moved. The makeup is applied as a correction on top of the law, so the level follows the knob at once and is exact about 0.1 s later. On 18 of the user's tracks (`cargo run --profile fasttest -p mite_comp --example auto_gain_report`, 216 cases: mono, stereo, unlinked, M/S, sidechain, lookahead): 0.3 dB off on the sound measured, 1.1 on the 10 s after it (law: 5.7), 1.2 with the threshold automated by 10 dB. Known limits: set on a quiet verse, a much louder chorus comes out lower; peaks can end above the input's. The Nova DAW's Comp has no worker and keeps the law.

**The same auto gain in the other plugins (2026-12-28, user: "why dont we apply same auto gain everywhere where it makes sense?"):** the recorder, the sample, the worker and the state text are shared now (`mite_dsp::auto_gain`): a plugin implements `Measured` for its settings (what they take from a sample, and its law until there is one), the engine holds an `AutoLink`, the parameters an `AutoGain`, and the editor sends its events through `mite_ui::TouchHost`. A plugin with bands gets a makeup for each, and its sample keeps the whole range (44.1 kHz, the treble lifted by a first-order emphasis for the packing; up to about 240 kB in stereo). On by default in new instances, except EQ, where it stays off as before (its curve's law until there is a sample). Comp, Multiband, Sat, Tape, Shape and EQ have it. Not DeEss (it cuts only the sibilants, usually under 1 dB; giving that back would lift the rest), Gate (its silence is the point), Limit, or Double (it adds copies by a fixed amount). Every plugin with it passes `mite_plugin::auto_gain_checks::check`: the level holds, nothing moves by itself, a reopened session is bit-identical.

**Auto makeup on the Peak detector (2026-12-28, user: "how come fabfilter just works well if i have auto gain and i change threshold"):** measured on the user's vocal and mix against Pro-C 3 (`MITEFX_ATTACK_MAP=1`). At one threshold our RMS and Loudness detectors cut about as deep as Pro-C or less, Peak 3 to 6 dB deeper, on the same makeup: at −30 dB, 4:1, 0.1 ms the vocal came out 8 dB down, Pro-C's 3. Peak stages now give back 0.44 of their cut at 0 dBFS (0.324 for the others, as below): 5.5 dB down there, and within about 2 dB of Pro-C or closer to the input at every setting tried. Pro-C's makeup also falls with a slow attack, e^(−1 − (attack / 22 ms)^⅔) of the cut, within 0.02 dB at 4:1; not copied, because it leaves music up to 10 dB down (average error 3.5 to 4.6 dB at 30 ms, ours 2.4 to 2.9). No fixed law holds every level: from −34 to −16 dBFS RMS the best of them, Pro-C's included, is 2.5 dB off on average and up to 6 to 9 at worst. Existing sessions with Peak and auto makeup play 1 to 3 dB louder.

**Auto makeup as Pro-C 3 (2026-12-19, user: "just implement same auto makeup that fabfilter has", after "compression is not same all the time"):** the measured makeup (loudness in against out, meters growing to 10 s, trim to 30 s) made the same quiet verse come out 2–5 dB louder when a loud chorus had played before it than when playback started at the verse, and REAPER does not reset a plugin on play. Pro-C 3's own is static: measured over thresholds −40…0 dB, ratios 1.5…100:1, knees 0…24 dB, ranges 6 and 18 dB and every style (`cargo xtask compare comp` with `MITEFX_MAKEUP_MAP=1`), its makeup is 0.324 × the curve's reduction at 0 dBFS, within 0.05 dB. `mite_dsp::dynamics::auto_makeup_db` is exactly that, from the stages as they play (Smart Master's threshold slide is left out, so it stays fixed). Tested against Pro-C 3's figures and for no memory (a quiet section after a loud one is the same sample for sample). The makeup glide is an S curve (see §4). **Vocal makes up more (2026-12-20, user: "deep down with threshold … with ours I get almost silence"):** "every style" above missed Vocal, which Pro-C 3 makes up by its own law: 0.5913 × the threshold's depth, or the range when shorter, the same at every level (measured over thresholds −60…−10 dB and ranges 6 and 12 dB, within 0.01 dB; cases `*vocal*`, Mite's Smart · Vocal paired with Pro-C 3's Vocal style). With 0.324 a −60 dB Vocal threshold came out 16 dB under Pro-C 3. `dynamics::comp_auto_makeup_db` uses it for the stages Vocal plays and 0.324 for the rest; tested against the figures; in REAPER the two now agree within 1.3 dB at every level and threshold (the knee's lower end).
**Smart Master stops sliding thresholds (2026-12-19):** it kept the gentle program-dependent release, but its ±9 dB threshold slide toward Target GR made a quiet section 6 dB louder after a loud one (still 2 dB 8 s in, 3.6 dB between two passes). Pro-C has no leveler, so it is gone, as Vocal's went on 2026-11-05; `target_gr` stays in the state, unused. The compressor now works out its release scale on its own 64-sample clock, so Smart's output no longer depends on the host's block size.

### 3. Mite Limit. Rival: FabFilter Pro-L 2

- Nova's overshoot-proof core and 5+ styles.
- True-peak limiting with HQ oversampling up to 16×.
- Full R128 metering (M/S/I/LRA/PLR).
- **Beyond:**
  - Streaming loudness targets (Spotify, Apple, YouTube, Tidal, broadcast) with "what will the platform do" preview.
  - **Unity-gain audition** to judge the limiting itself rather than the loudness.
  - Multiband-assisted transient protection.
  - Clipping-before-limiting stage with its own style.

**Status (2026-11-03): designed in-house** (user decision, as Sat): `docs/design/limit-brief.md` is the design and build spec, delivered in slices (full roster, user decision). Loudness numbers (M/S/I/LRA/TP/PLR) are allowed in the loudness column, an exception to the no-readouts rule (user, 2026-11-03). **Slice 8 done (2026-11-23):** `docs/dsp/limit-truepeak.md` (compliance and CPU per factor), three presets for the later stages, and `docs/compare/pro-l-2.md` from `cargo xtask compare limit` (Pro-L 2 under yabridge; its output level is a trim after a 0 dB limit, so our gain is set the ceiling lower for the same drive). Ahead: the standard true-peak meter never more than 0.004 dB over (Pro-L 2 up to 0.29 dB without oversampling), a bit-exact null under the ceiling (Pro-L 2 −19 dB), less latency, Transparent 20 dB cleaner on steady bass limiting. Behind: Safe ripples on a steady tone (−52 against −88 dB THD+N) and the CPU is twice Pro-L 2's.
**Slice 1 built (2026-11-03):** the limiter, styles, true peak (with a guard after the down filter, which lifted peaks by up to 0.2 dB), 1×–16×, Delta, the history shared with Comp (`mite_ui::widgets::history`), meters and loudness numbers; every parameter declared (`tests/golden/mite_limit.params.txt`, state 1).
**Baseline accepted (user, 2026-11-03):** slices 0–3 (core, loudness targets and preview, the gain shape); unity gain, the clipper, transient protection, dither/DC and the report are deferred. Next plugin: Mite Gate.
**Slices 4–7 built (2026-11-09, user: "let's go next with enhancing limiter"):** (4) **unity-gain audition**: the limited sound turned to the dry input's measured loudness (K-weighted short-term, 2 s glide, held in silence), so bypass compares at equal loudness; the loudness column still reads the master. (5) **the clipper** before the limiter, at the engine rate (`mite_dsp::limit::clip`: Hard, Soft with a quadratic knee, Round that leaves everything under the ceiling alone and bends into the level), its level a dashed line with its own grip over the ceiling, what it shaved hatched on the input's peaks (record field `CLIP`); a footer list (Off/Hard/Soft/Round). (6) **transient protection** (`mite_dsp::limit::Protect`, base rate, PROTECT footer dial): three LR4 bands decide who ducks: the excess is taken from the bands with the peak's sign, the biggest first (water-filling), each band on the limiter's own ramp and release; a hat under a kick 8 dB over keeps 0.97 of its level against 0.50 broadband. With it on the output is the bands' allpass and the latency grows by the lookahead (switched behind the dip); at 0 % the stage does not run. (7) **dither** (`mite_dsp::dither`: TPDF to 24/20/16 bit, rounded onto the grid, shaping Light `1 − z⁻¹` or Strong Lipshitz E-weighted: −6 / −18.5 dB in 2–5 kHz), last in the chain and off under bypass, one footer list for word length and shaping; the **DC filter** (5 Hz, second order, faded) first. Footer toggles DC and Unity (new shared glyphs).
**Unity Gain as Pro-L 2's (2026-12-19, user: "make it as fab filter has it so it doesnt break ever"):** the trim is GAIN taken back off, from the setting alone. The metered version (dry short-term loudness against the output's, 2 s glide) put the same section up to 14 dB apart on a second pass and moved with the block size. What you hear now is the limiting's own loss of level, not equal loudness.

### 4. Mite Multiband. Rival: FabFilter Pro-MB

- Up to 6 bands, each with compress, expand, up-compress, up-expand and gate.
- Crossover modes: minimum phase (LR4/LR8), linear phase, and **dynamic phase** (Pro-MB's trick).
- Per-band M/S and sidechain.
- **Beyond:**
  - Per-band Nova 4-node curves.
  - Per-band transient and sustain targeting.
  - Bands draggable directly on the spectrum, like EQ bands.

**Status (2026-11-03): designed in-house** (user decision): `docs/design/multiband-brief.md`. Accent mint. Scope: Pro-MB baseline plus sidechain (six bands on the shared crossover and rail, Comp's dynamics per band, solo, mute, bypass, Delta, external sidechain with the shared sidechain EQ). DSP in `mite_dsp::multiband`. Auto gain (2026-11-04): each band's own loudness-matched makeup (Comp's, whose trim became a closed loop the same day).

**Bands made and removed without a click (2026-12-28):** turning a crossover on or off was a +54 dB step. `Multiband` runs a second core with the new bands, waits until its lookahead is full, and crossfades to it over 10 ms; solo, mute, a band's Delta and Listen fade on S curves.

**Linear Phase (2026-12-28, user: the multiband on the master "introduces problems with phase"; `phase`, state 3, off by default):** four LR4 crossovers turn the phase by up to −1300° across the spectrum, and on the user's mix that alone raised the peaks by 2.4 dB at the same loudness. In Linear Phase the bands come from FIR kernels (`mite_dsp::linear_split::LinearSplit`, as in Shape and Sat, which still have copies of their own): no phase turn, and the bands add back to the input exactly. It costs about 0.1 s of latency (90.7 ms at 48 kHz, plus the lookahead) and some CPU (2.8 → 4.3 % of a core). Pre-echo, measured on the user's kick and snare with the master's settings: with the bands left alone, none (the sum is the input); while compressing, the sound just before a hit is 1–2 dB lower than with LR4. Switching the mode: the new path's delays fill while the old one still plays, then a short dip hides the change of latency. A slot without a band rests while silent: run on silence, an upward stage lifted it all the way and the band made there burst in (+18 dB). The step gate now waits for the plugin's latency, and the shared kernel crossfade (`conv`) holds its end: it ran past it into the cosine and stepped by up to 1 %, in Shape, Sat and EQ too.

**Auto gain measured on the sound itself (2026-12-28, §2, `mite_dsp::auto_gain`):** each band against what went into it, so the balance between the bands holds as well as the whole; on by default (sessions saved before the parameter existed get it off). On the user's mixes (`--example auto_gain_report`, five crossovers' worth of random settings): 0.04 dB off on the sound measured, 0.3 on the 10 s after it (law: 1.2); on single tracks 0.1 and 0.4 (law: 7.5). The law below stands until 2 s of sound were heard.

**Auto gain at a band's own level (2026-12-26, user: "i turn on auto gain and it explodes with like +5 db"):** Comp's law (below) gives back 32 % of the cut at 0 dBFS, but one band of a mix never gets near 0 dBFS: with the user's bands it added 4.4 to 9.3 dB whatever they lost. `multiband::band_makeup_db` now works out the power each band's curve takes from music at −26 dBFS RMS (pink to 3.5 kHz, falling above; levels spread by 4.5 dB) between its crossovers, and gives that back. Still a function of the settings alone, no meter and no memory, so material much louder or quieter than that comes out a little quieter or louder. The reference is a mix before its limiter: −20 dBFS, tried first the same day, left the user's Necu mix 3 dB louder, because it reaches the plugin near −24 with 12.75 dB of limiter gain after it. At −23 to −26 dBFS that mix now comes out within 0.8 dB of its input, and the other one 0.3 to 1.2 dB under; a mix at −17 comes out 4 dB under.

**Auto gain from the settings (2026-12-19):** each band takes Comp's auto makeup (Pro-C 3's law, §2), so it no longer measures loudness. Comp's makeup glide is now an S curve: with a band GAIN jump of 48 dB on top of the makeup, a straight 20 ms ramp's corners read as a +12.9 dB click in the step gate.

### 5. Mite Verb. Rival: FabFilter Pro-R 2

- Hybrid algorithmic engine: input diffusion → early reflections → modulated FDN (32 lines, long modulated allpasses in every loop).
- Decay-rate EQ (Pro-R style) plus post EQ.
- "Space" morph and stereo width.
- Freeze and ducking.
- **Beyond:**
  - Convolution mode with IR import, and **reverb as an IR-matched algorithm** (analyse an IR, fit the algorithm to it).
  - A real-time decay spectrogram display.

**Status (2026-11-04): a room, rebuilt against measurements** (`docs/design/verb-brief.md`; accent ice; designed in-house). The first engine "sounded cheap" (user): measured with `mite_dsp::reverb_quality` (periodicity, spectral peakiness, echo density, L/R correlation), it was metallic at size 0 (periodicity 0.146 against 0.024 for noise). Now: 32 lines with two short allpasses each in the loop, outputs read once per line inside the main delays (line-end outputs echoed at each loop length), a P·H·D mixing matrix, smoothed random modulation, a 24-reflection early field (size, level, send), since 2026-11-04 two free EQs with no default bands (user: "fully flexible eq like eq plugin … dont make default bands … remove default low cut and high cuts"): the decay EQ (eight bands, each a bell, low or high shelf or tilt; the loop gain checked < 1) and the tone EQ on the reverb (eight of Mite EQ's bands, every shape, cuts with slopes; state 3 migrates the old shelves and cuts into bands), width, ducking, freeze; size 0 at 2 s measures 0.040 and the default 0.032. `decay_at`/`decay_curve` are what the editor draws. Room only (user). Editor: both EQs on one plot over the spectra (two glyph pills pick which one is edited; double-click makes a band, right-click picks its shape; drawn and dragged against a one-line `DecayModel`, under 1 ms a drag event), the history with the tail and the duck threshold, the dials grouped SPACE / MOD / EARLY / DUCK. 3.8 % of a core, 5.2 % with all sixteen bands on. Next: convolution and the IR-matched algorithm, the decay spectrogram.

**Shimmer (2026-11-09, user: "we need some shimmer … in reverb"; state 4):** SHIMMER AMOUNT and PITCH (−24…+24 semitones, +12 by default) in their own dial panel. The tank's output goes through a low cut (150 Hz), a peak-locked phase vocoder (`mite_dsp::shimmer::SpectralShifter`, 85 ms frames, 75 % overlap; the two-grain time-domain shifter before it was "still grainy" (user): its crossfades dip several dB twenty times a second, the vocoder's envelope stays within 2 dB on a steady tone, tested). Phases are kept from the frame's centre (bin k turned by kπ) and each partial's phase carries over from the last frame: before, a drifting partial (every modulated tail is) flipped by π at each bin crossing and dipped 12 dB, ±7 dB in all, heard as lo-fi; now ±0.7 dB, tested and a 24 dB/oct lowpass at 6.5 kHz *after* the shift (5 kHz and 220 Hz until "kind of lo fi" (user); 8 kHz put 37 % of a late tail over 6 kHz), then back into the tank's input: each octave returns softer and darker, so the cascade blooms and fades upward. Gain 1.8·amount/√T60 (100 % at 8 s: +5…10 dB bloom that still decays), a soft ceiling on what goes back, faded out under 2 semitones (unshifted feedback builds on the tail's resonances), off while frozen. Rejected the same day: shifting inside the tank's loop with power matching — the user: "sounds like someone is cutting metal"; measured, 80–90 % of the tail sat over 6 kHz (centroid 10–12 kHz) because the match kept every octave at full strength. `examples/shimmer_probe.rs` measures it (high share, centroid, grain roughness). Dials 56 px since 2026-11-09 (user: "reverb knobs are small"); the history is narrower for them. Preset "Shimmer Hall". Later the same day (user: "still a bit washy … more control … feedback or frequency range"; "that beautiful shimmer like in Hall of Fame 2"): the vocoder's frame halved to 43 ms with 8× overlap (`Stft::with_overlap`), the two sides detuned ±6 cents (a slow chorus in the octave), and the dials FEEDBACK, PITCH, LOW and HIGH (the range as heard, after the shift: 12 dB/oct low cut, 24 dB/oct high cut; state 5). TC's algorithm is not public; these are the general means of a lush shimmer. Ducking threshold as a dial (user's idea, to make room): the input plays as a ring on THRESHOLD, lit where it is over; the grip on the history is gone, the dashed line stays. Panels sized to their dials: SPACE and DUCK above, EARLY, SHIMMER and MOD below. Then (user: "remove [the] graph … enlarge every knob"; shimmer "still … metallic and unnatural, not diffusing well"): the level history is gone, the dials are 64 px across the full width; the shifter rebuilt as a phase-vocoder time stretch (identity phase locking) plus Hermite resampling, 64 ms frames, 8× overlap, the synthesis hop's fraction carried so the pitch is exact. The bin-shifting vocoder had a comb built in: doubling every frequency of a frame plays its sound twice in it, an echo at half a frame (correlation 0.11 on noise; now 0.037, noise 0.01; tested). The shifted tail now runs through four allpasses per side (4.7–17.9 ms, g 0.6) before going back in. Gain 1.4·amount/√T60. **Then the classic recipe** (user: "still metallic whatever you do … try the most popular solution online"): the shimmer is now a Jon Dattorro plate ("Effect Design, Part 1", JAES 1997, fig. 1, delays and output taps scaled from 29 761 Hz; `mite_dsp::shimmer::ShimmerPlate`) beside the room, fed what the room is fed, with a two-grain shifter (93/107 ms) where each tank half crosses into the other: 35 % of the crossing power shifted, the rest as it is (all of it climbed out of the top in 1.5 s), the halves ±6 cents. The tank's modulated allpasses, damping (LOW/HIGH) and decay act on the shifted sound every pass, so it becomes part of the plate. FEEDBACK sets the plate's gain per half pass (0.7…0.95 along √) and its level (√). Nothing feeds back into the room any more; 0 % leaves the room exactly as it was. 5.1 % of a core (the vocoder path took 10.9 %).

**Types (2026-11-09, user: "let's add other types of reverb too"; picked Hall, Plate, Chamber, Spring; state 6, `reverb_type`):** a TYPE dropdown in the footer. Room, Hall and Chamber are voicings of the 32-line network (`ReverbKind::voicing`: Hall lines ×1.9, modulation ×1.6, early field ×1.8; Chamber ×0.7, ×0.6, ×0.6, denser loop allpasses). Plate is Dattorro's tank (sizes ×0.5…1.5 by SIZE; his damping and decay replaced by the decay EQ's absorption designed per tank half; first decay diffusion 0.80, both allpasses per half modulated, MODULATION 30 % = his excursion: periodicity 0.064 against his 0.09). Spring is two loops (Välimäki, Parker & Abel 2010, simplified) of 40 stretched allpasses (a = −0.62, K = fs/8.8 kHz: highs arrive ~12 ms before lows, tested), a delay (38/44 ms ×0.6…1.6), a 4.4 kHz lowpass and the absorption. Every type obeys the decay EQ (T60 within 6 %, tested), level-matched to the room (±1.5 dB, tested); a type change fades out and in over 25 ms each way (tested). Early field, tone EQ, width, ducking and shimmer apply to all. CPU: network types 4 %, plate and spring 1.7 %. Presets Concert Hall, Bright Plate, Studio Chamber, Spring Tank. `examples/verb_types.rs` measures each type.

**Shimmer is a type (2026-11-09, user: "move shimmer as a type so that we can give it more options"; state 7):** the sixth TYPE runs the plate's tank (decay EQ, SIZE, DIFFUSION, MOD as Plate) with shifters where its halves cross: AMOUNT (share of the crossing power shifted, at most 50 %; 70 % turned a late tail bright), PITCH and PITCH 2 with BLEND between them (two voices, each its own two-grain shifter, equal power; a voice within 2 semitones of unison fades out), DETUNE (the halves ± cents), LOW and HIGH (the range of what climbs: 6 dB/oct low cut, 12 dB/oct high cut). Its panel shows only for the Shimmer type (the dials relaid out). The old shimmer plate beside the room is gone; a version 6 state with shimmer on becomes the Shimmer type (`migrate::v6_to_v7`, tested). At AMOUNT 100 % a chord's tail climbs from a 670 Hz to a 2.6 kHz centroid over 5 s, 6 % over 6 kHz. 1.9 % of a core. Then (user: "amount does nothing still no shimmer effect"; their project read back from the RPP: DECAY 2 s, two decay bells at ×0.11, HIGH 2.2 kHz): the passes alone were too slow for a short tail (octave 21 dB under the note half a second on), so the input is now shifted too as it enters the tank (two voices, the same range, equal power): the interval sounds at once, the passes carry it on (octave 0.5 dB under the note, tested in `tests/shimmer_type.rs`). **Accepted for now, with room to sound better** (user, 2026-11-09: "washed with diffusion is acceptable but make a note that it has room for making it better sounding"). Leads to try when it is picked up again: a better shifter than two grains (more grains with randomised positions, or a pitch-synchronous one: the grains are what diffusion has to wash out); the shifted voices less smeared (fewer allpasses on the shifted path, or the shift after the tank's diffusion instead of before it); a dedicated shimmer tone (its own modulation, a softer top than HIGH's 12 dB/oct); A/B against a reference (Valhalla Shimmer, TC Hall of Fame 2) by ear with the user, since the metrics (peakiness, periodicity, centroid) never caught "metallic" or "washy".

**Long modulated loop allpasses (2026-11-10, user: "investigate their code … is there more professional way to enhance our current solution"; then "go ahead").** Read against Zita-rev1, Cloud Seed (Core, MIT) and Dragonfly (Freeverb3's zrev2, progenitor2): our structure (free decay EQ, P·H·D matrix, outputs inside the lines, random motion) is as advanced as theirs; what all three share and we lacked is a *long* allpass inside each loop (Zita 13–31 ms, Cloud Seed 1–100 ms in 1–8 stages, both modulated except Zita). A loop's modes per Hz are its whole delay: at Size 0 the main delays gave modes 3 Hz apart, each ~1 Hz wide at 2 s, so small rooms rang (peaky 0.19–0.24 % against noise's 0). Now every network line carries two long allpasses (5–11 and 2–4 ms at Size 0, ×√ of the main delays' growth with Size, ×the voicing's scale; g ±0.35 alternating by line, its own fixed value) before its two short ones, each wandering by its own random motion as far as the main delay does, read through first-order allpass interpolation (lossless). The loops' lengths include them, so `decay_at` stays exact. Measured at Size 0: peaky 0.24→0.13 % (1 s), 0.19→0.10 % (2 s), late tail 0.22→0.03 %; mode overlap at 2 s 0.45→0.84; Size ≥ 25 at noise level; the room's level kept (OUT_GAIN +1.8 dB; the types still match it). Costs: the tank turns dense after 30–35 ms at Size 0 instead of 15–20 (the early field ends before the delayed second pass fills in; reading outputs inside the long allpasses did not help), CPU 3.5→5.8 % of a core. Rejected: g tied to DIFFUSION (0.65 at 100 % made a minute of noise grow under the fastest, deepest modulation); g ≥ 0.45 (a deep decay bell measured over 10 % long: the modes where an allpass's group delay is longest decay slowest); 10–22 ms (rang less early, more late). Tests: the decay tests now fit T30 (−5…−35 dB, ISO 3382) against the octave's model (`band_t60`) at seven octaves (a centre frequency near a shelf was 16 % off before and after); the lo_cut click case has its own 5× bound (the tone EQ's glide, 3.9× before, 4.4× now). `examples/verb_quality.rs` now prints the modes' overlap, T30 per octave, and Zita-rev1's network (re-implemented for measurement only) as a reference row: dense after 415–505 ms, peaky 0.15 % at 1 s. Known, not new: at Size 100 / 4 s the 250 Hz and 1 kHz octaves measure 12–16 % short of `decay_at` (old engine −13/−12 %). Not yet heard by the user: A/B against Dragonfly Room/Hall by ear, Size 0 first.

**Decay cuts (2026-11-10, user: "why dont we have low cut and high cut for decay eq" → "just allow it in eq as input eq has it"; state 8):** the decay EQ's shapes gain Low Cut and High Cut, with a slope per band (`d1…d8_slope`, the tone EQ's 6…96 dB/oct, 24 by default; appended). A decay cut is Mite EQ's cut filter inside every loop (up to eight sections; `CUT_SECTIONS`, 64 section slots a line, only the active ones run): each pass loses the cut's response, so past the corner the tail dies within a few passes, and a gentle cut also shortens the decay an octave or two inside its corner, more for shorter loops (drawn as it is). Tried first and dropped: a decay-domain cut built of four shelves fitted per line — a second-order shelf turns by 12 dB an octave at most, so steep cuts spilled octaves past the corner (and Mite EQ's matched shelves rose up to 1.7 dB on their far side near Nyquist). A cut fades in/out (and with Freeze) by sliding its corner from 10 Hz / 30 kHz; no click (tested, "cut on", "cut shape"). Editor: Low Cut and High Cut in the shape menu; the grip sits on the curve at the corner and moves only in frequency; the wheel steps the slope; help names the slope. Two 24 dB/oct cuts: +0.9 % of a core. Snapshots store normalized values, so `migrate::v7_to_v8` rescales every snapshot's `d…_type` (index/3 → index/5); the same latent bug in `v6_to_v7` for `reverb_type` (5 → 6 choices: a version 6 snapshot holding Plate came back as Chamber) is fixed there. Host automation of `d…_type` written before version 8 maps to other shapes (as `reverb_type`'s did in version 7). Tests: measured T30 per octave matches what is drawn, cuts never make the loop gain, editor menu/wheel/drag.

### 6. Mite Delay. Rival: FabFilter Timeless 3

- Up to 4 taps with sync, ping-pong, tape, BBD and digital modes.
- Filters and diffusion inside the feedback loop.
- Ducking.
- A full **modulation matrix** (LFO, envelope follower, MIDI and XY sources), shared with Sat and Filter.
- **Beyond:** a granular/pitch "smear" stage and per-tap EQ on the spectrum display.

**Status (2026-11-04): slice 1 built** (`docs/design/delay-brief.md`; accent orchid tint; designed
in-house). Four taps, each its own stereo echo line with feedback (time synced to the host's tempo
as a note, 1/64…2/1 with dotted and triplets, or free 10 ms…5 s; level, feedback, pan,
ping-pong); inside every loop a free loop EQ (six of Mite EQ's bands, none by default), the
machine (Digital: clean, a new time crossfades; Tape: soft saturation, 35 Hz/9 kHz losses, wow and
flutter, a new time glides with inertia; BBD: darker the longer its time, harder saturation,
triangle chorus), DRIVE and diffusion, held under a soft safety so nothing blows up; width and
ducking on the sum. Echo `k` lands at exactly `k × time`; echo 1 matches `loop_gain` (what the
editor draws) within 0.5 dB in every machine; click-free and block-size invariant (tested).
Editor: the echo plot (each tap's echoes as stems, left up and right down; a tap's grip is its
first echo, time and level; its second echo sets the feedback), the loop EQ over the spectra, the
dials grouped MACHINE / MOD / DUCK / SPACE / TAP. 0.4 % of a core with one tap, 2.2 % with four
taps and six bands; 120 fps. **Modulation matrix (2026-11-05)**, shared with Sat and Mod (see Mod): Delay's targets are drive, modulation and its rate, diffusion, width, ducking, mix, output, each tap's time (the time it plays, a synced note's too), level, feedback and pan, and each loop band's frequency, gain and Q (state 2, appended). Next: the smear stage and per-tap EQ.

### 7. Mite Sat. Rival: FabFilter Saturn 2

- Multiband, up to 6 bands (from Nova Sat).
- **Stateful** analog models: tape (since 2026-12-30 the curve of AC-biased tape, which has no hysteresis, behind a 15 ips emphasis: sat-brief §1.3), tube stages with bias drift, transformer, and diode clippers via ADAA (antiderivative anti-aliasing) plus oversampling.
- Per-band dynamics.
- Modulation matrix.
- **Beyond:**
  - A harmonics display showing actual measured harmonic levels per band.
  - Mid/side per band.
- Design and build spec: `docs/design/sat-brief.md` (designed in-house, no Claude Design pass; user decision 2026-10-26). Accent **crimson** (`#F0284A`; user: "Sat is red"): 17 ΔE from Comp's ember but on top of `danger`, so Sat draws no danger role (`tokens.json` `rules.satRed`).

**Status (2026-10-26): slice 1 built (one band).** All 139 parameters of the full design exist (golden manifest; modulation targets in `tests/golden/mite_sat.modtargets.txt`, append only), so the state stays at version 1 as slices arrive. DSP in `mite_dsp::sat`: per band `u = g·x + b`, `F = f(u) − f(b)` at 1/2/4/8× (`mite_dsp::oversample`, now with an 8× stage, latency 78), back down, the tone tilt (first order, ±T/2 about the band's centre), then `y = x_d + a·HP₅(wet − x_d)` with `a = smoothstep(drive/6 dB)·mix·engaged`: drive 0, band bypass and mix 0 null bit for bit at every factor, and the DC a bias makes is taken out without touching the band's lows. Models: Tube (asymmetric, the bias drifts down with level: even harmonics that grow when pushed), Diode (asinh), Soft (cubic), Hard (clip with a rounded knee), Fold (sine fold), Rectify (smooth full wave); every curve smooth (C¹). **ADAA dropped** (sat-brief §1.2): on the nonlinear part alone it leaks `g·Δu/2` at high drive, on the whole curve its half-sample delay combs against the dry path; oversampling does the anti-aliasing. Model changes crossfade two curve lanes (20 ms), a band waking up pre-rolls its last 80 samples through the oversampler (no transient), a new band starts silent (its delay and oversampler empty; the band below keeps playing what it held), and a split change crossfades only once the new core has run one round trip. Auto gain per band: a table of each curve's sine gain (built once) read at the band's level (instant as drive moves), times a trim measured on the music (1.5 s, ±6 dB). The engine already splits into six bands (`mite_dsp::crossover`); the editor shows one. Processed in stretches that end on 16-sample control steps, so the output is identical for every block size. Tests: 12 in `mite_dsp::sat` (closed-form Soft harmonics; every static model's harmonics within 0.05 dB of the curve the editor draws; no even harmonics from the symmetric models; bit-exact nulls; latency = impulse; block-size invariance; changes never step past what either setting makes; six bands sum flat; auto gain within 1 dB; tilt), plus the plugin's (engine, golden params and state through CLAP, no allocation, editor gestures). Editor: spectrum (input dim, output lit, the harmonics the saturation adds filled in crimson), the band's card: model icons drawn from their own curves (hover: a ghost curve), the transfer square (drag up for drive, across for bias, Alt for tone), DRIVE/BIAS/TONE/MIX/OUTPUT, the band's power button; footer with the oversampling list. CPU (`examples/bench`, music, one band at 12 dB): Tube 0.39 % at 1×, 1.01 % at 2×, 1.42 % at 4×, 2.45 % at 8×; six bands of Tube at 4× 8.8 %. UI at 2× DPI (2560×1520, headless gamescope at 120 Hz): 120 fps, worst frame interval 8.8 ms, scene 0.27 ms, render plus GPU 1.57 ms median. clap-validator 34 passed, 0 failed. **Slice 2, multiband (2026-10-26):** the crossover rail moved out of Shape into `mite_ui::widgets::rail` (Shape renders pixel-identical on it) and Sat edits up to six bands with it: pull a ghost grip in or double-click the strip to split (the new band copies the one it splits: model, every band dial, stereo, bypass, mute), drag a crossover onto its neighbour or off an end, or double-click it, to merge; the band menu; S, M, Delete and Esc. Shape's lanes: the spectrum shrinks from 210 to 160 px and the rail grows from 36 to 64 as the first crossover appears (220 ms); the band regions tint the spectrum, with the crossovers drawn through it. The selected band's card is wide (600 px: badge, model icons, range, S M ⏻ ×, the square, DRIVE large and BIAS TONE MIX OUTPUT in a 2×2 grid), the others narrow (badge, S, M, a square of their own curve, lit where their music reaches, DRIVE and MIX); dragging any card's square drives its band and selects it. Sat draws no danger role, so the remove button and menu entry are a cross in the text colour. Badges choose their ink by contrast (white on crimson). UI at 2× DPI with six bands: 120 fps, worst frame interval 9.0 ms, scene 0.48 ms, render 1.69 ms median. **Slice 3, Tape and Transformer (2026-10-26):** `mite_dsp::hysteresis`, a Jiles–Atherton core in normalised units, solved per oversampled sample by an exponential integrator (predictor-corrector, substeps even in `asinh h`; stable for any step, within 0.005 of a fine solution), between an emphasis shelf and its exact inverse: Tape lifts the highs 18 dB into a wide loop (they saturate first and come out compressed), Transformer the lows into a narrow one (sat-brief §1.3). Quiet signals pass at unity; no even harmonics without bias; the engine's harmonics match `magnet_response` (what the editor traces) within 0.1 dB; auto gain reads the level after the emphasis (trim ±12 dB for these two). The band's two channels now run their curves in the same pass. Editor: all eight models offered; Tape and Transformer draw their anhysteretic curve faint and the loop at the band's peak lit (traced through the real core at the band's centre frequency, cached); their icons are loops. Presets Tape Warmth and Iron Bass. CPU (music, one band, 12 dB): Tape 2.7 % at 1×, 4.0 % at 2×, 5.3 % at 4×, 7.6 % at 8×; Transformer 0.9 / 2.0 / 3.4 / 6.0 %; six bands of Tape at 4× 21 % (each core step is a serial chain of exponentials and divisions; Tape's treble lift needs about three substeps a sample on bright music). UI at 2× DPI with six Tape/Transformer bands: 120 fps, scene 0.91 ms median. **Slice 4, harmonics probe (2026-11-01):** `mite_dsp::sat::probe_harmonics` sends a sine through the band's own code (curve or core and emphasis, tone, the 5 Hz high-pass and the dry blend, phase included) at a rate of its own above every partial, and reads H1…H9. Tested against the engine at 8× for all eight models with bias, tone and mix: within 0.25 dB down to −60 dB under the strongest partial (Tape and Transformer across the band: within 1 dB down to −40 dB, below 0.9 × Nyquist, where the way down starts to roll off). A biased core's loop takes up to about 32 cycles to find its centre, so the probe runs until a cycle repeats the last. Tube's drift is held at the reported point. It costs at most 0.3 ms, on the UI thread, at most every 50 ms and only for the band whose card shows it. Editor: H2–H9 bars on the single and wide cards, at the band's centre, the music's peak and the live point, 0 to −72 dB against the strongest partial (Rectify gives H1 away, so H1 cannot be the reference). A partial above the base Nyquist is hollow. With no music the probe plays at −12 dBFS and the bars are dim. The single card's dials shrink to 92/64 px and the wide card's to 84/52 px to make room. UI, six bands: 120 fps, worst frame interval 10.9 ms, scene 0.55 ms median (Tape/Transformer: worst 8.9 ms, scene 0.91 ms). **Drive calibration (2026-11-01):** the knees moved 12 dB under full scale at drive 0 (sat-brief §1.1): a kick at −18 dBFS started to distort only past +18 dB of drive. Saved settings and presets change sound; factory presets took back 6 of the 12 dB. **Slice 5, stereo modes (2026-11-01):** Stereo, Mid, Side and M/S per band (`StereoMode`, sat-brief §1.1), bit-exact when neutral, a clean part only gets the band's fader, changes crossfade two cores. **Even harmonics (2026-11-02):** six models made none at bias 0 and every model's H2 faded with drive (a fixed offset is lost under the signal). The operating point now follows the envelope of what enters the curve (`b = β·(0.5 + 0.5·e)`, Tube's drift `−0.2·e` uncapped; Fold and Rectify fixed), and Diode is an unmatched pair (knees 0.3 / 0.6): H2 holds from 12 to 36 dB of drive (tested), CPU unchanged, probe under 0.25 ms (sat-brief §1.1). Saved settings with bias, Tube and Diode sound different. **Auto gain on the hits (2026-11-02):** its prediction and trim meters run only while the band's 20 ms level is within 10 dB of its recent loudest, so on sparse material (a kick and its bleed) it matches the hits, not the gaps that saturation lifts by the whole drive; on the user's kick stem at 36 dB the hits' peaks rose from −29 to −22 dBFS (sat-brief §1.1). **Slice 6, per-band dynamics (2026-11-03):** after the curve, a gain set by the band's input peak (input-referred, so drive never moves it) against an **automatic threshold**, the band's own level averaged in dB over a second and held in silence (user, 2026-11-03, as Saturn has none; `dyn_thr` stays in the state, unused), so steady material is left alone and what rises above it moves, at any track level: DYN below 0 compresses (−50 % 2:1, −100 % ∞:1), above 0 lifts what passes the threshold (+100 % 1:2, at most +12 dB), 6 dB knee, attack and release on the gain (`mite_dsp::sat::dynamics_gain_db`, on `dynamics::soft_above`/`soft_cap`); DYN 0 and bypass null bit for bit, changes click-free (tested). Editor: a dynamics row (DYNAMICS, ATTACK, RELEASE) on the single and wide cards, the live threshold dashed in the square and the curve times the live gain. Six bands of Tube at 4× with dynamics 9.2 % (8.9 % without). **Modulation matrix (2026-11-05):** built on the parameters frozen since slice 1 (now from `mite_core::modmatrix`, the manifest byte for byte the same), shared with Delay and Mod (see Mod); targets each band's drive, bias, tone, mix, output and dynamics, the crossovers (one that is off stays off), mix and output. `env_src` stays unused: Sat has no sidechain input, so the panel offers no source choice. **Slice 8 (2026-11-03):** aliasing and THD measured on the engine (`mite_dsp::sat::distortion`, report and tables in `docs/dsp/sat-aliasing.md`, `examples/sat_report`): the oversampler leaves under −100 dB, the curves themselves alias (no ADAA), at 8× 33–43 dB under the strongest partial for a 5 kHz tone at −6 dBFS and 18 dB of drive (Rectify 17 dB; Fold and Rectify broadband by nature); a test holds the 8× figures. The half-band's 35-pair first stage runs as a mirrored eight-lane dot product (six Tube bands at 4×: 8.9 → 7.7 %; Tube 2× 1.02 → 0.87 %); Tape's core stays the cost (4.2 / 5.7 / 7.3 / 10.3 % at 1/2/4/8×; a cheaper predictor slope missed the loop's accuracy bound and was dropped). Presets Punch Back (upward dynamics), Bus Glue (three bands, compressed), Wide Air (side-only highs), Mid Bite and Tamed Fuzz; every factory preset is played through the engine in a test (finite, within 6 dB of the input). clap-validator 34 passed, 0 failed. UI with three bands at 1×: 120 fps, worst frame interval 9.7 ms, scene 0.46 ms median. **Next:** compact layout and help mode with the other plugins.


**Left / Right (2026-11-10, user: "i need l/r or m/s control in saturation i miss that"):** each band's stereo choice gains Left and Right (only that channel through the curve, the other passing as the band's dry part, bit-exact: tested), after Stereo, Mid, Side and M/S. The control was a bare glyph beside the power button and absent on narrow cards; now it is a labelled pill (STEREO, MID, SIDE, M/S, LEFT, RIGHT) on the single and wide cards, and the narrow cards' corner badge opens the same list. State 2: snapshots store the choice normalized over the list, so `migrate::v1_to_v2` rescales them (i/3 → i/5, tested). Then (user: "where the fuck are l/r and mid/side knobs"; picked balance knobs): each band has **L/R** and **M/S** dials (−100…+100 %, `b{N}_lr`, `b{N}_ms`, state 3, appended): they weigh what the band changes (its output minus its dry part), first toward the left or the right, then toward the mid or the side, so at a far end the other part passes exactly as it came and centred nothing changes bit for bit (tested); a 20 ms glide (snapping when within 1e-4). On the single card beside the dynamics, on the wide card in the dynamics row (five across). Same day (user: "nooo i need it as output control... just like saturn 2", per band): the two dials now act on the **band's output**, as Saturn 2's band output does: L/R pans it (−100 % the left only, +100 % the right only), M/S balances its mid against its side (−100 % mono, +100 % the side only); centred bit for bit (tested). They sit under MIX and OUTPUT. **One side at a time (2026-11-26, user: "L/R control with M/S beside it makes no sense… make it toggleable like in FabFilter: you are either in stereo or in M/S"):** a band is in L/R (Stereo, Left, Right) or in M/S (Mid+Side, Mid, Side), told by its stereo choice (no new parameter). An L/R | M/S switch stands where the M/S dial was and moves the band across keeping the part (Stereo ↔ Mid+Side, Left ↔ Mid, Right ↔ Side); the stereo list offers only that side's three; one BALANCE dial binds to `b{N}_lr` or `b{N}_ms` as the band is, and in the engine only that side's balance acts (the other glides to neutral, so a saved band in L/R with an M/S balance set loses it: tested). Comp and Shape already worked this way (one global L/R | M/S switch); the EQ's per-band placement is unchanged.

**Auto gain measured on the sound itself (2026-12-28, §2, `mite_dsp::auto_gain`):** each band's driven signal before the curve against after it, all bands in one pass; asked with the controls as they are set, before the matrix, so a modulated drive does not keep asking. On the user's music, 8 s after the move: mixes 0.2 dB off (law: 1.9), tracks 0.4 (law: 2.9) (`cargo test … --test auto_gain -- --ignored --nocapture` with the music folders set). Bands are matched one by one, so with extreme drive their distortion can add up in the sum (worst 2.6 dB). Until 2 s were heard, and in the Nova DAW, the law below.

**A sudden move and its makeup arrive together (2026-12-30, user: "when i change gain suddenly by some amount it changes volume and then suddenly drops"):** measuring took 65 to 280 ms (one band to six), and until then the law stood alone: up to 2 dB too loud after a move from 6 to 24 dB, 5 to 9 dB after a full sweep on a quiet track. Now 0.7 s of the sample answers first (within 0.1 dB of the whole, 50 to 80 ms after the move), measurements out of date are given up, and a drive moved by hand waits for that answer (at most 250 ms; automation and renders do not wait). The same move stays within 0.3 dB (`--example auto_jump`). The quick answer also serves Tape, Multiband, Shape and EQ.

**Auto gain from the settings (2026-12-19, user: "just implement same auto makeup that fabfilter has"):** Saturn 2's level compensation is static, a function of the drive (`cargo xtask compare sat` with `MITEFX_MAKEUP_MAP=1`: a tone held at every level from −60 to 0 dBFS; its Saturation, Tape and Transformer styles cross unity between −13 and −19 dBFS peak from 60 % drive, the tubes nearer −9; quieter is lifted, by up to +10 dB at full drive, louder pulled down). Sat now does the same: each band's predicted gain (`predicted_gain`) for a 1 kHz sine at −14 dBFS (`AUTO_REF_DB`; Tape and Transformer through their emphasis at 1 kHz) is taken back. No meters, no trim, no memory: the measured auto gain it replaces made the same passage up to 3 dB louder after a loud one. A tone at the reference comes out within 0.01 dB (Tape 0.5 dB at 36 dB drive); a quiet passage after a loud one is bit-identical to one played alone (tests).

**Drive against Saturn 2, per model (2026-12-19, state 10, user: "nowhere near saturn, i have to crank up so much gain to hear something"):** read at the same dial position (THD of a 1 kHz tone at −18 and −12 dBFS, 20…60 % of travel, from the `MITEFX_MAKEUP_MAP` renders), Tube, Tape, Transformer and Soft were already as driven as Warm Tube, Warm Tape, Warm Transformer and Gentle Saturation (Tube within 1 dB up to 40 %, hotter past it), but Hard was a wire to half the dial (a −18 dBFS track met its knee at 30 dB) where Heavy Saturation clips from 20 %, and Fold folded 12 dB late. Each model now has a knee offset (`sat::knee_db`: Hard 20 dB, Fold 12, the rest 0), in before the curve and out after it as `CALIBRATION` is, so quiet signals and the level law do not move. Hard now reads −21/−8.5 dB THD at 20/40 % against Heavy Saturation's −23/−14; Fold −40/−13 against Foldback's −35/−12. `v9_to_v10` keeps old sessions' sound: a Hard or Fold band's drive comes down by the shift (exact, tested), with what the drive above 24 dB added moved to the band's output when auto gain is off; below the shift plus the fade-in it goes into the fade-in where the cubic (share × push²) is what it was. Factory presets moved the same way. Two clicks found on the way: auto gain jumped by tens of dB as a model crossfade ended (it now moves with the fade), and Output Pan's straight glide read +6 dB end to end (now an S curve).

**Linear Phase (2026-11-10, user: "do linear phase in saturation plugin"; state 4, `phase`):** a footer dropdown, Minimum Phase (LR4, as before) or Linear Phase. Linear Phase splits the bands with FIR kernels (`mite_dsp::crossover::linear_phase_kernels`: each band the same LR4 magnitude with zero phase, 8192 taps at 48 kHz, Tukey 30 %, the top band = delay − the others, so the sum is a pure delay exactly; within 0.3 dB of LR4 down to an 80 Hz crossover, tested), one convolver per band slot (`mite_dsp::conv`, 256-sample blocks), fed to `Saturator::process_bands`. A designer thread redesigns when crossovers move; all six convolvers swap together with a 20 ms crossfade and the old kernels go back to the thread to be freed. Switching phase or oversampling: dip, wait for kernels, fill the latency muted, fade in. +90.7 ms latency at 48 kHz (reported); +1.7 % of a core (six bands Tube 4×: 8.4 → 10.1 %). Tested: the band sum at mix 0 equals the input delayed by the reported latency (1e-5), the switch moves the latency both ways, no allocation in debug with Linear Phase toggling and crossovers moving.

### 8. Mite DeEss. Rival: FabFilter Pro-DS

- Wideband and split-band modes.
- Single-vocal and allround detection.
- Lookahead.
- **Beyond:** spectral mode (soothe-like, attenuates only the offending bins) and a detection heat-map display.

**Status (2026-11-05): slice 1 built** (`docs/design/deess-brief.md`; accent deep sky). Relative
detection (the default: a sibilant is the 5–12 kHz band loud against the voice, so loud and quiet
lines are de-essed alike) or absolute; reduction by a dynamic shelf, a three-bell band (the air
above it kept) or wide; exactly the identity when nothing is reduced (bit for bit); 3 ms
lookahead (latency reported); smart release (a vowel after a sibilant comes back in a fifth of the
time); Listen. Editor: the spectrum with the draggable trigger band and the reduction's response,
the history with the voice, the band, the threshold riding on the voice and the reduction, a big
reduction meter. 0.5–1.1 % of a core, 120 fps. Same day, slice 2: the **spectral mode** (every
94 Hz bin of the band against the broadband threshold spread over the band: a peaky sibilant
loses only its peak, the hiss beside it stays; 10.7 ms latency) and the **heat-map** (where in
frequency it turned down, every mode); state 2 migrates snapshots' `reduce`. Then **auto gain**
(on by default: the reduced signal K-weighted against the input over 3 s, given back 0…+6 dB;
bypass stays exact; state 3, older sessions keep it off) and the **lookahead as a time** (0…10 ms
dial, applied once the dial stops; state 4). Next: mid/side detection.

**Auto gain retired (2026-12-19, user: "make it as fab filter has it so it doesnt break ever"):** the K-weighted meters over 3 s made a passage's level depend on what had played before (in the probe 0.14 dB, but it is memory), and a de-esser cuts only where there is sibilance, so a fixed law of the settings would lift everything else; Pro-DS has none. The engine has none now (`DeEssSettings::auto_gain` and the telemetry's `auto_db` removed); the `auto_gain` parameter stays in the state, hidden and doing nothing, and its footer toggle is gone. Sessions saved with it on come out as much quieter as the reduction took (usually under 1 dB).

### 9. Mite Gate. Rival: FabFilter Pro-G

- Gate, expander and ducker.
- Hysteresis, hold and lookahead.
- External sidechain with a sidechain EQ.
- MIDI trigger output (via CLAP note output).
- **Beyond:**
  - Transient-triggered gating using the Shape detector.
  - Spectral gate mode for denoise.

**Status (2026-11-03): designed in-house** (user decision): `docs/design/gate-brief.md`. Scope: Pro-G parity baseline (gate, expander, ducker; hysteresis, hold, lookahead; sidechain with Comp's EQ; MIDI trigger); main view in Comp's frame (history plus transfer square). Transient trigger and spectral denoise later. DSP in `mite_dsp::gate`. **MIDI trigger (slice 3, 2026-11-23):** a note at each opening, its note off at each closing (the expander: crossing half its range), sent where the delayed audio opens (the lookahead's latency after the key), the same at every block size; the held note is remembered, so a change of note or channel, switching the trigger off, bypass or a reset let go of the note that sounds. Velocity fixed, or from the hit's peak over the 2 ms after the opening (`mite_dsp::gate::EventKind::Peak`; 1 at the threshold, 127 at full scale, straight in dB): with at least 2 ms of lookahead the note still lands on the opening, without it 2 ms late. Editor: a MIDI button in the footer opens a panel docked like the sidechain EQ's (power, an octave of keys and the octave cells for the note, the sixteen channels, Fixed/Level glyphs, the velocity dial or the level mapping); the note sent lights its key, and the history marks each note with a tick as long as its velocity (`record::NOTE`). Untried in REAPER.

### 10. Mite Shape. Rival: none from FabFilter (SPL Transient Designer, Kilohearts)

Nova Shaper ported:
- Threshold-free detection, attack and sustain.
- Multiband 1–5.
- M/S and Delta.
- **Beyond:** sustain-length control in ms, and a clip/soft-limit stage.
- Design brief: `docs/design/shape-brief.md` (2026-10-25). Detection reuses the EQ's transient detector (`mite_dsp::eq::ShapeDetector`), so the EQ's transient bands and Shape behave and draw alike.

**Status (2026-10-25): first version built** to the pass-5 design (`docs/design/mockups/shape-main.dc.html`; accent leaf). DSP in `mite_dsp::shape`: one band, or up to five split by four LR4 crossovers (a cascade with allpass compensation, so the bands always sum to an allpass of the input: one band has no filters and nulls exactly; tested flat within 0.01 dB). Slots never swap: crossover slot k, when on, owns band slot k + 1 (the region above it up to the next crossover), band 1 is always the lowest, and the editor numbers bands by frequency, so automation stays on its band. Each band runs the shared `ShapeDetector` on its own region (with one band, on the input through an optional detector high-/low-pass) and applies its attack amount (±18 dB) during onsets and its sustain amount during decays (see **Differential detector** below), at 8-sample control steps with the gain ramped between; attack, sustain, transient time (5–200 ms), transition (0–200 %), band mix, band output, mute and solo per band. Global: L/R or M/S with continuous link (each side's detector hears its own level blended towards the louder), floor (a lift fades out below it, so tails are never pulled out of noise), lookahead to 5 ms (latency reported, a dip around changes), auto gain (the band sum's loudness against the result's over 1.5 s, ±12 dB), mix and delta against the band sum (so mixing never combs), bypass against the latency-aligned dry signal. A band made or removed, or an L/R ↔ M/S switch, crossfades between two engine cores over 10 ms (the new crossover starts from rest, its band from the band it split; filter states and delays are carried across M/S linearly); tested click-free right on the crossover. Every amount, time and crossover glides over 20 ms. Engine (`plugins/mite-shape/src/dsp.rs`): output identical for every block size, one history record per 5 ms (in, out, per band: gain per side, attack weight, hit sharpness, level). Editor: the history (level lane; under its own 0 dB line the selected or soloed band's gain, boosts in gainUp and cuts in gr, the attack part solid and the sustain part light, the other bands as quiet lines, a tick per detected hit as tall as it was sharp; it scrolls with the clock), the crossover rail over the input spectrum (and, with several bands, the output's, analysed like it), band regions breathing with their gain (eased like the spectrum: 60 ms up, 300 ms down), grips with frequencies, ghost grips at both ends, number badges with S/M tags, funnels to the cards, and a card per band with its transient scope (a test hit through the band's real detector via `mite_dsp::shape::simulate_hit`; drag before the handover for attack, after it for sustain, the pill for time, Alt for transition; handles on the selected band) and dials (six on the wide card, attack and sustain on the others). Bands are made by pulling a ghost grip in or double-clicking the rail (a sixth is refused), merged by dragging a crossover onto its neighbour (the growing band survives) or off the end, or by double-clicking it (the selected band survives, else the lower), removed with the bin or Delete; a right-click menu has solo, mute, copy, paste, reset, merge down or up and remove. Detector sheet (filter with draggable nodes and the heard spectrum, one band only; Listen; floor; lookahead) and the stereo popover in the header; LR4 readout and latency in the footer. Measured: 0.33 % of a core for one band, 0.65 % for three, 1.10 % for five with lookahead (`examples/bench`); the preview at 2× DPI (2560×1520) holds the display rate with 0.53 / 0.87 ms scene and 1.48 / 2.05 ms GPU per frame (median, one / three bands); clap-validator 34 passed, 0 failed. **The detector fix (shared with the EQ, 2026-10-25):** the slow envelope now follows the fast one instead of the raw level, and a hit must fall back under 1.5 dB of lead before another can start. Before, steady noise sat right on the 3 dB onset mark (median lead 3.04 dB) and retriggered 967 times in 2 s; now 0 dB on steady noise, under 0.7 dB on held tones down to 30 Hz, and a 9 dB step over noise still starts a hit (tested). **Clip stage and sustain length (2026-10-25):** a soft clipper after the shaping (ceiling −12…0 dB, softness 0–100 %: unchanged up to (1 − softness) × the ceiling, then a tanh into it, slope continuous, never past it; `mite_dsp::shape::soft_clip`), 4× oversampled while on (latency +76 samples, behind the same dip as a lookahead change; delta is heard unclipped); the footer's Clip toggle, a draggable ceiling on the level lane (Alt-drag: softness) and what it takes off filled in gr (`record::CLIP`, the level going in). Per band, a sustain length (10 ms…2 s, the top endless): sustain acts for that long after the handover, then the gain returns to 0 dB along a smoothstep over 30 % of the length (5–150 ms); `sustain_scale` is shared by the engine and the scope, which shows the release and a handle for it (off its right edge: endless); a LENGTH dial on the wide card (seven dials, 4 + 3). CPU: three bands 0.73 %, with the clip 1.47 %. **Theory suite (`plugins/mite-shape/tests/theory.rs`, 20 tests, no FabFilter counterpart to compare with):** bit-exact nulls at 44.1–192 kHz with and without lookahead; each band's magnitude against the closed-form LR4 responses (bilinear-warped, within 0.05 dB to −60 dB) and the band sum's phase against the analytic product of the crossovers' allpasses (within 0.5°), −6.02 dB and in phase on a crossover; a tone on a crossover hearing both bands' faders added in phase (1.25×); mute + solo adding to the whole; a sharp hit getting exactly the attack amount, then exactly sustain, the handover's midpoint at the transient time with the mean of the two in dB and monotone; transient time and transition placing and widening the handover; the attack weight following smoothstep(lead / 12 dB) for 6, 9 and 24 dB steps and nothing under the 3 dB onset; the same shape within 0.001 dB at −6, −26 and −46 dBFS; nothing shaped under the −80 dBFS gate; the floor fading a lift linearly over 6 dB; the gain never outside the two amounts; sustain length's release; the same shape in time at 44.1–192 kHz; lookahead moving the gain exactly its latency ahead (sample-identical); link and M/S algebra; mix, band mix and band output as exact blends; the clip curve (monotone, odd, ceiling, slope 1 into the knee), the ceiling held on a 0 dBFS sine, quiet signals a pure delay, and folded aliases at least 20 dB under a plain clipper's. **Lookahead across a band made or merged (fixed 2026-10-26):** a new band used to start with a copy of its parent's lookahead delay, so the parent's region played twice for the lookahead's length (masked by the crossfade), and a merged band's delay was dropped (a dip). Now a new band starts with an empty delay (the parent still plays out the whole region it delayed) and a merged band's delay is added into the band that takes its region; tested at 5 ms (every 1 ms window within ±6 % of the tone through a split and a merge). The rail is now `mite_ui::widgets::rail`, shared with Sat. **Differential detector (2026-10-30, shared with the EQ; replaces the attack phase and flat sustain described above and in §6.1):** the old detector switched between two fixed gains, so sustain acted as a volume change on anything steady and attack as a 25 ms block. `ShapeDetector` is now a standard differential envelope follower: `fast` (0.5 ms attack, 20 ms peak hold, release = transient time), `rise` (follows it up with a time constant of half the transient time, down at once), `fall` (up at once, down with 20 × the transient time). Attack weight w = tanh(knee(`fast/rise` dB) / 12), sustain weight v = tanh(knee(`fall/fast` dB) / 6), knee 1 dB; gain = attack·w + sustain·v·(1 − w), so it never passes either amount, and with both cutting it eases towards 0 dB between them. A steady signal gets 0 dB (tested: tones down to 30 Hz, noise, no distortion). Parameters are unchanged: the transient time sets the speed of attack and the transition how gradually sustain comes in; hits now only drive the history's ticks and the sustain length. Saved settings load as before but sound different. Against Reaper's Transient Controller on the same hit, attack +12 dB gives 8.0 dB at 5 ms and 4.4 dB at 10 ms (Reaper at +100 %: 8.4 and 5.6), without its 60 Hz distortion (−23 dB). **Later:** linear- and dynamic-phase crossovers (with Mite Multiband), the compact layout (with the EQ's and Comp's), help mode.

**Auto gain is back, measured on the sound itself (2026-12-28, §2, `mite_dsp::auto_gain`):** its footer toggle again, on by default in new instances (older sessions have it saved as it was). It has no law: 0 dB until 2 s were heard and a control is moved. One gain for all bands, on the shaped signal ahead of the clip stage, so the ceiling holds; band faders are not made up for. On the user's music 0.2 to 0.3 dB off in the 8 s after the move.

**Auto gain retired (2026-12-19, user: "make it as fab filter has it so it doesnt break ever"):** the measured auto gain (the band sum's loudness against the result's over 1.5 s) made the level depend on what had played before, and how much a shaper changes the loudness depends on the material, so no fixed law of the settings stands in for it (FabFilter has no shaper to copy). The engine has none now; `auto_gain` (off by default) stays in the state, hidden and doing nothing, and its footer toggle is gone.

**Linear Phase (2026-11-26, state 2; user: the kick's phase turned at Shape's crossovers):** a
PHASE choice (appended; Minimum Phase by default, so older sessions sound as they did) picked from
the footer's split button (LR4 / LINEAR). Linear Phase splits the bands with Mite Sat's kernels
(`mite_dsp::crossover::linear_phase_kernels`, 8192 taps at 48 kHz, one convolver per slot,
designed on a worker, crossfaded on a crossover move) and `Shaper::process_bands` takes them: the
detector hears their sum (the input, delayed as they are), mid and side come from each band's left
and right. No phase turn at any crossover: a neutral Shape is the input delayed by the latency
(within 0.003 on tones at and between crossovers, tested), 90.7 ms of latency, switched behind the
dip with the new path filled first.

### 11. Mite Soothe (dropped, 2026-12-30)

User: "we have it inside eq". The EQ's spectral bands do the job; what is missing there is improved there.

### 12. Mite Filter (dropped, 2026-12-30)

User: "crazy filter also no".

### 13. Mite Mod. Rival: Twin-style modulation, Soundtoys

- Chorus, ensemble, flanger (through-zero), phaser (2–24 stages), vibrato and rotary in one plugin.
- Each mode has its own deep editor.
- Nova's LFO shapes plus the modulation matrix.

**Status (2026-11-05): slice 1 built** (`docs/design/mod-brief.md`; accent lilac). `mite_dsp::modulation`:
chorus (1–4 voices), ensemble (slow sweep + fast shimmer), flanger (through zero: the dry waits
5 ms, reported), phaser (2–24 stages), vibrato (all wet around 5 ms, its cents tested) on one LFO
whose six shapes are all continuous (Random glides to alternating random heights), free or synced
and phase-locked to the song position; every swept read by the doubler's 32-tap sinc (Lagrange
crossfaded in only under 15 samples); modes switch by crossfading programs (no click, tested);
the editor draws from the same functions the engine plays (flanger and phaser responses tested
against tones). Editor: mode tiles, each mode's view (scrolling voice delays or pitch; a live
response with the sweep shaded and a MANUAL/CENTRE × FEEDBACK puck), the LFO strip, MOTION and
SOUND groups. 0.4–2.1 % of a core, 118 fps. **Slice 2, Rotary (2026-11-05, user: "let's do mod
rotary"):** a spinning speaker as a sixth mode, its own motion instead of the LFO: the mono sum
split at 800 Hz (Linkwitz–Riley), the horn and the drum each a Doppler read (±0.45 / ±0.2 ms
at DEPTH 100 %) and a swell as it passes each mic (the horn's highs beaming further, a back-wall
reflection 1.3 ms later), two mics SPREAD apart (0–180°), Slow / Fast / Brake with each rotor's
own inertia (the horn 0.7 s up, the heavy drum 3.2 s; INERTIA ×¼…×4), BALANCE horn against drum;
latency 2 ms (the paths at rest, reported, tested by an impulse). 1.6 % of a core. Editor: the
cabinet from above (the horn's two bells and beam, the drum's scoop, turning past the mics; a
click switches slow ⇄ fast), the rotors' speeds over 8 s where the LFO strip is, SLOW/FAST/BRAKE
with BALANCE and INERTIA; RATE reads the speed. State 2: `mode` appended (snapshots re-normalised,
`migrate::v1_to_v2`), `rotor`, `balance`, `inertia` appended; presets Rotary Chorale, Rotary
Tremolo, Warm Cabinet. **Micro pitch shift (2026-11-05, user: "let's add pitchshifter like micro
pitch shifter, can be within mod if it fits"):** a seventh mode: the left DETUNE cents down, the
right as many up (0–50 ct), at DELAY and 1.5 × DELAY; the LFO sways the shift (DEPTH 0: steady).
Each side one tap sliding through a 50 ms window at (1 − ratio) a sample; at the window's end a new
tap from the other end, placed where its recent past best matches the old tap's (normalised
correlation, ±7 ms), crossfaded over 10 ms. The classic two taps always crossfading half a window
apart dipped 2.9 dB on a 1030 Hz tone (and drop out where they meet out of phase); this one 0.14 dB.
Pitch tested within 0.3 Hz; 0.66 % of a core. Editor: each side's cents scrolling (a drag sets
DETUNE), DETUNE and DELAY in MODE. State 3 (`mode` again re-normalised, `detune` appended);
presets Micro Shift, Thicken, Wide Detune. **Modulation matrix (2026-11-05, user: "let's do the modulation matrix", for Mod, Sat and Delay at once):** the shared component (DSP table): two LFOs, an envelope follower (−60…0 dB after its gain read as 0…100 %), eight slots (source, target, amount); a slot moves its target as a hand on its knob would (the amount a share of the knob's travel, held inside it), applied before the engine sees the settings, so every target glides as its knob does. The plugin runs in 32-sample control steps from the start, so the output is the same for every block size (tested through each engine at blocks 1, 7, 333, 512; the LFOs move once a step completes, by a whole step: a phase summed per host block rounded differently, 3e−8 off after 16 000 samples); nothing routed is one call with the plain settings, bit for bit as before (tested). Editor: a MOD button in the footer (lit, with the count, while routes play) opens the panel over the lower view: LFO cards (the cycle playing with a dot, seven shapes drawn by `lfo_at`, SYNC and division, rate or division, phase), the envelope (its level, attack, release, gain), eight slots (source pill steps Off/LFO 1/LFO 2/ENV, target from a sheet of the plugin's targets, amount bar dragged across with a tick where it plays now); a modulated dial shows its reach as an arc and where it plays as a dot. Escape or × closes it; the routes keep playing. Mod's targets: rate, depth, spread, feedback, delay, manual, centre, mix, width, low and high cut, output, balance, inertia, detune (state 4, appended).

### 14. Mite Analyzer (Mite Utility dropped, 2026-12-30)

- **Mite Analyzer** (named Mite Meter until 2026-11-09, user: "rename it as analyzer"): loudness (R128 with history graph), true peak, spectrum, spectrogram, phase scope, correlation and stereo imager.
- **Mite Utility and an imager: dropped** (user, 2026-12-30): the DAW has the first, and the plugins have their own stereo controls.

**Mite Analyzer status (2026-11-09): v1 built** (`docs/design/analyzer-brief.md`; accent pewter). Pass-through; on the audio thread BS.1770 loudness (momentary, short-term, integrated, range) and 4× true peak, a history record every 100 ms, the raw L/R streams (`SpectrumTap`) for the editor. Editor: spectrum (8192 FFT, sum / mid-side / left-right, tilt, speed, peak hold, hover with note) over a spectrogram on the same axis (8 s, heat scale, drawn as one image), loudness panel (integrated vs target, M, S, LRA, TP, PLR, last minute), stereo panel (vectorscope, correlation, balance, correlation per band). Tested: −23 LUFS tone reads −23 ±0.3, true peak, a record per 100 ms, reset; mono vs out-of-phase lows per band; menus, HOLD, RESET; no allocation. 120 fps, 0.27 ms scene + 0.65 ms render a frame. Same day: 1520×900 (bigger than the others), larger text, the numbers held 250 ms and right-aligned (user: fonts small, numbers too fast and shaking). **Phase page (2026-11-21, user: "focus on phase analysis", picked "phase response of a chain"):** a SPECTRUM | PHASE switch in the footer (`page`, state 2 with `psmooth` and `pavg`). It measures what a chain does to live material, no test signal: the reference is the signal before the chain, either another Mite Analyzer before it (found through `mite_analyzer::INSTANCES`; streams lined up by write count, Δ = the running minimum of the reference's count minus ours over 2 s) or the new stereo sidechain input ("Reference"). `mite_dsp::transfer`: the delay by GCC-PHAT (65536 samples, averaged over about 1 s; fractional, signed, with polarity and a confidence), then H = Gxy/Gxx averaged over 75 %-overlapped Hann frames (16384, and 65536 below 180–360 Hz so a bass note's window lobe doesn't lend its phase to its neighbours), read at 600 points as the coherence-weighted mean of the bins' own H (the ratio of smoothed spectra let the loudest bin win and stepped between notes), coherence γ² from the smoothed spectra, group delay as the phase slope over at least 1/12 octave. Editor: magnitude, phase (wrapped ±180°, on top of the delay) and group delay (total, the delay dashed) on one frequency axis, every curve fading with its coherence; the chain delay (ms, samples), polarity, mean coherence and coherence across the band; the impulse response around the delay (min/max per column, the window from where it reaches 1 % of its peak). The instance before the chain finds the other lagging it and says it is the reference. Tested: delay 1234 → ±0.05, a fractional half sample, polarity, all-pass and low-pass phase within 3°, a 60 Hz high-pass's group delay within 6 % down to 20 Hz, unrelated noise finds nothing; through the plugin: a 256-sample inverted chain on the sidechain, a one-pole's phase at its corner, two registered instances 300 samples apart (each knows its role); no allocation with the sidechain. 120 fps at 2× DPI with the measurement live (worst interval 9.4 ms over 1657 frames). Untried in REAPER.

**Phase page: level dependence (2026-11-27, user: behind a gate "the time delay curve is still messy in lows"):** a gate, compressor, limiter or saturator has no one phase response, but on a drum loop its output fits one filter to γ² 0.98–0.99, so the page drew delays the chain does not have (a compressor: ±31 ms around 50 Hz; a limiter 9 ms). `mite_dsp::transfer::Transfer` also averages the frames louder and quieter than the running mean level apart: `TransferPoint::level_spread` = |H_loud − H_quiet| / |H|, and `level_noise`, the spread the measurement's own noise gives (each class's random error |H|·√((1−γ²)/(γ²·n)), its own coherence and averages). **The curves are never hidden** (a first cut faded phase and group delay out by a stricter coherence and the raw spread; on real chains with any hiss the quiet frames' noise read as level dependence and the page went blank; user: "why would you think that smartest way to handle this is to just hide"). Instead the phase and group delay are drawn over in the warning colour where the spread is 2–2.8× its noise or more (means over ±1/3 octave; gaps under 2/3 octave between clear marks closed), and the coherence strip shades there; the hover says so. Coherence fades all curves as before. Tested end to end (`tests/phase_level.rs`): behind Comp and Limit every delay off by over 3 ms is marked; a low shelf, clean or under hiss to γ² 0.85, is never marked. Not caught: a tail-cutting gate below the kick's pitch (its closed frames are so incoherent the noise hides the spread; only coherence fades it), and identical hits at one velocity. Time-variant chains that do not follow level (Mod, Tape wow, Double, Pitch, modulated tails) lose coherence instead.
**Phase page: polarity from the band (2026-11-27):** the correlation peak's sign alone read "Inverted" behind the user's kick chain (Mite Sat's two crossovers at 2× oversampling smear the impulse; its largest spike is negative, −0.40 against +0.2 around it, while the highs come out near 0°). Polarity is now the coherence-weighted mean of cos φ across 40 Hz–16 kHz (after the delay): Normal from +0.4, Inverted from −0.4, **Rotated** between (the phase turns across the band, crossovers and allpasses, so no one flip fixes it); the peak's sign only until the band is coherent. The user's kick chain reads 0.09 (Rotated), its gate alone 1.0 (`examples/chain_probe` in mite-plugin runs the installed plugins with a project's states). Tested: a Hilbert shift reads Rotated, a flip Inverted, a delay Normal. The kick chain's 44 ms in REAPER against 8.4 ms offline is still open (the gate alone reads its 6.65 ms in REAPER).

### 14b. Mite Tuner (2026-11-04)

- A big, precise chromatic tuner for guitar and bass (user: "simple tuner plugin for guitars. make
  it in a way it's big. keep the styling").

**Status (2026-11-04): built** (`docs/design/tuner-brief.md`; accent seafoam, new). The audio
passes untouched or muted; the editor finds the pitch every 20 ms with the McLeod pitch method
(`mite_dsp::pitch`, refined on a sinc-interpolated NSDF): within 0.2 cent on guitar strings, 0.5
cent on a bass's lowest (tested). A huge note with its arrows, a ±50-cent strip with a needle, a
six-second trace of the cents, the tuning's strings (nine tunings), A4 420…460 Hz, Mute.

### 14c. Mite Double (2026-11-04)

- A smart guitar doubler: "as close as possible to a real double take" (user).

**Status (2026-11-04): built** (`docs/design/double-brief.md`; accent rose, new). Each picked note
is heard (onset detector) and every double plays it again with its own timing, detune, level and
tone, the switch done in the gap before the note reaches the double so each attack arrives whole
(tested); the detune is a slow change of the reading that settles like a bent string; chorus, tone
and up to three doubles; the source and each double placed in a stereo field (pucks), a mono
correlation strip, TIMING and PITCH lanes showing every note's lag and cents. 2026-11-05 (user: "sounds actually ok … less distorted", "auto gain"): the readings by a 32-tap windowed sinc (the sliding detune no longer roughens the treble: 10 kHz junk −34 → −64 dB), equal-gain switch fades as long as there is room, auto gain from the settings (on by default; the doubles trimmed as a group so takes 2 and 3 add width, not level), mono bass (under 150 Hz the output is the source's lows on both sides, in phase: the user's "correlation issues" were the doubles' lows cancelling 5–6 dB at moments). 0.5–1.2 % of a core.

### 14d. Mite Console (tried and dropped, 2026-11-05)

A master-bus overview of every Mite plugin in the mix (a shared-memory bus all instances report
to, chains found from the signals, levels, each chain's share of the master, masking, a bus-wide
audition) was built the same day and dropped by the user ("drop this plugin it's too buggy"),
after its editor froze REAPER (a name-shortening loop that never ended on long track names). None
of it is in the code; the plugins report to nothing. The nih-plug fork keeps the track-info hook
it added (miteffects/nih-plug 75780dc), unused: MiteFX stays pinned to 2d0eca3.

### 14f. Mite Kit (built 2026-12-30)

Microphones of one source lined up in time, polarity and phase, against the overheads. An ordinary insert on every mic, first on its track; one ALIGN in any of them reads every mic's items, the whole song without playing it (REAPER, `mite_plugin::reaper`; in other hosts it listens to all while the song plays), and puts each in its place. The places are fixed and saved in each instance's state (not parameters). Engine `mite_dsp::align`, plugin `plugins/mite-kit`, decisions and numbers in `docs/design/kit-brief.md`. Named Mite Align until 2026-12-30 (the plugin IDs still are). Its Toms page cuts the toms to their own hits (engine `mite_dsp::strikes`): found by the same ALIGN, played by song position, with KEEP, LENGTH and DIPS dials and a click on a hit, all while the song plays. Mite Cut goes once the user is happy with it. Held back from the release until the user has heard it in REAPER.

### 14e. Mite Pitch (2026-11-05)

- A Melodyne-style note editor for monophonic takes (user: "let's implement our melodyne"): per
  note pitch, drift and vibrato, timing and length, formant and level. Audio comes in by transfer
  first, ARA 2 after (user decision); see `docs/design/pitch-brief.md`.

**Status (2026-11-05): slice 1, the engine** (`mite_dsp::melody`): the pitch every 5 ms (McLeod,
40 ms window), voicing gated relative to the take's loud level, notes cut at vibrato-smoothed
pitch steps and level dips, each note's centre and drift, pitch marks; TD-PSOLA resynthesis with
a time map, formant-resampled grains, per-note gain; unedited stretches pass the input exactly.
Tested on a synthetic sung line (notes found, centres within 5 cents; a 300-cent edit within 3
cents with the formants kept; drift 0 flat, 2 doubled; timing and length; formant ±3 st; level;
no clicks). On the user's real vocal stem (245 s, 44.1 kHz): 90 notes, analysis 1.9 s, a full
render 2.1 s (`examples/melody_render`). Not yet heard by the user. 

**Compared with Melodyne 5 (2026-12-20)**, run headless under wine on 20 s of the user's vocal and
overlaid on its editor: the pitch curves match almost exactly. Melodyne also gives the short pickup
and passing notes a blob of their own, so the shortest note is now 25 ms (it was 50 ms). Its long
thin lines after a phrase only link one blob to the next; the audio under them is silent.

**Slice 2, the plugin (2026-11-05)** (`plugins/mite-pitch`, accent blush): TRANSFER arms; the
next stretch the transport plays is recorded (mono) against the timeline into a buffer
allocated on arming (600 s max) and ends on stop or a jump; a worker writes the take to
`<data dir>/MiteFX/Pitch/<id>.f32`, analyses and renders it, and the audio thread plays the
render in the take's stretch of the timeline (5 ms crossfades at its ends; elsewhere, stopped or
bypassed, the input). State keeps the take's id, start, rate, length and edits (`take` field);
a reload reads the file back. An edit re-renders only its stretch (`melody::render_range` from
sync points before each note: identical to a full render, tested). Editor: note blobs on a
pitch grid (thickness = level), pitch curves, ghosts where sung, drag = pitch (semitones, Alt
free), double-click = centre, undo/redo, wheel scroll/zoom, playhead follow. Bypass is the
only parameter.

**Slice 3 (2026-11-05): the sound fixed, the tools.** User: pitch changes "sound horribly
broken", and note-by-note moves are not enough (Melodyne fine-tunes). Measured on the user's
vocal (`examples/melody_quality`: clarity, jitter, pitch error, resynthesis at no shift): output
grains were laid at tracker-pitch spacing unrelated to the marks, and marks jumped between
peaks: at no shift the resynthesis error was louder than the voice (−2.8 dB). Now marks follow
the waveform by normalised cross-correlation, grains are anchored on marks (after unvoiced audio
and at sync points), each grain's halves are the periods either side of its mark, and the next
output period is the marked period over the pitch ratio: no shift is 30 dB under the take,
pitch error after a shift ~1 cent (95 %: 5–7, was 21–32), clarity kept. The drift splits into
slow (two 220 ms averages: slides, sags) and modulation (vibrato): `NoteEdit::drift` scales the
slow part, `NoteEdit::modulation` (new, state index 6) the fast. Notes split and merge
(`Analysis::split/merge/set_bounds`; the state keeps the bounds). The key is found
(Krumhansl–Kessler). Editor: tools main (pitch / timing by first movement, edges = length,
double-click = onto the snap), vibrato, drift, formant, level (vertical drags, double-click =
as sung), split (click = split, click a seam = join); selection by click, Shift, Ctrl, box,
Ctrl+A; snap semitone / scale / free (Alt inverts, Shift fine, 1/10); key menu; Correct macro
(Centre: pull onto the snap by %, Drift: take slow drift out by %) on the selection or all;
undo/redo covers splits. Then: transitions (`NoteEdit::transition_ms`, state index 7: a
legato note's shift eases in from the note before's over that long; `melody::pitch_offset` is
the one function the resynthesis and the drawn curve share; transition tool) and a waveform lane
of the rendered take (peaks per 128 samples, each column at least 10 ms wide so pulses do not
notch it). The plugin's own transport (ruler click = cursor, drag = loop,
Space / play button, L), playing the take while the host is stopped. ARA 2 over CLAP built
(brief §1a, steps A1–A5): `crates/mite-ara` (generated bindings, document controller, instances,
test host), our nih-plug fork's CLAP hooks for extra factories and extensions (190d4dd), and
Mite Pitch bound to the host's document (clips without transfer, regions on the song timeline,
edits archived by the host, transport through the host). REAPER crashes in its own code over
CLAP (ARA over CLAP is now off by default); over VST3 (fork 965eb1b) it binds an editor
instance and a hidden playback instance and works (brief §1c, §1d).

**2026-11-06: consonants belong to notes.** A note carries the unpitched sound around it (a
leading consonant up to 350 ms, a final one up to 250 ms): the time map moves it with the note,
unstretched, and level edits reach it. On the user's vocal the energy outside any note fell from
6.7 % to 0.9 % (room tone, long breaths); the editor draws them as a faint lead-in and tail
(`examples/melody_gaps`). User confirmed ARA over VST3 works in REAPER (c61d2e1).

**2026-11-09 (user: "go with everything"):** (1) **Edits play at once under ARA:** the editor
instance shares its render through the document (`Document::share`, keyed by the modification's
state); the hidden player takes it instead of rendering the whole clip again (~2 s on a 4-minute
vocal); without it, the player re-renders only the notes whose edits changed. (2) **The whole
track:** the editor shows every clip on its track in its place on the song, the current one in the
accent, the others faint (notes, curves, waveform); a click edits another clip, the view, cursor
and loop staying on the song, each clip with its own undo; a clip's notes outside its region are
hidden; unedited clips need no render. (3) **Bars and beats:** the tempo map and bar signatures
from the ARA musical context (host content access, model thread) or, without ARA, the transport
(`grid::Grid`); the ruler counts bars and beats, a timing drag puts the note's start on the nearest
line (Alt or snap off: free). (4) The CLAP crash written up for Cockos:
`docs/design/reaper-clap-ara-report.md` (not posted: the user posts it).

**Fix 2026-11-09 (user: "I hear double vocals, one after the other"):** over ARA the player read
the clip's samples at the host's timeline positions: a 44.1 kHz vocal in a 48 kHz project played
8.8 % fast and sharp, running ahead of the untouched copy the user sends elsewhere. Regions are now
placed in the host's samples and read through a windowed sinc (`mite_dsp::resample::SincTable`)
when the rates differ; the editor's playhead converts too. Found by rendering in a private REAPER
(HOME and config in the scratchpad, `-new`, `__startup.lua`, render stem 41716) and correlating
with the stem: −0.006 in time before, 0.9997 after. `MITE_PITCH_DIAG=1` logs each instance's
in/out peaks to the ARA log.

**2026-11-09 (user: ruler at the bottom "a bit weird"; "make the timeline teleport if I click
wherever when not on a note"):** the ruler sits over the notes; a click off the notes (in the roll,
the lane, or another clip's empty stretch) puts the play cursor there (playing: the host jumps);
a drag still selects a box.

**Fix 2026-11-09 (user: "Ctrl+Z doesn't work, I have to type Ctrl+Y on my QWERTZ keyboard"; "if I
leave the plugin and come back it forgets its history"):** with Ctrl held, baseview names a key as
on a US keyboard (its xkb lookup is skipped then), so every plugin's Ctrl shortcuts followed key
positions, not labels. `mite_ui` now looks the letter and digit keys up in the X server's current
layout and group while Ctrl is down (`keymap::layout_char`, the UI thread's own x11rb connection,
XKB for the group). The editor's undo and redo, per take, move into `Session::history` when the
editor closes and come back when it opens (tested).

**2026-11-26 (user: "can we enhance our melodyne counterpart"; picked quality, detection errors,
timing macro + attack):** measured on the user's stems (`examples/melody_artifacts`: envelope,
air, consonants and seams; `examples/melody_notes`: readings note by note). (1) **Quality:** a
raised grain is two output periods long (two input periods overlapped 2 × ratio deep and their
tops averaged away: −2…−5 dB over 1.6–6 kHz at +3…+7 st; now air −0.9 dB at +7); sync points
only in gaps (one inside a legato note before jumped the grains: seams up to +7.9 dB); a short
gap (< 250 ms) between notes blends their pitch, level and formant. (2) **Detection:** octave
slips up to 60 ms fold back; a note holds one pitch (frames an octave, a fifth or an octave and a
fifth off its majority folded): notes with in-note jumps on the user's vocals 13 → 4, 16 → 9,
11 → 5, 6 → 2; no-shift resynthesis 31 → 41 dB under the take. **Reading tool (8)**, Melodyne's
note assignment: a note's reading moves to ±702/1200/1902/2400 cents, frames, marks and centre
following, the sound as sung kept (`Analysis::move_reading`/`set_fixes`, marks found again
through the note's voiced stretch only: 10 ms, each stretch's marks start on its own first frame
so a local pass equals a whole one); undo, plugin state and the ARA archive keep the fixes.
(3) **TIME** macro beside CENTRE and DRIFT (Quantize Time: note starts onto the beats, as fine
as the ruler shows, by its share; needs the song's tempo) and the **Attack tool (9)**
(`NoteEdit::attack`, state index 8: softer is a fade in over up to 300 ms from where the note's
sound begins, sharper lifts its onset up to +9 dB back over 60 ms; the envelope is drawn on the
note).

**Resynthesis faults fixed (2026-12-19, user: "often makes weird distortions"; Melodyne is the bar):** an edit that moves nothing (a millionth of a dB) must give the input back, and on KARLO VOX 3 % of 10 ms frames did not (within 10 dB of the input). Four faults: (1) at every edited note's onset after a consonant, the jump to the first pitch mark was skipped and left a hole up to a period and a frame long (−73 dB against −36 dB in: a click); now filled with the input there. (2) Grains were laid on whole output samples but read at the fractional grain centre, so every grain sat up to a sample off (a blur on the top, jitter on every period); now each output sample reads the input at its exact distance from the centre. (3) Past a voiced stretch's last mark (its frames can stay voiced a little longer) the nearest mark was behind, and its period was repeated (a 4 ms echo buzz); now a mark must be within 0.75 of a period, otherwise the input is copied as unvoiced sound. (4) Where two stretches' marks meet, two marks can lie a few samples apart; a grain half that short was a spike, so gaps under 0.35 of a period are not used for the grain halves. Pitch marks are fractional now (the correlation peak refined by a parabola). Result: the 99th percentile of frames went from −7.4 dB to exact (−120 dB) on KARLO VOX, and frames within 10 dB went from 67 to 3 on karlo lead 2. Seams over 1 dB after a ±3/±7 semitone shift went from 33 to 22 over both takes (`melody_artifacts` now counts them); consonants are untouched (−0.6 → 0.0 dB). Test: `an_edit_that_moves_nothing_gives_the_input_back_consonants_and_onsets_included`. Seen and left: a whole note on karlo lead 2 reads 1902 cents up (468 Hz). Its spectrum says it really is up there (156/312 Hz 14 dB down, the 4th and 5th harmonics of 156 Hz absent), so it is not folded.

**Readable pitch axis (2026-12-24, user: "too packed vertically", notes on the left not clear as in
Melodyne):** the view opens on at most 18 semitones (a row about 29 px) around what is sung in the
time shown, instead of the whole take's range; Ctrl+wheel zooms in pitch around the pointer (4 to 72
semitones, as REAPER's vertical zoom), Shift+wheel or the wheel over the piano scrolls, dragging the
piano scrolls, a double-click on it shows every note. The left side is a real piano with a name on
every key (out of the key: fainter), the pointed key tinted and the playing one lit; the row under
the pointer is tinted, each row's middle (in tune) is a dotted line, blobs grow with the rows, and
notes above or below the view leave a bar at that edge.

**2026-12-26: leveling inside Pitch** (user: Leveler cannot be added to a track that already has
Pitch; a track holds one ARA plug-in, and an ARA player replays the host's clip, not what the FX
before it made). `src/level.rs` runs Mite Leveler's engine (§19) on the clips: LEVEL beside the
waveform lane is Amount (0: off, the default, bit for bit as before), its name opens TARGET,
DETAIL and BREATHS. The gains come from the take as sung, not from the render: tuning never changes
them, a note's timing carries them along (`Curve::warped` through the `TimeMap`), the level tool
stays on top. The audio thread applies them (`Segment::gain`, a new curve glides in over 5 ms), so
a change renders no note: 15 ms to the audio thread on a 150 s take (`examples/level_bench.rs`).
The settings are the track's (whichever clip holds them), kept as `level` in each clip's state and
in a transferred take's, both optional; its undo steps are its own. The lane and the blobs'
thickness show the level that plays. No phrase edits by hand here (Leveler has them); a note's
level does that. Fixed with it: a note's edit still waiting for its render was lost when something
else on the track changed at the same moment.

**A track sounds from the first moment (2026-12-28,** user: "on first play, vocals are very quiet at
first and then they gain their volume"**).** Until a clip's notes were found, its track played
silence: 3 s of the first play after opening the user's project (measured in REAPER, one track
alone). Clips now play as sung, with their leveling, as soon as their audio is read
(`AraState::play_as_sung`), and turn to their render when it comes, what differs fading over 5 ms.
An edited note is therefore heard unedited for those first seconds. An offline render waits for
every clip instead (`Session::unsettled`, at most 60 s): it could start without the vocal.

### 16. Mite DeNoise. Rival: Acon Digital DeNoise

Spectral noise reduction (user, 2026-11-09: "the functionality of Acon Digital's DeNoise but
apply our design"; built without prompts, questions after). `docs/design/denoise-brief.md`.
Accent linen.

- A gate per frequency on an STFT (`mite_dsp::denoise`).
- The floor is learned (LEARN; saved with the session) or tracked (ADAPTIVE: minimum
  statistics with a per-bin lift, so it lands on a steady hum as on random noise).
- Threshold over the floor, tilted by emphasis; reduction over a 6 dB knee; attack, release and
  smoothing across frequencies; noise only; bypass at the same latency.
- The plot draws the denoiser's own spectra, floor, threshold (grips for threshold and tilt)
  and the reduction per frequency.

**Status (2026-11-09):** first version built. All tests pass, installed, 0.8 % CPU at 48 kHz,
120 fps. Not yet heard by the user; open questions in the brief §4.

### 15. Mite Rig (dropped, 2026-12-28)

A guitar and bass board with NAM captures and TONE3000, built 2026-11-11 and dropped by the user
("let's drop support for mite rig, that one is not needed"). The code is in the git history up to
this date, the briefs in `docs/design/rig-*.md`. Its NAM engine, `crates/mite-nam`, stays; no
plugin uses it.

Shared engines across the suite:
- **Filter bank:** EQ, Comp sidechain, Verb decay EQ, DeEss.
- **Dynamics cell:** Comp, Multiband, Gate, DeEss and EQ dynamic bands.
- **Spectral engine** (`mite-dsp::spectral`): EQ, Soothe and DeEss.
- **Modulation matrix:** Delay, Sat, Filter and Mod.
- **Loudness:** Limit, Analyzer, auto-gain everywhere.

---

### 17. Mite Tape. Rival: tape machine emulations (Kramer Master Tape, J37, Satin)

**Built 2026-11-26** (user: "how much sense does it have tape style of saturation and then tape
emulation in the same plugin… move tape emulation into separate plugin"). The deck built into Sat
the day before (`mite_dsp::tape`, sat-brief §1.4) as a plugin of its own: Sat keeps its Tape curve
per band (a model, like Tube); the machine is a print through a deck, used once on a bus or the
master, and its latency (164 samples at 48 kHz) and CPU (about 9 % of a core at 4×) are paid only
where it is wanted. Accent oxide (`color.accent.tape`, #C59587, checked against the ramp and the
semantics). Parameters: LEVEL (record level, −12…+24 dB; comes back off after the tape, so it moves
saturation, not volume), BIAS, SPEED (3¾, 7½, 15, 30 ips), EQ (NAB, CCIR), WOW, FLUTTER, HISS, MIX
against the latency-aligned dry, OUTPUT, Bypass (bypass and mix 0 null bit for bit; tested). The
machine runs at 4× (minimum-phase oversampling); the latency is constant and reported once.
Editor: the spectrum (input dim, output lit) with the deck's **response measured, not drawn**: pink
noise at −30 dBFS RMS through a machine set as the dials (no wow, flutter or hiss), its spectrum
against the input's, on a worker thread whenever speed, EQ, bias or level move (white noise was
mostly treble, which the slow speeds' record emphasis drove into the core: +9 dB of false bass).
Under it the deck from Sat (reels at the tape's speed, the transport's speed trace, the level going
into the tape against operating level and MOL, speed and EQ chips, five dials); IN/OUT meters;
MIX, OUTPUT and Bypass in the footer. **Auto gain (2026-11-26, state 2, user: "tape doesnt have auto gain"):** on by default (`migrate::v1_to_v2` turns it off in older sessions); `mite_dsp::output::LoudnessMatch` (shared, reusable): K-weighted loudness of the tape before its own gain against the latency-aligned input, metered as a running average of all sound heard settling into 3 s (only while the input sounds, so gaps and phrases don't move it), the gain gliding over 300 ms, ±12 dB; it applies to the tape's side of the mix only, so MIX blends equal loudness and Bypass compares fairly. Measured: LEVEL +18 dB is −3.6 dB without it, +24 dB under-biased −6.6 dB, −12 dB over-biased +1.3 dB; with it each within 0.01 dB, and the gain holds within 0.3 dB over hits and gaps (tested). Six factory presets. Not embeddable yet (no `core` split):

**Auto gain measured on the sound itself (2026-12-28, §2, `mite_dsp::auto_gain`):** the deck without its transport and hiss; 0.2 dB off on the user's music in the 8 s after the move (law: 0.8 on mixes, 1.6 on tracks). The law below stands until 2 s were heard.

**Auto gain from the settings (2026-12-19, user: "just implement same auto makeup that fabfilter has", after the loudness meter made a quiet section come out up to 6 dB louder after a loud one):** Saturn 2's law, as in Mite Sat: the deck's gain for a 1 kHz sine at −14 dBFS, given back. The deck is measured, not modelled (core, emphasis and heads all play a part): a table per speed and equaliser over record level (2 dB steps) and bias (5 points) at 48 kHz, built in since 2026-12-28 (`auto_gain.rs`, checked against the deck by a test; bless with `MITEFX_BLESS=1`), read by `dsp::auto_makeup_db`. Measured by the plugin on a thread, they crashed Windows hosts that unloaded it meanwhile (rule 15). A tone at the reference comes out within 0.01 dB at any setting; a quiet passage after a loud one is bit-identical to one played alone (tests). `mite_dsp::output::LoudnessMatch` is gone.
split it when a host wants to embed it.

### 18. Mite Cut. Rival: Strip Silence, REAPER Dynamic Split, Cubase Hitpoints, Beat Detective

**Started 2026-11-27** (user: "a professional plugin which detects hits on a track (let's focus on
drums) and with tuning options/parameters offers a user to have pre-cut silences … i dont want to
manually edit toms"). An ARA plugin (over VST3, the Mite Pitch pattern): it reads whole tracks,
so detection is offline (no lookahead limit, no latency), and plays each track back cut; the
project's items are never touched; the cut tracks also export as audio (WAV, aligned to the
source) for any DAW. It goes on several drum tracks and the user names each (Kick, Snare, Tom,
Hat, Cymbal; OH and Room are never cut nor compared): every track is judged against the others,
which is what level gates (Strip Silence and the rest) cannot do, as a tom mic hears the snare as
loudly as a soft tom. Plan: `~/.claude/plans/snappy-hugging-lemur-*.md`; slices: 1–2 engine (done),
3 the ARA plugin, 4 the editor (lanes, hit markers by confidence, overrides, audition what is
cut), 5 WAV export.

**Engine (`mite_dsp::hits`, slices 1–2, 2026-11-27):** candidates from a SuperFlux onset function,
each onset to the sample (the energy rise, then the first sample a linear predictor of what
sounded before cannot explain); each candidate fit, band by band, as this drum's learned sound
plus every compared track's learned bleed (each ±6 dB free), its *dominance* the share that is
this drum's; less up to 12 dB where another mic heard it first (a drum reaches its own close mic
first); the boundary −7 dB or a clear gap between −12 and −5. Alone (no track to compare) only
what is 30 dB under the loud hits is cut. Ends at the floor (a low percentile of the envelope)
plus a margin; regions with pre-roll, fades, hold, minimum gap and length, a floor gain; user
overrides (keep, remove, edges) win and survive re-detection. Measured on three synthetic kits
(every drum bleeding into every close mic with delay, duller tone and ±1.5 dB hit to hit,
undamped toms ringing into each other, the softest toms quieter than the snare's bleed): over
415 real hits on the kick, snare and tom mics, precision 0.981, 99.8 % of real hits sound, 97.8 %
found as hits of their own, onsets within 1.33 ms (`crates/mite-dsp/tests/hits.rs`; known misses
listed there). Detection 0.35 s for 5 × 42 s; a settings change 25 ms.

**Plugin (`plugins/mite-cut`, slice 3, 2026-11-27):** ARA over VST3 as Mite Pitch (CLAP ARA off
unless `MITE_CUT_CLAP_ARA`: REAPER's CLAP ARA crash). Every clip in the document is detected at
once, aligned on the song (a later clip padded in front, one rate together), in one run per
document that all its instances share (REAPER binds one per track and a hidden player each). A
track's role is the user's, kept in its clips' modification states (so the project keeps it),
or guessed from its name (`session::guess_role`: "Kick In", "Snare Top", "Floor Tom", "HH",
"OH L", "Room"; anything else Off, which passes). The playback renderer plays each region's clip
through its cut curve, silence elsewhere; an editor-only instance passes its input. A new cut
crossfades in over 10 ms; Bypass (the clip as it is) and Listen Removed (only what is cut) glide
over the same. First editor: the tracks, each role a chip (click: next, Shift: back), hits kept
of candidates. Tested in the test host with a five-track kit (`tests/ara.rs`): roles from names,
one detection for two instances, tom hits play exactly, the snare's bleed away from the toms is
silent, Off passes, a role set by hand survives the archive, no allocation while playing.

**Editor (slice 4, 2026-11-27):** the session's drum tracks as lanes on one timeline (1100×680).
Each lane: the track's waveform dim, lit where the cut keeps it (the curve that plays), a mark
at each hit (accent kept; amber where the detection is unsure, 25–75 %: the ones to check; a
dot where it is surely bleed; a bar over one set by hand); marks show once they are 4 px apart
or more. A click on a mark keeps or cuts that hit, a double-click puts it back as detected, a
double-click on the lane adds a hit there; the wheel zooms around the pointer, a drag pans, a
double-click on the ruler shows the whole song; the host's playhead runs across. Left: name
(click selects the track for the dials), role chip, hits kept and how many to check. Dials (the
selected track's, on the editor's own parameter host; they live with the track in the
document): SENS, BLEED, PRE, HOLD, ENDS (above the floor), FADE, FLOOR (−80 dB is −80 dB, not
−∞: honest). Footer: Listen Removed, Bypass, the help strip. A clip cut right on a hit keeps it
(onsets from frame 0; a region from a clip's first sample opens without a fade). Drawing costs
the same at 8 s and 4 min (`examples/snapshot.rs`, `MITE_CUT_SNAP_SECONDS`).

**Export (slice 5, 2026-11-27):** EXPORT in the header writes every cut track (roles that cut;
Off, OH and Room are unchanged, so not written) as it plays: one WAV a clip, named by its track
(numbered when a track has several clips), 32-bit float, mono, at the clip's rate, from its
first sample, with a broadcast-wave (`bext`) time reference at the clip's place on the song, so
hosts that read it (REAPER, Pro Tools, Cubase) place it there. Into `~/Music/Mite Cut/<date
time>/` (the home folder's `Mite Cut` without a Music folder); the header says where. No new
dependency: `session::write_wav` (ffprobe reads it: pcm_f32le, the time reference, the tags).
Not yet: MIDI of the hits (for drum replacement), offered.

**Alone (2026-11-27, user: "i cant remove silent snare bleeds from kick track, neither floor
neither sens does anything"):** with Mite Cut on the kick only, the kick was judged by level
alone, the boundary sat at keep-everything, so Sensitivity and Floor (no gaps left) did nothing.
Now a track with no other to compare is judged by its own sound: the share of what a candidate
adds (over the window just before it) that lies in the drum's own bands (those holding 30 % of
its loudest), boundary −6 dB, Sensitivity moving it ±12 dB. A kick mic alone keeps its kicks
(−0.3 dB) and drops the snare's bleed (−6.4 dB and under; 3 of 91 left over three kits); the
floor tom's bleed, kick-like, stays. The editor marks such a track "judged alone" and says so
in the header when only one track has the plugin.

**One score, one threshold (2026-11-27, user: "one visually obvious and even sonically kick
sample gets cleared before some bleed by tweaking sensitivity … this is not professional"):**
the decision had read a hit's *share* of the drum's sound alone, blind to its level, so a loud
kick landing in a ring could score under quiet bleed. Now each hit's score is how loud the
drum's own part of it is (level in the drum's band plus the dominance or, alone, the in-band
share) and Sensitivity is a threshold on it (±24 dB): it cuts strictly in that order, more
sensitivity never drops a hit nor silences what sounded (tested over 21 steps, alone and in
the kit). The automatic threshold: in the kit, where it best agrees with the dominance's verdict
(precision over the three kits 0.981 → 0.988, nothing more cut); alone, the widest gap in the
scores under the loud hits (kick mic alone: precision 1.000, the floor tom's bleed gone too).
The help names a hit's score and its distance to the threshold; amber is near it.

**On the user's own kick track (2026-11-27, user: "now it's shit again … algorithm is garbage"):**
tested on the real KICK IN track (36.8 s, `crates/mite-dsp/examples/hits_probe.rs`), not only
synthetic kits. With the score a band level over 43 ms, a kick peaking at −13 dBFS was cut
before one at −18 as the dial moved, and the dial did everything between 0.3 and 0.8. Now,
alone, the score is the hit's peak (what the waveform shows) less what lies outside the drum's
bands: on that track kept and cut follow the peaks at every setting, and the default sits mid
a wide plateau (all 52 kicks kept, every bleed cut, from 0.4 to 0.6). With tracks to compare it
stays the level in the drum's band (bleed peaks loud and broadband in a tom mic). The dial is
THRESH, dB from the automatic threshold (+ cuts more); alone, the threshold is drawn across
the waveform (scaled to the track's loudest peak), as a gate's. A hit's help: its peak, how much
of it is bleed, how far over or under the threshold.

**THRESH is the threshold itself (2026-11-27, user: "why would you limit fucking threshold to
-24"):** −100 to 0 dB, showing the threshold the hits are read with (alone a peak in dBFS):
untouched it follows the automatic one (AUTO under it), turned it is set by hand
(`Settings::threshold_db`, saved with the track), double-click: automatic again.

**One drum, several mics (2026-11-27, user: "kick in and kick sub so that they enhance each
other … also for snare top vs snare bot"):** each mic had been its own drum, so a kick in read
the sub's kick as bleed (on a test kit with both, the kick in cut every kick; the snare bottom,
every snare). Now tracks of one drum (`session::drum_of`: every kick track one kick, every
snare one snare, every hat one hat; toms and cymbals by name less the mic's words, "Tom 1 Top"
with "Tom 1 Bot") are not each other's bleed (`hits::detect_linked`), and `hits::link` decides
each hit on all of them together: kept if any mic keeps it (a hand's verdict wins), the same
stretch on every mic (the earliest start, the latest end), a mic that heard no onset there
given the hit too. Kick in + sub, snare top + bottom: every hit kept on both, precision 0.98 and
up, identical regions. A hit kept or cut by hand on one mic is on all of them (at the same song
time). The lane says "with Kick Sub".

### 19. Mite Leveler. Rival: clip gain by hand, Melodyne's levelling macro, Vocal Rider

**Started and built 2026-12-26** (user: "automatic clip gain function which I would use for vocals
mostly … in some existing plugin or make a brand new one"). A plugin of its own: Pitch works on
notes (not breaths, consonants, spoken word), Comp in real time and after the fact. An ARA plugin
(over VST3, the Mite Pitch pattern; CLAP ARA off unless `MITE_LEVELER_CLAP_ARA`): it reads the
whole take, so a phrase's gain never depends on what played before it, and there is no latency.
Accent coral. It goes before the compressor.

**Engine (`mite_dsp::leveler`):** `analyse` (no settings in it, 0.15 s for a 4-minute take): 10 ms
frames of K-weighted energy and periodicity, the take's floor and loud level, *words* (voiced
sound with its consonants; loud unpitched singing too; scraps far under the voice dropped),
*breaths*, the pause before each word. `plan` (about 5 ms): words closer than Detail's pause
(1 s … 40 ms, 200 ms at the middle) are one phrase; a phrase's loudness is its gated mean; its
gain is Amount of the way to the target, +18/−24 dB at most, a trim by hand on top. Rules: one
steady gain a phrase, moving only in the pauses; breaths and pauses are never raised; more Detail
only adds borders; the same audio, settings and edits always give the same gains; Amount 0 is the
take, bit for bit. The target is automatic (the loudness the track's voice already has, all its
clips together) until set by hand. Tuned on six real takes, not only made-up ones
(`examples/leveler_probe.rs`): the phrases' spread of 2–6 dB goes to 0 at Amount 100.

**Plugin (`plugins/mite-leveler`):** settings live with the track, edits (trims, splits, joins,
breath or voice) with the clip, in the ARA archive, at their place in the audio; an edit on one
half of an item split in the host lands on the other half too. A take is read once a process.
Overlapping items add up; stereo stays stereo (`mite_ara::AudioSource::side`, new; Cut and Pitch
still play the mono mix); an offline render waits for the first gains. An untouched clip does not
claim to be unchanged (`FactoryInfo::untouched_preserves`). Editor (1100×640): the waveform as it
plays with the take's outline and the gain line; each phrase's loudness before and after against
the target line, which drags; a phrase drags up and down, double-click is automatic, Alt-click
splits or joins, Ctrl-click tells breath from voice, Ctrl+Z undoes; dials TARGET, AMOUNT, DETAIL,
BREATHS. 1.2 ms a frame at 2× on a 4-minute take (`examples/drag_bench.rs`, `preview.rs`).
Not in it: a real-time mode for hosts without ARA. A track that has Mite Pitch levels there (§14e).

### 20. Mite Organ. Rival: B-3 emulations (Blue3, B-3X, VB3-II)

**The first instrument** (user, 2026-12-29: "would we be able to replicate famous hammond?"; the
name is ours, Hammond and Leslie are trademarks). Brief: `docs/design/organ-brief.md`, with what is
documented fact about the real organ and what is our estimate.

**Slice 1 built 2026-12-29, unheard:** `mite_dsp::organ` (computed, no samples) and
`plugins/mite-organ`: one manual, nine drawbars, percussion, V1–C3, click, leakage, swell; CC 11 and
CC 64; 11 presets. No audio input, so no bypass; notes in (`MIDI_INPUT`), which no plugin had before.
Measured: A4 440.0 Hz and every wheel within 2 cents of equal temperament, 3.0 dB a drawbar step,
no latency, 3.4 % of a core for eight keys with every drawbar out. `examples/render.rs` plays a tune through a preset into a WAV, with Mod's Rotary if asked.

**The model redone from sources, 2026-12-29** (user: "we should be more precise with this"): wheel
voltages, impedances and the 549 taper wires as measured on real consoles (`organ_data`), robbing
from that circuit, the vibrato line solved as its schematic (V1 ±11, V2 ±23, V3 ±34 cents), chorus by
the lifted return, percussion from its capacitor and tube. What is documented, measured, borrowed or
still an estimate is in the brief's table; click, leakage and percussion's level are the open ones.

**Slice 2 built 2026-12-29**, after the user heard slice 1 ("still low quality … its top end is not
good"): `mite_dsp::speaker`, a tube preamp and power stage into a rotating speaker made from the
measured responses of a real horn (`speaker_data`), on by default (`speaker`, `drive`; CC 1 switches
the speed). Matched against twelve recorded notes of a real organ: distortion, balance, and the
attack's top, which had been up to 49 dB short because our contacts closed over 1.5 ms (at the
default Click) instead of at once. 5 samples of latency (the oversampler).

**Slice 3 built 2026-12-30, unheard: the console.** A lower manual and 25 pedals on the same wheels
(MIDI channels 2 and 3), each manual through the scanner or past it, the pedals' own circuit from
the service manual, the factory's preset keys (notes 24–35 of a manual's channel), and the drawbars on
CC 12–20, 21–29, 33 and 35. A controller or preset key overrides a drawbar until its parameter moves
(`OrganEngine::drawn`; the audio thread cannot write parameters), and the editor shows where it
stands. The organ takes 4.7 % of a core with 11 keys on three keyboards. The test host's notes have
a channel now (`testing::Note`, gate `keys` + 128 a channel).

Next: the same speaker as an option in Mod. Held back from the release until the user is happy with it.

---

## 7. Shared UX system (Claude Design brief)

### 7.1 What we want to beat

FabFilter's strengths:
- Calm dark canvas and a big interactive display.
- Direct manipulation (drag nodes on the curve).
- Contextual floating controls near the selected node.
- Excellent motion and responsiveness.
- Consistency across the line.

**We go further on:**
- **Depth and light:** subtle glow on active curves, bloom on peaks, glass panels with real-time blur over the spectrum, and a spectrum with heat and gradient fills. All of it is GPU-rendered at the monitor refresh rate.
- **Information density without clutter:** progressive disclosure. The default view is minimal and power features slide in.
- **Motion with meaning:** easing that follows the DSP (gain-reduction needles with physical ballistics, band nodes that "breathe" with their dynamic gain).
- **Personalisation:** themes (dark, light, high-contrast and colour-blind-safe palettes), user accent colour, and UI scale from 50 % to 400 %, all vector-based.

### 7.2 Behaviour every plugin shares

- **Window:** freely resizable and aspect-aware, with a full-screen mode. Layout breakpoints at compact, standard and large sizes.
- **Header bar:**
  - Plugin logo and menu.
  - Preset browser: tags, search, favourites, preview-on-hover with audition.
  - Undo and redo; the UI undo history is separate from host automation.
  - A/B/C/D snapshots and copy between them.
  - Morph slider (where supported).
  - Help, settings and the oversampling or quality selector.
- **Footer bar:**
  - MIDI learn.
  - Latency readout.
  - Mix (global dry/wet) and output gain.
  - Auto-gain.
  - Delta, bypass and channel mode (Stereo, L, R, M, S).
- **Main display:** spectrum or graph with direct manipulation.
  - Double-click creates.
  - Drag moves; Shift gives fine control.
  - Alt-drag adjusts the secondary parameter.
  - Mouse wheel adjusts Q or width.
  - Right-click opens a context menu.
  - Multi-select, lasso and group-drag.
  - **Numeric entry on every dial (2026-12-28).** With the pointer over a dial, a digit, minus or decimal point (or comma) opens a small field on it; Enter or a click anywhere sets the value, Esc leaves it. The window offers each key as `UiEvent::Type` before `KeyDown`, and a dial that takes it says so (`mite_ui::typing`), so names being typed, shortcuts and the host's keys go on as before. A panel that covers dials keeps `Type` from them, as it does the wheel.
  - Every level meter has its figure under it (`InOut`, or `Readout`), every control has its line in the help strip, and no text is under 7.5 px at 1×.
- **Reduction meters (2026-12-26, user: "the gauge should only be tied to the compression level"; "indication of reduction on all meters"):** a gain-reduction display has its own dB scale, never the levels': `mite_ui::widgets::GrGauge`, 6, 12, 24 or 48 dB, or Auto, which fits only the reduction in view. Threshold and input level never move it, and a picked scale stays. Defaults: Comp 24, Gate 48, Limit 12, Multiband 12, DeEss 12 dB. Every reduction meter has dB numbers beside it (ticks alone on Multiband's narrowest cards) and a figure under it (`Readout`: the peak, held 1.5 s); IN and OUT have figures too. A lift counts from the foot. Level scales default to a fixed range as well (Comp and Gate 60, Limit 36 dB), and a picked one is never widened for a deeper threshold: its grip waits at the end of the scale. Both are view settings saved with the session, not parameters.
- **Floating band panel** next to the selected item, following FabFilter's pattern, with richer content.
- **Help overlay:** hover any control to see an explanation in the help strip (Nova's `NativeHelp` idea), plus a "?" mode that annotates the whole UI.
- **Accessibility:** full keyboard navigation and a visible focus ring. AccessKit names every control and reports its value. Colour-blind-safe band colours. Reduce-motion setting.
- **Touch-ready:** hit targets of 32 px or more at 100 % scale and no hover-only functionality, so AUv3/iPad is possible later.

### 7.3 Components to design (inventory)

**Controls and readouts:**
- Knob: standard, small and bipolar, with a modulation ring.
- Slider: horizontal and vertical.
- Toggle, segmented control and dropdown.
- Numeric field with drag and type entry.
- Meters: peak/RMS, gain-reduction, loudness and correlation.

**Main-display layers:**
- Spectrum: pre and post, sidechain and collision.
- Curve layer: total curve and per-band curves.
- Band node: states for idle, hover, selected, dynamic, solo, bypass and disabled.
- Piano-roll overlay with frequency-to-note lookup.
- Collision/masking overlay.
- Transfer-curve editor (Comp).
- Waveform history with a gain-reduction overlay (Limit, Comp, Gate, Shape).
- Spectrogram (Analyzer, DeEss, Soothe).

**Chrome and panels:**
- Header and footer bars.
- Floating band panel.
- Preset browser.
- Settings sheet.
- Help strip.
- Modulation matrix (shared).
- Multiband crossover bar.

### 7.4 Design status

**Mite Verb designed in-house on 2026-11-04** (`docs/design/verb-brief.md`, interaction.md "Mite Verb"), as Sat, Limit, Gate and Multiband: the decay curve over the spectra is the hero, the history shows the tail; the accent is ice.

**Mite Delay designed in-house on 2026-11-04** (`docs/design/delay-brief.md`, interaction.md "Mite Delay"): the echo plot is the hero (each tap's echoes as stems, left up and right down; the first echo's grip sets time and level, the second's the feedback), the loop EQ under it; the accent is orchid tint.

**Mite Sat designed in-house on 2026-10-26** (`docs/design/sat-brief.md`, interaction.md "Mite Sat"): user decision, no Claude Design pass. Shape's frame with the spectrum on top and a card per band; the transfer square is the hero of the card; the accent is crimson. **Measured against Saturn 2 (2026-11-24, `cargo xtask compare sat`, docs/compare/saturn-2.md; user: "replicate everything Saturn 2 has" became "how much do we have in quality"; full style library not wanted):** at matched distortion our Tube, Tape and Transformer were 15–50 dB harsher in the upper harmonics and there was no gentle range. Fixed (user picked replace + migrate): Tube one analytic off-centre tanh; Tape/Transformer narrower loops (reversible share 0.97/0.95, as AC bias); drive law −12 dB calibration, 0–60 dB, level kept above 24 dB (state 5, `migrate::v4_to_v5`; presets record their state and are lifted on load, `PresetLibrary::with_state`). Soft unchanged (measured purer than Gentle Saturation). Feedback built 2026-11-24 (state 6, per band amount + frequency, never runs away). 16× oversampling, 4× default (state 7). Minimum Phase = low latency (minimum-phase oversampling, 5 smp at 4×; mix 0 / neutral match level not phase above ~10 kHz there — a user-chosen exception to the null rule; Linear Phase still nulls). Drawn harmonics (model Harmonic, drag the bars) and Punch / Body (transient / sustain drive) built (state 8). If models are added, a family row + variant row picker. **Tape machine (2026-11-25, state 9):** one deck after the band sum (`mite_dsp::tape`, sat-brief §1.4): record level around a Jiles–Atherton core, NAB/CCIR record and playback EQ with record-loss compensation, bias (loop and treble), the head's gap and spacing loss and bump per speed (3.75–30 ips), hiss at the deck's real level, one transport for wow and flutter; a TAPE panel over the cards with reels, a speed trace and a tape-level meter. +164 samples of latency at 48 kHz, 8.9 % of a core at 4×. **Moved out 2026-11-26 into Mite Tape (§6.17):** the deck, its panel and the TAPE button are gone from Sat; the eight `tape_*` parameters stay (frozen ids), hidden from the host and doing nothing, so saved sessions load and save back unchanged but no longer run a deck.

**Pass 5 (Mite Shape) received and built on 2026-10-25.** Design's answers (canvas note `shapeAnswers`): the history is the hero (levels on top, the signed gain under its own 0 dB line, attack solid and sustain light, a tick per hit); one card per band, always visible, the selected one wide with six dials; every band in the plugin accent with its number (the ramp keeps meaning stereo placement); one band is the same screen with a 36 px rail and ghost grips, which grows to 80 px when a crossover is made; the Shape accent moved from blush to leaf (`#6BA208`), far from both gainUp and gr.

**Mite Shape brief written on 2026-10-25** (`docs/design/shape-brief.md`): single-band and multiband (up to 5 bands, 4 crossovers, made and removed by pulling on the spectrum, no band-count control), the main view (history with the signed shaping gain, spectrum with the crossover bar, the EQ's transient scope per band), band panel, solo and mute, detector and stereo, a later clip stage, compact, and a band-colour rule that doesn't break the EQ's colour = stereo placement. The crossover bar is designed once, for Shape and Mite Multiband. Shape moves ahead of its Phase 4 slot for design only; it reuses the EQ's `ShapeDetector`.

**Mite Comp brief sent on 2026-10-22** (`docs/design/comp-brief.md`): the main view (history and transfer curve), creating stages by pulling the curve, the stage panel, Character, Smart, sidechain EQ, stereo link, compact, and a new upward-gain colour token.

**Second pass received on 2026-10-14.** All EQ screens are delivered (12 states × dark, light and colour-blind themes, plus a compact layout), as are the shared components. A short third pass covers accent and token clean-up; see `docs/design/third-pass-brief.md`.

**First pass received on 2026-10-14.** The canvas is https://claude.ai/artifact/W6i7s8rA3Q81U43ruRusH5, with a snapshot and review in `docs/design/README.md`.

What it settles:
- **Brand:** `miteFX`, monoline mite mark, per-plugin accent and glyph.
- **Font:** Manrope only, with tabular readouts.
- **Base:** near-black blue-grey neutrals with glass panels and glow.
- **Knob:** tick-scale dial.
- **EQ layout:** header, display, help strip, footer.
- **Band panel:** glass, floats above or below the node.

`docs/design/tokens.json` is the source for `mite-ui::tokens`. Open items for the second pass (colour collisions, contrast, missing screens, `interaction.md`) are listed in the README's review section. The brief sent to Design is `docs/design/second-pass-brief.md`.

### 7.5 Deliverables expected from Claude Design (into `docs/design/`)

1. **`tokens.json`:** colour, with full dark and light palettes, the band colour ramp, and semantic colours (gain-reduction, sidechain, collision); typography; spacing; radii; elevation and glow; blur; motion durations and easings. We translate this 1:1 into `mite-ui::tokens`.
2. **`mockups/*.html`:** Mite EQ screens (empty, 3 bands, dynamic band, linear-phase, collision view, preset browser, compact size, light theme), plus a component sheet.
3. **`interaction.md`:** gestures, states and transitions for every component, including timings.
4. **Brand:** suite name and logo direction, per-plugin glyph, and the accent rule (each plugin gets one accent hue on the shared neutral base).

Technical constraints for Design:
- Everything must be renderable as vector paths plus gradients plus blur/glow shader passes. Raster images are allowed only for subtle noise textures.
- Fonts must be OFL-licensed (we embed them). Chosen: Manrope.
- Animations must be describable as property tweens with easing curves.

---

## 8. Mite EQ: full specification (MVP)

### 8.1 Bands

- **Up to 24 bands.** Each band has: `enabled`, `type`, `freq` (10 Hz–30 kHz), `gain` (±30 dB), `q` (0.025–40), `slope`, `stereo` (Stereo/L/R/M/S), `solo`.

- **Band types:**
  - Bell
  - Low Shelf / High Shelf (variants: the shelf's Q runs from gentle, Baxandall-like, at low Q to vintage-style overshoot at high Q; no separate variant types)
  - Low Cut / High Cut
  - Notch
  - Band Pass
  - Tilt Shelf
  - Flat Tilt **(done 2026-10-16:** one straight slope across the whole range through the pivot, gain / 5.8 dB per octave, from nine first-order pole/zero pairs spread evenly in log frequency; within 0.3 dB of the line from 20 Hz to 20 kHz, tested; first-order matched sections are now matched at their own corner, between zero and pole, instead of the band frequency, which only changes the flat tilt's pairs: its IIR alone went from 3.0 to 0.25 dB worst at 44.1 kHz, and Zero Latency's correction takes it to 0.000 dB)
  - **All-Pass / Phase Rotate** **(done 2026-10-16:** second order at the frequency and Q; the digital section mirrors its denominator, so the level is exactly 1 and only the phase turns, −180° at the frequency, tested; Natural Phase follows the analog phase; Linear Phase, being zero phase, leaves it without effect, and the help strip says so; solo plays its band-pass region)
- **Slopes (cuts and shelves):** 6, 12, 18, 24, 30, 36, 48, 72 and 96 dB/oct, plus **Brickwall** (linear-phase modes only). **Brickwall done (2026-10-16):** the last slope choice; Linear Phase builds it as a vertical edge (a raised cosine over 1/24 octave down to −150 dB; tested: a tone a third of an octave past the corner is more than 60 dB down, a tone just inside passes within 0.1 dB); Zero and Natural Phase play 96 dB/oct for it, the plot draws whichever plays, and the help strip says so.

**Dynamic EQ (per band):**
- Parameters: `dyn_range` (±30 dB), `threshold` (or auto), `attack`, `release`, `ratio`/knee.
- Detection: band-internal, external sidechain, or another band.
- Direction: by the range's sign (pull up: the band rises when loud; down: it ducks). No below-threshold mode (tried and dropped 2026-10-16).
- **Transient/sustain focus** (beyond).

**Spectral dynamics (per band):** works per FFT bin inside the band, for surgical, dynamic resonance taming. The threshold is a fixed level or relative to each frequency's surroundings (soothe-style).

**Character (global):** Clean, Subtle and Warm. The coloured modes add oversampled saturation.

### 8.2 Processing modes

| Mode | Latency | Implementation |
|---|---|---|
| **Zero Latency** | 0 | Matched-magnitude IIR plus a minimum-phase magnitude correction FIR (no delay): the analog magnitude up to Nyquist |
| **Natural Phase** | 1.6 ms at 48 kHz (75 samples, scaled with the sample rate) | Matched IIR sections plus a 256-tap correction FIR (analog ÷ digital, complex, per 2×2 L/R matrix) peaking 11 taps in, fitted by weighted least squares (minimax-reweighted) up to 20 kHz and left free above, so magnitude and phase follow the analog prototypes across the audible band with 0.25 ms of pre-ringing at most |
| **Linear Phase** (Low / Medium / High / Max) | 13.3, 24.0, 88.0 or 173.3 ms at 48 kHz (1024, 2048, 8192 or 16384-tap FIR, scaled with the sample rate, plus one 128-sample block) | Uniformly partitioned FFT convolution (f64, 2×2 kernel matrix for L/R/M/S); kernel designed on a worker thread from the analog magnitude (Tukey window, 30 % cosine ends, target pre-compensated in four passes); crossfaded swap |

Mode switches are click-free. Dynamic bands in linear-phase mode use the Pro-Q approach: linear-phase static filtering, with dynamic gain applied through parallel filtering, latency-aligned.

### 8.3 Analyzer

- Pre, post and sidechain spectra. FFT size is 1k–32k with selectable range, speed (ballistics) and tilt (0, 3 or 4.5 dB/oct).
- **Spectrum grab:** hover the spectrum to see peaks; drag a peak to create a band there. **Done (2026-10-16)**, see Phase 1 slice 5.
- **Collision detection** against the sidechain or other MiteFX EQ instances (a shared-memory instance registry). The masking map highlights conflicting regions.
- **Carve suggestions** (from design pass 2): **Carve** on this instance, **Carve on <other>**, or **Ignore**. "Carve on <other>" writes to the other instance, so the instance registry needs a command channel as well as spectrum sharing.
- **Preset audition on hover:** crossfades into the hovered preset's state on the live signal without touching undo or the host's parameters, and reverts when the pointer leaves.
- **EQ Match:** match the spectrum to a reference (sidechain or an imported file) with smoothing and band-count limits.
- Piano-roll strip that snaps bands to notes.
- Auto-gain: gain compensation from loudness, not peak.

### 8.4 Global parameters

| ID | Meaning |
|---|---|
| `mode` | processing mode |
| `lp_res` | linear-phase resolution |
| `character` | character mode |
| `out_gain` | output gain |
| `out_pan` | output pan |
| `mix` | global dry/wet |
| `auto_gain` | loudness-based gain compensation |
| `delta` | Delta listen |
| `bypass` | bypass |

**Status (2026-10-16):** `out_gain`, `out_pan`, `mix`, `auto_gain`, `delta`, `bypass`, `mode` and `lp_res` exist (plus per-band `bNN_solo`); `character` follows with its slice; `morph` was dropped (snapshots switch, they do not blend). `gain_scale` was built and removed again (2026-10-16): not worth a control.

**Per-band ID scheme:** `b{NN}_{param}` (for example `b03_freq`, `b03_dyn_range`). All 24 bands are pre-declared, because hosts need static parameter lists. IDs are frozen once released (rule 5.5).

### 8.5 Performance targets (48 kHz, 128-sample buffer, one modern x64 core)

| Configuration | Target |
|---|---|
| 8 static bands, Zero Latency | < 0.5 % CPU |
| 8 dynamic bands, Zero Latency | < 1.5 % CPU |
| 24 bands, Linear Phase High | < 3 % CPU |
| 8 spectral bands (relative) | < 1.5 % CPU (measured 1.14 %) |
| GUI open at 120 fps, 4k-wide spectrum | < 1 ms GPU frame time, < 3 % CPU (2026-10-22, 2560×1520 with bloom and glass: 1.6–2.4 ms including the CPU–GPU round trip; not yet met) |

### 8.6 Acceptance

- Measured magnitude matches the analog prototype within 0.1 dB up to 20 kHz at 44.1 kHz (Zero Latency).
- Linear-phase group delay is flat within 0.01 samples.
- Automation of every parameter and snapshot switches are click-free (ramp tests).
- State round-trips across versions.
- The plugin passes `clap-validator`, `pluginval` (strictness 10) and `auval`.
- The plugin loads and saves correctly in Reaper, Bitwig, Ableton Live, Logic, FL Studio, Cubase and Nova on the relevant OSes.

---

## 9. Roadmap

### Phase 0: Foundation

- Cargo workspace and the crate skeletons from §3.
- CI on Windows, macOS and Linux.
- `cargo xtask bundle|install|validate`.
- **Mite Gain:** a hello-world plugin through `mite-plugin`. It has one param, state, latency reporting and a Vello UI with one knob and a meter.

**Exit criteria:**
- CLAP, VST3 and AU bundles pass the validators in CI.
- The plugin loads in Reaper and Bitwig on all three OSes.
- `assert_no_alloc` is active in debug and CI builds.

**Status (2026-10-14):**

Done and verified on Linux:
- **Workspace:** the workspace and its crates; Mite Gain with a golden parameter manifest; `cargo xtask bundle|install|validate`.
- **Validators:** clap-validator passes every applicable test (34 of 34), and pluginval passes at strictness 10, in both debug and release builds.
- **Real host:** the editor opens and draws inside Reaper (checked by capturing its window).
- **Fixes along the way:**
  - **Windows were never shown.** Fixed by calling `show()` after creating them.
  - **Presentation:** frames go straight from the GPU to the window (wgpu surface, mailbox mode, synced to the display without blocking). Measured inside Reaper: 0.8 ms per frame for the full EQ at 2560×1520. A softbuffer CPU path remains only as a fallback when no GPU surface can be created. An earlier diagnosis that Vulkan could not present into host child windows under XWayland was wrong: the windows were simply never shown or redrawn.
  - **baseview's Present-extension redraw pacing never fires inside Reaper.** Frames are now driven by our own 60 Hz UI timer.
- **nih-plug fork:** we pin the fork `miteffects/nih-plug`, branch `mitefx`, which fixes two CLAP state bugs:
  - the untrusted state length could abort the host;
  - parameter values were not rescanned after a state load.
- **Design:** third-pass tokens (`mitefx-tokens/3`) and `docs/design/interaction.md` are wired in.

**Platforms by choice (2026-12-28, user: "not every build needs to be for building executable on each platform"):** a push is checked on Linux only; Windows and macOS checks, and the public downloads, are started by hand for the platforms chosen (README, "Releases"). macOS is always a release of its own, after the Windows and Linux one (2026-12-29): GitHub often has no Mac, and waiting for one held up the others. CI runs: tests, clippy, bundles, clap-validator and pluginval strictness 10 (GUI tests skipped: hosted runners have no GPU). Since 2026-10-22 it bundles and validates every plugin (Mite Gain and Mite EQ), not only Mite Gain.

Open:
- AU via clap-wrapper.
- Bitwig and Ableton, and macOS and Windows hosts.
- The WGSL bloom pass. **Done (2026-10-22)**, see Phase 1 slice 9.
- Exact log parameter ranges.
- Offering the two nih-plug fixes upstream.

### Phase 1: Mite EQ (MVP)

**Status (2026-10-14), slice 1 done:**
- **Filters and engine:**
  - Zero-latency matched filters (`mite-dsp::filter`, `mite-dsp::eq`): Bell, Low/High Shelf, Low/High Cut at 6–96 dB/oct, Notch, Band Pass and Tilt.
  - Cuts are designed as inverted boosts, so boost and cut are exact mirror images.
  - 24 bands with click-free smoothing; type, slope and on/off changes crossfade; disabled bands are bit-exact.
- **Analyzer:** `realfft`, 1/12-octave smoothing, 4.5 dB/oct tilt.
- **Display range (2026-10-22, as FabFilter's):** the plot's dB scale is ±3, ±6, ±12 or ±30 (labels at the range; the plot's edge at 1.5 ×), or Auto (the default): it keeps ±12 and widens to ±30 when a band's gain, or gain plus dynamic range, would leave the plot. A pill at the top of the scale shows the range (an A while Auto chooses) and opens the list; the wheel over the scale steps; double-click returns to Auto. The scale glides (log easing, 120 ms); the grid and labels are the target range's round numbers. A picked range is saved with the state (`display_range`; Auto writes nothing, so older states read as Auto). Shared: `mite_ui::widgets::RangePicker`. Mite Comp uses it for the history's level range (24/36/48/60 dB or Auto, which fits the music's quiet tenth and the deepest stage's line; the GR scale zooms with it).
- **Parameters:** 145 frozen IDs (`b01_freq` …) checked against a golden manifest.
- **Editor**, per the mockup:
  - spectrum, curves and nodes;
  - glass band panel;
  - add, drag, Shift-fine, Alt or wheel for Q, reset and delete.
- **Validation:** clap-validator and pluginval (strictness 10) pass, debug and release. Draws in Reaper.

**Measured accuracy** of the analog match:
- Bells up to the mid range: within 0.01–0.1 dB.
- Cuts: exact slopes.
- Bands near Nyquist: the matched IIR alone was worse than this line used to say (measured 2026-10-16 with `mite-dsp/examples/nyquist_error`, up to 20 kHz at 44.1 kHz where the prototype is within 24 dB of unity): bells up to 1.3 dB, cuts up to 8 dB, notches up to 7 dB, and resonant shelves (Q 8) up to 26 dB off; wide bells at 1–2 kHz already 0.25–0.5 dB, because their skirts reach Nyquist. **Done (2026-10-16): Zero Latency correction** (`mite-dsp::min_phase`). The worker designs, for the bands' static settings, the residual analog/digital in magnitude per channel (and per mid/side for mid/side bands), and turns it into a **minimum-phase FIR** (real cepstrum, folded; no delay, so Zero Latency stays zero, tested causal from the first sample). It uses the shortest of 64/128/256/512 taps (× the rate ratio) that brings the response within 0.05 dB of the analog curve where it is audible; the median setting needs 64. Stopbands (analog below −40 to −60 dB) are left alone; corrections go up to ±30 dB. Result: every type within 0.05 dB up to 20 kHz at 44.1 kHz, except high shelves at Q 8 within about 1.5 kHz of 20 kHz (4 of 112 test settings, at most 0.48 dB). It corrects the magnitude only: the phase stays minimum phase, a few degrees off the prototype in the mids and about 15° near Nyquist (as before; Natural Phase matches the phase, tested). A new correction crossfades in over 20 ms (`CorrectionFilter`, direct-form FIRs in eight lanes, allocation-free; tested click-free while a high bell is automated). The plot now draws every band's analog curve up to 30 kHz in every mode, which is what each mode plays. CPU (`bench_dyn`): 8 static bands 0.39 % (0.30 % without), 8 dynamic 0.86 %, the worst case (8 resonant shelves near Nyquist, 512 taps) 0.84 %. **Phase shaped (2026-10-25):** the magnitude above 20 kHz is free, so the correction shapes it (eight raised-cosine bumps from 20 kHz to Nyquist, fitted by least squares to the phase still missing below 20 kHz, Lawson-reweighted; up to three zeros at Nyquist, half a sample of delay each, their droop made up below 20 kHz) to pull the minimum phase towards the analog phase. Of every fit whose kernel holds the magnitude within 0.05 dB (the plain magnitude fit among them), the shortest within 2.5° of the best phase is used, preferring one within 0.01 dB: longer kernels cost more to run for a difference nobody hears. Designed on a 4096-point grid (× the rate ratio). At 44.1 kHz: a 16 kHz bell 21° → 7° off, a 10 kHz bell 17° → 5°, a 12 kHz 24 dB/oct cut 178° → 128° (Pro-Q 4: 17°, 22°, 164°), magnitude unchanged; low bands keep their short plain kernels. A 96 dB/oct cut at 15 kHz stays about 180° off: its analog prototype has 0.17 ms more group delay than 2 kHz of free band can give a minimum-phase filter (Pro-Q 4 gets 110° by leaving its magnitude 28 dB off). Design 2.5–4 ms (5 ms for a steep cut). **The filter is partitioned (2026-10-25):** the first 64 taps (× the rate ratio) run in direct form, the rest as a uniformly partitioned FFT convolution of 64-sample blocks, whose one block of latency is exactly where those taps start, so the sum is the whole kernel with no delay; tested against direct convolution at host blocks of 1, 7, 64 and 333 samples, through a crossfade. The transforms run only while a kernel has a tail (the last blocks are kept as they were and rebuild the delay line when one arrives), the mid/side streams only while a kernel has a mid/side stage, and a kernel with nothing to correct passes the audio while only the history follows it. Worst case 0.46 % (was 0.72 %).

**Next slices:**
1. Dynamic EQ. **Done (2026-10-14):** band-internal detection, above-threshold, range/threshold/attack/release/ratio per band; 8 dynamic bands measured at 0.62 % of a core worst case (`examples/bench_dyn`). **Sidechain and other-band detection done (2026-10-16):** each band's `dsrc` (Own, Sidechain, Band 1–24). The plugin has a sidechain input (stereo, mono with mono), silent when unconnected. A band detecting from the sidechain hears its own region of it (`BandProcessor::process_detecting`); in Linear Phase the sidechain is delayed by the kernel's latency, because the bands' dynamics run after the kernel there (tested: the duck lands where the output shows the key, in both modes; it lands 45 ms early without the delay). A band detecting from another band listens through that band's region (frequency, Q, type) of the signal it processes (`set_detect_region`, set each block; tested: a 1 kHz band listening at 8 kHz ignores its own 1 kHz and ducks on 8 kHz content). Spectral bands keep their own detection. Panel (plain compressor only): a source dropdown right of the dials (Own, Sidechain and the other bands that are on; the dropdown now shows a subset of its choices and shortens rows when a list would not fit). A below-threshold (expander) direction was built and removed again (2026-10-16): pulling the range up already makes a band rise when loud, and the expander added nothing worth its confusion. **Open:** transient/sustain focus. **UX (2026-10-15):** no "Dynamic" switch. A band becomes dynamic by pulling: the two ghost grips above/below a selected node (above = band rises, below = band dips), or the hidden ring around the panel's gain dial (right/left). Back to zero or a double-click makes it static. Nothing on the plot steps (2026-10-16): the band's compressor curve (threshold, ratio, range, transient amounts) eases towards its settings with a 20 ms time constant (`eq::CURVE_SMOOTH_MS`, shared with the spectral stage), so dragging the range glides the gain (tested: −6 → −12 dB in steps under 0.6 dB, where it jumped 6 dB before); and the editor follows the live dynamic and spectral gains and the detected level through two eased stages (12 ms each), so the curve moves at the frame rate even when the host's blocks are 20 ms apart, and its speed changes smoothly too (one stage restarted a ramp at every block). **The range is a depth (2026-10-16):** the compressor curve runs from 0 at the threshold (6 dB soft knee) to the whole range once the level is 6 dB past the threshold after the ratio (`eq::FULL_RANGE_DB`), eased into it at the top (no corner); before, the movement was overshoot × (1 − 1/ratio) capped at the range, so pulling the range past what the signal reached did nothing. The ratio now sets how quickly the band gets there (tested: every range from 3 to 24 dB reached, monotone, no corner). The spectral compressor uses the same curve. CPU for 8 dynamic bands in `bench_dyn` rose to 0.77 % because they now move their whole range. The range end is a draggable grip on the plot. Gain plus range is clamped to the gain dial's ±30 dB (UI and DSP, `GAIN_LIMIT_DB`), so the ring never goes past its ends. Two modes, picked by icon buttons beside the panel's scope. **Compressor** (threshold, attack, release, ratio): the scope plots movement against level on a fixed square-root scale (±30 dB at the edges), with a live dot, and works as an XY pad (sideways = threshold, vertical = range). **Transient shaper** (attack and sustain amounts, ±12 dB each, own parameters independent of the range): moves by shape whatever the level. The ring and plot grips are compressor controls; on a transient band they only show the live motion. A hit (fast envelope 3 dB ahead of a slow one, the slow one following the fast; it re-arms under 1.5 dB, 2026-10-25, §6.10) starts the attack phase, which lasts exactly the transient time. Through the attack phase the band follows the hit: the attack weight rises with the hit's sharpness (fast-over-slow lead, full at 12 dB, eased) and holds its peak, so sharp hits get the whole attack amount and soft ones a share (tested). Gain = attack·w + sustain·(1 − w) with w in 0…1, so it always lies between the two amounts (tested: no louder spot when both cut); around the mark the band crossfades to sustain along a logistic S curve (curl 8, rescaled to run exactly 1 → 0) whose width is the per-band Transition (0–200 % of the transient time, default 100 %, never under 1.5 ms; tested click-free; shaded on the scope; 0.25 ms into a new hit, tested click-free with the amounts 24 dB apart), and sustain is a flat shelf over everything until the next hit, held notes included. Gated below −80 dBFS. The scope runs a synthetic hit through the band's own `ShapeDetector` (shared with the DSP, eased smoothstep response) and draws it as it comes in and as it leaves, on a square-root time axis; dragging the attack part sets the attack amount, the tail sets sustain. A line marks where attack hands over to sustain: the per-band transient time (5–200 ms, default 25 ms), which scales every detector time except the 0.5 ms attacks. Drag the line sideways, or use the TIME dial. The analyzer threshold bar was tried and removed. No numeric "gain now" readout and no explanatory words in the controls. Attack (0.5–200 ms) and release (10 ms–2.5 s) show readable values and move continuously; their dials have their own feel (`DialCurve`, separate from host normalisation), with attack 10–50 ms and release 100–300 ms taking 45 % of the travel each. Analyzer: 1/6-octave raised-cosine smoothing across frequency (Catmull-Rom in dB where bins are sparser than the display, then a light dB rounding pass so dips stay round), eased rise (60 ms) and fall (300 ms), drawn as a Catmull-Rom curve. The panel docks away from the edited band and grows into the plot, so the core row never moves under the pointer.
2. Natural phase and linear phase (partitioned FFT convolution). **Linear Phase done (2026-10-15):** `mite-dsp::conv` (uniformly partitioned overlap-save convolution, f64, Shared/Diagonal/Matrix kernel layouts, raised-cosine kernel crossfade, allocation-free, non-finite input silenced) and `mite-dsp::linear_phase` (zero-phase analog magnitude per bin as a 2×2 L/R matrix per band, Blackman-windowed, exactly symmetric about len/2). `mite-core::handover` (worker → audio `Handover<T>` with audio-side retire; `triple_buffer` for settings snapshots). Engine: a designer thread per instance (polls every 2 ms), `mode`/`lp_res` global params, latency = block + len/2 reported in `initialize` and signalled on change; mode/resolution changes fade out 10 ms, wait muted for the new kernel and for its delay line to fill, then fade in. Dynamic bands in Linear Phase: static curve in the kernel, dynamic movement as a gain-only IIR after it (their detector sees the band's own static gain, unlike Zero Latency). Tests: pure-delay null (< 1e-7), impulse symmetric about the reported latency, magnitude matches Zero Latency within 0.05 dB, click-free switches both ways and kernel updates, allocation guard over 2400 blocks of switches and swaps. CPU (`examples/bench_lp`, 24 bands): 0.30 % at High, 1.06 % at Max with a mid/side band. **Natural Phase done (2026-10-15):** `mite-dsp::natural_phase` designs the correction analog·digital⁻¹ per bin as complex 2×2 matrices (easing to identity where the digital determinant falls from 1e-6 to 1e-8, a cut's stopband; entries capped at ±12 dB), centred on a 128-sample delay, Blackman-windowed to 256 taps; it runs after the zero-latency IIR chain in its own 64-sample-block convolver. Dynamic bands move in the IIR chain; the correction follows their static settings. Measured: within 0.1 dB and 2° of the analog magnitude and phase up to 20 kHz at 44.1 kHz (closes the §8.6 near-Nyquist gap in this mode); pure-delay null; click-free switches through all modes. CPU 0.69 % for 24 bands. **Open:** the dynamic part in Linear Phase is minimum phase (Pro-Q's approach), and its detector offset. **Redesigned (2026-10-25, Pro-Q 4 parity):** Natural Phase's correction is a weighted least-squares fit (relative error, Lawson-reweighted to the smallest worst error, 12 passes; normal equations from the weights' FFT, solved by Levinson) that holds up to 20 kHz and is free above (weight 1e-4): a real kernel must be real at Nyquist where the analog phase is not, and matching it there is what rang. Peak at tap 11 (× the rate ratio), 256 taps: pre-ringing 0.25 ms at most at 44.1 kHz (was 1.5 ms; Pro-Q 4 0.7–0.9 ms), every compared band within 0.012 dB and 0.1° up to 20 kHz, latency 75 samples (was 192). Above 20 kHz the response may sit up to about 4 dB over the analog curve. Linear Phase: Tukey window (flat, 30 % cosine ends) instead of Blackman, the target pre-compensated (each pass adds back what the windowed kernel misses, on a grid twice as fine), and the resolutions now 1024/2048/8192/16384 taps: a Q 8 bell at 100 Hz is 0.10 dB off at Max (189 ms at 44.1 kHz; was 2.95 dB at 96 ms; Pro-Q 4 0.53 dB at 209 ms). Designs: Natural Phase 1.5 ms, Linear Phase Max 3 ms (`mite-dsp/examples/np_prering`, `lp_accuracy`). `prepare` designs the Zero Latency correction only in Zero Latency (the designer thread brings it on a switch), and keeps what it designed, so a host re-activating with the same settings (as Reaper does around a render) takes 0.6 ms instead of designing again (`examples/bench_prepare`).
3. Spectral dynamics. **Done (2026-10-16):** a 1024-sample STFT (× the 48 kHz rate ratio; 21.3 ms at 48 kHz) runs after the EQ chain in every mode, only while some band is a spectral compressor. Turning it on or off changes the latency, so it goes through the mode-switch path: 10 ms fade out, muted while the STFT fills, fade in, latency signalled to the host. `mite-dsp::stft` (75 % overlap, sqrt-Hann WOLA, exact reconstruction, latency = size). `mite-dsp::spectral` (`SpectralBands`): a **spectral compressor** (a dynamic bell/shelf/tilt in compressor mode with `spectral` on) gives every point of the spectrum in its region its own envelope (the band's attack and release) and runs the band's compressor curve (ratio, range, knee) on it; its IIR keeps only the static gain. **Detection is the analyzer (2026-10-16):** the band hears the spectrum exactly as the plot draws it, an 8192-point Hann FFT of the stage's input (every second STFT frame) read at the plot's 301 log-spaced points by the same `mite_dsp::analyzer::LogSpectrum` the editor uses (1/6-octave raised cosine, 4.5 dB/oct tilt, dB rounding), so the scope and the main graph agree by construction, the low end included (tested within 0.5 dB of the analyzer's reading). Thresholds are therefore on the analyzer's scale (pink noise flat; a pure sine reads about 12 dB under its dBFS peak, as the plot shows it). The per-point gains are read onto the 1024-sample STFT's bins (the mean of the points a bin spans, linear between points where they are sparser), so the cut itself is as fine as the STFT allows: at the low end, bins 47 Hz apart; the scope shows that applied cut, not a finer one. **Threshold:** a fixed level (`thresh`, on the analyzer's scale), or **relative** (`srel`, `rthresh` 0–24 dB, default 6): each point's envelope against its surroundings, the envelopes averaged in dB over 0.6 octave around it (envelopes on both sides, so the attack/release bias cancels; plain noise moves 0.00 dB on average, tested). Relative catches what sticks out (a resonance, a ringing note) however loud the whole signal is, and leaves loud even material alone where a fixed threshold squashes it (tested). **Smoothing** (`ssmooth`, 0–100 %, default 25 %): each point's gain averaged over up to half an octave (fractional window edges, so the dial is continuous), so neighbours move together (tested). Gains are weighted by the band's region (`spectral::weight`: the power of a band-pass at Q for bells, of a low/high-pass for shelves, all bins for tilt; cut off 40 dB down and rescaled to reach 0 continuously). Power, not amplitude (2026-10-16): that is how a bell's own gain spreads over frequency; the amplitude skirt fell only 6 dB/oct, so a Q 2 bell at 8 kHz still trimmed a little down to a few hundred hertz. Stereo/Left/Right bands add up per channel in dB; Mid/Side bands combine as 2×2 matrices after them. Applying a band's gains touches only the bins its region reaches. A separate Resonance band type (depth/sharpness/selectivity/speed) was built first and then merged into this relative mode (2026-10-16): one mode, both behaviours. Tests: neutral spectral stage nulls against the delayed input in all three modes (< 1e-6) with latency = phase-mode latency + STFT size; a ringing tone in noise is cut > 6 dB through the engine; the fixed compressor moves only the loud bins; adding and removing spectral bands is click-free in stereo and mono; allocation guard over spectral on/off switches in every mode. CPU (`examples/bench_spectral`, analyzer detection): 0.60 % for one relative band (the detector's FFTs), 1.14 % for 8, 2.40 % for 24; 1.92 % for 24 fixed-threshold bands. **UX:** the dynamics modes are three stacked icon buttons beside the scope: compressor, spectral compressor (the compressor's bend over a row of bins), transient shaper. The spectral compressor has its own **spectral scope**: the band's frequencies (three octaves either side, log) against level (−60…0 dB, the analyzer's scale), with each point's detected level (faint), the level after the band (lit), the change between them filled, and the threshold. That threshold is a line at a fixed level, or a curve riding the surroundings in relative mode, drawn from the engine's own per-point thresholds (`EqShared::focus_*`, the selected band only, at the analyzer's 301 points). The scope draws the detector's points directly, eased with the analyzer's 60 ms rise and 300 ms fall like the main spectrum; the cut it shows is what the STFT bins apply, read back through a monotone cubic (smooth, no overshoot, tested). The curve's settings (threshold, relative threshold, ratio, range) ease towards their values with a 20 ms time constant per frame, so dragging the threshold glides the cut instead of stepping (tested). Drag it up or down to set the threshold. A toggle under the remove-dynamics button switches fixed/relative (icon: a line riding the tops of the bins), and the THRESHOLD dial follows (dBFS or dB over the surroundings). The row has a fifth dial, SMOOTHING. On the plot, the total curve includes the live per-bin gain (`EqShared::spectral`, the 301 analyzer points, Catmull-Rom between bins held between neighbours so it never overshoots), and the area between the curve without it and with it is lit. The total curve is drawn as a monotone cubic through its samples (no corners, no overshoot). UI: 120 fps at 2× DPI in the standalone preview with a spectral band cutting live, 0.62 ms mean frame work. **Open:** a finer cut at the low end (a longer or multi-resolution STFT, at a latency cost), and a detection heat map.
4. Output stage and solo. **Done (2026-10-16):** `mite-dsp::output` and the engine's output stage, in this order: auto gain, mix and delta against the dry signal, solo, output gain and balance, bypass, then the mode-switch dip over all of it. The dry signal is delayed by exactly the running latency (`DryDelay`, sized in `prepare` for the longest mode plus the STFT), so mix, delta and bypass stay phase-aligned in every mode: mix 0 % and bypass null bit-exactly against the delayed input in all three modes, delta plus the dry signal equals the wet signal (< 1e-6), and a neutral EQ's delta is silent (all tested). Every switch fades (mix and balance 20 ms; bypass, delta and solo 10 ms; tested click-free through all of them). **Auto gain** reads the static curve, not the signal, so it never pumps: the loudness change of pink noise through the curve, K-weighted (BS.1770 high pass near 38 Hz, +4 dB shelf above 1.5 kHz), over 48 points from 20 Hz to 20 kHz; bands on one channel or on mid or side count for the half of the power they reach. Worked out at most every 1024 samples while the curve moves, glides over 50 ms, limited to ±24 dB. Tested on pink noise, measured K-weighted as it is defined: a broad +6 dB bell at 2 kHz raises the loudness 3.3 dB without it and moves it 0.09 dB with it (within 0.5 dB asserted). **Balance** (`out_pan`): unity in the centre, the far side fades along a quarter sine; ignored for mono. **Solo** (`bNN_solo`, one band at a time): the output crossfades to a filter over the band's region (band pass at its frequency and Q for bells, notches and band passes; 12 dB/oct below or above a shelf's corner; what a cut removes, at its slope) of the part of the stereo image the band processes (left, right, mid or side alone; tested: a side band soloed on identical channels is silent). Tilt has no region and cannot solo. UI: a headphones button right of the stereo dropdown; the soloed node wears a white ring and the other bands fade to 35 %; the solo ends when the panel closes (it is an audition, not a mode). Footer: three icon toggles (auto gain: a boost brought back to the line; delta: Δ; bypass: power), then MIX, PAN and OUTPUT dials with name and value beside each. The band panel's remove button is a bin (the power glyph is only the plugin's bypass). The help strip draws its values in fixed slots as wide as their widest value (tabular digits), so moving the pointer changes the numbers without moving the words after them. The empty-state guide in the middle of the plot is gone (the help strip still says how to add a band). Every icon button shares one look (`icon_button`): hovered, its border lights in the band's (or the accent) colour and the glyph brightens; on, it is also tinted and the glyph takes the colour; the panel and footer dropdowns light their border on hover too. Long host blocks run in 512-sample chunks. The analyzer's pre tap is fed from the same delayed dry signal (2026-10-16): before, it heard the input at once while the post tap heard the output a latency later, so with any latency (spectral stage, Natural or Linear Phase) the two spectra showed different moments and parted everywhere on changing material (tested: below a spectral bell at 8 kHz they now agree within 0.2 dB on bursty noise; they differed by 5.7 dB). CPU (`examples/bench_dyn`): 8 static bands 0.28 %, with the output stage busy (mix, delta, auto gain, balance, solo) 0.34 %; 8 dynamic bands 0.68 % (0.87–0.89 % measured later on the same machine under other load, before and after the sidechain change alike). Editor frame build 0.49 ms mean. Found on the way: a band's gain, frequency or Q glide that ended between two coefficient updates kept the coefficients from up to 16 samples before its end (a 6 dB move landed about 0.1 dB short); it now redesigns when the glide settles (tested). **Open:** `character` (needs oversampled saturation) and `morph` (needs snapshots, slice 6).
5. Spectrum grab. **Done (2026-10-16):** interaction.md's "Spectrum peak" column. A peak is a local maximum of the post spectrum (as drawn) standing 3 dB above the lowest point a third of an octave either side, found within 18 px of the pointer and placed between grid points by a parabola through its neighbours (its level read from the drawn line); nodes and panel controls win over it. Hover: a ring on the peak that glides with the moving spectrum and fades in and out (50 ms), and the help strip names it (frequency, note, level in fixed slots); no tooltip, the strip is the tooltip. **Only under the spectrum:** the spectrum answers the pointer (peak hold, markers, grabbing) only inside its filled area, below the line as drawn (the held line while holding; 4 px of give), never above it, where the plot belongs to the curve and adding bands (tested both ways). Peak levels and that test use the drawn line itself (the same Catmull-Rom spline), so a marker sits on the line and a tone's tip between grid points counts. **Peak hold (as Pro-Q):** once the pointer has rested under the spectrum for 300 ms (not on a node, a control or the panel), the spectrum's maxima accumulate into a held curve, drawn faintly with a dot on each of its peaks and faded in and out (80 ms); peaks are then found on the held curve, so they stay put and can be grabbed after the sound has moved on (tested: a tone that stopped is still grabbed at its frequency); leaving the plot or moving onto a node lets it go. Drag: a ghost Bell (Q 3, the new band's colour) stays on the peak's frequency (sideways movement is ignored) while up and down set its gain from 0 dB, Shift fine; release adds it in the first free band and selects it; Esc drops it; a click without a drag clears the selection as on empty display. Double-click: a Bell at the peak, Q 3, −3 dB. `mite-ui` gained key events (`UiEvent::KeyDown`, Esc, Delete/Backspace, characters): a key the view does not use goes on to the host, so transport shortcuts keep working; Esc also closes an open menu. Tested through the editor with a real tone in the analyzer taps (drag, Esc, double-click). Snapshot gained `SNAPSHOT_DRAG` (a drag in progress) and ticks after `SNAPSHOT_HOVER` so fading hover states show.
6. Collision view and EQ Match. **EQ Match and sidechain masking done (2026-10-21):** `mite-dsp::matching` (long-term power-averaged spectra at the analyzer's points; a greedy fitter that puts each band, a bell or a shelf at the ends, where the residual is worst, then refines every band together by coordinate descent over frequency, gain and Q against their analog responses; masking scores; carve suggestions). The plugin now publishes the sidechain spectrum (`EqShared::sidechain`, silence while unconnected), drawn in `sidechain` colour while it carries signal. **Match:** a header button opens a panel in the band panel's place; it learns this track before the EQ and the reference on the sidechain while both play (pauses don't dilute the averages; a ring fills over 10 s of learned audio; pause and start over). The aim is the reference over the track as the current bands already shape it, smoothed (Smooth, 1/12–1 oct), without its mean (tone, not level), scaled by Amount, and silent past any cut's corner, so the match never undoes a cut. The fit runs on a worker thread (11 ms for 4 bands, 111 ms for 24, `mite-dsp/examples/bench_match`; rms error 0.57 dB at 4 bands, 0.16 dB at 12) and refreshes every 0.5 s while learning or when a dial moves. The plot shows the aim (sidechain colour, only where the match listens), the EQ with the fitted bands as a ghost curve, and a dashed ring per band to add. The tick adds them in free slots as one undo step. Tested: a darker reference yields bands that are more than 10 dB down at 8 kHz against 200 Hz, and one undo removes them. **Masking:** 3 s averages of this track (post) and the sidechain; a point collides where both *peak*, each standing at least 3 dB above its own 3-octave neighbourhood (and that baseline never more than 6 dB under its median), hysteresis down to 1.5 dB, at least 1/6 octave wide. Two broadly bright spectra don't collide. Collisions draw as the token's 45° hatch with 1.5 px edges and fade in and out. Hovering one shows its carve, a bell at the score's centre of mass, cutting half the depth (1.5–6 dB), as wide as the region, as a ghost and a dashed ring. Pressing the ring adds the band, already in hand to drag; right-click ignores that range. Words stay in the help strip. **Other instances and reference files done (2026-10-21):** `mite-core::Registry` lists a plugin's live instances in the process (weak entries, numbered from 1 with the lowest free number; locked, so UI threads and construction only). Every Mite EQ registers itself (`mite_eq::INSTANCES`), and its editor compares its track with the sidechain and with each other instance's post spectrum at its sample rate, analysed every 4th frame, each with its own 3 s average. Collisions remember whom they are with ("Masking with EQ 2"); hovering one draws that instance's average. Hosts that sandbox plugins in separate processes see no peers. **Carve on the other instance:** `mite_plugin::create_editor_with` hands the plugin a `SharedParamHost` over its GUI context each time its window opens. It stays valid while the instance lives, window open or not, and is stored in `EqShared::remote`. A second dashed ring with an arrow, in the other's colour, sits beside the carve ring and writes the same cut into the other instance's first free band, as gestures. nih-plug gives out the GUI context only with a window, so an instance whose editor never opened can't be written: its ring is dim and the help strip says to open it once. Instances are named by number; hosts don't tell the plugin its track name through nih-plug. **Reference file:** the Match panel's page button opens a native dialog (`mite_ui::dialog`, rfd; a worker thread, except macOS, which needs its panels on the main thread). `mite_eq::reference` decodes the file with symphonia (WAV, AIFF, FLAC, MP3, AAC/ALAC in MP4, Ogg Vorbis), sums it to mono and streams it into `mite_dsp::matching::RecordingSpectrum` (analyzer frames, half overlapping, read as the plot draws them, silent frames skipped). With a file, Match learns only this track; the file's name sits by the title, with a × back to the sidechain. Tested: two registered instances find their shared 100 Hz peak and the arrow ring writes the cut into the other's band 1 only; a darker WAV yields bands more than 10 dB down at 8 kHz against 200 Hz without any sidechain. **Open:** track names for instances (CLAP track-info through the nih-plug fork); dropping a file onto the editor.
7. Snapshots and presets. **Snapshots done (2026-10-16):** four snapshots A–D (now `mite_core::snapshots` and `mite_ui::session`, shared by every plugin). One is active: the band parameters are its contents, so editing always edits it. Clicking a letter stores the parameters in the active slot and recalls the clicked one (only parameters that differ are written, each as a gesture, so the band smoothers glide and host undo sees them); a slot never stored starts as a copy. Dragging a letter onto another copies it. Stored slots are the band parameters' normalized values by id (solo excluded), saved in the plugin state under `snapshots` (`serialize_fields`, with the active slot taken from the parameters; tested round trip through `EqParams`). The audio thread only plays the parameters. The letters A–D sit in the header (interaction.md's order), the edited one lit, empty ones dim. **Morph between snapshots was built and removed again (2026-10-16): overkill;** no `morph` parameter. **Presets done (2026-10-16)** (now `mite_core::presets` and `mite_ui::session`; the EQ's `presets.rs` keeps its sound ids and factory files): a preset is the sound parameters as plain values by id (bypass, delta and solo are monitoring and never part of one; the snapshots neither: a preset loads into the snapshot being edited); what a preset leaves out is at its default, so factory presets (`presets/*.json`, built in: Init, vocal presence, kick, mix bus, de-mud, de-ess, resonance tamer, telephone; tested to parse and to name only real parameters) list only what they change, and user presets save only what differs from the defaults. User presets are files in the OS settings folder (`~/.config/MiteFX/Mite EQ/Presets`, `~/Library/Application Support/…`, `%APPDATA%\…`), one JSON file per preset (`plugin`, `version`, `name`, `params`), named after the preset (characters file systems refuse become `_`); a user preset shadows a factory one of the same name. Header: ‹ name › (the arrows step through factory then user presets, wrapping); clicking the name opens the list (Save as…, FACTORY, YOURS; the current one lit; the wheel scrolls past 18 rows). Save as… turns into a name field (a suggestion typed over; Enter or the tick saves, Esc leaves it); a dot after the name shows the sound has moved on from the preset. The current preset's name is saved with the state (`preset`). Loading only writes parameters that differ, as gestures. **UI undo/redo done (2026-10-16):** the editor's own edits only; automation, the host's undo and state loads never become steps (the editor's writes pass through a recording host; changes from elsewhere just move the history's base, tested). A whole drag is one step; loading a preset or switching a snapshot is one step; each step keeps the sound parameters, the snapshots and the preset name; 100 steps. Header buttons (dim with nothing to go to) and Ctrl/Cmd-Z, Shift-Ctrl/Cmd-Z, Ctrl-Y (`mite-ui` gained Backspace and Enter keys for the name field). **Open:** the full preset browser (tags, search, curve thumbnails, audition on hover).
8. Stereo placement (M/S/L/R). **Done (2026-10-14).**
9. WGSL bloom and glass blur. **Done (2026-10-22):** `mite-ui::effects` (`effects.wgsl`) composites around Vello. **Glow:** `glow_stroke`/`glow_fill` draw the shape into the scene and into the frame's glow layer (`DrawCx::glow`), which is blurred by two Gaussians (σ 2 px at half size and 6 px at quarter size, in linear light, f16) and laid over the layer: screen-blended in the dark themes, "over" in the light one; the stacked translucent strokes are gone. A call's `sigma` sets its glow's strength (the source is the shape itself, as an SVG glow blurs the graphic). Off in high contrast. **Glass:** `DrawCx::glass(shape, blur)` (via `paint::glass_panel`) closes the current layer; everything under it is blurred (σ from `blur.glassPanel`/`blur.menu`, 18 px, at quarter size), saturated 1.2× (`blur.saturate`) inside the rounded rect, then the panel's own tint (`glass`, 72 % in dark) and what follows are drawn over it, so the band panel, Match panel, dropdowns and the preset list frost what lies under them, stacked (a menu over the panel frosts both). Each layer's glow is composited before the next layer, so a panel covers the curve's glow. Each layer is one Vello render (its glow drawn at half size in a strip under the frame); a frame with one layer and nothing glowing is a single render as before. Tests (`mite-ui/tests/effects.rs`, on rendered pixels): the halo falls off and is gone 40 px away, the line stays white; glass blurs a sharp edge only under it and leaves what is drawn after it crisp. Measured at 2560×1520 (2× DPI) on an RX 7900 GRE, waiting for the GPU each frame (`MITE_UI_GPU_TIME=1`): 1.58 ms per frame with bloom (1.38 ms before), 2.41 ms with the band panel open (1.42 ms); live preview at 120 fps steady with the panel open. `PREVIEW_CLICK` clicks in the preview (e.g. a node, to open its panel).

Ordered steps:
1. `mite-dsp` filters (SVF, matched designs, cascades), the FFT wrapper, partitioned convolution and oversampling.
2. `mite-core` param, state, telemetry and undo model.
3. `mite-ui` tokens from Claude Design, the widget kit, spectrum and curve rendering.
4. EQ static bands, then dynamic, spectral, linear phase, analyzer extras, Match, collision, presets.

**Exit criteria:** everything in §8.6.

**MVP review (2026-10-22):** feature-complete for the MVP. Before plugin 2 the shared parts were taken out of the EQ (see §3, "What a new plugin reuses"), state got its version and golden tests, and CI validates the EQ. Measured locally the same day: clap-validator 34 passed, 0 failed (10 not applicable); pluginval strictness 10 passes with and without its GUI tests. Still open before a public release: hosts other than Reaper on Linux, the §10 gates without EQ tests yet (ramp test over every parameter, block-size invariance, 44.1–384 kHz, NaN/Inf recovery through `reset()`, the CPU-fallback render), and the GUI frame-time target. **§10 gates for the EQ (2026-11-23):** `mite_plugin::gates` runs them through the real CLAP entry (`ClapInstance` now activates and processes, with parameter events): on the golden state the EQ is bit-identical at block sizes 1, 7, 64, 128, 4096, 8192 and random ones, runs at 44.1–384 kHz, recovers from NaN/±Inf through `reset()`, and none of its 339 continuous parameters clicks when it jumps end to end in one sample (the largest second difference while it moves within 6 dB of the settled sound; `plugins/mite-eq/tests/gates.rs`). The test found one: a bell's Q glided straight in log Q, so a wide bell's whole effect on a far tone landed in the glide's last milliseconds and stopped on a corner (+8.4 dB); the Q glide is now a smoothstep (`LinearSmoother::set_s_curve`), +5.7 dB. Still open: a CPU-only frame (the fallback still renders on the GPU and only presents through softbuffer). **Every plugin (same day):** each has `tests/gates.rs` (`mite_plugin::gate_tests!`, on its newest golden state). The step test found and fixed real clicks on a lookahead change: Shape's lookahead rings were not written at zero lookahead (+41.8 dB), Multiband reset its bands' delay lines (+45.9), Limit faded in before its new delay lines held audio (+29.5; it now waits a latency); latency dips and Shape's and Double's output glides are smoothsteps. Allowed with reasons in each file: crossover sweeps across the test tone, Comp's threshold drop (its attack). Open: Sat's band output, drive, tone and mod amount (+10 to +17 dB, level rising over 60–100 ms with no discontinuity found), Rig's Macro 1 (+10.2 dB) and Rig's 4.6e-5 difference between block sizes. Deferred past the MVP: `character`, the full preset browser, the piano-roll strip, transient/sustain focus.

### Parity with FabFilter (from `docs/compare`, 2026-10-25)

`cargo xtask compare <eq|comp>` renders the same signals through Pro-Q 4 / Pro-C 3 and ours in
Reaper (off screen, under gamescope's headless backend) and measures both
(`xtask/src/compare/`). The bar is to be as good or better on every shared feature.

**Mite EQ (86 pass, 1 close, 0 fail; was 89 / 1 / 12 under the old scoring):** Natural Phase
pre-ringing, Linear Phase resolution and Zero Latency phase now beat Pro-Q 4 (§8, 2026-10-25
notes). Zero Latency's phase is scored as a reading (the mode is minimum phase by design; a
96 dB/oct cut at 15 kHz cannot follow its analog phase without latency, Natural Phase does), and
render times within 5 % are close (a render swings more than that). A dynamic band now redesigns
once more when its gain settles short of a 0.01 dB redesign step, so a steady level lands
exactly on its gain (was up to 0.005 dB short; tested). Close, and left as is (user decision,
2026-10-25): the single-band Zero Latency render total (each new instance designs its
correction, about 3 ms, before rendering). Measure next: spectral dynamics, click-free
automation, EQ Match, auto gain.

**Mite Comp (14 pass, 0 close, 0 fail; was 11 / 1 / 2):** oversampling (2×/4×), a faster loop and
the Peak detector's inter-sample reading put it level or ahead everywhere measured. Measure next:
hold, transient overshoot, program-dependent release, side chain EQ and external key, the GR
meter, click-free automation.

**Feature gaps (deferred; MVP first, 2026-10-25):** EQ: Character modes, fractional slopes,
analyzer settings and freeze, typed value entry, phase invert, gain-Q interaction, split into
L/R or M/S, horizontal zoom, piano display, EQ Sketch, resizing, MIDI learn, EQ Match from another
instance, instance list, surround. Comp: Character saturation, more styles (Versatile, Smooth,
Upward, TTM, Op-El, Classic, Vocal, Mastering, Pumping), a 6-band side chain EQ with every shape
and M/S bands, M>S and S>M, input level, mix above 100 %, knee to 72 dB, attack to
0.005 ms, host-tempo and MIDI triggering, loudness meters, compact layout and resizing, MIDI
learn, instance list, surround, oversampling above 4×.

### Phase 2: Dynamics core

Mite Comp, Mite Limit and Mite Multiband. These build the dynamics cell and the loudness engine.

**Status (2026-10-25):** Mite Comp's first version is built (§6.2), with oversampling (shared, `mite_dsp::oversample`). Next: Character saturation, then Mite Limit. Mite Limit started 2026-11-03 (§6.3, `docs/design/limit-brief.md`).

### Phase 3: Space and colour

Mite Verb, Mite Delay and Mite Sat, plus the modulation matrix.

**Status (2026-10-26):** Mite Sat's first slice is built (§6.7), designed in-house. Mite Verb (§6.5) and Mite Delay's first slice (§6.6) were built 2026-11-04.

### Phase 4: The rest

DeEss, Gate, Shape, Mod and Analyzer. Soothe, Filter, Utility (2026-12-30) and Amp (2026-12-28) were dropped: **the roster is complete**.

**Status (2026-10-25):** Mite Shape's first version is built ahead of this phase (§6.10), at the user's request.

### Phase 5: Special cases

AAX, AUv3/iPad, standalone, LV2 and surround layouts.

---

## 10. Quality gates (every plugin, every pull request)

- [ ] DSP unit tests, including frequency, phase and group-delay measurements against analytic references.
- [ ] **Null tests:** bypass, mix 0 % and neutral settings null to −140 dBFS after latency compensation.
- [ ] **Aliasing and THD+N measurements** with sine sweeps at every oversampling setting, stored as reports in `docs/dsp/`.
- [ ] **Switch tests (2026-12-28):** every switch and choice flipped under a steady tone stays under +12 dB of the tone's own second difference (a fade's corner reads up to +9 dB, a hard switch +20 dB and more). Rendered offline, or a worker thread makes it a race.
- [ ] **Robustness (`robustness_tests!`):** a host can type back every value it is shown and tell the parameters apart; a broken state (numbers out of range, NaN, rubbish) neither crashes nor breaks the sound; random settings stay finite and save as they are; a reset plays like a fresh start.
- [ ] **Editor gates (`ux_tests!`, `tests/ux.rs`):** a monkey at the editor leaves no gesture open, begun twice or written outside one; every text is on the window, apart from its neighbours and the dials, and readable; nothing the wheel or a click changes is missing from the help strip.
- [ ] **Practices (`xtask/tests/practices.rs`):** CI validates every bundled plugin, every plugin has its gates, a skipped gate gives its reason, the shared crates do not know the framework, no debug printing or `make_bypass()` ships, and the test profile keeps debug assertions (without them `assert_no_alloc` checks nothing).
- [ ] **Ramp tests:** automating every continuous parameter at its full range in one block produces no step discontinuity above the threshold.
- [ ] NaN/Inf injection recovers via `reset()` without allocating.
- [ ] Block sizes 1, 7, 64, 128, 4096 and 8192 plus random variable blocks give identical output (where the DSP is block-invariant).
- [ ] Sample rates 44.1k–384k work.
- [ ] Parameter golden file is unchanged, or the change is an explicit, versioned migration.
- [ ] State golden blobs from every released version load correctly.
- [ ] `clap-validator`, `pluginval` and `auval` pass.
- [ ] `criterion` CPU benchmarks show no regression greater than 10 %.
- [ ] UI renders a frame with the GPU and with the CPU fallback (snapshot images in CI).

**Focus mode instead of the compact layouts (user, 2026-11-23).** The 640×400 compact layouts are not built; EQ, Comp and Shape have a header switch (saved with the state, `focus` session field) that gives the display the whole window instead: EQ hides the band panel (the selected band's values in a corner bar; edit on the nodes), Comp hides the transfer square and its strip (the history spans to the meters), Shape hides the bands' cards (the level and gain lanes take their room). Same day for the EQ: masking is a soft red glow (faint at a region's edges, strongest at its peak) behind a header switch, off by default; a cursor readout (frequency and note at the plot's top, gain at its right edge); auto shape (a click makes a low cut under 30 Hz, a low shelf under 70 Hz, a high shelf over 9 kHz, a high cut over 15 kHz, a Bell between, previewed dashed while hovering). Comp: auto makeup on by default.
