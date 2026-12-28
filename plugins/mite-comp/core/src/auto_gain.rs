//! Exact auto makeup: what the settings take from the sound itself, given back.
//!
//! The engine keeps the last seconds of sound it was given ([`Recorder`]; silence is left out).
//! When a control is moved in the editor ([`AutoGain::touch`]), a worker takes those seconds as the
//! *sample*, plays them through a second compressor with the settings as they are and measures
//! how much quieter they come out. That is the makeup, from then on a fixed function of the
//! settings and the saved sample: automation and renders follow it, playing changes nothing (user,
//! 2026-12-28). The sample goes into the state, so a reopened project sounds the same.
//!
//! What the audio thread applies is a correction on top of the law from the settings alone
//! (`mite_dsp::dynamics::comp_auto_makeup_db`): with no sample yet it is 0, the law by itself, and
//! while the worker is busy the law still follows the knob.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mite_core::{request_line, AtomicF32, RequestReader, RequestWriter};
use mite_dsp::dynamics::{comp_auto_makeup_db, CompSettings, Compressor};
use mite_dsp::loudness::KWeighting;

/// The sound is kept and judged in pieces this long, ms.
const PIECE_MS: f32 = 100.0;
/// Pieces in a sample (4 s), and the fewest that make one (2 s).
pub const PIECES: usize = 40;
pub const PIECES_MIN: usize = 20;
/// A piece is sound above this level (mean square, dBFS), and within this much of the loudest
/// lately (which is forgotten at `FORGET_DB` per piece): room noise between phrases is not.
const FLOOR_DB: f32 = -65.0;
const BELOW_DB: f32 = 25.0;
const FORGET_DB: f32 = 0.1;
/// Quiet pieces kept after sound (the gaps a release works in).
const GAP_PIECES: usize = 5;
/// The sample is kept at about this rate, 4 bits a value.
const SAMPLE_RATE: f32 = 22_050.0;
/// A pause this long between moves of a control starts a new one, with a fresh sample.
const NEW_MOVE: Duration = Duration::from_millis(1000);
/// Left, right, and the key's two.
const CHANNELS: usize = 4;

/// The last seconds of sound, written by the audio thread piece by piece.
struct Ring {
    channels: [Vec<AtomicF32>; CHANNELS],
    piece: usize,
    rate: f32,
    /// Pieces kept so far (the next one is written at `kept % (PIECES + 1)`).
    kept: AtomicUsize,
    /// The worker asks the audio thread to leave the ring alone, and is told that it does.
    hold: AtomicBool,
    held: AtomicBool,
}

impl Ring {
    fn new(rate: f32) -> Self {
        let piece = ((PIECE_MS * 0.001 * rate) as usize).max(1);
        Self {
            channels: std::array::from_fn(|_| (0..piece * (PIECES + 1)).map(|_| AtomicF32::new(0.0)).collect()),
            piece,
            rate,
            kept: AtomicUsize::new(0),
            hold: AtomicBool::new(false),
            held: AtomicBool::new(false),
        }
    }

    /// Worker: the sound kept, oldest first, if there is enough of it.
    fn take(&self) -> Option<Sample> {
        if self.kept.load(Ordering::Acquire) < PIECES_MIN {
            return None;
        }
        self.hold.store(true, Ordering::Release);
        // A stopped host does not answer, and does not write either.
        let start = Instant::now();
        while !self.held.load(Ordering::Acquire) && start.elapsed() < Duration::from_millis(60) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let kept = self.kept.load(Ordering::Acquire);
        let n = kept.min(PIECES);
        let read = |c: usize| -> Vec<f32> {
            (kept - n..kept).flat_map(|p| { let at = p % (PIECES + 1) * self.piece; self.channels[c][at..at + self.piece].iter().map(AtomicF32::load) }).collect()
        };
        let sound: [Vec<f32>; CHANNELS] = std::array::from_fn(read);
        self.hold.store(false, Ordering::Release);
        Some(Sample::new(&sound, self.rate))
    }
}

/// The audio thread's side of the ring.
struct Recorder {
    ring: Arc<Ring>,
    pos: usize,
    power: f32,
    loudest_db: f32,
    quiet: usize,
}

impl Recorder {
    fn new(ring: Arc<Ring>) -> Self {
        Self { ring, pos: 0, power: 0.0, loudest_db: -200.0, quiet: GAP_PIECES }
    }

    fn push(&mut self, input: [&[f32]; 2], key: Option<[&[f32]; 2]>) {
        let hold = self.ring.hold.load(Ordering::Acquire);
        self.ring.held.store(hold, Ordering::Release);
        if hold {
            (self.pos, self.power) = (0, 0.0);
            return;
        }
        let mut base = self.ring.kept.load(Ordering::Relaxed) % (PIECES + 1) * self.ring.piece;
        for i in 0..input[0].len() {
            let (l, r) = (input[0][i], input[1][i]);
            let k = key.map_or([0.0; 2], |k| [k[0][i], k[1][i]]);
            for (ch, v) in self.ring.channels.iter().zip([l, r, k[0], k[1]]) {
                ch[base + self.pos].store(if v.is_finite() { v } else { 0.0 });
            }
            self.power += 0.5 * (l * l + r * r);
            self.pos += 1;
            if self.pos == self.ring.piece {
                let db = 10.0 * (self.power / self.pos as f32).max(1e-20).log10();
                let db = if db.is_finite() { db } else { -200.0 };
                self.loudest_db = db.max(self.loudest_db - FORGET_DB);
                self.quiet = if db > FLOOR_DB && db > self.loudest_db - BELOW_DB { 0 } else { self.quiet + 1 };
                if self.quiet < GAP_PIECES {
                    let kept = self.ring.kept.fetch_add(1, Ordering::AcqRel) + 1;
                    base = kept % (PIECES + 1) * self.ring.piece;
                }
                (self.pos, self.power) = (0, 0.0);
            }
        }
    }
}

/// A few seconds of sound, small enough for the state. What is measured is always the packed
/// sound, so a reopened project measures the same.
struct Sample {
    rate: f32,
    /// One channel (both the same) or two, and the key's (none, one or two).
    main: Vec<Vec<f32>>,
    key: Vec<Vec<f32>>,
    text: String,
}

impl Sample {
    fn new(sound: &[Vec<f32>; CHANNELS], rate: f32) -> Self {
        let factor = ((rate / SAMPLE_RATE).floor() as usize).max(1);
        let pair = |a: &[f32], b: &[f32]| if a == b { vec![pack(&decimate(a, factor))] } else { vec![pack(&decimate(a, factor)), pack(&decimate(b, factor))] };
        let main = pair(&sound[0], &sound[1]);
        let key = if sound[2].iter().chain(&sound[3]).any(|v| v.abs() > 1e-6) { pair(&sound[2], &sound[3]) } else { Vec::new() };
        let mut text = format!("1;{};{}", rate / factor as f32, main.len());
        for (peak, codes) in main.iter().chain(&key) {
            text.push_str(&format!(";{peak};{}", to_text(codes)));
        }
        Self::from_text(&text).expect("what was just written reads back")
    }

    fn from_text(text: &str) -> Option<Self> {
        let mut parts = text.split(';');
        if parts.next()? != "1" {
            return None;
        }
        let rate: f32 = parts.next()?.parse().ok()?;
        let mains: usize = parts.next()?.parse().ok()?;
        let mut all = Vec::new();
        while let Some(peak) = parts.next() {
            let peak: f32 = peak.parse().ok()?;
            all.push(unpack(peak, &from_text(parts.next()?)?));
        }
        let same = all.windows(2).all(|w| w[0].len() == w[1].len());
        if !(1..=2).contains(&mains) || all.len() < mains || all.len() > mains + 2 || !same || all[0].is_empty() || !(8_000.0..100_000.0).contains(&rate) || all.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let key = all.split_off(mains);
        Some(Self { rate, main: all, key, text: text.to_owned() })
    }

    /// The gain that makes the sample as loud after `s` as before, dB. None where it says nothing
    /// (too quiet to have a loudness).
    fn makeup_db(&self, s: &CompSettings) -> Option<f32> {
        let mut s = CompSettings { auto_makeup: false, auto_offset_db: 0.0, ..question(s) };
        if self.main.len() == 1 {
            // Both channels the same: the side is silent and the link has nothing to do.
            s.mid_side = false;
        }
        let mut out = self.main.clone();
        let mut comp = Compressor::new(self.rate);
        comp.prepare(self.rate, &s);
        comp.reset(&s);
        let mut at = 0;
        while at < out[0].len() {
            let end = (at + 512).min(out[0].len());
            let key: Option<[&[f32]; 2]> = (!self.key.is_empty()).then(|| [&self.key[0][at..end], &self.key[self.key.len() - 1][at..end]]);
            let mut parts = out.iter_mut().map(|c| &mut c[at..end]);
            match (parts.next(), parts.next()) {
                (Some(a), Some(b)) => comp.process(&mut [a, b], key.as_ref().map(|k| &k[..]), &s),
                (Some(a), None) => comp.process(&mut [a], key.as_ref().map(|k| &k[..]), &s),
                _ => return None,
            };
            at = end;
        }
        let latency = comp.latency();
        let (i, o) = (self.loudness(&self.main, 0), self.loudness(&out, latency));
        // The envelopes start from rest: the first moments are not judged. Then BS.1770's gates,
        // on the input: blocks above −70, and within 10 dB of their mean.
        let n = i.len().min(o.len());
        let loud: Vec<usize> = (3..n).filter(|&k| i[k] > 1e-7).collect();
        if loud.is_empty() {
            return None;
        }
        let mean = loud.iter().map(|&k| i[k]).sum::<f64>() / loud.len() as f64;
        let sum = |v: &[f64]| loud.iter().filter(|&&k| i[k] > mean * 0.1).map(|&k| v[k]).sum::<f64>();
        let db = (10.0 * (sum(&i) / sum(&o).max(1e-20)).log10()) as f32;
        db.is_finite().then_some(db.clamp(-24.0, 36.0))
    }

    /// K-weighted power per 100 ms, `skip` samples late.
    fn loudness(&self, sound: &[Vec<f32>], skip: usize) -> Vec<f64> {
        let block = (0.1 * self.rate) as usize;
        let mut out = Vec::new();
        for ch in sound {
            let mut k = KWeighting::new(f64::from(self.rate));
            for (i, b) in ch[skip.min(ch.len())..].chunks_exact(block).enumerate() {
                let p = b.iter().map(|v| k.run(*v).powi(2)).sum::<f64>() / block as f64;
                if i < out.len() { out[i] += p } else { out.push(p) }
            }
        }
        out
    }
}

/// Every `factor`th value after a low pass (a windowed sinc).
fn decimate(x: &[f32], factor: usize) -> Vec<f32> {
    if factor == 1 {
        return x.to_vec();
    }
    let half = 12 * factor as isize;
    let mut h: Vec<f32> = (-half..=half)
        .map(|i| {
            let t = i as f32 / factor as f32 * 0.92;
            let sinc = if i == 0 { 1.0 } else { (std::f32::consts::PI * t).sin() / (std::f32::consts::PI * t) };
            sinc * (0.5 + 0.5 * (std::f32::consts::PI * i as f32 / (half + 1) as f32).cos())
        })
        .collect();
    let sum: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= sum);
    (0..x.len() / factor)
        .map(|n| {
            let c = (n * factor) as isize - half;
            h.iter().enumerate().filter_map(|(k, w)| usize::try_from(c + k as isize).ok().and_then(|i| x.get(i)).map(|v| v * w)).sum()
        })
        .collect()
}

/// ADPCM's (IMA) step sizes and how a code moves along them.
fn steps() -> [f32; 89] {
    std::array::from_fn(|i| (7.0 * 1.1f32.powi(i as i32)).min(32767.0).floor())
}
const MOVE: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Where the decoder is after `code`: (value, step index).
fn next(steps: &[f32; 89], (value, at): (f32, i32), code: u8) -> (f32, i32) {
    let m = f32::from(code & 7);
    let d = steps[at as usize] * (m + 0.5) / 4.0;
    ((value + if code & 8 == 0 { d } else { -d }).clamp(-32768.0, 32767.0), (at + MOVE[(code & 7) as usize]).clamp(0, 88))
}

/// 4 bits a value, and the peak they are scaled to.
fn pack(x: &[f32]) -> (f32, Vec<u8>) {
    let steps = steps();
    let peak = x.iter().fold(1e-6f32, |m, v| m.max(v.abs()));
    let mut state = (0.0, 40);
    let codes: Vec<u8> = x
        .iter()
        .map(|v| {
            let d = v / peak * 32000.0 - state.0;
            let m = ((d.abs() * 4.0 / steps[state.1 as usize]) as u8).min(7);
            let code = m | if d < 0.0 { 8 } else { 0 };
            state = next(&steps, state, code);
            code
        })
        .collect();
    (peak, codes.chunks(2).map(|c| c[0] | c.get(1).copied().unwrap_or(0) << 4).collect())
}

fn unpack(peak: f32, codes: &[u8]) -> Vec<f32> {
    let steps = steps();
    let mut state = (0.0, 40);
    codes.iter().flat_map(|b| [b & 15, b >> 4]).map(|c| { state = next(&steps, state, c); state.0 / 32000.0 * peak }).collect()
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 without padding.
fn to_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for c in bytes.chunks(3) {
        let v = c.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (16 - 8 * i));
        (0..=c.len()).for_each(|i| out.push(char::from(DIGITS[(v >> (18 - 6 * i) & 63) as usize])));
    }
    out
}

fn from_text(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for c in text.as_bytes().chunks(4) {
        let mut v = 0u32;
        for (i, b) in c.iter().enumerate() {
            v |= (DIGITS.iter().position(|d| d == b)? as u32) << (18 - 6 * i);
        }
        out.extend((0..c.len() - 1).map(|i| (v >> (16 - 8 * i)) as u8));
    }
    Some(out)
}

/// The settings as far as they change how loud the compressor plays: what the makeup depends on.
fn question(s: &CompSettings) -> CompSettings {
    CompSettings { makeup_db: 0.0, listen: false, solo: None, oversampling: 1, auto_offset_db: 0.0, ..*s }
}

/// Whether moving the parameter `id` asks for the makeup again.
pub fn matters(id: &str) -> bool {
    !matches!(id, "makeup" | "mix" | "out_pan" | "out_gain" | "delta" | "bypass" | "listen" | "oversampling") && !id.ends_with("_solo")
}

/// What the parameters (the state), the editor, the engine and its worker share.
pub struct AutoGain {
    ring: Mutex<Option<Arc<Ring>>>,
    sample: Mutex<Option<Arc<Sample>>>,
    /// Counts a control's moves, and samples replaced from outside (a state loaded).
    touches: AtomicU32,
    loads: AtomicU32,
    /// The correction in force, dB.
    offset_db: AtomicF32,
}

impl Default for AutoGain {
    fn default() -> Self {
        Self { ring: Mutex::new(None), sample: Mutex::new(None), touches: AtomicU32::new(0), loads: AtomicU32::new(0), offset_db: AtomicF32::new(0.0) }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl AutoGain {
    /// The editor moved a control that [`matters`].
    pub fn touch(&self) {
        self.touches.fetch_add(1, Ordering::Release);
    }

    pub fn touches(&self) -> u32 {
        self.touches.load(Ordering::Acquire)
    }

    pub fn offset_db(&self) -> f32 {
        self.offset_db.load()
    }

    /// Whether the makeup is measured (a sample is there), not the law's guess.
    pub fn exact(&self) -> bool {
        lock(&self.sample).is_some()
    }

    /// For the state: the correction in force and the sample. None without one.
    pub fn save(&self) -> Option<String> {
        let sample = lock(&self.sample).clone()?;
        Some(format!("{};{}", self.offset_db(), sample.text))
    }

    /// From a state ([`Self::save`]'s text); without one, or with one that cannot be read, the law.
    pub fn load(&self, text: Option<&str>) {
        let read = text.and_then(|t| t.split_once(';')).and_then(|(offset, sample)| Some((offset.parse::<f32>().ok().filter(|v| v.is_finite())?, Sample::from_text(sample)?)));
        let (offset, sample) = read.map_or((0.0, None), |(o, s)| (o.clamp(-72.0, 72.0), Some(Arc::new(s))));
        *lock(&self.sample) = sample;
        self.offset_db.store(offset);
        self.loads.fetch_add(1, Ordering::Release);
    }
}

/// The engine's end: records what comes in and asks the worker when the settings change. The
/// worker is joined when it goes.
pub struct AutoLink {
    shared: Arc<AutoGain>,
    recorder: Recorder,
    requests: RequestWriter<CompSettings>,
    asked: Option<CompSettings>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl AutoLink {
    /// Allocates and starts the worker.
    pub fn new(shared: Arc<AutoGain>, rate: f32) -> Self {
        let (requests, reader) = request_line(CompSettings::default());
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (shared, stop) = (shared.clone(), stop.clone());
            std::thread::Builder::new().name("mite-comp-auto".into()).spawn(move || work(&shared, reader, &stop)).ok()
        };
        let mut link = Self { shared, recorder: Recorder::new(Arc::new(Ring::new(rate))), requests, asked: None, stop, worker };
        link.prepare(rate);
        link
    }

    /// For `rate`. Allocates when it is a new one.
    pub fn prepare(&mut self, rate: f32) {
        if self.recorder.ring.rate != rate {
            self.recorder = Recorder::new(Arc::new(Ring::new(rate)));
        }
        *lock(&self.shared.ring) = Some(self.recorder.ring.clone());
    }

    /// Offline, a change of settings waits for its makeup (a render is the same every time).
    pub fn set_offline(&mut self, offline: bool) {
        self.requests.set_offline(offline && self.worker.is_some());
    }

    /// One block's input and settings. Lock- and allocation-free.
    pub fn follow(&mut self, input: [&[f32]; 2], key: Option<[&[f32]; 2]>, s: &CompSettings) {
        self.recorder.push(input, key);
        let q = question(s);
        if self.asked != Some(q) {
            self.asked = Some(q);
            self.requests.write(q);
        }
    }

    pub fn offset_db(&self) -> f32 {
        self.shared.offset_db()
    }
}

impl Drop for AutoLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn work(shared: &AutoGain, mut requests: RequestReader<CompSettings>, stop: &AtomicBool) {
    let mut settings: Option<CompSettings> = None;
    let (mut touches, mut loads) = (shared.touches.load(Ordering::Acquire), shared.loads.load(Ordering::Acquire));
    let mut moved: Option<Instant> = None;
    let answer = |s: &CompSettings, loads: u32| {
        let sample = lock(&shared.sample).clone();
        let offset = sample.map_or(Some(0.0), |x| x.makeup_db(s).map(|db| db - comp_auto_makeup_db(&CompSettings { auto_offset_db: 0.0, ..*s })));
        // Not over a state loaded meanwhile (its own correction is already there).
        if let Some(db) = offset.filter(|_| shared.loads.load(Ordering::Acquire) == loads) {
            shared.offset_db.store(db);
        }
    };
    while !stop.load(Ordering::Relaxed) {
        let mut again = false;
        let l = shared.loads.load(Ordering::Acquire);
        if l != loads {
            loads = l;
            again = true;
        }
        let t = shared.touches.load(Ordering::Acquire);
        if t != touches {
            touches = t;
            if moved.is_none_or(|at| at.elapsed() > NEW_MOVE) {
                let ring = lock(&shared.ring).clone();
                if let Some(sample) = ring.and_then(|r| r.take()) {
                    *lock(&shared.sample) = Some(Arc::new(sample));
                    again = true;
                }
            }
            moved = Some(Instant::now());
        }
        requests.serve(|s| {
            settings = Some(*s);
            answer(s, loads);
            again = false;
        });
        if let Some(s) = settings.filter(|_| again) {
            answer(&s, loads);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, gain: f32) -> Vec<f32> {
        let mut x = 7u32;
        (0..n).map(|i| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let env = if i / 6000 % 2 == 0 { 1.0 } else { 0.2 };
            ((x >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * gain * env
        }).collect()
    }

    #[test]
    fn text_and_packing_read_back() {
        for n in 0..7 {
            let b: Vec<u8> = (0..n).map(|i: u8| i.wrapping_mul(37).wrapping_add(200)).collect();
            assert_eq!(from_text(&to_text(&b)).unwrap(), b);
        }
        let x: Vec<f32> = (0..8000).map(|i| 0.01 * (i as f32 * 0.2).sin()).collect();
        let (peak, codes) = pack(&x);
        let y = unpack(peak, &codes);
        let err: f32 = x.iter().zip(&y).skip(200).map(|(a, b)| (a - b).powi(2)).sum::<f32>() / x.iter().skip(200).map(|a| a * a).sum::<f32>();
        assert!(err < 0.003, "{err}");
    }

    #[test]
    fn silence_and_room_noise_are_not_kept() {
        let rate = 48_000.0;
        let mut r = Recorder::new(Arc::new(Ring::new(rate)));
        let mut play = |x: Vec<f32>| { x.chunks(512).for_each(|c| r.push([c, c], None)); r.ring.kept.load(Ordering::Relaxed) };
        assert_eq!(play(noise(96_000, 1e-4)), 0, "noise at the very start");
        let sound = play(noise(144_000, 0.5));
        assert!(sound >= PIECES_MIN);
        assert!(play(vec![0.0; 480_000]) <= sound + GAP_PIECES);
        assert!(play(noise(480_000, 1e-3)) <= sound + 2 * GAP_PIECES, "a noisy gap");
    }

    #[test]
    fn a_bad_state_falls_back_to_the_law() {
        let a = AutoGain::default();
        let x = noise(192_000, 0.5);
        *lock(&a.sample) = Some(Arc::new(Sample::new(&[x.clone(), x.clone(), vec![0.0; x.len()], vec![0.0; x.len()]], 48_000.0)));
        a.offset_db.store(3.5);
        let text = a.save().unwrap();
        let b = AutoGain::default();
        b.load(Some(&text));
        assert_eq!((b.save().unwrap(), b.offset_db()), (text.clone(), 3.5));
        for bad in ["", ";", "3;", "3;1;22050;1;0.5", "nan;1;22050;1;0.5;AAAA", "3;1;22050;9;0.5;AAAA", "3;1;22050;1;0.5;A*AA", "3;1;22050;1;inf;AAAA", &text[..text.len() / 2].replace(';', ",")] {
            b.load(Some(bad));
            assert!(!b.exact() && b.offset_db() == 0.0, "{bad:.40}");
        }
    }
}
