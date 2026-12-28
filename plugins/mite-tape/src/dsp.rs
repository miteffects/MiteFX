//! Mite Tape's engine: the tape machine (`mite_dsp::tape`, oversampled 4×), mix against the
//! latency-aligned dry signal, output gain and bypass; and the telemetry: peak in and out per 10 ms
//! slice, whatever the host's block size, and the input and output for the spectrum.

use mite_core::{SpectrumTap, StereoMeter};
use mite_dsp::auto_gain::{whole, AutoGain, AutoLink, Measured, Sample, PARTS};
use mite_dsp::analyzer::{Analyzer, LogSpectrum, SPECTRUM_POINTS};
use mite_dsp::output::DryDelay;
use mite_dsp::tape::{Machine, MachineSettings, MachineTelemetry, Speed, Standard, MAX_BLOCK};
use mite_dsp::{db_to_gain, gain_to_db, LinearSmoother, MINUS_INFINITY_DB};

use crate::params::TapeSettings;

/// The machine's oversampling (Sat's default; the core's harmonics fold back far less).
pub const FACTOR: usize = 4;
/// Peak meters: one reading per slice this long.
const METER_SLICE_MS: f32 = 10.0;
/// Auto gain gives back at most this much either way, dB.
pub const AUTO_MAX_DB: f32 = 18.0;

/// Auto gain, as FabFilter's Saturn 2 makes up its tape styles (user, 2026-12-19: "just implement
/// same auto makeup that fabfilter has"; the loudness meter it replaced made a quiet section come
/// out up to 6 dB louder after a loud one): from the settings alone, the deck's gain for a 1 kHz
/// sine at this level taken back, so every playback is the same. Quieter material comes out a
/// little louder, louder material quieter, as the tape compresses it.
pub const AUTO_REF_DB: f32 = -14.0;
/// The deck's gain is measured (not modelled: the core, its emphasis and the heads all play a
/// part) at these record levels and biases, per speed and equaliser, and built in
/// (`auto_gain.rs`): measured by the plugin itself, on a thread, it took seconds, read as a
/// neighbour's until then, and crashed a Windows host that unloaded the plugin meanwhile.
const TABLE_DRIVE_STEP: f32 = 2.0;
const TABLE_DRIVES: usize = ((mite_dsp::tape::DRIVE_DB.1 - mite_dsp::tape::DRIVE_DB.0) / TABLE_DRIVE_STEP) as usize + 1;
const TABLE_BIASES: usize = 5;
/// The auto gain glide, ms (record level and bias glide over 20 ms in the deck).
const AUTO_GLIDE_MS: f32 = 20.0;

/// The deck's gain, dB, for the reference sine: by record level, then bias.
pub(crate) type GainTable = [[f32; TABLE_BIASES]; TABLE_DRIVES];

fn table_index(speed: Speed, standard: Standard) -> usize {
    speed.index() * Standard::ALL.len() + standard.index()
}

/// The makeup auto gain gives the deck as `s` sets it, dB (what the deck takes from the reference
/// sine, given back). Allocation-free.
pub fn auto_makeup_db(s: &MachineSettings) -> f32 {
    let t = &crate::auto_gain::TABLES[table_index(s.speed, s.standard)];
    let x = ((s.drive_db.clamp(mite_dsp::tape::DRIVE_DB.0, mite_dsp::tape::DRIVE_DB.1) - mite_dsp::tape::DRIVE_DB.0) / TABLE_DRIVE_STEP).min((TABLE_DRIVES - 1) as f32);
    let y = ((s.bias.clamp(-1.0, 1.0) + 1.0) / 2.0 * (TABLE_BIASES - 1) as f32).min((TABLE_BIASES - 1) as f32);
    let (i, j) = ((x as usize).min(TABLE_DRIVES - 2), (y as usize).min(TABLE_BIASES - 2));
    let (fx, fy) = (x - i as f32, y - j as f32);
    let at = |ii: usize, jj: usize| t[ii][jj];
    let g = (at(i, j) * (1.0 - fx) + at(i + 1, j) * fx) * (1.0 - fy) + (at(i, j + 1) * (1.0 - fx) + at(i + 1, j + 1) * fx) * fy;
    (-g).clamp(-AUTO_MAX_DB, AUTO_MAX_DB)
}

impl Measured for TapeSettings {
    const FULL_RANGE: bool = true;

    fn question(&self) -> Self {
        // Wow, flutter and hiss say nothing about the loudness of the music.
        Self { machine: MachineSettings { wow: 0.0, flutter: 0.0, hiss: 0.0, ..self.machine }, mix: 1.0, out_db: 0.0, bypass: false, auto_gain: false }
    }

    fn law_db(&self) -> [f32; PARTS] {
        whole(auto_makeup_db(&self.machine))
    }

    fn makeup_db(&self, sound: &Sample) -> [Option<f32>; PARTS] {
        let s = self.question();
        let mut machine = Machine::new(sound.rate, FACTOR, &s.machine);
        machine.prepare(sound.rate, FACTOR, &s.machine);
        machine.reset(&s.machine);
        let out = sound.play(|x, _| {
            for at in (0..x[0].len()).step_by(MAX_BLOCK) {
                let end = (at + MAX_BLOCK).min(x[0].len());
                let mut parts = x.iter_mut().map(|c| &mut c[at..end]);
                match (parts.next(), parts.next()) {
                    (Some(l), Some(r)) => machine.process(&mut [l, r], &s.machine),
                    (Some(m), None) => machine.process(&mut [m], &s.machine),
                    _ => {}
                }
            }
        });
        whole(sound.lost_db(&sound.main, &out, machine.latency()))
    }
}

pub struct TapeEngine {
    /// Auto gain measured on the sound itself; without it, the law from the settings.
    auto_link: Option<AutoLink<TapeSettings>>,
    machine: Machine,
    dry: DryDelay,
    wet: [Vec<f32>; 2],
    mix: LinearSmoother,
    gain: LinearSmoother,
    bypass: LinearSmoother,
    /// Auto gain: the makeup from the settings (linear), gliding.
    auto: LinearSmoother,
    fs: f32,
    slice_len: usize,
    slice_pos: usize,
    /// Peak in L, R and out L, R over the slice so far (linear).
    peaks: [f32; 4],
}

impl TapeEngine {
    pub fn new(sample_rate: f32, s: &TapeSettings) -> Self {
        let mut e = Self {
            auto_link: None,
            machine: Machine::new(sample_rate, FACTOR, &s.machine),
            dry: DryDelay::new(1, MAX_BLOCK),
            wet: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            mix: LinearSmoother::new(1.0),
            gain: LinearSmoother::new(1.0),
            bypass: LinearSmoother::new(0.0),
            auto: LinearSmoother::new(1.0),
            fs: sample_rate,
            slice_len: 1,
            slice_pos: 0,
            peaks: [0.0; 4],
        };
        e.prepare(sample_rate, s);
        e
    }

    /// Measures the auto gain on the sound from now on. Allocates, starts its worker.
    pub fn measure_auto(&mut self, shared: std::sync::Arc<AutoGain>) {
        self.auto_link = Some(AutoLink::new(shared, self.fs, &TapeSettings::default()));
    }

    /// Whether the host renders offline (then a change of settings waits for its auto gain).
    pub fn set_offline(&mut self, offline: bool) {
        if let Some(a) = &mut self.auto_link {
            a.set_offline(offline);
        }
    }

    /// Sizes everything for `sample_rate`. Allocates.
    pub fn prepare(&mut self, sample_rate: f32, s: &TapeSettings) {
        self.fs = sample_rate;
        if let Some(a) = &mut self.auto_link {
            a.prepare(sample_rate);
        }
        self.machine.prepare(sample_rate, FACTOR, &s.machine);
        let latency = self.machine.latency();
        self.dry = DryDelay::new(latency, MAX_BLOCK);
        self.dry.set_delay(latency);
        for sm in [&mut self.mix, &mut self.gain, &mut self.bypass] {
            sm.set_ramp(sample_rate, 20.0);
        }
        self.auto.set_ramp(sample_rate, AUTO_GLIDE_MS);
        // Bypass and mix fade as S curves (a straight fade kinks where it starts and ends).
        self.bypass.set_s_curve(true);
        self.mix.set_s_curve(true);
        self.slice_len = ((METER_SLICE_MS * 0.001 * sample_rate).round() as usize).max(1);
        self.reset(s);
    }

    /// Clears the state and snaps every glide to `s`.
    pub fn reset(&mut self, s: &TapeSettings) {
        self.machine.reset(&s.machine);
        self.dry.reset();
        self.mix.reset(s.mix.clamp(0.0, 1.0));
        self.gain.reset(db_to_gain(s.out_db));
        self.bypass.reset(if s.bypass { 1.0 } else { 0.0 });
        self.auto.reset(self.auto_target(s));
        self.slice_pos = 0;
        self.peaks = [0.0; 4];
    }

    /// The latency, samples (the oversampler's round trip and the transport's centre; constant).
    pub fn latency(&self) -> usize {
        self.machine.latency()
    }

    /// What auto gain gives back now, dB (0 when off).
    pub fn auto_gain_db(&self) -> f32 {
        gain_to_db(self.auto.current())
    }

    /// The makeup `s` asks for, linear (1 with auto gain off).
    fn auto_target(&self, s: &TapeSettings) -> f32 {
        if s.auto_gain { db_to_gain(auto_makeup_db(&s.machine) + self.auto_link.as_ref().map_or(0.0, AutoLink::offset_db)) } else { 1.0 }
    }

    pub fn telemetry(&self) -> MachineTelemetry {
        self.machine.telemetry()
    }

    /// One or two channels in place. `meters`: input and output peaks; `spectra`: the input and
    /// the output (mono).
    #[allow(clippy::needless_range_loop)] // channels and their buffers indexed together
    pub fn process(&mut self, channels: &mut [&mut [f32]], s: &TapeSettings, meters: Option<[&StereoMeter; 2]>, spectra: Option<[&SpectrumTap; 2]>) {
        let n_ch = channels.len().min(2);
        if n_ch == 0 {
            return;
        }
        let len = channels.iter().map(|c| c.len()).min().unwrap_or(0);
        self.mix.set_target(s.mix.clamp(0.0, 1.0));
        self.gain.set_target(db_to_gain(s.out_db));
        self.bypass.set_target(if s.bypass { 1.0 } else { 0.0 });
        if let Some(a) = &mut self.auto_link {
            a.follow([&channels[0][..len], &channels[n_ch - 1][..len]], None, s);
        }
        self.auto.set_target(self.auto_target(s));
        let mut start = 0;
        while start < len {
            let n = (len - start).min(MAX_BLOCK).min(self.slice_len - self.slice_pos);
            let end = start + n;
            for c in 0..n_ch {
                self.wet[c][..n].copy_from_slice(&channels[c][start..end]);
                let p = channels[c][start..end].iter().fold(0.0f32, |m, v| m.max(v.abs()));
                self.peaks[c] = self.peaks[c].max(p);
            }
            if let Some([pre, _]) = spectra {
                let (l, r) = (&channels[0][start..end], &channels[n_ch - 1][start..end]);
                pre.push(l.iter().zip(r).map(|(a, b)| 0.5 * (a + b)));
            }
            self.dry.write(&channels[0][start..end], (n_ch == 2).then(|| &channels[1][start..end]));
            {
                let [a, b] = &mut self.wet;
                let mut wet: [&mut [f32]; 2] = [&mut a[..n], &mut b[..n]];
                self.machine.process(&mut wet[..n_ch], &s.machine);
            }
            for i in 0..n {
                let (mix, g, bp) = (self.mix.next_value(), self.gain.next_value(), self.bypass.next_value());
                // Auto gain gives back to the tape's side of the mix only.
                let makeup = self.auto.next_value();
                for c in 0..n_ch {
                    let d = self.dry.read(c, i);
                    let w = self.wet[c][i] * makeup;
                    // Mix 0 and bypass are the dry signal bit for bit.
                    let y = if mix == 0.0 { d } else { d + (w - d) * mix } * g;
                    let out = if bp == 1.0 { d } else if bp == 0.0 { y } else { y + (d - y) * bp };
                    channels[c][start + i] = out;
                    self.peaks[2 + c] = self.peaks[2 + c].max(out.abs());
                }
            }
            self.dry.advance(n);
            if let Some([_, post]) = spectra {
                let (l, r) = (&channels[0][start..end], &channels[n_ch - 1][start..end]);
                post.push(l.iter().zip(r).map(|(a, b)| 0.5 * (a + b)));
            }
            if n_ch == 1 {
                self.peaks[1] = self.peaks[0];
                self.peaks[3] = self.peaks[2];
            }
            self.slice_pos += n;
            if self.slice_pos >= self.slice_len {
                if let Some([input, output]) = meters {
                    let db = |v: f32| if v > 0.0 { gain_to_db(v) } else { MINUS_INFINITY_DB };
                    input.store(db(self.peaks[0]), db(self.peaks[1]));
                    output.store(db(self.peaks[2]), db(self.peaks[3]));
                }
                self.peaks = [0.0; 4];
                self.slice_pos = 0;
            }
            start = end;
        }
    }
}

/// The analysis size of [`response`] and the frames it averages.
const RESPONSE_SIZE: usize = 4096;
const RESPONSE_FRAMES: usize = 24;
/// The pink noise [`response`] plays, dBFS RMS: a quiet mix, so it shows the deck's filters and
/// only a little of its saturation (at the record level set; driven harder, the curve sinks as the
/// tape compresses).
pub const RESPONSE_LEVEL_DBFS: f32 = -30.0;

/// The deck's response, dB at each `spectrum_point_freq` (as the spectrum draws): measured, not
/// modelled, by playing pink noise through a machine set as `s` with no wow, flutter or hiss and
/// comparing the spectra in and out. Allocates and takes tens of milliseconds: run it off the
/// audio and UI threads.
pub fn response(s: &MachineSettings, sample_rate: f32) -> Vec<f32> {
    response_at(s, sample_rate, RESPONSE_LEVEL_DBFS)
}

/// [`response`] with the noise at `level_dbfs` (RMS).
pub fn response_at(s: &MachineSettings, sample_rate: f32, level_dbfs: f32) -> Vec<f32> {
    let quiet = MachineSettings { on: true, wow: 0.0, flutter: 0.0, hiss: 0.0, ..*s };
    let mut m = Machine::new(sample_rate, FACTOR, &quiet);
    let latency = m.latency();
    let warm = RESPONSE_SIZE;
    let total = warm + latency + RESPONSE_SIZE * RESPONSE_FRAMES;
    // Pink noise (Kellet's filter, −3 dB/oct, about a mix's balance; white noise is mostly
    // treble, which the slow speeds' record emphasis drives far harder into the core than music),
    // scaled to `level_dbfs` RMS.
    let mut seed = 0x2545_F491u32;
    let mut b = [0.0f32; 7];
    let mut x: Vec<f32> = (0..total)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let w = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.153_852;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let p = b[..6].iter().sum::<f32>() + b[6] + w * 0.5362;
            b[6] = w * 0.115926;
            p
        })
        .collect();
    let rms = (x[warm..].iter().map(|v| v * v).sum::<f32>() / (total - warm) as f32).sqrt();
    let k = db_to_gain(level_dbfs) / rms.max(1e-9);
    x.iter_mut().for_each(|v| *v *= k);
    let mut y = x.clone();
    for block in y.chunks_mut(MAX_BLOCK) {
        m.process(&mut [block], &quiet);
    }
    let mut analyzer = Analyzer::new(RESPONSE_SIZE);
    let bins = analyzer.bins();
    let (mut px, mut py, mut frame) = (vec![0.0f32; bins], vec![0.0f32; bins], vec![0.0f32; bins]);
    for k in 0..RESPONSE_FRAMES {
        let at = warm + k * RESPONSE_SIZE;
        analyzer.analyze_power(&x[at..at + RESPONSE_SIZE], &mut frame);
        px.iter_mut().zip(&frame).for_each(|(a, b)| *a += b);
        analyzer.analyze_power(&y[at + latency..at + latency + RESPONSE_SIZE], &mut frame);
        py.iter_mut().zip(&frame).for_each(|(a, b)| *a += b);
    }
    let log = LogSpectrum::new(RESPONSE_SIZE, f64::from(sample_rate));
    let (mut dx, mut dy) = (vec![0.0f32; SPECTRUM_POINTS], vec![0.0f32; SPECTRUM_POINTS]);
    log.read(&px, &mut dx);
    log.read(&py, &mut dy);
    dy.iter().zip(&dx).map(|(b, a)| b - a).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mite_dsp::analyzer::spectrum_point_freq;
    use mite_dsp::tape::Speed;

    fn sine(n: usize) -> Vec<f32> {
        (0..n).map(|i| (i as f32 * 0.031).sin() * 0.3).collect()
    }

    fn run(s: &TapeSettings, x: &[f32]) -> (Vec<f32>, Vec<f32>, usize) {
        let mut e = TapeEngine::new(48_000.0, s);
        let (mut l, mut r) = (x.to_vec(), x.iter().map(|v| -0.5 * v).collect::<Vec<f32>>());
        for (a, b) in l.chunks_mut(333).zip(r.chunks_mut(333)) {
            e.process(&mut [a, b], s, None, None);
        }
        (l, r, e.latency())
    }

    #[test]
    fn bypass_and_mix_zero_are_the_input_at_the_latency() {
        let x = sine(9600);
        for s in [TapeSettings { bypass: true, ..TapeSettings::default() }, TapeSettings { mix: 0.0, ..TapeSettings::default() }] {
            let (l, r, look) = run(&s, &x);
            assert!(look > 0);
            assert_eq!(&l[look..], &x[..x.len() - look], "{s:?}");
            let right: Vec<f32> = x.iter().map(|v| -0.5 * v).collect();
            assert_eq!(&r[look..], &right[..x.len() - look]);
        }
    }

    #[test]
    fn the_tape_changes_the_sound_and_mono_runs() {
        let x = sine(9600);
        let (l, _, look) = run(&TapeSettings { machine: MachineSettings { drive_db: 18.0, ..TapeSettings::default().machine }, ..TapeSettings::default() }, &x);
        let moved = l[look..].iter().zip(&x).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(moved > 0.01, "the deck left it alone: {moved}");
        let s = TapeSettings::default();
        let mut e = TapeEngine::new(48_000.0, &s);
        let mut m = x.clone();
        e.process(&mut [&mut m], &s, None, None);
        assert!(m.iter().all(|v| v.is_finite()));
    }

    /// Music-like: a bass and a chord, a hit every half second.
    fn program(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                let hit = (-((i % 24_000) as f32) / 2400.0).exp();
                (0.25 * (std::f32::consts::TAU * 55.0 * t).sin() + 0.08 * (std::f32::consts::TAU * 440.0 * t).sin() + 0.05 * (std::f32::consts::TAU * 3300.0 * t).sin()) * (0.5 + hit)
            })
            .collect()
    }

    #[test]
    fn auto_gain_gives_back_what_the_deck_takes_from_the_reference() {
        // A 1 kHz sine at the reference level comes out as loud as it went in, at any record
        // level, bias and speed (Saturn 2's law: a fixed makeup from the settings).
        let fs = 48_000.0f32;
        let amp = db_to_gain(AUTO_REF_DB);
        let x: Vec<f32> = (0..fs as usize).map(|i| amp * (std::f32::consts::TAU * 1000.0 * i as f32 / fs).sin()).collect();
        let rms = |v: &[f32]| 20.0 * (v.iter().map(|a| f64::from(*a).powi(2)).sum::<f64>() / v.len() as f64).sqrt().log10();
        for (level, bias, speed) in [(18.0, 0.0, Speed::Ips15), (23.0, -0.6, Speed::Ips3_75), (-12.0, 0.6, Speed::Ips30), (7.0, 0.3, Speed::Ips7_5)] {
            let machine = MachineSettings { drive_db: level, bias, speed, wow: 0.0, flutter: 0.0, ..TapeSettings::default().machine };
            let s = TapeSettings { machine, ..TapeSettings::default() };
            let (l, _, look) = run(&s, &x);
            let db = rms(&l[fs as usize / 2..]) - rms(&x[fs as usize / 2 - look..x.len() - look]);
            println!("level {level:+} dB, bias {bias:+}, {speed:?}: {db:+.2} dB (makeup {:+.2})", auto_makeup_db(&machine));
            // Between table points the deck's gain is interpolated (2 dB of record level apart).
            assert!(db.abs() < 0.3, "level {level}, bias {bias}, {speed:?}: {db:.2} dB");
        }
    }

    /// The rate the tables are measured at.
    const TABLE_RATE: f32 = 48_000.0;
    const AUTO_REF_HZ: f32 = 1000.0;

    /// Measures one speed and equaliser's table.
    fn measure_table(speed: Speed, standard: Standard) -> GainTable {
        let n = (0.06 * TABLE_RATE) as usize;
        let tail = n / 3;
        let amp = mite_dsp::db_to_gain(AUTO_REF_DB);
        let input: Vec<f32> = (0..n).map(|i| amp * (std::f64::consts::TAU * f64::from(AUTO_REF_HZ) * i as f64 / f64::from(TABLE_RATE)).sin() as f32).collect();
        let rms = |v: &[f32]| (v.iter().map(|a| f64::from(*a).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
        let reference = rms(&input[n - tail..]);
        let mut t = [[0.0; TABLE_BIASES]; TABLE_DRIVES];
        let mut x = vec![0.0f32; n];
        for (d, row) in t.iter_mut().enumerate() {
            for (b, cell) in row.iter_mut().enumerate() {
                let s = MachineSettings {
                    on: true,
                    drive_db: mite_dsp::tape::DRIVE_DB.0 + d as f32 * TABLE_DRIVE_STEP,
                    bias: -1.0 + b as f32 * 2.0 / (TABLE_BIASES - 1) as f32,
                    speed,
                    standard,
                    wow: 0.0,
                    flutter: 0.0,
                    hiss: 0.0,
                };
                let mut m = Machine::new(TABLE_RATE, FACTOR, &s);
                x.copy_from_slice(&input);
                for c in x.chunks_mut(MAX_BLOCK) {
                    m.process(&mut [c], &s);
                }
                *cell = (20.0 * (rms(&x[n - tail..]) / reference).log10()) as f32;
            }
        }
        t
    }

    /// The built-in tables are what the deck does. After a change to the deck, bless new ones with
    /// `MITEFX_BLESS=1`.
    #[test]
    fn the_auto_gain_tables_are_the_decks() {
        let tables: Vec<GainTable> = std::thread::scope(|s| {
            let all: Vec<_> = Speed::ALL.iter().flat_map(|&speed| Standard::ALL.iter().map(move |&standard| (speed, standard))).map(|(a, b)| s.spawn(move || (table_index(a, b), measure_table(a, b)))).collect();
            let mut t: Vec<_> = all.into_iter().map(|h| h.join().unwrap()).collect();
            t.sort_by_key(|t| t.0);
            t.into_iter().map(|t| t.1).collect()
        });
        if std::env::var_os("MITEFX_BLESS").is_some() {
            let mut out = String::from("//! The tape deck's gain, dB, for auto gain's reference sine: per speed and equaliser, by record\n//! level, then bias (`dsp::auto_makeup_db`). Written by the test `the_auto_gain_tables_are_the_decks`.\n\nuse crate::dsp::GainTable;\n\n#[rustfmt::skip]\npub(crate) static TABLES: [GainTable; 8] = [\n");
            for t in &tables {
                out += "    [\n";
                for row in t {
                    out += &format!("        [{}],\n", row.map(|v| format!("{v:.4}")).join(", "));
                }
                out += "    ],\n";
            }
            out += "];\n";
            std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/auto_gain.rs"), out).unwrap();
            return;
        }
        for (i, (now, built_in)) in tables.iter().zip(&crate::auto_gain::TABLES).enumerate() {
            for (a, b) in now.iter().flatten().zip(built_in.iter().flatten()) {
                assert!((a - b).abs() < 0.01, "table {i}: the deck does {a}, built in {b}");
            }
        }
    }

    #[test]
    fn auto_gain_has_no_memory() {
        // A quiet passage comes out the same whether a loud one played before it or not (the
        // loudness meter it replaced made it up to 6 dB louder for seconds).
        let sec = 48_000;
        let x = program(sec * 6);
        let loud: Vec<f32> = x[..sec * 3].iter().map(|v| v * 4.0).collect();
        let quiet: Vec<f32> = x[sec * 3..].iter().map(|v| v * 0.25).collect();
        let s = TapeSettings { machine: MachineSettings { drive_db: 18.0, wow: 0.0, flutter: 0.0, ..TapeSettings::default().machine }, ..TapeSettings::default() };
        let mut both = loud.clone();
        both.extend_from_slice(&quiet);
        let (after, _, _) = run(&s, &both);
        let (alone, _, _) = run(&s, &quiet);
        let (a, b) = (&after[loud.len() + sec..], &alone[sec..]);
        let worst = a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "{worst}");
    }

    #[test]
    #[ignore]
    fn print_response_at_levels() {
        use mite_dsp::tape::Standard;
        for speed in [Speed::Ips3_75, Speed::Ips15] {
            for standard in [Standard::Nab, Standard::Ccir] {
                for lvl in [-48.0, -30.0, -24.0, -18.0] {
                    let r = response_at(&MachineSettings { speed, standard, ..TapeSettings::default().machine }, 48_000.0, lvl);
                    let row: Vec<String> = [20.0, 30.0, 50.0, 100.0, 300.0, 1000.0, 3000.0, 8000.0, 16000.0].iter().map(|&f| {
                        let i = (0..SPECTRUM_POINTS).min_by(|&a, &b| (spectrum_point_freq(a) / f).ln().abs().total_cmp(&(spectrum_point_freq(b) / f).ln().abs())).unwrap();
                        format!("{:+5.1}", r[i])
                    }).collect();
                    println!("{speed:?} {standard:?} {lvl}: {}", row.join(" "));
                }
            }
        }
    }

    #[test]
    fn the_measured_response_shows_the_head_bump_and_the_top_falling_off_slower_tape() {
        let at = |r: &[f32], f: f64| {
            let i = (0..SPECTRUM_POINTS).min_by(|&a, &b| (spectrum_point_freq(a) / f).ln().abs().total_cmp(&(spectrum_point_freq(b) / f).ln().abs())).unwrap();
            r[i]
        };
        let base = TapeSettings::default().machine;
        let slow = response(&MachineSettings { speed: Speed::Ips7_5, ..base }, 48_000.0);
        let fast = response(&MachineSettings { speed: Speed::Ips30, ..base }, 48_000.0);
        let mid = at(&slow, 1000.0);
        assert!(mid.abs() < 1.0, "flat in the middle: {mid}");
        let (bump, _) = mite_dsp::tape::head_bump(Speed::Ips7_5);
        assert!(at(&slow, bump) > mid + 1.0, "the head bump at {bump} Hz: {}", at(&slow, bump));
        assert!(at(&slow, 16_000.0) < at(&fast, 16_000.0) - 1.0, "slower tape loses more top: {} vs {}", at(&slow, 16_000.0), at(&fast, 16_000.0));
    }
}

