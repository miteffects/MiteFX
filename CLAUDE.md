# MiteFX: open-source pro audio effects suite (Rust)

**Read `BLUEPRINT.md` first.** It is the source of truth for vision, stack, crate layout,
plugin roster, UX system and roadmap. When a decision changes, update `BLUEPRINT.md` in
the same change.

Stack: Rust workspace · nih-plug (CLAP/VST3, isolated in `crates/mite-plugin`) ·
clap-wrapper (AU) · baseview + wgpu + Vello UI · GPL-3.0-or-later.

## Build

Package names use underscores (`mite_gain`); bundle names come from `bundler.toml`.

```bash
cargo test --workspace                          # DSP, core, UI and plugin tests
cargo test --profile fasttest --lib --tests -p mite_sat   # one crate, release speed, rebuilds in seconds (debug assertions on: allocations in process() abort)
cargo clippy --workspace --all-targets
cargo xtask bundle mite_gain --release          # CLAP + VST3 into target/bundled/
cargo xtask bundle mite_gain                    # debug build: allocations in process() abort
cargo xtask install mite_gain                   # release bundle, then copy to ~/.clap, ~/.vst3 (or OS equivalent)
cargo xtask validate mite_gain                  # clap-validator + pluginval, if on PATH
cargo xtask version                             # the suite's one version; `… version 0.2.0` / `0.3.0-dev` sets it (README, Releases)
cargo run -p mite_gain --example preview        # editor in a standalone window, fake meter
cargo run -p mite_gain --example snapshot -- out.png 2   # editor → PNG (GPU, no window)
```

## Layout

- `crates/mite-dsp`: DSP primitives (smoother, meter, dB).
- `crates/mite-nam`: Neural Amp Modeler captures (`.nam` A1/A2) in pure Rust, matched to NeuralAmpModelerCore (no plugin uses it since Mite Rig was dropped).
- `crates/mite-core`: `ParamSpec`, telemetry atomics, golden manifest, presets, snapshots A–D, undo history.
- `crates/mite-ui`: tokens (from `docs/design/tokens.json`), text (embedded Manrope), widgets, the header `Session`, effects (bloom, glass), window, offscreen render.
- `crates/mite-ara`: ARA 2's C API (bindgen output, regenerate with `crates/mite-ara/gen`), the plug-in side of an ARA document, a test host.
- `crates/mite-embed`: the embeddable plugins behind one typed interface (`Embedded`), for hosts that are not a plugin wrapper: the Nova DAW (`~/nova-rs`). The plugins themselves never depend on it, so the standalone bundles are unchanged.
- `crates/mite-session`: MiteMix without a host: what each track is, what a session still needs (`docs/design/mix-brief.md`).
- `crates/mite-plugin`: the only nih-plug glue; `state` (versions, migrations) and `testing` (CLAP test host, golden states).
- `plugins/<name>`: the plugin crates; an embeddable one keeps its engine, params and editor in `plugins/<name>/core` (`mite_<name>_core`), which the Nova DAW links; Comp, Delay, Verb, Mod, Double, Tuner, EQ, Gate, Sat and Limit have one. A test that needs two plugins' engines links their cores: two plugin crates in one binary clash on the entry points.
- `xtask/tests/practices.rs`: checks of the repository itself. Every plugin has `tests/gates.rs` (`gate_tests!`) and `tests/ux.rs` (`ux_tests!`).
- `tests/golden/`: frozen parameter manifests and golden states (`<plugin>.state.v<N>.json`; bless a new version with `MITEFX_BLESS=1`).

A new plugin reuses these instead of copying from the EQ: see BLUEPRINT.md §3, "What a new plugin reuses".

## Hard rules (full list: BLUEPRINT.md §5)

- The audio thread never allocates, locks, does I/O, logs or panics. `assert_no_alloc` guards `process()` and `reset()` in debug and CI builds.
- Buffers are sized only in `prepare()`. Expensive work (FIR design, IR or model load) runs on a worker thread and arrives via `handover` with a crossfade.
- `mite-dsp` and `mite-core` never import nih-plug, baseview or wgpu. Only `mite-plugin` touches the framework.
- One version for all plugins. A change users notice gets a line in `CHANGELOG.md`'s top section in the same change (`**Sound:**` if existing projects sound different). Published files are never replaced.
- Parameter IDs are frozen once released. State is versioned and migrated, with golden tests for every version.
- Reported latency equals measured group delay (tested). Latency changes are signalled to the host.
- A thread is joined by its owner or started with `mite_core::background::spawn` (a loose one crashes a Windows host on unload).
- Every continuous parameter is click-free (ramp test). Bypass, mix 0 % and neutral settings null.
- The UI reads parameters and telemetry and writes parameters only via begin/set/end gestures. It never owns DSP state.

## Parallel work (agents in `.claude/agents/`)

- `plugin-dev`: one per plugin, run in parallel. It owns `plugins/mite-<name>/**` only, and does
  tests, install, commit and push on its own. It asks for changes to shared crates in its report.
- `rules-reviewer`: a read-only check of a diff against §5 and §10.
- `ui-verifier`: renders snapshots and measures live fps at 2× before a UI is called done.
- The main session owns `crates/*`, `xtask/`, root Cargo files and `BLUEPRINT.md`, and makes
  shared changes one at a time, never while a plugin agent depends on them mid-build.
- Everyone works in one tree and shares `target/`. Builds queue on cargo's lock, so don't use
  worktrees or a second target dir. Run cargo with `nice -n 19 … -j 4`. Commit with explicit
  paths (`git commit -- <paths>`), never `-a` or `add -A`.

## Reference code

Nova's C++ engine (`~/Nova/engine/src/plugin/native/`) is the algorithm reference: port
ideas, not code. See BLUEPRINT.md §4 for what to port and what to replace.
