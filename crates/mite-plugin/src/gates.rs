//! The quality gates every plugin owes (BLUEPRINT §10), run through the plugin's real CLAP entry
//! by [`crate::testing::ClapInstance`]: block-size invariance, sample rates 44.1–384 kHz, NaN/Inf
//! recovery through `reset()`, and a step on every continuous parameter (the ramp test).
//!
//! A plugin's test builds a [`Gates`] (optionally with a state that switches its features on, so
//! the parameters have something to act on) and asserts on what each check returns, naming the
//! exceptions it allows and why.

use clap_sys::entry::clap_plugin_entry;

use crate::testing::{ClapInstance, Controller, ParamChange, ParamInfo};

/// The block sizes §10 names, then a run of variable ones.
pub const BLOCK_SIZES: [usize; 6] = [1, 7, 64, 128, 4096, 8192];
pub const SAMPLE_RATES: [f64; 8] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0, 352_800.0, 384_000.0];
const MAX_BLOCK: u32 = 8192;

pub struct Gates {
    entry: &'static clap_plugin_entry,
    id: String,
    state: Option<Vec<u8>>,
    /// Parameters the step test sets first (by name, CLAP units), unless it steps them.
    hold: Vec<(String, f64)>,
    /// Keys held throughout (an instrument has no input to hear).
    keys: Vec<u16>,
    pub sample_rate: f64,
}

/// What a parameter step did: the largest second difference of the output while the parameter
/// moves, against the larger of the settled levels before and after (dB; 0 means no worse than
/// the sound on either side, a click shows as a positive figure).
#[derive(Debug, Clone)]
pub struct Step {
    pub param: String,
    pub up_db: f64,
    pub down_db: f64,
}

impl Step {
    pub fn worst_db(&self) -> f64 {
        self.up_db.max(self.down_db)
    }
}

/// A stereo test signal: a steady 220 Hz tone at −12 dBFS with a little noise (so detectors
/// have something to follow), `n` samples at `rate`. Steady, so the step test's windows before,
/// during and after a change hear the same level (a swell biased them by up to 4 dB, and far
/// more through a saturator, whose harmonics grow steeply with level).
pub fn test_signal(rate: f64, n: usize) -> [Vec<f32>; 2] {
    let mut seed = 0x2468_ace1u32;
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    for i in 0..n {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let noise = (seed as f64 / u32::MAX as f64 * 2.0 - 1.0) * 0.002;
        let t = i as f64 / rate;
        let tone = 0.25 * (std::f64::consts::TAU * 220.0 * t).sin();
        l.push((tone + noise) as f32);
        r.push((0.9 * tone - noise) as f32);
    }
    [l, r]
}

impl Gates {
    pub fn new(entry: &'static clap_plugin_entry, id: &str) -> Self {
        Self { entry, id: id.to_owned(), state: None, hold: Vec::new(), keys: Vec::new(), sample_rate: 48_000.0 }
    }

    /// Loads the newest golden state `<dir>/<prefix>.state.v<N>.json` (a state that switches the
    /// plugin's features on) into every instance, if there is one.
    pub fn with_golden_state(self, dir: &std::path::Path, prefix: &str) -> Self {
        let newest = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|n| n.strip_prefix(&format!("{prefix}.state.v"))?.strip_suffix(".json")?.parse::<u32>().ok())
            .max();
        match newest {
            Some(v) => self.with_state(std::fs::read(dir.join(format!("{prefix}.state.v{v}.json"))).expect("golden state")),
            None => self,
        }
    }

    /// Loads `state` (a saved state's JSON) into every instance first.
    pub fn with_state(mut self, state: Vec<u8>) -> Self {
        self.state = Some(state);
        self
    }

    /// The step test sets parameter `name` to `value` (CLAP units) first, unless it is the one
    /// stepped: a free-running modulator (an LFO) moves the sound by itself, and the test, which
    /// compares the sound before, during and after a step, would hear that as a click.
    pub fn holding(mut self, name: &str, value: f64) -> Self {
        self.hold.push((name.to_owned(), value));
        self
    }

    /// For an instrument: these MIDI keys (plus 128 for each channel past the first) are
    /// held from the first block of every run.
    pub fn playing(mut self, keys: &[u16]) -> Self {
        self.keys = keys.to_vec();
        self
    }

    fn instance(&self, rate: f64) -> ClapInstance {
        self.loaded(rate, false)
    }

    /// The same, rendering offline: what a worker thread designs is there from the block that
    /// asked for it. In real time a test outruns the worker, and what it measures is a race.
    fn offline_instance(&self, rate: f64) -> ClapInstance {
        self.loaded(rate, true)
    }

    fn loaded(&self, rate: f64, offline: bool) -> ClapInstance {
        let mut p = ClapInstance::new(self.entry, &self.id);
        if let Some(s) = &self.state {
            assert!(p.load(s), "the state did not load");
        }
        if offline {
            p.set_render_offline(true);
        }
        p.hold_keys(&self.keys);
        p.activate(rate, MAX_BLOCK);
        p
    }

    /// Creates an instance (golden state loaded), activates it and plays a few blocks: what a
    /// host's main and audio threads do first. Run on a small stack by the gate below.
    pub fn smoke(&self) {
        let input = test_signal(self.sample_rate, 4 * 512);
        self.run(self.sample_rate, &input, &mut || 512);
    }

    /// Runs `input` through a fresh instance in blocks of the sizes `blocks` yields (cycled).
    fn run(&self, rate: f64, input: &[Vec<f32>; 2], blocks: &mut dyn FnMut() -> usize) -> Vec<Vec<f32>> {
        let mut p = self.instance(rate);
        let n = input[0].len();
        let mut out = vec![Vec::with_capacity(n), Vec::with_capacity(n)];
        let mut at = 0;
        while at < n {
            let len = blocks().clamp(1, MAX_BLOCK as usize).min(n - at);
            let mut block = vec![input[0][at..at + len].to_vec(), input[1][at..at + len].to_vec()];
            p.process(&mut block, &[]);
            out[0].extend_from_slice(&block[0]);
            out[1].extend_from_slice(&block[1]);
            at += len;
        }
        out
    }

    /// The largest difference (absolute) between the output at 512-sample blocks and at each of
    /// [`BLOCK_SIZES`] and a random run of sizes, over `seconds` of the test signal.
    pub fn block_sizes(&self, seconds: f64) -> Vec<(String, f32)> {
        let input = test_signal(self.sample_rate, (seconds * self.sample_rate) as usize);
        let reference = self.run(self.sample_rate, &input, &mut || 512);
        let diff = |o: &[Vec<f32>]| o.iter().zip(&reference).flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs())).fold(0.0f32, f32::max);
        // Where the outputs first part (> 1e-6), for the report: a time that moves between runs
        // points at something arriving from another thread.
        let first = |o: &[Vec<f32>]| o.iter().zip(&reference).filter_map(|(a, b)| a.iter().zip(b).position(|(x, y)| (x - y).abs() > 1e-6)).min();
        let named = |b: String, o: &[Vec<f32>]| match first(o) {
            Some(at) => (format!("{b} (from sample {at})"), diff(o)),
            None => (b, diff(o)),
        };
        let mut out: Vec<(String, f32)> = BLOCK_SIZES.iter().map(|&b| named(format!("{b}"), &self.run(self.sample_rate, &input, &mut || b))).collect();
        let mut seed = 0x9e37_79b9u32;
        let random = self.run(self.sample_rate, &input, &mut || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            1 + (seed % 3000) as usize
        });
        out.push(named("random".to_owned(), &random));
        out
    }

    /// At each of [`SAMPLE_RATES`]: half a second of the test signal; the output's peak (finite,
    /// or the check failed) and the latency reported.
    pub fn sample_rates(&self) -> Vec<(f64, Result<(f32, u32), String>)> {
        SAMPLE_RATES
            .iter()
            .map(|&rate| {
                let input = test_signal(rate, (0.5 * rate) as usize);
                let p = self.instance(rate);
                let latency = p.latency();
                drop(p);
                let out = self.run(rate, &input, &mut || 1024);
                let bad = out.iter().flatten().any(|v| !v.is_finite());
                let peak = out.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
                (rate, if bad { Err("a non-finite sample".to_owned()) } else { Ok((peak, latency)) })
            })
            .collect()
    }

    /// NaN and ±Inf in the input for a block, then `reset()`, then a second of the test signal:
    /// whether every output sample after the reset is finite, and the peak of that second.
    pub fn nan_recovery(&self) -> (bool, f32) {
        let rate = self.sample_rate;
        let mut p = self.instance(rate);
        let warm = test_signal(rate, 4096);
        let mut block = vec![warm[0].clone(), warm[1].clone()];
        p.process(&mut block, &[]);
        let mut poison = vec![vec![0.25f32; 512], vec![0.25f32; 512]];
        for (i, v) in poison[0].iter_mut().enumerate() {
            *v = match i % 3 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                _ => f32::NEG_INFINITY,
            };
        }
        poison[1][100] = f32::NAN;
        p.process(&mut poison, &[]);
        p.reset();
        let input = test_signal(rate, rate as usize);
        let mut finite = true;
        let mut peak = 0.0f32;
        for k in 0..input[0].len() / 512 {
            let mut b = vec![input[0][k * 512..(k + 1) * 512].to_vec(), input[1][k * 512..(k + 1) * 512].to_vec()];
            p.process(&mut b, &[]);
            finite &= b.iter().flatten().all(|v| v.is_finite());
            peak = b.iter().flatten().filter(|v| v.is_finite()).fold(peak, |m, v| m.max(v.abs()));
        }
        (finite, peak)
    }

    /// The continuous parameters a host would automate (not stepped, hidden, read-only or the
    /// bypass), minus `skip`.
    pub fn continuous(&self, skip: &[&str]) -> Vec<ParamInfo> {
        let p = ClapInstance::new(self.entry, &self.id);
        p.params().into_iter().filter(|i| !i.stepped && !i.internal && i.max > i.min && !skip.contains(&i.name.as_str())).collect()
    }

    /// Steps `param` from its minimum to its maximum (and back, on a second instance) in one
    /// sample, with the test signal playing, and measures the click (see [`Step`]).
    pub fn step(&self, param: &ParamInfo) -> Step {
        let rate = self.sample_rate;
        // A change may be heard only a latency later: the windows wait for it.
        let late = self.offline_instance(rate).latency() as usize;
        let n = (1.0 * rate) as usize + late;
        let jump = (0.4 * rate) as usize + 37;
        let window = (0.1 * rate) as usize;
        let block = 256;
        // A plugin without sample-accurate automation applies the change where its host block
        // starts, up to a block before `jump`: the "during" window opens there, or a click on the
        // change itself would count as "before" and pass.
        let start = jump - jump % block;
        let input = test_signal(rate, n);
        let params = self.instance(rate).params();
        let held: Vec<ParamChange> = self
            .hold
            .iter()
            .filter(|(name, _)| *name != param.name)
            .map(|(name, value)| {
                let id = params.iter().find(|i| i.name == *name).unwrap_or_else(|| panic!("no parameter {name:?} to hold")).id;
                ParamChange { offset: 0, id, value: *value }
            })
            .collect();
        let measure = |from: f64, to: f64| -> f64 {
            let mut p = self.offline_instance(rate);
            let mut out: [Vec<f32>; 2] = [Vec::with_capacity(n), Vec::with_capacity(n)];
            let mut at = 0;
            let mut first = true;
            while at < n {
                let len = block.min(n - at);
                let mut changes = Vec::new();
                if first {
                    changes.extend_from_slice(&held);
                    changes.push(ParamChange { offset: 0, id: param.id, value: from });
                    first = false;
                }
                if (at..at + len).contains(&jump) {
                    changes.push(ParamChange { offset: (jump - at) as u32, id: param.id, value: to });
                }
                let mut b = vec![input[0][at..at + len].to_vec(), input[1][at..at + len].to_vec()];
                p.process(&mut b, &changes);
                out[0].extend_from_slice(&b[0]);
                out[1].extend_from_slice(&b[1]);
                at += len;
            }
            // MITEFX_GATES_DUMP=<dir>: the output of every step, as raw f32 (`<param>-<up|down>.f32`).
            if let Some(dir) = std::env::var_os("MITEFX_GATES_DUMP") {
                let name = format!("{}-{}.f32", param.name.replace(' ', "_"), if to > from { "up" } else { "down" });
                let bytes: Vec<u8> = out[0].iter().flat_map(|v| v.to_le_bytes()).collect();
                let _ = std::fs::write(std::path::Path::new(&dir).join(name), bytes);
            }
            // Both channels: a pan or balance silences one of them.
            let d2 = |range: std::ops::Range<usize>| out.iter().flat_map(|o| range.clone().map(move |i| (o[i] - 2.0 * o[i - 1] + o[i - 2]).abs())).fold(0.0f32, f32::max);
            let before = d2(start - window..start);
            // A lookahead steps once it has settled.
            let settle = (f64::from(mite_dsp::smooth::SETTLE_MS) * 0.001 * rate) as usize;
            let during = d2(start..start + window + settle + late);
            let after = d2(n - window..n);
            let floor = before.max(after).max(1e-6);
            20.0 * f64::from(during / floor).log10()
        };
        Step { param: param.name.clone(), up_db: measure(param.min, param.max), down_db: measure(param.max, param.min) }
    }

    /// Drags `params` end to end over a second, all at once, under a steady tone, then lets go: how
    /// often the latency changed (each time the sound dips and the host lines its tracks up again).
    pub fn latency_changes_in_a_drag(&self, params: &[ParamInfo]) -> usize {
        let (rate, block) = (self.sample_rate, 256);
        let mut p = self.offline_instance(rate);
        let blocks = |seconds: f64| (seconds * rate) as usize / block;
        let (rest, drag, after) = (blocks(0.2), blocks(1.0), blocks(0.5));
        let input = test_signal(rate, (rest + drag + after) * block);
        let (mut last, mut changes) = (None, 0);
        for k in 0..rest + drag + after {
            let t = (k as f64 - rest as f64) / drag as f64;
            let at = |i: &ParamInfo| ParamChange { offset: 0, id: i.id, value: i.min + (i.max - i.min) * t.clamp(0.0, 1.0) };
            let set: Vec<ParamChange> = if k == 0 || (0.0..=1.0).contains(&t) { params.iter().map(at).collect() } else { Vec::new() };
            let mut b = vec![input[0][k * block..(k + 1) * block].to_vec(), input[1][k * block..(k + 1) * block].to_vec()];
            p.process(&mut b, &set);
            // The first value set may itself be a change.
            if k >= rest {
                let now = p.latency();
                changes += usize::from(last.is_some_and(|l| l != now));
                last = Some(now);
            }
        }
        changes
    }

    /// Each parameter whose text a host cannot rely on, and why: a value that reads back as
    /// something that shows differently, an empty text, or typed nonsense taken as a value that
    /// is not a number or lies outside the range.
    pub fn parameter_text(&self) -> Vec<String> {
        let p = ClapInstance::new(self.entry, &self.id);
        let mut bad = Vec::new();
        for i in p.params() {
            for k in 0..=16 {
                let v = i.min + (i.max - i.min) * f64::from(k) / 16.0;
                let v = if i.stepped { v.round() } else { v };
                let text = p.value_to_text(i.id, v).unwrap_or_default();
                if text.trim().is_empty() {
                    bad.push(format!("{}: no text at {v}", i.name));
                    break;
                }
                let Some(back) = p.text_to_value(i.id, &text) else {
                    bad.push(format!("{}: refuses its own text {text:?}", i.name));
                    break;
                };
                let again = p.value_to_text(i.id, back).unwrap_or_default();
                if again != text {
                    bad.push(format!("{}: {text:?} typed back shows {again:?}", i.name));
                    break;
                }
            }
            for typed in ["", " ", "-", "nan", "NaN", "inf", "-inf", "1e999", "-1e999", "abc", "1.2.3", "−", "∞", "9".repeat(60).as_str()] {
                if let Some(v) = p.text_to_value(i.id, typed) {
                    if !v.is_finite() || v < i.min - 1e-6 || v > i.max + 1e-6 {
                        bad.push(format!("{}: typing {typed:?} sets {v}", i.name));
                        break;
                    }
                }
            }
        }
        bad
    }

    /// Parameters a host's list cannot tell apart, or whose default lies outside their range.
    pub fn parameter_list(&self) -> Vec<String> {
        let p = ClapInstance::new(self.entry, &self.id);
        let mut seen = std::collections::HashSet::new();
        let mut bad = Vec::new();
        for i in p.params() {
            if i.name.trim().is_empty() || !seen.insert(i.name.to_lowercase()) {
                bad.push(format!("{:?}: empty or used twice", i.name));
            }
            if !(i.default >= i.min && i.default <= i.max) {
                bad.push(format!("{}: default {} outside {}…{}", i.name, i.default, i.min, i.max));
            }
        }
        bad
    }

    /// Loads states no plugin wrote (cut short, wrong types, extreme numbers) and plays after
    /// each: which left the output non-finite. (A panic in the plugin aborts the test.)
    pub fn broken_states(&self) -> Vec<String> {
        let good = self.instance(self.sample_rate).save();
        let json: serde_json::Value = serde_json::from_slice(&good).expect("the state is JSON");
        let mut cases: Vec<(String, Vec<u8>)> = vec![
            ("empty".into(), Vec::new()),
            ("not JSON".into(), b"MiteFX".to_vec()),
            ("null".into(), b"null".to_vec()),
            ("{}".into(), b"{}".to_vec()),
        ];
        for cut in [1, good.len() / 3, good.len() / 2, good.len().saturating_sub(1)] {
            cases.push((format!("cut to {cut} bytes"), good[..cut].to_vec()));
        }
        let mut with = |name: &str, f: &dyn Fn(&mut serde_json::Value)| {
            let mut j = json.clone();
            f(&mut j);
            cases.push((name.to_owned(), serde_json::to_vec(&j).expect("JSON")));
        };
        let each = |j: &mut serde_json::Value, key: &str, f: &dyn Fn(&mut serde_json::Value)| {
            if let Some(o) = j.get_mut(key).and_then(|v| v.as_object_mut()) {
                o.values_mut().for_each(f);
            }
        };
        with("numbers of 1e30", &|j| {
            each(j, "params", &|v| {
                if let Some(o) = v.as_object_mut() {
                    o.values_mut().for_each(|x| if x.is_f64() { *x = 1e30.into() } else if x.is_i64() { *x = i64::from(i32::MAX).into() });
                }
            });
        });
        with("numbers of −1e30", &|j| {
            each(j, "params", &|v| {
                if let Some(o) = v.as_object_mut() {
                    o.values_mut().for_each(|x| if x.is_f64() { *x = (-1e30).into() } else if x.is_i64() { *x = i64::from(i32::MIN).into() });
                }
            });
        });
        with("parameters as text", &|j| each(j, "params", &|v| *v = "x".into()));
        with("fields emptied", &|j| each(j, "fields", &|v| *v = "".into()));
        with("fields of another type", &|j| each(j, "fields", &|v| *v = "[1,{\"a\":null}]".into()));
        with("no parameters", &|j| j["params"] = serde_json::json!({}));
        let input = test_signal(self.sample_rate, 8 * 512);
        cases
            .into_iter()
            .filter_map(|(name, state)| {
                let mut p = ClapInstance::new(self.entry, &self.id);
                // Refusing it is fine; whatever it did, the plugin must still play.
                p.load(&state);
                p.hold_keys(&self.keys);
                p.activate(self.sample_rate, MAX_BLOCK);
                let mut finite = true;
                for k in 0..8 {
                    let mut b: Vec<Vec<f32>> = input.iter().map(|c| c[k * 512..(k + 1) * 512].to_vec()).collect();
                    p.process(&mut b, &[]);
                    finite &= b.iter().flatten().all(|v| v.is_finite());
                }
                (!finite).then_some(name)
            })
            .collect()
    }

    /// `rounds` sets of random values for every parameter a host can automate, each played for a
    /// few blocks (with the values also changing mid-block): the faults found, each with its
    /// round. The output must stay finite; what is saved must load as the same values.
    pub fn random_settings(&self, rounds: u32) -> Vec<String> {
        let mut bad = Vec::new();
        let mut p = self.instance(self.sample_rate);
        let params: Vec<ParamInfo> = p.params().into_iter().filter(|i| !i.internal).collect();
        let input = test_signal(self.sample_rate, 6 * 512);
        let mut seed = 0x1357_9bdfu32;
        for round in 0..rounds {
            let mut change = |offset: u32| -> Vec<ParamChange> {
                params
                    .iter()
                    .map(|i| {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        // Ends of the range as often as its middle: that is where faults sit.
                        let u = f64::from(seed) / f64::from(u32::MAX);
                        let u = ((u - 0.25) * 2.0).clamp(0.0, 1.0);
                        let v = i.min + (i.max - i.min) * u;
                        ParamChange { offset, id: i.id, value: if i.stepped { v.round() } else { v } }
                    })
                    .collect()
            };
            for k in 0..6 {
                let changes = if k == 0 { change(0) } else if k == 3 { change(200) } else { Vec::new() };
                let mut b: Vec<Vec<f32>> = input.iter().map(|c| c[k * 512..(k + 1) * 512].to_vec()).collect();
                p.process(&mut b, &changes);
                if let Some(at) = b.iter().flatten().position(|v| !v.is_finite()) {
                    bad.push(format!("round {round}, block {k}: sample {at} is not finite"));
                    p.reset();
                }
            }
            if round % 8 == 7 {
                let copy = ClapInstance::new(self.entry, &self.id);
                if !copy.load(&p.save()) {
                    bad.push(format!("round {round}: its own state does not load"));
                    continue;
                }
                for i in &params {
                    let (a, b) = (p.param_value(i.id).unwrap_or(f64::NAN), copy.param_value(i.id).unwrap_or(f64::NAN));
                    if a.is_nan() || b.is_nan() || (a - b).abs() > 1e-5 * (i.max - i.min) {
                        bad.push(format!("round {round}: {} saved as {a}, loaded as {b}", i.name));
                    }
                }
            }
        }
        bad.truncate(20);
        bad
    }

    /// Plays the test signal, resets, and plays it again: the largest difference between the
    /// second pass and a fresh instance's first (BLUEPRINT §5 rule 14). Offline, so a kernel
    /// designed on a worker is there from the block that asked for it.
    pub fn reset_replay(&self) -> f32 {
        let n = (0.75 * self.sample_rate) as usize / 512;
        let input = test_signal(self.sample_rate, n * 512);
        let fresh = || self.offline_instance(self.sample_rate);
        let play = |p: &mut ClapInstance| -> Vec<f32> {
            let mut out = Vec::with_capacity(2 * n * 512);
            for k in 0..n {
                let mut b: Vec<Vec<f32>> = input.iter().map(|c| c[k * 512..(k + 1) * 512].to_vec()).collect();
                p.process(&mut b, &[]);
                out.extend(b.into_iter().flatten());
            }
            out
        };
        let mut p = fresh();
        play(&mut p);
        p.reset();
        let again = play(&mut p);
        play(&mut fresh()).iter().zip(&again).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
    }

    /// Sound, silence longer than any plugin remembers, sound: the largest difference between the
    /// second sound out of a plugin that slept ([`crate::rest`]) and out of one kept awake by an
    /// input too small to hear (−174 dBFS); the same between two kept awake, one through a longer
    /// silence (what runs freely, an LFO or a drift, is elsewhere by then anyway); and how long a
    /// block of the silence's last second took, µs (asleep, awake).
    pub fn sleep(&self) -> (f32, f32, [f64; 2]) {
        const B: usize = 512;
        let rate = self.sample_rate;
        let sound = test_signal(rate, rate as usize / B * B);
        let blocks = ((crate::rest::MEMORY_S + 14.0) * rate as f32) as usize / B;
        let play = |hum: f32, blocks: usize| -> (Vec<f32>, f64) {
            let mut p = self.instance(rate);
            let pass = |p: &mut ClapInstance| -> Vec<f32> {
                (0..sound[0].len() / B).flat_map(|k| {
                    let mut b: Vec<Vec<f32>> = sound.iter().map(|c| c[k * B..(k + 1) * B].to_vec()).collect();
                    p.process(&mut b, &[]);
                    b.into_iter().flatten()
                }).collect()
            };
            pass(&mut p);
            let mut took: Vec<f64> = Vec::new();
            for _ in 0..blocks {
                let mut b = vec![(0..B).map(|i| if i % 2 == 0 { hum } else { -hum }).collect::<Vec<f32>>(); 2];
                let t = std::time::Instant::now();
                p.process(&mut b, &[]);
                took.push(t.elapsed().as_secs_f64() * 1e6);
            }
            let mut end = took.split_off(took.len() - rate as usize / B);
            end.sort_by(f64::total_cmp);
            (pass(&mut p), end[end.len() / 2])
        };
        let ((a, slept), (b, woke), (c, _)) = (play(0.0, blocks), play(2e-9, blocks), play(2e-9, blocks + 37));
        let apart = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
        (apart(&a, &b), apart(&b, &c), [slept, woke])
    }

    /// A learned controller against the host moving the same parameter to the same value at the same
    /// sample: the largest difference between the two outputs, and whether the parameter got
    /// there and the link is still in a state saved then. The window is never opened.
    pub fn midi_learn(&self) -> (f32, bool, bool) {
        const CC: u8 = 20;
        let p = self.instance(self.sample_rate);
        let mut state: serde_json::Value = serde_json::from_slice(&p.save()).expect("JSON");
        // The first parameter of the sound: the IDs in the state are text, the host's a hash, so
        // it is found by what the controller moves.
        let infos = p.params();
        if infos.is_empty() {
            return (0.0, true, true);
        }
        let ids: Vec<String> = state["params"].as_object().expect("params").keys().cloned().collect();
        let value = |p: &ClapInstance, i: &ParamInfo| p.param_value(i.id).unwrap_or(f64::NAN);
        let input = test_signal(self.sample_rate, 40 * 512);
        let play = |p: &mut ClapInstance, move_it: &mut dyn FnMut(&mut ClapInstance, &mut Vec<Vec<f32>>)| -> Vec<f32> {
            (0..40).flat_map(|k| {
                let mut b: Vec<Vec<f32>> = input.iter().map(|c| c[k * 512..(k + 1) * 512].to_vec()).collect();
                if k == 10 { move_it(p, &mut b) } else { p.process(&mut b, &[]) }
                b.into_iter().flatten()
            }).collect()
        };
        // A dial to its middle; in a plugin of switches only, one of those to an end.
        for (id, to) in [64u8, 127, 0].iter().flat_map(|to| ids.iter().map(move |id| (id, *to))) {
            state["fields"][crate::midi::MIDI_KEY] = format!("{CC}={id}").into();
            let linked = serde_json::to_vec(&state).expect("JSON");
            let fresh = || {
                let mut p = ClapInstance::new(self.entry, &self.id);
                assert!(p.load(&linked), "the state did not load");
                p.set_render_offline(true);
                p.hold_keys(&self.keys);
                p.activate(self.sample_rate, MAX_BLOCK);
                p
            };
            let mut p = fresh();
            let before: Vec<f64> = infos.iter().map(|i| value(&p, i)).collect();
            let by_controller = play(&mut p, &mut |p, b| p.control(b, &[Controller { offset: 100, channel: 3, cc: CC, value: to }]));
            let Some(k) = infos.iter().zip(&before).position(|(i, b)| !i.internal && i.stepped != (to == 64) && (value(&p, i) - b).abs() > 1e-6) else { continue };
            let i = &infos[k];
            let there = (value(&p, i) - (i.min + (i.max - i.min) * f64::from(to) / 127.0)).abs() < 1e-3;
            let kept = String::from_utf8_lossy(&p.save()).contains(&format!("{CC}={id}"));
            let to = value(&p, &infos[k]);
            let by_host = play(&mut fresh(), &mut |p, b| p.process(b, &[ParamChange { offset: 100, id: infos[k].id, value: to }]));
            let apart = by_controller.iter().zip(&by_host).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            return (apart, there, kept);
        }
        panic!("no parameter follows a controller");
    }

    /// With the parameter named `Bypass` on, the output against the input delayed by the
    /// latency reported: the largest difference once settled, dBFS. `None` without the parameter.
    pub fn bypass_null(&self) -> Option<f64> {
        let mut p = self.instance(self.sample_rate);
        let id = p.params().into_iter().find(|i| i.name.eq_ignore_ascii_case("bypass"))?.id;
        let input = test_signal(self.sample_rate, 2 * self.sample_rate as usize / 512 * 512);
        let mut out = [Vec::new(), Vec::new()];
        for k in 0..input[0].len() / 512 {
            let mut b: Vec<Vec<f32>> = input.iter().map(|c| c[k * 512..(k + 1) * 512].to_vec()).collect();
            let on = [ParamChange { offset: 0, id, value: 1.0 }];
            p.process(&mut b, if k == 0 { &on } else { &[] });
            for (o, b) in out.iter_mut().zip(b) {
                o.extend(b);
            }
        }
        let latency = p.latency() as usize;
        let n = input[0].len();
        let worst = (0..2).flat_map(|c| (n / 2..n).map(move |i| (c, i))).map(|(c, i)| (out[c][i] - input[c][i - latency]).abs()).fold(0.0f32, f32::max);
        Some(20.0 * f64::from(worst.max(1e-12)).log10())
    }

    /// The stepped parameters (switches and choices), minus `skip`.
    pub fn stepped(&self, skip: &[&str]) -> Vec<ParamInfo> {
        let p = ClapInstance::new(self.entry, &self.id);
        p.params().into_iter().filter(|i| i.stepped && !i.internal && i.max > i.min && !skip.contains(&i.name.as_str())).collect()
    }
}

/// The gate tests for a plugin crate's `tests/gates.rs`:
///
/// ```ignore
/// mite_plugin::gate_tests!(mite_comp, MiteComp, "mite_comp", block_tolerance = 0.0, skip = []);
/// ```
///
/// `block_tolerance` is the largest difference allowed between block sizes (0: bit-identical);
/// `skip` names parameters left out of the ramp test (each with its reason beside it); the
/// optional `hold = [("LFO 1 Rate", 0.02)]` sets parameters first in it (see [`Gates::holding`]).
/// An instrument adds `keys = [48, 60]`, held throughout (see [`Gates::playing`]).
#[macro_export]
macro_rules! gate_tests {
    ($krate:ident, $plugin:ident, $prefix:literal, block_tolerance = $tol:expr, skip = [$($skip:literal),* $(,)?]) => {
        $crate::gate_tests!($krate, $plugin, $prefix, block_tolerance = $tol, skip = [$($skip),*], hold = []);
    };
    ($krate:ident, $plugin:ident, $prefix:literal, block_tolerance = $tol:expr, skip = [$($skip:literal),* $(,)?], hold = [$(($hold:literal, $value:expr)),* $(,)?]) => {
        $crate::gate_tests!($krate, $plugin, $prefix, block_tolerance = $tol, skip = [$($skip),*], hold = [$(($hold, $value)),*], keys = []);
    };
    ($krate:ident, $plugin:ident, $prefix:literal, block_tolerance = $tol:expr, skip = [$($skip:literal),* $(,)?], hold = [$(($hold:literal, $value:expr)),* $(,)?], keys = [$($key:literal),* $(,)?]) => {
        fn gates() -> $crate::gates::Gates {
            use nih_plug::prelude::ClapPlugin;
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden");
            let g = $crate::gates::Gates::new(&$krate::clap_entry, $krate::$plugin::CLAP_ID).with_golden_state(&dir, $prefix);
            $(let g = g.holding($hold, $value);)*
            let g = g.playing(&[$($key),*]);
            g
        }

        /// Windows gives a thread 1 MB of stack (Linux 8 MB), and a host creates and runs a plugin
        /// on such threads: nothing may need more (Sat once overflowed it on Windows only).
        #[test]
        fn it_runs_on_a_one_megabyte_stack() {
            let g = gates();
            std::thread::Builder::new()
                .stack_size(1 << 20)
                .spawn(move || g.smoke())
                .expect("a thread")
                .join()
                .expect("the plugin panicked on a 1 MB stack");
        }

        #[test]
        fn the_output_is_the_same_at_every_block_size() {
            let tol: f32 = $tol;
            let all = gates().block_sizes(1.0);
            for (blocks, diff) in &all {
                println!("blocks {blocks}: max difference {diff:e}");
            }
            let bad: Vec<String> = all.iter().filter(|(_, d)| *d > tol).map(|(b, d)| format!("{b}: {d:e}")).collect();
            assert!(bad.is_empty(), "allowed {tol}; over it: {}", bad.join(", "));
        }

        #[test]
        fn every_sample_rate_from_44_1_to_384_khz_works() {
            for (rate, r) in gates().sample_rates() {
                let (peak, latency) = r.unwrap_or_else(|e| panic!("{rate} Hz: {e}"));
                println!("{rate} Hz: peak {peak:.3}, latency {latency}");
                assert!(peak < 8.0, "{rate} Hz: peak {peak}");
                assert!(f64::from(latency) < rate, "{rate} Hz: latency {latency}");
            }
        }

        #[test]
        fn nan_and_inf_recover_through_reset() {
            let (finite, peak) = gates().nan_recovery();
            println!("after reset: peak {peak}");
            assert!(finite, "non-finite output after reset");
        }

        $crate::robustness_tests!(skip = [$($skip),*]);

        #[test]
        fn no_continuous_parameter_clicks_when_it_jumps_end_to_end() {
            let g = gates();
            let mut steps: Vec<_> = g.continuous(&[$($skip),*]).iter().map(|p| g.step(p)).collect();
            steps.sort_by(|a, b| b.worst_db().total_cmp(&a.worst_db()));
            for s in steps.iter().take(12) {
                println!("{:<32} up {:+6.1} dB  down {:+6.1} dB", s.param, s.up_db, s.down_db);
            }
            let clicks: Vec<_> = steps.iter().filter(|s| s.worst_db() > 6.0).map(|s| format!("{} ({:+.1} dB)", s.param, s.worst_db())).collect();
            assert!(clicks.is_empty(), "{} of {} click: {}", clicks.len(), steps.len(), clicks.join(", "));
        }
    };
}

/// The gates every plugin passes without exceptions, over the test file's own `gates()`
/// ([`gate_tests!`] includes them).
#[macro_export]
macro_rules! robustness_tests {
    (skip = [$($skip:literal),* $(,)?]) => {
        #[test]
        fn every_value_a_host_shows_can_be_typed_back() {
            let bad = gates().parameter_text();
            assert!(bad.is_empty(), "{} parameters:\n{}", bad.len(), bad.join("\n"));
        }

        /// Turning a knob that moves the latency (Lookahead) switched it at every step: the sound
        /// stuttered (user, 2026-12-30). It waits for the hand to stop: one dip.
        #[test]
        fn dragging_a_knob_moves_the_latency_once() {
            let g = gates();
            let params = g.continuous(&[]);
            if g.latency_changes_in_a_drag(&params) > 1 {
                // Which one: each by itself.
                let bad: Vec<String> = params.chunks(1).map(|p| (&p[0].name, g.latency_changes_in_a_drag(p))).filter(|(_, n)| *n > 1).map(|(p, n)| format!("{p}: {n} times")).collect();
                panic!("only together, or: {}", bad.join(", "));
            }
        }

        #[test]
        fn a_host_can_tell_the_parameters_apart() {
            let bad = gates().parameter_list();
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }

        #[test]
        fn a_broken_state_neither_crashes_it_nor_breaks_the_sound() {
            let bad = gates().broken_states();
            assert!(bad.is_empty(), "not finite after: {}", bad.join(", "));
        }

        #[test]
        fn random_settings_stay_finite_and_save_as_they_are() {
            let bad = gates().random_settings(48);
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }

        #[test]
        fn a_reset_plays_like_a_fresh_start() {
            let diff = gates().reset_replay();
            println!("largest difference {diff:e}");
            assert!(diff < 1e-5, "{diff:e}");
        }

        #[test]
        fn sleep_in_silence_is_not_heard() {
            let (diff, free, [slept, woke]) = gates().sleep();
            println!("largest difference {diff:e} (after a longer silence {free:e}); a silent block {slept:.1} µs asleep, {woke:.1} µs awake");
            // (1e-3 is 0.03 dB on this signal: the end of a long release.)
            assert!(diff < 1e-3 + 4.0 * free, "{diff:e}, {free:e} awake");
        }

        /// MIDI learn: as good as the host's own automation, with the window closed.
        #[test]
        fn a_learned_controller_moves_its_parameter_like_the_host_does() {
            let (apart, there, kept) = gates().midi_learn();
            assert!(there && kept, "got there: {there}, still saved: {kept}");
            assert!(apart < 1e-6, "{apart:e} from the host's own move");
        }

        #[test]
        fn bypass_is_the_input_at_the_latency_reported() {
            if let Some(db) = gates().bypass_null() {
                println!("bypass leaves {db:.0} dBFS");
                assert!(db < -120.0, "{db:.1} dBFS");
            }
        }

        /// Every switch and choice, flipped under a steady tone. A fade's own corner reads up to
        /// +9 dB; a hard switch +20 dB and more.
        #[test]
        fn no_switch_clicks() {
            let g = gates();
            let mut steps: Vec<_> = g.stepped(&[$($skip),*]).iter().map(|p| g.step(p)).collect();
            steps.sort_by(|a, b| b.worst_db().total_cmp(&a.worst_db()));
            for s in steps.iter().filter(|s| s.worst_db() > 6.0) {
                println!("SWITCH {:<32} up {:+6.1} dB  down {:+6.1} dB", s.param, s.up_db, s.down_db);
            }
            let bad: Vec<String> = steps.iter().filter(|s| s.worst_db() > 12.0).map(|s| format!("{}: {:+.1} dB", s.param, s.worst_db())).collect();
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }
    };
}
