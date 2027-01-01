//! Exact auto gain, shared by every plugin that has one: what the settings take from the sound
//! itself, given back.
//!
//! The engine keeps the last seconds of sound it was given ([`Recorder`]; silence is left out).
//! When a control is moved in the editor ([`AutoGain::touch`]), a worker takes those seconds as the
//! *sample*, plays them through the processor with the settings as they are and measures how much
//! quieter they come out ([`Measured`]). That is the makeup, from then on a fixed function of the
//! settings and the saved sample: automation and renders follow it, playing changes nothing (user,
//! 2026-12-28). The sample goes into the state, so a reopened project sounds the same.
//!
//! What the audio thread applies is a correction on top of the plugin's law from the settings
//! alone ([`Measured::law_db`]): with no sample yet it is 0, the law by itself, and while the
//! worker is busy the law still follows the knob. A processor with bands has a makeup for each.
//!
//! Where measuring takes long (bands, distortion: 65 to 280 ms), the law stood alone meanwhile and
//! a sudden move played up to 2 dB off, then dropped (user, 2026-12-30: "changes volume and then
//! suddenly drops"). So a short excerpt of the sample answers first, with what it was off at the last
//! settings added; a measurement is given up as soon as newer settings wait; and Sat plays a drive
//! moved by hand together with its makeup ([`AutoLink::heard`]).
//!
//! Every instance carries this, used or not, so what is not needed takes no memory (2026-12-31):
//! the ring's right channel while it equals the left, its key while there is none, and the sample
//! is kept packed (`Packed`), its sound only while the worker is busy.

use std::cell::RefCell;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mite_core::{request_line, triple_buffer, AtomicF32, Bell, Pages, RequestReader, RequestWriter, TripleReader, TripleWriter, Turn, Worker};
use crate::loudness::KWeighting;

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
/// The sample is kept at about this rate, 4 bits a value; one for [`Measured::FULL_RANGE`] at
/// twice that, its treble lifted by a first-order emphasis meanwhile, so that the packing's noise
/// lies under the music at every frequency.
const SAMPLE_RATE: f32 = 22_050.0;
const EMPHASIS: f32 = 0.9;
/// The most makeups a processor has (one per band).
pub const PARTS: usize = 6;
/// The excerpt that answers first, pieces, and how many of them only settle the processor (as in
/// [`Sample::lost_db`]).
const EXCERPT: usize = 7;
const SETTLE: usize = 3;
/// A pause this long between moves of a control starts a new one, with a fresh sample.
const NEW_MOVE: Duration = Duration::from_millis(1000);
/// The worker lets go of the unpacked sample when nothing was asked for this long.
const QUIET: Duration = Duration::from_secs(3);
/// A move by hand waits at most this long for its makeup ([`AutoLink::heard`]), s; moves this long
/// after the last touch are automation's.
const HOLD_MAX: f32 = 0.25;
const HAND: f32 = 1.0;
/// Left, right, and the key's two.
const CHANNELS: usize = 4;

thread_local! {
    /// On a worker, while it may give up: whether newer settings wait.
    static NEWER: RefCell<Option<Box<dyn Fn() -> bool>>> = const { RefCell::new(None) };
}

fn out_of_date() -> bool {
    NEWER.with_borrow(|n| n.as_ref().is_some_and(|newer| newer()))
}

/// A processor's settings, as auto gain needs them.
pub trait Measured: Copy + PartialEq + Send + 'static {
    /// Whether the treble matters (bands, distortion): the sample then keeps the whole range.
    const FULL_RANGE: bool = false;

    /// The settings as far as they change how loud it plays: what the makeup depends on.
    fn question(&self) -> Self;

    /// The makeup guessed from the settings alone, dB (0 for the parts there are not).
    fn law_db(&self) -> [f32; PARTS];

    /// The gain that makes `sound` as loud after these settings as before, dB, without any auto
    /// gain in it. None where the sound says nothing (the law stands).
    fn makeup_db(&self, sound: &Sample) -> [Option<f32>; PARTS];

    /// What the measurement corrects in the law, dB.
    fn offsets_db(&self, sound: &Sample) -> [f32; PARTS] {
        let (exact, law) = (self.makeup_db(sound), self.law_db());
        std::array::from_fn(|k| exact[k].map_or(0.0, |db| db - law[k]))
    }
}

/// A saved state's text ([`AutoGain::load`]) for a processor that has not heard anything yet: the
/// sound it is going to get (the first [`PIECES`] pieces of `main`).
pub fn heard_before<S: Measured>(main: [&[f32]; 2], rate: f32) -> String {
    let len = ((PIECES as f32 * PIECE_MS * 0.001 * rate) as usize).min(main[0].len());
    let main = main.map(|c| c[..len].to_vec());
    let [l, r] = main;
    format!("0;{}", Sample::pack(&[l, r, vec![0.0; len], vec![0.0; len]], rate, S::FULL_RANGE))
}

/// One makeup, for a processor without bands.
pub fn whole<T: Default>(v: T) -> [T; PARTS] {
    let mut out: [T; PARTS] = std::array::from_fn(|_| T::default());
    out[0] = v;
    out
}

/// The last seconds of sound, written by the audio thread piece by piece.
struct Ring {
    channels: [Pages<AtomicF32>; CHANNELS],
    /// What each piece has beyond its left channel ([`WIDE`], [`KEYED`]); the rest is not written.
    has: [AtomicU8; PIECES + 1],
    piece: usize,
    rate: f32,
    /// Pieces kept so far (the next one is written at `kept % (PIECES + 1)`).
    kept: AtomicUsize,
    /// The worker asks the audio thread to leave the ring alone, and is told that it does.
    hold: AtomicBool,
    held: AtomicBool,
}

/// A right channel that is not the left's copy; a key that is not silence.
const WIDE: u8 = 1;
const KEYED: u8 = 2;

impl Ring {
    fn new(rate: f32) -> Self {
        let piece = ((PIECE_MS * 0.001 * rate) as usize).max(1);
        Self {
            channels: std::array::from_fn(|_| Pages::zeros(piece * (PIECES + 1))),
            has: std::array::from_fn(|_| AtomicU8::new(0)),
            piece,
            rate,
            kept: AtomicUsize::new(0),
            hold: AtomicBool::new(false),
            held: AtomicBool::new(false),
        }
    }

    /// Worker: the sound kept, oldest first, if there is enough of it.
    fn take(&self, full_range: bool) -> Option<Packed> {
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
            let mut out = Vec::with_capacity(n * self.piece);
            for slot in (kept - n..kept).map(|p| p % (PIECES + 1)) {
                let has = self.has[slot].load(Ordering::Relaxed);
                let from = if c == 1 && has & WIDE == 0 { 0 } else { c };
                if from >= 2 && has & KEYED == 0 {
                    out.resize(out.len() + self.piece, 0.0);
                } else {
                    out.extend(self.channels[from][slot * self.piece..][..self.piece].iter().map(AtomicF32::load));
                }
            }
            out
        };
        let sound: [Vec<f32>; CHANNELS] = std::array::from_fn(read);
        self.hold.store(false, Ordering::Release);
        Some(Sample::pack(&sound, self.rate, full_range).into())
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
        let mut at = 0;
        while at < input[0].len() {
            let n = (input[0].len() - at).min(self.ring.piece - self.pos);
            self.write(input.map(|c| &c[at..at + n]), key.map(|k| k.map(|c| &c[at..at + n])));
            at += n;
        }
    }

    /// A stretch that ends in this piece.
    fn write(&mut self, [l, r]: [&[f32]; 2], key: Option<[&[f32]; 2]>) {
        let ring = &*self.ring;
        let slot = ring.kept.load(Ordering::Relaxed) % (PIECES + 1);
        let start = slot * ring.piece;
        let before = if self.pos == 0 { 0 } else { ring.has[slot].load(Ordering::Relaxed) };
        let mut has = before;
        if l != r {
            has |= WIDE;
        }
        let key = key.filter(|k| before & KEYED != 0 || k.iter().any(|c| c.iter().any(|v| *v != 0.0)));
        if key.is_some() {
            has |= KEYED;
        }
        // What the piece turns out to have, from its beginning on.
        let done = start..start + self.pos;
        if has & !before & WIDE != 0 {
            ring.channels[1][done.clone()].iter().zip(&ring.channels[0][done.clone()]).for_each(|(r, l)| r.store(l.load()));
        }
        if has & !before & KEYED != 0 {
            ring.channels[2..].iter().for_each(|c| c[done.clone()].iter().for_each(|v| v.store(0.0)));
        }
        let put = |c: usize, x: &[f32]| ring.channels[c][start + self.pos..].iter().zip(x).for_each(|(to, v)| to.store(if v.is_finite() { *v } else { 0.0 }));
        put(0, l);
        if has & WIDE != 0 {
            put(1, r);
        }
        if has & KEYED != 0 {
            for c in 0..2 {
                match key {
                    Some(k) => put(2 + c, k[c]),
                    None => ring.channels[2 + c][start + self.pos..][..l.len()].iter().for_each(|v| v.store(0.0)),
                }
            }
        }
        ring.has[slot].store(has, Ordering::Relaxed);
        for (l, r) in l.iter().zip(r) {
            self.power += 0.5 * (l * l + r * r);
        }
        self.pos += l.len();
        if self.pos == ring.piece {
            let db = 10.0 * (self.power / self.pos as f32).max(1e-20).log10();
            let db = if db.is_finite() { db } else { -200.0 };
            self.loudest_db = db.max(self.loudest_db - FORGET_DB);
            self.quiet = if db > FLOOR_DB && db > self.loudest_db - BELOW_DB { 0 } else { self.quiet + 1 };
            if self.quiet < GAP_PIECES {
                ring.kept.fetch_add(1, Ordering::AcqRel);
            }
            (self.pos, self.power) = (0, 0.0);
        }
    }
}

/// A [`Sample`] as the state has it: the text that is its sound.
type Packed = Arc<str>;

/// A few seconds of sound, small enough for the state. What is measured is always the packed
/// sound, so a reopened project measures the same.
pub struct Sample {
    pub rate: f32,
    /// One channel (both the same) or two, and the key's (none, one or two).
    pub main: Vec<Pages<f32>>,
    pub key: Vec<Pages<f32>>,
}

impl Sample {
    /// From sound given directly (tests, reports): left, right and the key, at `rate`.
    pub fn of(main: [&[f32]; 2], key: Option<[&[f32]; 2]>, rate: f32, full_range: bool) -> Self {
        let [k, l] = key.map_or_else(|| [vec![0.0; main[0].len()], vec![0.0; main[0].len()]], |k| k.map(<[f32]>::to_vec));
        Self::new(&[main[0].to_vec(), main[1].to_vec(), k, l], rate, full_range)
    }

    fn new(sound: &[Vec<f32>; CHANNELS], rate: f32, full_range: bool) -> Self {
        Self::from_text(&Self::pack(sound, rate, full_range)).expect("what was just written reads back")
    }

    fn pack(sound: &[Vec<f32>; CHANNELS], rate: f32, full_range: bool) -> String {
        let factor = ((rate / if full_range { 2.0 * SAMPLE_RATE } else { SAMPLE_RATE }).floor() as usize).max(1);
        let pack = |x: Vec<f32>| pack(&if full_range { emphasis(&x) } else { x });
        let pair = |a: &[f32], b: &[f32]| if a == b { vec![pack(decimate(a, factor))] } else { vec![pack(decimate(a, factor)), pack(decimate(b, factor))] };
        let main = pair(&sound[0], &sound[1]);
        let key = if sound[2].iter().chain(&sound[3]).any(|v| v.abs() > 1e-6) { pair(&sound[2], &sound[3]) } else { Vec::new() };
        let mut text = format!("{};{};{}", if full_range { 2 } else { 1 }, rate / factor as f32, main.len());
        for (peak, codes) in main.iter().chain(&key) {
            text.push_str(&format!(";{peak};{}", to_text(codes)));
        }
        text
    }

    fn from_text(text: &str) -> Option<Self> {
        let mut parts = text.split(';');
        let full_range = match parts.next()? {
            "1" => false,
            "2" => true,
            _ => return None,
        };
        let rate: f32 = parts.next()?.parse().ok()?;
        let mains: usize = parts.next()?.parse().ok()?;
        let mut all = Vec::new();
        while let Some(peak) = parts.next() {
            let peak: f32 = peak.parse().ok()?;
            let mut x = unpack(peak, &from_text(parts.next()?)?);
            if full_range {
                de_emphasis(&mut x);
            }
            all.push(x);
        }
        let same = all.windows(2).all(|w| w[0].len() == w[1].len());
        if !(1..=2).contains(&mains) || all.len() < mains || all.len() > mains + 2 || !same || all[0].is_empty() || !(8_000.0..100_000.0).contains(&rate) || all.iter().flat_map(|x| x.iter()).any(|v| !v.is_finite()) {
            return None;
        }
        let key = all.split_off(mains);
        Some(Self { rate, main: all, key })
    }

    /// The stretch of [`EXCERPT`] pieces whose loudness is nearest the whole's; None if the sample
    /// is not much longer than that.
    fn excerpt(&self) -> Option<Self> {
        let power = self.loudness(&self.main, 0);
        if power.len() < 2 * EXCERPT {
            return None;
        }
        let mean = power.iter().sum::<f64>() / power.len() as f64;
        let loud: Vec<f64> = power.iter().copied().filter(|p| *p > mean * 0.1).collect();
        let level = loud.iter().sum::<f64>() / loud.len().max(1) as f64;
        let off = |k: usize| {
            let judged = &power[k + SETTLE..k + EXCERPT];
            (judged.iter().sum::<f64>() / judged.len() as f64 / level.max(1e-20)).max(1e-20).ln().abs()
        };
        let at = (0..=power.len() - EXCERPT).min_by(|a, b| off(*a).total_cmp(&off(*b)))?;
        let piece = (0.1 * self.rate) as usize;
        let cut = |x: &[Pages<f32>]| x.iter().map(|c| c[at * piece..(at + EXCERPT) * piece].into()).collect();
        Some(Self { rate: self.rate, main: cut(&self.main), key: cut(&self.key) })
    }

    /// The sound through `run` in blocks of 512 (its channels and the key's two), as it comes out.
    pub fn play(&self, mut run: impl FnMut(&mut [&mut [f32]], Option<[&[f32]; 2]>)) -> Vec<Pages<f32>> {
        let mut out = self.main.clone();
        let mut at = 0;
        // Out of date: what is left is not played, and the caller throws the answer away.
        while at < out[0].len() && !out_of_date() {
            let end = (at + 512).min(out[0].len());
            let key: Option<[&[f32]; 2]> = (!self.key.is_empty()).then(|| [&self.key[0][at..end], &self.key[self.key.len() - 1][at..end]]);
            let mut parts = out.iter_mut().map(|c| &mut c[at..end]);
            match (parts.next(), parts.next()) {
                (Some(a), Some(b)) => run(&mut [a, b], key),
                (Some(a), None) => run(&mut [a], key),
                _ => {}
            }
            at = end;
        }
        out
    }

    /// What `after` (`latency` samples late) is quieter than `before`, dB.
    pub fn lost_db<C: Deref<Target = [f32]>>(&self, before: &[C], after: &[C], latency: usize) -> Option<f32> {
        let (i, o) = (self.loudness(before, 0), self.loudness(after, latency));
        // The envelopes start from rest: the first moments are not judged. Then BS.1770's gates,
        // on the input: blocks above −70, and within 10 dB of their mean.
        let n = i.len().min(o.len());
        let loud: Vec<usize> = (SETTLE..n).filter(|&k| i[k] > 1e-7).collect();
        if loud.is_empty() {
            return None;
        }
        let mean = loud.iter().map(|&k| i[k]).sum::<f64>() / loud.len() as f64;
        let sum = |v: &[f64]| loud.iter().filter(|&&k| i[k] > mean * 0.1).map(|&k| v[k]).sum::<f64>();
        let db = (10.0 * (sum(&i) / sum(&o).max(1e-20)).log10()) as f32;
        db.is_finite().then_some(db.clamp(-24.0, 36.0))
    }

    /// K-weighted power per 100 ms, `skip` samples late.
    fn loudness<C: Deref<Target = [f32]>>(&self, sound: &[C], skip: usize) -> Vec<f64> {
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

/// The treble lifted (a first difference that leaves some bass), and back.
fn emphasis(x: &[f32]) -> Vec<f32> {
    let mut last = 0.0;
    x.iter().map(|&v| v - EMPHASIS * std::mem::replace(&mut last, v)).collect()
}

fn de_emphasis(x: &mut [f32]) {
    let mut y = 0.0;
    x.iter_mut().for_each(|v| { y = *v + EMPHASIS * y; *v = y; });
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

fn unpack(peak: f32, codes: &[u8]) -> Pages<f32> {
    let steps = steps();
    let mut state = (0.0, 40);
    let mut out = Pages::zeros(codes.len() * 2);
    for (v, c) in out.iter_mut().zip(codes.iter().flat_map(|b| [b & 15, b >> 4])) {
        state = next(&steps, state, c);
        *v = state.0 / 32000.0 * peak;
    }
    out
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// What each byte stands for; 64 and up: nothing.
const VALUES: [u8; 256] = {
    let mut v = [64; 256];
    let mut i = 0;
    while i < 64 {
        v[DIGITS[i] as usize] = i as u8;
        i += 1;
    }
    v
};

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
            v |= u32::from(Some(VALUES[usize::from(*b)]).filter(|v| *v < 64)?) << (18 - 6 * i);
        }
        out.extend((0..c.len() - 1).map(|i| (v >> (16 - 8 * i)) as u8));
    }
    Some(out)
}

/// What the parameters (the state), the editor, the engine and its worker share.
pub struct AutoGain {
    ring: Mutex<Option<Arc<Ring>>>,
    /// Calls the worker, once there is one.
    bell: Mutex<Option<Bell>>,
    sample: Mutex<Option<Packed>>,
    /// Counts a control's moves, and samples replaced from outside (a state loaded).
    touches: AtomicU32,
    loads: AtomicU32,
    /// The corrections in force, dB.
    offsets_db: [AtomicF32; PARTS],
}

impl Default for AutoGain {
    fn default() -> Self {
        Self { ring: Mutex::new(None), bell: Mutex::new(None), sample: Mutex::new(None), touches: AtomicU32::new(0), loads: AtomicU32::new(0), offsets_db: std::array::from_fn(|_| AtomicF32::new(0.0)) }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl AutoGain {
    /// The editor moved a control that changes the loudness.
    pub fn touch(&self) {
        self.touches.fetch_add(1, Ordering::Release);
        self.call();
    }

    fn call(&self) {
        if let Some(b) = &*lock(&self.bell) {
            b.ring();
        }
    }

    pub fn touches(&self) -> u32 {
        self.touches.load(Ordering::Acquire)
    }

    /// The first correction in force, dB (the only one without bands).
    pub fn offset_db(&self) -> f32 {
        self.offsets_db[0].load()
    }

    pub fn offsets_db(&self) -> [f32; PARTS] {
        std::array::from_fn(|k| self.offsets_db[k].load())
    }

    fn set_offsets(&self, db: [f32; PARTS]) {
        self.offsets_db.iter().zip(db).for_each(|(o, v)| o.store(v));
    }

    /// Whether the makeup is measured (a sample is there), not the law's guess.
    pub fn exact(&self) -> bool {
        lock(&self.sample).is_some()
    }

    /// For the state: the corrections in force and the sample. None without one.
    pub fn save(&self) -> Option<String> {
        let sample = lock(&self.sample).clone()?;
        let db = self.offsets_db();
        let n = db.iter().rposition(|v| *v != 0.0).map_or(1, |k| k + 1);
        let offsets: Vec<String> = db[..n].iter().map(f32::to_string).collect();
        Some(format!("{};{}", offsets.join(","), sample))
    }

    /// From a state ([`Self::save`]'s text); without one, or with one that cannot be read, the law.
    pub fn load(&self, text: Option<&str>) {
        let offsets = |t: &str| -> Option<[f32; PARTS]> {
            let mut db = [0.0; PARTS];
            for (k, v) in t.split(',').enumerate() {
                *db.get_mut(k)? = v.parse::<f32>().ok().filter(|v| v.is_finite())?.clamp(-72.0, 72.0);
            }
            Some(db)
        };
        let read = text.and_then(|t| t.split_once(';')).and_then(|(o, sample)| Sample::from_text(sample).and(Some((offsets(o)?, sample))));
        let (db, sample) = read.map_or(([0.0; PARTS], None), |(o, s)| (o, Some(s.into())));
        *lock(&self.sample) = sample;
        self.set_offsets(db);
        self.loads.fetch_add(1, Ordering::Release);
        self.call();
    }
}

/// The engine's end: records what comes in and asks the worker when the settings change. The
/// worker is joined when it goes.
pub struct AutoLink<S: Measured> {
    shared: Arc<AutoGain>,
    recorder: Recorder,
    requests: RequestWriter<S>,
    asked: Option<S>,
    /// The settings the corrections in force are for, as the worker answers them.
    answers: TripleReader<S>,
    answered: Option<S>,
    offline: bool,
    touches: u32,
    /// Samples since a control was touched, and since the last answer while one is due; whether
    /// the wait for it was given up.
    untouched: usize,
    waited: usize,
    late: bool,
    worker: Worker,
}

impl<S: Measured> AutoLink<S> {
    /// Allocates and starts the worker. `s`: any settings, until the first block brings its own.
    pub fn new(shared: Arc<AutoGain>, rate: f32, s: &S) -> Self {
        let bell = Bell::new();
        let (requests, reader) = request_line(*s, &bell);
        let (answer, answers) = triple_buffer(*s);
        *lock(&shared.bell) = Some(bell.clone());
        let worker = Worker::start_tidy("mite-auto-gain", &bell, QUIET, {
            let shared = shared.clone();
            // Read here, not when the thread gets going: a touch in between would be missed, and
            // the move it announces never answered (seen on a loaded machine, 2026-12-31).
            let seen = (shared.touches.load(Ordering::Acquire), shared.loads.load(Ordering::Acquire));
            move || work(shared, seen, reader, answer)
        });
        let touches = shared.touches();
        let mut link = Self { shared, recorder: Recorder::new(Arc::new(Ring::new(rate))), requests, asked: None, answers, answered: None, offline: false, touches, untouched: usize::MAX / 2, waited: 0, late: false, worker };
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
        self.offline = offline;
        self.requests.set_offline(offline && self.worker.runs());
    }

    /// One block's input and settings. Lock- and allocation-free.
    pub fn follow(&mut self, input: [&[f32]; 2], key: Option<[&[f32]; 2]>, s: &S) {
        self.recorder.push(input, key);
        let q = s.question();
        if self.asked != Some(q) {
            self.asked = Some(q);
            self.requests.write(q);
        }
        let len = input[0].len();
        self.untouched = self.untouched.saturating_add(len);
        let touches = self.shared.touches();
        if touches != self.touches {
            (self.touches, self.untouched) = (touches, 0);
        }
        self.waited += len;
        if let Some(a) = self.answers.read() {
            (self.answered, self.waited) = (Some(a), 0);
        }
        if self.answered == self.asked {
            (self.waited, self.late) = (0, false);
        }
        self.late |= self.waited as f32 > HOLD_MAX * self.recorder.ring.rate;
    }

    /// While a move by hand waits for its makeup (some tens of ms): the settings the makeup in
    /// force is for, and those asked about. A processor that plays the first until the second are
    /// answered never sounds with a makeup that is not its own. None: play what is set.
    pub fn heard(&self) -> Option<(S, S)> {
        let by_hand = (self.untouched as f32) < HAND * self.recorder.ring.rate;
        let (was, now) = (self.answered?, self.asked?);
        (by_hand && !self.late && !self.offline && was != now).then_some((was, now))
    }

    pub fn offset_db(&self) -> f32 {
        self.shared.offset_db()
    }

    pub fn offsets_db(&self) -> [f32; PARTS] {
        self.shared.offsets_db()
    }
}

/// The sample's sound, unpacked while it is worked with.
#[derive(Default)]
struct Open {
    of: Option<Packed>,
    whole: Option<Sample>,
    /// None: not cut yet, or the sample is too short for one.
    excerpt: Option<Sample>,
}

impl Open {
    fn sound(&mut self, packed: &Packed, full_range: bool) -> Option<(&Sample, Option<&Sample>)> {
        if !self.of.as_ref().is_some_and(|of| Arc::ptr_eq(of, packed)) {
            let whole = Sample::from_text(packed);
            let excerpt = whole.as_ref().filter(|_| full_range).and_then(Sample::excerpt);
            *self = Self { of: Some(packed.clone()), whole, excerpt };
        }
        Some((self.whole.as_ref()?, self.excerpt.as_ref()))
    }
}

/// The excerpt's answers: at once, near enough until the whole sample's.
#[derive(Default)]
struct Quick {
    /// The sample they are about.
    of: Option<Packed>,
    /// What the excerpt said last, and what the whole sample said beyond it, dB.
    said: [f32; PARTS],
    off: [f32; PARTS],
}

impl Quick {
    /// `now`: the corrections in force, kept where the excerpt says nothing.
    fn offsets_db<S: Measured>(&mut self, s: &S, packed: &Packed, excerpt: &Sample, now: [f32; PARTS]) -> [f32; PARTS] {
        if !self.of.as_ref().is_some_and(|of| Arc::ptr_eq(of, packed)) {
            *self = Self { of: Some(packed.clone()), ..Self::default() };
        }
        let (exact, law) = (s.makeup_db(excerpt), s.law_db());
        self.said = std::array::from_fn(|k| exact[k].map_or(now[k] - self.off[k], |db| db - law[k]));
        std::array::from_fn(|k| self.said[k] + self.off[k])
    }

    /// `exact`: the whole sample's answer to the settings just asked about.
    fn learn(&mut self, exact: [f32; PARTS]) {
        self.off = std::array::from_fn(|k| exact[k] - self.said[k]);
    }
}

/// The worker: its state, and the turn it does each time it is called. The touches and loads seen
/// before it.
fn work<S: Measured>(shared: Arc<AutoGain>, (mut touches, mut loads): (u32, u32), mut requests: RequestReader<S>, mut answered: TripleWriter<S>) -> impl FnMut(Turn) {
    let mut settings: Option<S> = None;
    let mut moved: Option<Instant> = None;
    let mut quick = Quick::default();
    let watch: Rc<dyn Fn() -> bool> = Rc::new(requests.watch());
    let mut answer = move |shared: &AutoGain, open: &mut Open, s: &S, loads: u32| {
        let packed = lock(&shared.sample).clone();
        let Some((packed, (sample, excerpt))) = packed.as_ref().and_then(|p| Some((p, open.sound(p, S::FULL_RANGE)?))) else {
            if shared.loads.load(Ordering::Acquire) == loads {
                shared.set_offsets([0.0; PARTS]);
            }
            answered.write(*s);
            return;
        };
        // Not over a state loaded meanwhile (its own correction is already there).
        let set = |db| {
            if shared.loads.load(Ordering::Acquire) == loads {
                shared.set_offsets(db);
            }
        };
        let first = excerpt.map(|e| quick.offsets_db(s, packed, e, shared.offsets_db()));
        if let Some(db) = first {
            set(db);
            answered.write(*s);
            let watch = watch.clone();
            NEWER.set(Some(Box::new(move || watch())));
        }
        let db = s.offsets_db(sample);
        // Asked before the closure goes: a measurement given up is nobody's answer.
        let late = out_of_date();
        NEWER.set(None);
        if !late {
            set(db);
            answered.write(*s);
            quick.learn(db);
        }
    };
    let mut open = Open::default();
    move |why| {
        if why == Turn::Quiet {
            open = Open::default();
            return;
        }
        let shared = &*shared;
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
                if let Some(sample) = ring.and_then(|r| r.take(S::FULL_RANGE)) {
                    *lock(&shared.sample) = Some(sample);
                    again = true;
                }
            }
            moved = Some(Instant::now());
        }
        requests.serve(|s| {
            settings = Some(*s);
            answer(shared, &mut open, s, loads);
            again = false;
        });
        if let Some(s) = settings.filter(|_| again) {
            answer(shared, &mut open, &s, loads);
        }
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
        let err: f32 = x.iter().zip(y.iter()).skip(200).map(|(a, b)| (a - b).powi(2)).sum::<f32>() / x.iter().skip(200).map(|a| a * a).sum::<f32>();
        assert!(err < 0.003, "{err}");
    }

    #[test]
    fn a_full_range_sample_keeps_quiet_treble() {
        // Music's slope: a strong bass, and treble 40 dB under it.
        let x: Vec<f32> = (0..88_200).map(|i| { let t = i as f32 / 44_100.0 * std::f32::consts::TAU; 0.5 * (80.0 * t).sin() + 0.005 * (9000.0 * t).sin() }).collect();
        let zero = vec![0.0; x.len()];
        let s = Sample::new(&[x.clone(), x.clone(), zero.clone(), zero], 44_100.0, true);
        assert_eq!(s.rate, 44_100.0);
        // What differs, above 5 kHz or so (a second difference leaves no bass).
        let high = |v: &[f32]| -> f32 { v.windows(3).skip(400).map(|w| (w[2] - 2.0 * w[1] + w[0]).powi(2)).sum::<f32>() };
        let err: Vec<f32> = x.iter().zip(s.main[0].iter()).map(|(a, b)| a - b).collect();
        assert!(high(&err) < 0.1 * high(&x), "{} of {}", high(&err), high(&x));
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

    /// What the ring gives back is what went in, whatever it left out: mono, stereo and keyed
    /// stretches that begin and end anywhere, in blocks of any size, round and round.
    #[test]
    fn the_ring_gives_back_every_sample() {
        let rate = 8_000.0;
        let ring = Arc::new(Ring::new(rate));
        let mut r = Recorder::new(ring.clone());
        let (a, b) = (noise(8_000 * 24, 0.5), noise(8_000 * 24 + 99, 0.3).split_off(99));
        let mut fed: [Vec<f32>; CHANNELS] = Default::default();
        let (mut at, mut seed) = (0, 5usize);
        while at < a.len() {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            let n = [1, 64, 513, 1800, 37][(seed >> 8) % 5].min(a.len() - at);
            // Each held for some seconds and some blocks.
            let (wide, keyed) = (at / 13_001 % 2 == 1, at / 17_003 % 3);
            let l = &a[at..at + n];
            let r_ = if wide { &b[at..at + n] } else { l };
            let zero = vec![0.0; n];
            let k = match keyed { 0 => None, 1 => Some([&zero[..], &zero[..]]), _ => Some([&b[at..at + n], &zero[..]]) };
            r.push([l, r_], k);
            for (f, x) in fed.iter_mut().zip([l, r_, k.map_or(&zero[..], |k| k[0]), &zero[..]]) {
                f.extend_from_slice(x);
            }
            at += n;
            if at / 24_000 != (at - n) / 24_000 && at > 40_000 {
                let kept = ring.kept.load(Ordering::Relaxed);
                assert_eq!(kept, at / ring.piece, "all of it is sound");
                let span = (kept - PIECES) * ring.piece..kept * ring.piece;
                let want: [Vec<f32>; CHANNELS] = std::array::from_fn(|c| fed[c][span.clone()].to_vec());
                assert!(*ring.take(true).unwrap() == *Sample::pack(&want, rate, true), "at {at}");
            }
        }
    }

    /// A plain gain that is slow to measure, whose law knows nothing.
    #[derive(Clone, Copy, PartialEq)]
    struct Slow(f32);
    impl Measured for Slow {
        const FULL_RANGE: bool = true;
        fn question(&self) -> Self { *self }
        fn law_db(&self) -> [f32; PARTS] { [0.0; PARTS] }
        fn makeup_db(&self, sound: &Sample) -> [Option<f32>; PARTS] {
            let g = crate::db_to_gain(self.0);
            let out = sound.play(|x, _| {
                std::thread::sleep(Duration::from_millis(2));
                x.iter_mut().for_each(|c| c.iter_mut().for_each(|v| *v *= g));
            });
            whole(sound.lost_db(&sound.main, &out, 0))
        }
    }

    /// The whole sample takes 700 ms here; the answer is there long before, and moves that keep
    /// coming (a drag) are followed instead of queueing.
    #[test]
    fn a_sudden_move_is_answered_before_the_whole_sample_is_measured() {
        let x = noise(192_000, 0.5);
        let shared = Arc::new(AutoGain::default());
        let mut link = AutoLink::new(shared.clone(), 48_000.0, &Slow(0.0));
        x.chunks(512).for_each(|c| link.follow([c, c], None, &Slow(0.0)));
        let silence = [0.0; 64];
        let wait = |link: &mut AutoLink<Slow>, s: Slow| {
            let t = Instant::now();
            while (link.offset_db() + s.0).abs() > 0.3 && t.elapsed() < Duration::from_secs(5) {
                link.follow([&silence, &silence], None, &s);
                std::thread::sleep(Duration::from_millis(1));
            }
            let ms = t.elapsed().as_millis();
            // The answer is marked just after its correction is in force: the next block sees it.
            std::thread::sleep(Duration::from_millis(5));
            link.follow([&silence, &silence], None, &s);
            ms
        };
        // What the whole sample takes on this machine, now: a busy one stretches every sleep (a
        // macOS runner answered after 842 ms, past the 500 once allowed here).
        let sample = Sample::from_text(&Sample::pack(&std::array::from_fn(|_| x.clone()), 48_000.0, true)).unwrap();
        let whole = || {
            let t = Instant::now();
            let _ = Slow(0.0).makeup_db(&sample);
            t.elapsed().as_millis()
        };
        shared.touch();
        for db in [12.0, -6.0, 9.0, 3.0] {
            let (ms, whole) = (wait(&mut link, Slow(db)), whole());
            println!("{db} dB: {ms} ms, the whole sample {whole} ms");
            assert!(ms * 10 < whole * 7, "{db} dB answered after {ms} ms, the whole sample takes {whole} ms");
        }
        assert!(link.heard().is_none(), "a settled move is played");
        // The next move is held until its answer, one by automation (no touch lately) is not.
        shared.touch();
        link.follow([&silence, &silence], None, &Slow(-3.0));
        assert!(link.heard() == Some((Slow(3.0), Slow(-3.0))));
        wait(&mut link, Slow(-3.0));
        link.follow([&silence, &silence], None, &Slow(-3.0));
        assert!(link.heard().is_none());
        (0..800).for_each(|_| link.follow([&silence, &silence], None, &Slow(-3.0)));
        link.follow([&silence, &silence], None, &Slow(4.0));
        assert!(link.heard().is_none(), "automation is played at once");
        // Offline a change waits for the whole sample's answer, not the excerpt's.
        link.set_offline(true);
        let t = Instant::now();
        link.follow([&silence, &silence], None, &Slow(5.0));
        assert!(t.elapsed().as_millis() > 600 && (link.offset_db() + 5.0).abs() < 0.01, "{:?} {}", t.elapsed(), link.offset_db());
    }

    #[test]
    fn a_bad_state_falls_back_to_the_law() {
        let a = AutoGain::default();
        let x = noise(192_000, 0.5);
        *lock(&a.sample) = Some(Sample::pack(&[x.clone(), x.clone(), vec![0.0; x.len()], vec![0.0; x.len()]], 48_000.0, false).into());
        a.set_offsets(whole(3.5));
        let text = a.save().unwrap();
        let b = AutoGain::default();
        b.load(Some(&text));
        assert_eq!((b.save().unwrap(), b.offset_db()), (text.clone(), 3.5));
        let bands = [1.0, 0.0, -2.5, 0.0, 0.25, 0.0];
        a.set_offsets(bands);
        b.load(a.save().as_deref());
        assert_eq!(b.offsets_db(), bands);
        for bad in ["", ";", "1,2,3,4,5,6,7;1;22050;1;0.5;AAAA", "3;", "3;1;22050;1;0.5", "nan;1;22050;1;0.5;AAAA", "3;1;22050;9;0.5;AAAA", "3;1;22050;1;0.5;A*AA", "3;1;22050;1;inf;AAAA", &text[..text.len() / 2].replace(';', ",")] {
            b.load(Some(bad));
            assert!(!b.exact() && b.offset_db() == 0.0, "{bad:.40}");
        }
    }
}
