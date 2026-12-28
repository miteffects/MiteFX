//! Bands split without turning the phase: one linear-phase FIR per band slot
//! ([`crate::crossover::linear_phase_kernels`]), designed on a thread of its own and crossfaded in
//! when a crossover moves. The bands add back to the input exactly, [`linear_split_latency`]
//! samples late.
//!
//! The owner switches into it behind a mute: [`LinearSplit::install`] until it says yes, then
//! [`LinearSplit::update`] and [`LinearSplit::process`] per stretch.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use mite_core::{request_line, Handover, RequestReader, RequestWriter};

use crate::conv::{Convolver, KernelLayout, KernelSet};
use crate::crossover::{linear_phase_kernels, Layout};

/// Kernel length and convolution block at 48 kHz (both scale with the sample rate): 8192 taps
/// hold an LR4 band down to the lowest crossovers within 0.3 dB; the latency is a block plus
/// half the kernel, 90.7 ms.
const LEN_48K: usize = 8192;
const BLOCK_48K: usize = 256;
/// A kernel swap's crossfade, ms.
const FADE_MS: f64 = 20.0;

fn rate_ratio(sample_rate: f64) -> usize {
    ((sample_rate / 48_000.0).round().max(1.0) as usize).next_power_of_two()
}

/// The split's latency at `sample_rate`, samples.
pub fn linear_split_latency(sample_rate: f32) -> usize {
    let r = rate_ratio(f64::from(sample_rate));
    BLOCK_48K * r + LEN_48K * r / 2
}

/// The most crossovers a split takes.
const MAX: usize = 8;
type Freqs = [Option<f32>; MAX];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Request {
    crossovers: Freqs,
    sample_rate: f64,
    len: usize,
    block: usize,
}

/// A band slot's kernel each (zero for slots the split does not use), and what they are for.
struct Kernels<const B: usize> {
    request: Request,
    sets: [Option<Box<KernelSet>>; B],
}

fn design<const B: usize>(r: &Request) -> Kernels<B> {
    let crossovers = &r.crossovers[..B - 1];
    let kernels = linear_phase_kernels(&Layout::<B>::new(crossovers), crossovers, r.sample_rate, r.len);
    Kernels { request: *r, sets: std::array::from_fn(|b| Some(Box::new(KernelSet::new(r.block, KernelLayout::Shared, std::slice::from_ref(&kernels[b]), r.len / 2)))) }
}

fn work<const B: usize>(mut requests: RequestReader<Request>, kernels: &Handover<Kernels<B>>, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        requests.serve(|r| kernels.send(Box::new(design(r))));
        kernels.collect();
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub struct LinearSplit<const B: usize> {
    sample_rate: f32,
    convs: Vec<Convolver>,
    bands: Vec<[Vec<f32>; 2]>,
    kernels: Arc<Handover<Kernels<B>>>,
    /// Offline, each waits for its design (see [`request_line`]).
    requests: RequestWriter<Request>,
    asked: Option<Request>,
    installed: Option<Request>,
    /// A set whose old kernels are still fading out.
    spare: Option<Box<Kernels<B>>>,
    stop: Arc<AtomicBool>,
    designer: Option<JoinHandle<()>>,
}

impl<const B: usize> Drop for LinearSplit<B> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.designer.take() {
            let _ = t.join();
        }
    }
}

impl<const B: usize> LinearSplit<B> {
    /// Allocates and starts the designer, called `name`; call [`Self::prepare`] before use.
    pub fn new(name: &str) -> Self {
        assert!(B >= 1 && B <= MAX + 1);
        let kernels = Arc::new(Handover::new());
        let stop = Arc::new(AtomicBool::new(false));
        let (requests, reader) = request_line(Self::request(&[None; MAX][..B - 1], 48_000.0));
        let designer = {
            let (kernels, stop) = (kernels.clone(), stop.clone());
            std::thread::Builder::new().name(name.into()).spawn(move || work(reader, &kernels, &stop)).ok()
        };
        Self { sample_rate: 48_000.0, convs: Vec::new(), bands: Vec::new(), kernels, requests, asked: None, installed: None, spare: None, stop, designer }
    }

    fn request(crossovers: &[Option<f32>], sample_rate: f32) -> Request {
        let r = rate_ratio(f64::from(sample_rate));
        Request { crossovers: std::array::from_fn(|k| crossovers.get(k).copied().flatten()), sample_rate: f64::from(sample_rate), len: LEN_48K * r, block: BLOCK_48K * r }
    }

    /// Sizes everything for `sample_rate` and stretches of up to `max_block`; `running`, the
    /// kernels for `crossovers` are designed here, so it starts with them. Allocates.
    pub fn prepare(&mut self, sample_rate: f32, max_block: usize, crossovers: &[Option<f32>], running: bool) {
        self.sample_rate = sample_rate;
        let r = Self::request(crossovers, sample_rate);
        let fade = (FADE_MS * 0.001 * f64::from(sample_rate)) as usize;
        self.convs = (0..B).map(|_| Convolver::new(r.block, r.len, fade)).collect();
        self.bands = (0..B).map(|_| [vec![0.0; max_block], vec![0.0; max_block]]).collect();
        (self.spare, self.asked, self.installed) = (None, None, None);
        if running {
            let mut set = design::<B>(&r);
            for (conv, k) in self.convs.iter_mut().zip(&mut set.sets) {
                if let Some(k) = k.take() {
                    conv.replace(k);
                }
            }
            (self.asked, self.installed) = (Some(r), Some(r));
        }
    }

    /// Whether the host renders offline (then a move of a crossover waits for its kernels).
    pub fn set_offline(&mut self, offline: bool) {
        self.requests.set_offline(offline && self.designer.is_some());
    }

    /// Clears the sound, not the kernels.
    pub fn reset(&mut self) {
        self.convs.iter_mut().for_each(Convolver::reset);
    }

    /// The crossovers of the kernels playing (or fading in), by slot.
    pub fn crossover(&self, slot: usize) -> Option<f32> {
        self.installed.and_then(|r| r.crossovers[slot])
    }

    /// Gives a set back to the designer to free; never frees on this thread.
    fn give_back(&mut self, set: Box<Kernels<B>>) {
        if let Err(set) = self.kernels.retire(set) {
            if self.spare.is_none() {
                self.spare = Some(set);
            } else {
                // Nowhere to keep it: leaking is the only way that keeps the audio thread clean.
                std::mem::forget(set);
            }
        }
    }

    fn ask(&mut self, r: Request) {
        if self.asked != Some(r) {
            self.asked = Some(r);
            self.requests.write(r);
        }
    }

    /// Behind a mute: the kernels for `crossovers` in at once, the convolvers empty. False while
    /// they are still being designed (ask again). Allocation-free.
    pub fn install(&mut self, crossovers: &[Option<f32>]) -> bool {
        let r = Self::request(crossovers, self.sample_rate);
        if self.installed != Some(r) {
            self.ask(r);
            loop {
                let Some(mut set) = self.kernels.take() else { return false };
                if set.request != r {
                    // An older design: the one asked for follows.
                    self.give_back(set);
                    continue;
                }
                for (conv, slot) in self.convs.iter_mut().zip(&mut set.sets) {
                    if let Some(k) = slot.take() {
                        *slot = conv.replace(k);
                    }
                }
                self.installed = Some(r);
                self.give_back(set);
                break;
            }
        }
        self.reset();
        true
    }

    /// Once per stretch while it runs: asks for kernels when the crossovers move, takes a new
    /// set into every band at once (they fade together), returns the old ones. Allocation-free.
    pub fn update(&mut self, crossovers: &[Option<f32>]) {
        let r = Self::request(crossovers, self.sample_rate);
        self.ask(r);
        let fading = self.convs.iter().any(Convolver::is_fading);
        if let Some(mut spare) = self.spare.take() {
            for (conv, slot) in self.convs.iter_mut().zip(&mut spare.sets) {
                if let Some(old) = conv.retired() {
                    *slot = Some(old);
                }
            }
            if fading {
                self.spare = Some(spare);
            } else {
                self.give_back(spare);
            }
            return;
        }
        if fading {
            return;
        }
        if let Some(mut set) = self.kernels.take() {
            if set.request.sample_rate != r.sample_rate {
                self.give_back(set);
                return;
            }
            for (conv, slot) in self.convs.iter_mut().zip(&mut set.sets) {
                if let Some(k) = slot.take() {
                    if let Err(k) = conv.offer(k) {
                        *slot = Some(k);
                    }
                }
            }
            self.installed = Some(set.request);
            self.spare = Some(set);
        }
    }

    /// Splits a stretch (at most `max_block`; mono: the same twice) into the band slots.
    pub fn process(&mut self, left: &[f32], right: &[f32]) -> [[&[f32]; 2]; B] {
        let n = left.len();
        for (conv, [l, r]) in self.convs.iter_mut().zip(&mut self.bands) {
            l[..n].copy_from_slice(left);
            r[..n].copy_from_slice(right);
            conv.process(&mut l[..n], &mut r[..n]);
        }
        std::array::from_fn(|b| [&self.bands[b][0][..n], &self.bands[b][1][..n]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bands_add_back_to_the_input_even_while_crossovers_move() {
        let mut s = LinearSplit::<4>::new("test-split");
        let mut x = [Some(150.0), None, Some(3000.0)];
        s.prepare(48_000.0, 480, &x, true);
        s.set_offline(true);
        let mut seed = 1u32;
        let input: Vec<f32> = (0..96_000).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5 }).collect();
        let mut out = Vec::new();
        for (i, c) in input.chunks(480).enumerate() {
            match i {
                60 => x[0] = Some(400.0),
                100 => x[1] = Some(900.0),
                140 => x[2] = None,
                _ => {}
            }
            s.update(&x);
            let b = s.process(c, c);
            out.extend((0..c.len()).map(|i| b.iter().map(|b| b[0][i]).sum::<f32>()));
        }
        assert_eq!((s.crossover(0), s.crossover(1), s.crossover(2)), (Some(400.0), Some(900.0), None));
        let late = linear_split_latency(48_000.0);
        let worst = (late..out.len()).map(|i| (out[i] - input[i - late]).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-4, "{worst}");
    }
}
