//! Mite Multiband's engine: `mite_dsp::multiband` plus its telemetry: one record per 5 ms slice
//! (levels in and out, each band's input peak and gain change), and the input and output for the
//! spectrum.

use mite_core::{HistoryTap, SpectrumTap};
use mite_dsp::auto_gain::{AutoGain, AutoLink};
use mite_dsp::multiband::{MbSettings, MbTelemetry, Multiband, BANDS};
use mite_dsp::linear_split::{linear_split_latency, LinearSplit};
use mite_dsp::output::DryDelay;
use mite_dsp::{LinearSmoother, MINUS_INFINITY_DB};

/// Fields of a history record (`MbShared::history`).
pub mod record {
    use mite_dsp::multiband::BANDS;
    /// Peak in and out, L and R, dBFS.
    pub const IN: usize = 0;
    pub const OUT: usize = 2;
    /// Each band slot's input peak (dBFS) and gain change (signed dB).
    pub const BAND_IN: usize = 4;
    pub const BAND_GAIN: usize = BAND_IN + BANDS;
    /// Each band slot's detector level (dBFS): what its threshold is compared with.
    pub const BAND_DET: usize = BAND_GAIN + BANDS;
    /// Each band slot's auto makeup (dB, 0 while auto gain is off), at the slice's end.
    pub const BAND_AUTO: usize = BAND_DET + BANDS;
    pub const WIDTH: usize = BAND_AUTO + BANDS;
}

pub const HISTORY_SLICE_MS: f32 = 5.0;
pub const HISTORY_RECORDS: usize = 6000;
/// Longest stretch processed at once.
const CHUNK: usize = 512;
/// The fade out and in around a change of phase mode, ms.
const DIP_MS: f32 = 10.0;

/// Where a change of phase mode stands (it moves the latency).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    Steady,
    /// The old path plays while Linear Phase's delays fill.
    Priming(usize),
    FadingOut,
    /// Muted while the lookahead fills, so the sound comes back with the fade.
    Filling(usize),
}

pub struct MbEngine {
    mb: Multiband,
    slice_len: usize,
    slice_pos: usize,
    acc: [f32; record::WIDTH],
    mono: Vec<f32>,
    /// Linear Phase: running, its split, and the input and the key delayed alike.
    linear: bool,
    split: LinearSplit<BANDS>,
    dry: DryDelay,
    dry_key: DryDelay,
    delayed: [Vec<f32>; 4],
    switch: Switch,
    dip: LinearSmoother,
    sample_rate: f32,
    /// The lookahead asked for, once the knob rests.
    look: mite_dsp::smooth::Settled,
    /// Auto gain measured on the sound itself; without it, the law from the settings.
    auto: Option<AutoLink<MbSettings>>,
}

impl MbEngine {
    pub fn new(sample_rate: f32, s: &MbSettings) -> Self {
        let mut e = Self {
            mb: Multiband::new(sample_rate),
            slice_len: 1,
            slice_pos: 0,
            acc: empty_record(),
            mono: vec![0.0; CHUNK],
            linear: false,
            split: LinearSplit::new("mite-multiband-split"),
            dry: DryDelay::new(1, 1),
            dry_key: DryDelay::new(1, 1),
            delayed: std::array::from_fn(|_| vec![0.0; CHUNK]),
            switch: Switch::Steady,
            dip: LinearSmoother::new_s_curve(1.0),
            sample_rate,
            look: mite_dsp::smooth::Settled::new(s.lookahead_ms),
            auto: None,
        };
        e.prepare(sample_rate, s);
        e
    }

    /// Measures the auto gain on the sound from now on. Allocates, starts its worker.
    pub fn measure_auto(&mut self, shared: std::sync::Arc<AutoGain>) {
        self.auto = Some(AutoLink::new(shared, self.sample_rate, &MbSettings::default()));
    }

    /// `s` with the measured auto gain in force.
    fn active(&self, s: &MbSettings) -> MbSettings {
        MbSettings { auto_offset_db: self.auto.as_ref().map_or([0.0; BANDS], AutoLink::offsets_db), ..*s }
    }

    /// Allocates.
    pub fn prepare(&mut self, sample_rate: f32, s: &MbSettings) {
        self.sample_rate = sample_rate;
        if let Some(a) = &mut self.auto {
            a.prepare(sample_rate);
        }
        self.look.prepare(sample_rate);
        self.mb = Multiband::new(sample_rate);
        self.linear = s.linear_phase;
        self.split.prepare(sample_rate, CHUNK, &s.crossovers, self.linear);
        let late = linear_split_latency(sample_rate);
        (self.dry, self.dry_key) = (DryDelay::new(late, CHUNK), DryDelay::new(late, CHUNK));
        self.dry.set_delay(late);
        self.dry_key.set_delay(late);
        self.dip.set_ramp(sample_rate, DIP_MS);
        self.slice_len = ((HISTORY_SLICE_MS * 0.001 * sample_rate).round() as usize).max(1);
        self.reset(s);
    }

    pub fn reset(&mut self, s: &MbSettings) {
        self.look.reset(s.lookahead_ms);
        let s = &self.active(s);
        self.mb.reset(s);
        // As a fresh start plays: in the mode set, on the crossovers set (where their kernels are
        // still being made, they fade in).
        if !s.linear_phase {
            self.linear = false;
        } else if self.split.install(&s.crossovers) {
            self.linear = true;
        }
        self.split.reset();
        self.dry.reset();
        self.dry_key.reset();
        self.switch = Switch::Steady;
        self.dip.reset(1.0);
        self.slice_pos = 0;
        self.acc = empty_record();
    }

    /// The lookahead, plus Linear Phase's split while it runs.
    pub fn latency(&self) -> usize {
        self.mb.latency() + if self.linear { linear_split_latency(self.sample_rate) } else { 0 }
    }

    /// Whether the host renders offline (then Linear Phase waits for its kernels, and a
    /// change of settings for its auto gain).
    pub fn set_offline(&mut self, offline: bool) {
        self.split.set_offline(offline);
        if let Some(a) = &mut self.auto {
            a.set_offline(offline);
        }
    }

    /// A change of phase mode: into Linear Phase, first its kernels and its delays fill while the
    /// old path still plays; then fade out, switch, fade in. How much of `n` to process before
    /// looking again.
    fn follow_phase(&mut self, s: &MbSettings, n: usize) -> usize {
        if self.linear && s.linear_phase {
            self.split.update(&s.crossovers);
        }
        let wanted = s.linear_phase != self.linear;
        match self.switch {
            Switch::Steady if wanted && !s.linear_phase => {
                self.switch = Switch::FadingOut;
                self.dip.set_target(0.0);
            }
            Switch::Steady if wanted && self.split.install(&s.crossovers) => {
                self.dry.reset();
                self.dry_key.reset();
                self.switch = Switch::Priming(linear_split_latency(self.sample_rate));
            }
            Switch::Priming(_) if !wanted => self.switch = Switch::Steady,
            Switch::Priming(0) => {
                self.switch = Switch::FadingOut;
                self.dip.set_target(0.0);
            }
            Switch::FadingOut if self.dip.current() == 0.0 => {
                if wanted {
                    self.linear = s.linear_phase;
                    self.mb.reset(s);
                }
                self.switch = Switch::Filling(self.mb.latency());
            }
            Switch::Filling(0) => {
                self.switch = Switch::Steady;
                self.dip.set_target(1.0);
            }
            _ => {}
        }
        match &mut self.switch {
            Switch::Priming(left) | Switch::Filling(left) if *left > 0 => {
                let n = n.min(*left);
                *left -= n;
                n
            }
            _ => n,
        }
    }

    /// Linear Phase's delays and split hear what the old path plays.
    fn prime(&mut self, channels: &[&mut [f32]], key: Option<[&[f32]; 2]>) {
        let (last, n) = (channels.len() - 1, channels[0].len());
        self.split.process(channels[0], channels[last]);
        self.dry.write(channels[0], Some(channels[last]));
        self.delayed[2][..n].fill(0.0);
        let silence = &self.delayed[2][..n];
        let [a, b] = key.unwrap_or([silence, silence]);
        self.dry_key.write(a, Some(b));
        self.dry.advance(n);
        self.dry_key.advance(n);
    }

    /// Linear Phase: the bands from their kernels, the input and the key as late as they are.
    fn process_linear(&mut self, channels: &mut [&mut [f32]], key: Option<[&[f32]; 2]>, s: &MbSettings) -> MbTelemetry {
        let (n_ch, n) = (channels.len(), channels[0].len());
        // The bands as the kernels have them (a crossover just moved has its design to wait for).
        let s = MbSettings { crossovers: std::array::from_fn(|k| self.split.crossover(k)), ..*s };
        let bands = self.split.process(channels[0], channels[n_ch - 1]);
        let [il, ir, kl, kr] = &mut self.delayed;
        self.dry.write(channels[0], (n_ch == 2).then(|| &*channels[1]));
        if key.is_none() {
            kl[..n].fill(0.0);
        }
        match key {
            Some(k) => self.dry_key.write(k[0], Some(k[1])),
            None => self.dry_key.write(&kl[..n], None),
        }
        for i in 0..n {
            (il[i], ir[i]) = (self.dry.read(0, i), self.dry.read(1, i));
            (kl[i], kr[i]) = (self.dry_key.read(0, i), self.dry_key.read(1, i));
        }
        self.dry.advance(n);
        self.dry_key.advance(n);
        for (c, x) in channels.iter_mut().zip([il, ir]) {
            c.copy_from_slice(&x[..n]);
        }
        self.mb.process_bands(channels, &bands, Some(&[&kl[..n], &kr[..n]][..n_ch]), &s)
    }

    /// Processes one host block in place; `spectrum` takes the input and the output (mono),
    /// `key_spectrum` the sidechain before its EQ (mono).
    pub fn process(&mut self, channels: &mut [&mut [f32]], key: Option<&[&[f32]]>, s: &MbSettings, history: &HistoryTap<{ record::WIDTH }>, spectrum: Option<[&SpectrumTap; 2]>) {
        self.process_keyed(channels, key, s, history, spectrum, None);
    }

    pub fn process_keyed(&mut self, channels: &mut [&mut [f32]], key: Option<&[&[f32]]>, s: &MbSettings, history: &HistoryTap<{ record::WIDTH }>, spectrum: Option<[&SpectrumTap; 2]>, key_spectrum: Option<&SpectrumTap>) {
        let n_ch = channels.len().min(2);
        if n_ch == 0 {
            return;
        }
        let len = channels.iter().map(|c| c.len()).min().unwrap_or(0);
        if let Some(a) = &mut self.auto {
            let key = key.filter(|k| !k.is_empty() && k.iter().all(|c| c.len() >= len)).map(|k| [&k[0][..len], &k[k.len().min(2) - 1][..len]]);
            a.follow([&channels[0][..len], &channels[n_ch - 1][..len]], key, s);
        }
        // The lookahead counts once its knob rests: every change is a dip.
        let s = &MbSettings { lookahead_ms: self.look.follow(s.lookahead_ms, len), ..self.active(s) };
        let mut start = 0;
        while start < len {
            let n = self.follow_phase(s, (len - start).min(self.slice_len - self.slice_pos).min(CHUNK));
            let end = start + n;
            if let Some([pre, _]) = spectrum {
                for (i, m) in self.mono[..n].iter_mut().enumerate() {
                    *m = 0.5 * (channels[0][start + i] + channels[n_ch - 1][start + i]);
                }
                pre.push(self.mono[..n].iter().copied());
            }
            let key_chunk: Option<[&[f32]; 2]> = key.filter(|k| !k.is_empty() && k.iter().all(|c| c.len() >= end)).map(|k| [&k[0][start..end], &k[k.len().min(2) - 1][start..end]]);
            if let Some(tap) = key_spectrum {
                match key_chunk {
                    Some(k) => tap.push(k[0].iter().zip(k[1]).map(|(a, b)| 0.5 * (a + b))),
                    None => tap.push(std::iter::repeat_n(0.0, n)),
                }
            }
            let t = {
                let (first, rest) = channels.split_at_mut(1);
                let a = &mut first[0][start..end];
                let mut parts: [&mut [f32]; 2] = [a, if n_ch == 2 { &mut rest[0][start..end] } else { &mut [] }];
                let parts = &mut parts[..n_ch];
                let t = if self.linear {
                    self.process_linear(parts, key_chunk, s)
                } else {
                    if s.linear_phase && matches!(self.switch, Switch::Priming(_) | Switch::FadingOut) {
                        self.prime(parts, key_chunk);
                    }
                    self.mb.process(parts, key_chunk.as_ref().map(|k| &k[..n_ch]), s)
                };
                if self.switch != Switch::Steady || self.dip.current() != 1.0 {
                    for i in 0..n {
                        let g = self.dip.next_value();
                        parts.iter_mut().for_each(|c| c[i] *= g);
                    }
                }
                t
            };
            if let Some([_, post]) = spectrum {
                post.push((0..n).map(|i| 0.5 * (channels[0][start + i] + channels[n_ch - 1][start + i])));
            }
            let a = &mut self.acc;
            for c in 0..2 {
                a[record::IN + c] = a[record::IN + c].max(t.in_peak_db[c]);
                a[record::OUT + c] = a[record::OUT + c].max(t.out_peak_db[c]);
            }
            for b in 0..BANDS {
                a[record::BAND_IN + b] = a[record::BAND_IN + b].max(t.band_in_db[b]);
                a[record::BAND_DET + b] = a[record::BAND_DET + b].max(t.band_det_db[b]);
                a[record::BAND_AUTO + b] = t.band_auto_db[b];
                let g = t.band_gain_db[b];
                if g.abs() > a[record::BAND_GAIN + b].abs() {
                    a[record::BAND_GAIN + b] = g;
                }
            }
            self.slice_pos += n;
            if self.slice_pos >= self.slice_len {
                history.push(&self.acc);
                self.acc = empty_record();
                self.slice_pos = 0;
            }
            start = end;
        }
    }
}

fn empty_record() -> [f32; record::WIDTH] {
    let mut r = [0.0; record::WIDTH];
    for i in [record::IN, record::IN + 1, record::OUT, record::OUT + 1] {
        r[i] = MINUS_INFINITY_DB;
    }
    for b in 0..BANDS {
        r[record::BAND_IN + b] = MINUS_INFINITY_DB;
        r[record::BAND_DET + b] = MINUS_INFINITY_DB;
    }
    r
}
