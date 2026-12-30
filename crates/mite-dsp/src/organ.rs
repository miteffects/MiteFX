//! A tonewheel organ (docs/design/organ-brief.md): 91 wheels that never stop turning, each a
//! near-sine at the pitch its gears give it, wired through nine contacts under every key to nine
//! drawbars: two manuals of 61 keys and 25 pedals. A key does not start a sound, it connects one: what it hears depends on where the
//! wheels are, and the contacts close one after another, which is the key click.
//!
//! - **Wheels** ([`wheel_hz`]): 20 turns a second through the twelve gear pairs, 2–192 teeth.
//!   Their phases are counted, not accumulated, so a wheel nobody plays costs nothing.
//! - **Contacts:** each closes at its own moment (faster keys closer together), with a ramp and a
//!   bounce set by Click. Each is fed through a resistance wire of its own from a wheel with an
//!   impedance of its own, as measured (`organ_data`): that is what makes the drawbars even over
//!   the manual, and contacts on one wheel rob each other, whichever keyboard they belong to.
//! - **Pedals:** eight contacts each on four busbars, which a panel of resistors shares out to two
//!   drawbars.
//! - **Percussion:** the 2nd or 3rd harmonic of the upper manual's keys, on one capacitor for all
//!   of it that drives a tube towards cut-off, and recharges only once every key is up.
//! - **Scanner:** the vibrato line's own circuit (18 coils and capacitors), whose taps a rotor
//!   sweeps there and back 412 times a minute (V1–V3); lifting the line's ground end on a
//!   resistor leaves the dry sound in (C1–C3). Each manual goes through it or past it; the pedals
//!   go with the lower one.
//!
//! Which numbers are documented, measured or estimated: the brief, §1.
//!
//! Everything runs on the engine's own clock in ticks of about 1/6000 s, so the output does not
//! depend on the host's blocks. No latency.

use crate::organ_data::{OPEN, SOURCE_OHMS, TAPER_OHMS};
use crate::LinearSmoother;

pub const WHEELS: usize = 91;
pub const KEYS: usize = 61;
pub const DRAWBARS: usize = 9;
/// The manual's lowest key (MIDI C2) and highest (C7).
pub const FIRST_NOTE: u8 = 36;
pub const LAST_NOTE: u8 = FIRST_NOTE + KEYS as u8 - 1;
pub const PEDALS: usize = 25;
pub const PEDAL_BARS: usize = 2;
/// Every key of the console: the upper manual's, the lower's, the pedals.
const ALL_KEYS: usize = 2 * KEYS + PEDALS;
/// The pitch of wheel 0, as a MIDI note (C1): wheel `w` sounds note `24 + w`.
pub const FIRST_WHEEL_NOTE: usize = 24;

/// Driving and driven gear teeth, C to B.
const GEARS: [(u32, u32); 12] = [(85, 104), (71, 82), (67, 73), (105, 108), (103, 100), (84, 77), (74, 64), (98, 80), (96, 74), (88, 64), (67, 46), (108, 70)];
/// Where each drawbar lies above the key's 16′ (semitones): 16′ 5⅓′ 8′ 4′ 2⅔′ 2′ 1⅗′ 1⅓′ 1′.
const OFFSETS: [usize; DRAWBARS] = [0, 19, 12, 24, 31, 36, 40, 43, 48];
/// The drawbars percussion borrows its harmonic from (4′, 2⅔′), and the one it silences (1′).
const PERC_BARS: [usize; 2] = [3, 4];
const PERC_MUTES: usize = 8;

/// A pedal's eight contacts, two to a busbar: where each lies above the 16′ (semitones). The
/// fundamental and 3rd harmonic, the 2nd and 4th, the 6th and 8th, the 10th and 12th.
const PEDAL_OFFSETS: [usize; 8] = [0, 19, 12, 24, 31, 36, 40, 43];
/// What each busbar gives the 16′ drawbar and the 8′, and the resistance in its way (Ω): the
/// panel's 10 and 5 Ω, 47 and 5 Ω, 470 and 20 Ω. The first goes to the 16′ alone, through a choke
/// with 10 Ω to ground before it (we take the choke and its drawbar for as much again).
const PEDAL_BUSES: [([f32; PEDAL_BARS], f32); 4] = [([0.5, 0.0], 5.0), ([5.0 / 15.0, 10.0 / 15.0], 3.33), ([5.0 / 52.0, 47.0 / 52.0], 4.52), ([20.0 / 490.0, 470.0 / 490.0], 19.2)];
/// A pedal's resistance wire (Ω), where the choke begins to hold back, and what it makes of a
/// contact's snap (ms); the pedals' level against the manuals'.
const PEDAL_OHMS: f32 = 10.0;
const CHOKE_HZ: f32 = 700.0;
const CHOKE_MS: f32 = 0.45;
const PEDAL_LEVEL: f32 = 0.7;

/// The median key's 8′ drawbar full out (peak); the others lie around it as measured.
const FULL_LEVEL: f32 = 0.04;
const TICK_HZ: f32 = 6000.0;
const MAX_TICK: usize = 128;
/// The last contact of the slowest and the fastest press, after the first (ms).
const SPREAD_MS: (f32, f32) = (14.0, 3.0);
/// A contact's ramp with Click at 0, and from `SNAP_FROM` on (ms: a tick, or less).
const RAMP_MS: (f32, f32) = (9.0, 0.12);
/// From this much Click on a contact closes at once, as metal does, and only its bouncing grows.
const SNAP_FROM: f32 = 0.35;
/// A closing contact springs open again: after this long, for this long the first time (ms), each
/// time this much shorter.
const BOUNCE_MS: (f32, f32) = (0.35, 0.9);
const BOUNCE_LESS: f32 = 0.6;
const BOUNCES: usize = 5;
/// Percussion's capacitor (0.33 µF) through 4.7 MΩ, slow, and with 1.5 MΩ across that, fast; and
/// its recharge through 104 kΩ (time constants, s).
const PERC_DECAY_S: (f32, f32) = (1.551, 0.375);
const PERC_CHARGE_S: f32 = 0.0343;
/// What the control tube loses over the capacitor's whole way (10 V towards cut-off), in dB.
const PERC_RANGE_DB: f32 = 55.0;
/// Fast starts this much louder (its bias resistor is switched out).
const PERC_FAST_GAIN: f32 = 1.5;
/// Percussion's level over a full drawbar, normal and soft; and the drawbars under normal (−6 dB).
const PERC_LEVEL: (f32, f32) = (1.6, 0.8);
const PERC_DUCK: f32 = 0.5012;

/// The scanner's rotor: 412 turns a minute.
const SCANNER_HZ: f64 = 412.0 / 60.0;
const SECTIONS: usize = 18;
const NODES: usize = SECTIONS + 1;
/// The vibrato line: coils in series (H), a capacitor to the return after each (F), the resistor
/// at its end and the one its return stands on in chorus (Ω).
const COIL_H: f64 = 0.5;
const CAP_F: f64 = 4e-9;
const LAST_CAP_F: f64 = 1e-9;
const END_OHM: f64 = 15_000.0;
const CHORUS_OHM: f64 = 22_000.0;
/// The first six taps are divided down: upper and lower resistor (Ω).
const DIVIDERS: [(f64, f64); 6] = [(27e3, 68e3), (56e3, 150e3), (39e3, 150e3), (33e3, 180e3), (18e3, 180e3), (12e3, 180e3)];
/// The nodes of the line each depth's nine scanner plates are wired to.
const TAPS: [[usize; 9]; 3] = [[0, 1, 2, 3, 4, 5, 6, 7, 8], [0, 1, 2, 4, 6, 8, 10, 11, 12], [0, 1, 3, 6, 9, 12, 15, 17, 18]];
/// The vibrato channel against the direct one (balanced by a selected resistor in the console).
const VIBRATO_GAIN: f64 = 1.17;
/// Off, V1–V3, C1–C3.
pub const VIBRATOS: usize = 7;

/// The pitch of wheel `w` (0…90), as its gears give it (within 2 cents of equal temperament).
pub fn wheel_hz(w: usize) -> f64 {
    // The top seven wheels have 192 teeth, on the gears of F–B.
    let (note, teeth) = if w < 84 { (w % 12, 2u32 << (w / 12)) } else { (w - 84 + 5, 192) };
    let (a, b) = GEARS[note.min(11)];
    20.0 * f64::from(a) / f64::from(b) * f64::from(teeth)
}

/// The wheel drawbar `bar` draws on for key `key` (0…60): past either end of the generator it
/// folds back by octaves. The lowest twelve wheels belong to the pedals.
pub fn wheel_of(key: usize, bar: usize) -> usize {
    let mut w = key + OFFSETS[bar];
    while w >= WHEELS {
        w -= 12;
    }
    if w < 12 { w + 12 } else { w }
}

/// The wheels in `w`'s compartment, which all turn at its speed: the one on its own shaft (four
/// octaves of teeth away; the 192 teeth go with 16) and the two on the other. Some places are
/// empty.
pub fn compartment(w: usize) -> (Option<usize>, [Option<usize>; 2]) {
    // Which gear, and which of the eight tooth counts.
    let (note, teeth) = if w < 84 { (w % 12, w / 12) } else { (w - 84 + 5, 7) };
    let at = |teeth: usize| match teeth {
        7 => (5..12).contains(&note).then(|| 84 + note - 5),
        t => Some(12 * t + note),
    };
    (at((teeth + 4) % 8), [at((teeth + 2) % 8), at((teeth + 6) % 8)])
}

/// A drawbar's gain at `position` (0…8): 3 dB a step, off at 0.
pub fn drawbar_gain(position: f32) -> f32 {
    let p = if position.is_finite() { position.clamp(0.0, 8.0) } else { 0.0 };
    if p >= 1.0 { 10f32.powf(-3.0 * (8.0 - p) / 20.0) } else { p * 10f32.powf(-21.0 / 20.0) }
}

/// The wheel contact `contact` (0…7) of pedal `pedal` (0…24) draws on.
pub fn pedal_wheel(pedal: usize, contact: usize) -> usize {
    pedal + PEDAL_OFFSETS[contact]
}

/// The console's three keyboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Upper,
    Lower,
    Pedals,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::Upper, Self::Lower, Self::Pedals];

    /// How many keys it has, from [`FIRST_NOTE`] up.
    pub fn keys(self) -> usize {
        if self == Self::Pedals { PEDALS } else { KEYS }
    }

    /// Its first key among all of them.
    fn first(self) -> usize {
        self as usize * KEYS
    }

    fn of(key: usize) -> (Self, usize) {
        let part = Self::ALL[(key / KEYS).min(2)];
        (part, key - part.first())
    }

    /// The key MIDI note `note` plays, among all of them.
    fn key(self, note: u8) -> Option<usize> {
        let k = usize::from(note.checked_sub(FIRST_NOTE)?);
        (k < self.keys()).then_some(self.first() + k)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrganSettings {
    /// The upper manual's, 0…8 each, 16′ to 1′.
    pub drawbars: [f32; DRAWBARS],
    /// The lower manual's, and the pedals' 16′ and 8′.
    pub lower: [f32; DRAWBARS],
    pub pedals: [f32; PEDAL_BARS],
    /// Which manuals the scanner takes; the pedals go with the lower.
    pub vibrato_upper: bool,
    pub vibrato_lower: bool,
    /// 0 off, 1–3 V1–V3, 4–6 C1–C3.
    pub vibrato: usize,
    pub percussion: bool,
    /// The 3rd harmonic (2⅔′) instead of the 2nd (4′).
    pub perc_third: bool,
    pub perc_soft: bool,
    pub perc_fast: bool,
    /// 0…1.
    pub click: f32,
    /// 0…1: how much of its neighbours each pickup hears.
    pub leakage: f32,
}

impl Default for OrganSettings {
    fn default() -> Self {
        Self { drawbars: [8.0, 8.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], lower: [8.0, 3.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], pedals: [6.0, 4.0], vibrato_upper: true, vibrato_lower: true, vibrato: 0, percussion: false, perc_third: true, perc_soft: false, perc_fast: true, click: 0.45, leakage: 0.25 }
    }
}

#[derive(Clone, Copy, Default)]
struct Contact {
    /// Ticks until it follows the key.
    wait: u16,
    /// Ticks since it closed.
    age: u16,
    closed: bool,
    /// How far the ramp has come (0…1), and what it passes with the bounce.
    ramp: f32,
    gate: f32,
}

#[derive(Clone, Copy, Default)]
struct KeyState {
    down: bool,
    /// Any contact not fully open.
    sounding: bool,
    /// Any contact still moving.
    moving: bool,
    contacts: [Contact; DRAWBARS],
}

/// What a contact is wired to: its wheel, the resistance between them (Ω), and what each of its
/// keyboard's drawbars takes of it (a manual's contact has a drawbar to itself).
#[derive(Clone, Copy)]
struct Wire {
    wheel: usize,
    ohms: f32,
    shares: [f32; PEDAL_BARS],
}

fn wire(part: Part, key: usize, contact: usize) -> Wire {
    if part != Part::Pedals {
        return Wire { wheel: wheel_of(key, contact), ohms: f32::from(TAPER_OHMS[key][contact]), shares: [1.0, 0.0] };
    }
    let contact = contact.min(PEDAL_OFFSETS.len() - 1);
    let wheel = pedal_wheel(key, contact);
    let (shares, panel) = PEDAL_BUSES[contact / 2];
    let choke = if contact < 2 { 1.0 / (1.0 + (wheel_hz(wheel) as f32 / CHOKE_HZ).powi(2)).sqrt() } else { 1.0 };
    Wire { wheel, ohms: PEDAL_OHMS + panel, shares: shares.map(|s| s * choke * PEDAL_LEVEL) }
}

#[derive(Clone, Copy, Default)]
struct Wheel {
    /// A turn's share per sample (2⁶⁴ is one period), and where it starts.
    step: u64,
    start: u64,
    /// The rotation per sample.
    rot: (f32, f32),
    /// Its output, and its third harmonic (low wheels are not quite sines).
    /// `level` is what it gives with nothing connected.
    level: f32,
    third: f32,
}

pub struct Organ {
    sample_rate: f32,
    tick: usize,
    /// Samples since the reset, and into the tick.
    clock: u64,
    pos: usize,
    wheels: [Wheel; WHEELS],
    keys: [KeyState; ALL_KEYS],
    wires: [[Wire; DRAWBARS]; ALL_KEYS],
    /// Each wheel's gain into the scanner and past it (percussion, and a manual without vibrato):
    /// at the tick's start and its end.
    main: [[f32; WHEELS]; 2],
    past: [[f32; WHEELS]; 2],
    bars: [[f32; DRAWBARS]; 2],
    pedals: [f32; PEDAL_BARS],
    /// How much of the upper and of the lower manual the scanner takes.
    scanned: [f32; 2],
    leakage: f32,
    /// Percussion's level, its harmonic (0: 2nd, 1: 3rd), the drawbars' duck, the 1′ bar's gate.
    perc_level: f32,
    perc_mix: f32,
    duck: f32,
    ninth: f32,
    /// How full percussion's capacitor is (0…1).
    charge: f32,
    fresh: bool,
    /// The wheels a contact snapped on or off in this tick.
    snapped: [bool; WHEELS],
    main_out: [f32; MAX_TICK],
    past_out: [f32; MAX_TICK],
    scanner: Scanner,
}

fn hash(a: usize, b: usize) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x9e37_79b9) ^ (b as u32 + 1).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 13;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Whether a contact `ms` after closing is off its bar again; `own` (0…1) is what this one is like.
fn bouncing(ms: f32, own: f32) -> bool {
    let (mut at, mut gap) = (BOUNCE_MS.0 * (0.6 + 0.8 * own), BOUNCE_MS.1 * (0.6 + 0.8 * own));
    for _ in 0..BOUNCES {
        if ms < at {
            return false;
        }
        if ms < at + gap {
            return true;
        }
        at += gap + BOUNCE_MS.0;
        gap *= BOUNCE_LESS;
    }
    false
}

/// One pole towards `to`.
fn glide(v: &mut f32, to: f32, k: f32) {
    *v += (to - *v) * k;
    if (to - *v).abs() < 1e-6 {
        *v = to;
    }
}

impl Organ {
    /// Allocates nothing itself; the whole organ is one value (box it).
    pub fn new(sample_rate: f32) -> Self {
        let fs = f64::from(sample_rate.max(8_000.0));
        let wheels = std::array::from_fn(|w| {
            let hz = wheel_hz(w);
            let turn = std::f64::consts::TAU * hz / fs;
            Wheel {
                step: (hz / fs * 2f64.powi(64)) as u64,
                start: (f64::from(hash(w, 77)) * 2f64.powi(64)) as u64,
                rot: (turn.sin() as f32, turn.cos() as f32),
                level: OPEN[w],
                third: if w < 12 { 0.12 } else if w < 48 { 0.012 * (1.0 - w as f32 / 48.0) } else { 0.0 },
            }
        });
        let mut o = Self {
            sample_rate: fs as f32,
            tick: ((fs as f32 / TICK_HZ).round() as usize).clamp(1, MAX_TICK),
            clock: 0,
            pos: 0,
            wheels,
            keys: [KeyState::default(); ALL_KEYS],
            wires: std::array::from_fn(|n| {
                let (part, key) = Part::of(n);
                std::array::from_fn(|c| wire(part, key, c))
            }),
            main: [[0.0; WHEELS]; 2],
            past: [[0.0; WHEELS]; 2],
            bars: [[0.0; DRAWBARS]; 2],
            pedals: [0.0; PEDAL_BARS],
            scanned: [1.0; 2],
            leakage: 0.0,
            perc_level: 0.0,
            perc_mix: 0.0,
            duck: 1.0,
            ninth: 1.0,
            charge: 1.0,
            fresh: true,
            snapped: [false; WHEELS],
            main_out: [0.0; MAX_TICK],
            past_out: [0.0; MAX_TICK],
            scanner: Scanner::new(fs as f32),
        };
        o.reset();
        o
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// Every key up, the wheels where they started.
    pub fn reset(&mut self) {
        self.clock = 0;
        self.pos = 0;
        self.keys = [KeyState::default(); ALL_KEYS];
        self.main = [[0.0; WHEELS]; 2];
        self.past = [[0.0; WHEELS]; 2];
        self.charge = 1.0;
        // The settings are taken whole at the next tick, not glided to.
        self.fresh = true;
        self.scanner.reset();
    }

    fn spread(&mut self, key: usize, velocity: f32, down: bool) {
        let ticks_per_ms = self.sample_rate / self.tick as f32 / 1000.0;
        let v = if velocity.is_finite() { velocity.clamp(0.0, 1.0) } else { 0.5 };
        let spread = (SPREAD_MS.0 + (SPREAD_MS.1 - SPREAD_MS.0) * v) * ticks_per_ms;
        let k = &mut self.keys[key];
        k.down = down;
        k.sounding = true;
        k.moving = true;
        for (bar, c) in k.contacts.iter_mut().enumerate() {
            // The contact springs are bent as they are: the last to close is the first to open.
            let at = hash(key, bar);
            c.wait = (spread * if down { at } else { 1.0 - at }) as u16;
        }
    }

    /// Presses MIDI note `note` on `part` (past its ends: nothing). `velocity` 0…1 is only how fast
    /// the key goes down: an organ has no loud and soft.
    pub fn note_on(&mut self, part: Part, note: u8, velocity: f32) {
        if let Some(key) = part.key(note).filter(|k| !self.keys[*k].down) {
            self.spread(key, velocity, true);
        }
    }

    pub fn note_off(&mut self, part: Part, note: u8) {
        if let Some(key) = part.key(note).filter(|k| self.keys[*k].down) {
            self.spread(key, 0.7, false);
        }
    }

    /// Whether key `key` (0…) of `part` is down.
    pub fn is_down(&self, part: Part, key: usize) -> bool {
        key < part.keys() && self.keys[part.first() + key].down
    }

    /// What each wheel puts out now (0…: one full drawbar is 1).
    pub fn wheel_level(&self, w: usize) -> f32 {
        self.main[1][w] + self.past[1][w]
    }

    /// Moves the contacts, the drawbars and percussion on by a tick and works out what each
    /// wheel gives at its end.
    fn control(&mut self, s: &OrganSettings) {
        let dt = self.tick as f32 / self.sample_rate;
        let k = if self.fresh { 1.0 } else { 1.0 - (-dt / 0.006).exp() };
        let click = s.click.clamp(0.0, 1.0);
        let [upper, lower] = &mut self.bars;
        for (b, p) in upper.iter_mut().zip(s.drawbars).chain(lower.iter_mut().zip(s.lower)).chain(self.pedals.iter_mut().zip(s.pedals)) {
            glide(b, drawbar_gain(p), k);
        }
        for (g, on) in self.scanned.iter_mut().zip([s.vibrato_upper, s.vibrato_lower]) {
            glide(g, if on { 1.0 } else { 0.0 }, k);
        }
        glide(&mut self.leakage, 0.045 * s.leakage.clamp(0.0, 1.0), k);
        glide(&mut self.perc_level, if !s.percussion { 0.0 } else if s.perc_soft { PERC_LEVEL.1 } else { PERC_LEVEL.0 } * if s.perc_fast { PERC_FAST_GAIN } else { 1.0 }, k);
        glide(&mut self.perc_mix, if s.perc_third { 1.0 } else { 0.0 }, k);
        glide(&mut self.duck, if s.percussion && !s.perc_soft { PERC_DUCK } else { 1.0 }, k);
        glide(&mut self.ninth, if s.percussion { 0.0 } else { 1.0 }, k);
        self.fresh = false;

        let ramp_ms = RAMP_MS.0 * (RAMP_MS.1 / RAMP_MS.0).powf((click / SNAP_FROM).min(1.0));
        let ramps = [dt * 1000.0 / ramp_ms, dt * 1000.0 / ramp_ms.max(CHOKE_MS)];
        self.snapped = [false; WHEELS];
        let ms = dt * 1000.0;
        let mut sounding = false;
        for (n, key) in self.keys.iter_mut().enumerate() {
            if key.moving {
                (key.moving, key.sounding) = (false, false);
                let pedal = n >= 2 * KEYS;
                let contacts = if pedal { PEDAL_OFFSETS.len() } else { DRAWBARS };
                for (bar, c) in key.contacts[..contacts].iter_mut().enumerate() {
                    let choked = pedal && bar < 2;
                    let ramp = ramps[usize::from(choked)];
                    if c.wait > 0 {
                        c.wait -= 1;
                        key.moving = true;
                    } else {
                        if key.down != c.closed {
                            c.closed = key.down;
                            c.age = 0;
                        }
                        c.ramp = if c.closed { (c.ramp + ramp).min(1.0) } else { (c.ramp - ramp).max(0.0) };
                        let own = hash(n + 200, bar);
                        let open = c.closed && bouncing(f32::from(c.age) * ms, own);
                        let was = c.gate;
                        c.gate = c.ramp * c.ramp * (3.0 - 2.0 * c.ramp) * if open { 1.0 - (1.6 * click).min(1.0) * (0.6 + 0.4 * own) } else { 1.0 };
                        if click >= SNAP_FROM && !choked && (c.gate - was).abs() > 0.05 {
                            self.snapped[self.wires[n][bar].wheel] = true;
                        }
                        c.age = c.age.saturating_add(1);
                        key.moving |= f32::from(c.age) * ms < 6.0 || c.ramp != if c.closed { 1.0 } else { 0.0 };
                    }
                    key.sounding |= c.gate > 0.0 || c.wait > 0;
                }
            }
            sounding |= key.sounding;
        }

        // One capacitor for the whole upper manual: it empties while any key holds its 1′ contact closed,
        // and fills again only once they are all open (so a legato line has one percussion, its
        // first note's, and one struck again at once is weaker).
        self.charge = if self.keys[..KEYS].iter().any(|k| k.contacts[PERC_MUTES].closed) {
            let tau = if s.perc_fast { PERC_DECAY_S.1 } else { PERC_DECAY_S.0 };
            self.charge * (-dt / tau).exp()
        } else {
            1.0 - (1.0 - self.charge) * (-dt / PERC_CHARGE_S).exp()
        };
        // Its voltage takes the tube to cut-off: near enough so many dB a volt, then nothing.
        let floor = 10f32.powf(-PERC_RANGE_DB / 20.0);
        let envelope = (floor.powf(1.0 - self.charge) - floor) / (1.0 - floor);

        self.main[0] = self.main[1];
        self.past[0] = self.past[1];
        // What goes into the scanner and past it, percussion's, and what the contacts draw.
        let (mut drawn, mut past, mut perc, mut load) = ([0.0f32; WHEELS], [0.0f32; WHEELS], [0.0f32; WHEELS], [0.0f32; WHEELS]);
        if sounding {
            for (n, key) in self.keys.iter().enumerate().filter(|(_, k)| k.sounding) {
                let (part, _) = Part::of(n);
                let scanned = self.scanned[usize::from(part != Part::Upper)];
                for (bar, (c, wire)) in key.contacts.iter().zip(&self.wires[n]).enumerate().filter(|(_, (c, _))| c.gate > 0.0) {
                    let w = wire.wheel;
                    let through = c.gate / wire.ohms;
                    let g = through
                        * match part {
                            Part::Upper => self.bars[0][bar] * if bar == PERC_MUTES { self.ninth } else { 1.0 } * self.duck,
                            Part::Lower => self.bars[1][bar],
                            Part::Pedals => self.pedals[0] * wire.shares[0] + self.pedals[1] * wire.shares[1],
                        };
                    drawn[w] += g * scanned;
                    past[w] += g * (1.0 - scanned);
                    load[w] += through;
                }
                if part == Part::Upper {
                    for (bar, mix) in PERC_BARS.into_iter().zip([1.0 - self.perc_mix, self.perc_mix]) {
                        perc[self.wires[n][bar].wheel] += key.contacts[bar].gate / self.wires[n][bar].ohms * mix;
                    }
                }
            }
        }
        let level = self.perc_level * envelope;
        for w in 0..WHEELS {
            // The voltage left at the wheel's terminal with all its contacts drawing on it.
            let terminal = self.wheels[w].level / (1.0 + SOURCE_OHMS[w] * load[w]);
            self.main[1][w] = drawn[w] * terminal;
            self.past[1][w] = past[w] * terminal;
            perc[w] *= terminal * level;
        }
        // Four wheels turn in one compartment, two on each shaft: a pickup hears a little of the
        // one on its own shaft and of the two beside it, and its terminal of the next ones.
        let leak = self.leakage;
        if leak > 0.0 && sounding {
            for bus in [&mut self.main[1], &mut self.past[1]] {
                let own = *bus;
                for (w, g) in bus.iter_mut().enumerate() {
                    let (shaft, beside) = compartment(w);
                    let at = |i: Option<usize>| i.and_then(|i| own.get(i)).copied().unwrap_or(0.0);
                    *g += leak * (at(shaft) + 0.6 * (at(beside[0]) + at(beside[1])) + 0.35 * (at(w.checked_sub(1)) + at(Some(w + 1))));
                }
            }
        }
        for (g, p) in self.past[1].iter_mut().zip(perc) {
            *g += p;
        }
    }

    /// Renders one tick into `main_out` and `past_out`.
    fn render_tick(&mut self) {
        let n = self.tick;
        self.main_out[..n].fill(0.0);
        self.past_out[..n].fill(0.0);
        let per = 1.0 / n as f32;
        for (w, wheel) in self.wheels.iter().enumerate() {
            let (m0, m1, p0, p1) = (self.main[0][w], self.main[1][w], self.past[0][w], self.past[1][w]);
            if m0 == 0.0 && m1 == 0.0 && p0 == 0.0 && p1 == 0.0 {
                continue;
            }
            let phase = wheel.start.wrapping_add(wheel.step.wrapping_mul(self.clock));
            let (s0, c0) = ((phase >> 11) as f64 / (1u64 << 53) as f64 * std::f64::consts::TAU).sin_cos();
            let (mut s, mut c) = (s0 as f32, c0 as f32);
            let (rs, rc) = wheel.rot;
            let scale = FULL_LEVEL;
            let (mut m, dm) = (m0 * scale, (m1 - m0) * scale * per);
            let (mut p, dp) = (p0 * scale, (p1 - p0) * scale * per);
            let passes = p0 != 0.0 || p1 != 0.0;
            // A contact that snaps does it between two samples.
            let (dm, dp) = if self.snapped[w] {
                (m, p) = (m1 * scale, p1 * scale);
                (0.0, 0.0)
            } else {
                (dm, dp)
            };
            for i in 0..n {
                let x = s + wheel.third * s * (3.0 - 4.0 * s * s);
                self.main_out[i] += m * x;
                if passes {
                    self.past_out[i] += p * x;
                    p += dp;
                }
                m += dm;
                (s, c) = (s * rc + c * rs, c * rc - s * rs);
            }
        }
    }

    /// Fills `out` (mono).
    pub fn process(&mut self, out: &mut [f32], s: &OrganSettings) {
        let mut at = 0;
        while at < out.len() {
            if self.pos == 0 {
                self.control(s);
                self.render_tick();
            }
            let n = (out.len() - at).min(self.tick - self.pos);
            for (i, y) in out[at..at + n].iter_mut().enumerate() {
                let i = self.pos + i;
                // Percussion joins after the scanner: it has no vibrato, nor has a manual switched past it.
                *y = self.scanner.next(self.main_out[i], s.vibrato) + self.past_out[i];
            }
            at += n;
            self.pos += n;
            self.clock += n as u64;
            if self.pos == self.tick {
                self.pos = 0;
            }
        }
    }
}

/// The vibrato line, solved as the circuit it is (trapezoidal rule, at twice the rate or more so
/// its cut-off at 7.1 kHz stays put). Currents are scaled by 1 kΩ. Voltages are against the
/// line's return, which stands on `CHORUS_OHM` in chorus and on ground in vibrato.
struct Line {
    substeps: usize,
    /// A coil's and each capacitor's conductance over a step.
    coil: f64,
    caps: [f64; NODES],
    /// What the line from each node on admits, and 1 / (coil + the next node's).
    admits: [f64; NODES],
    pivot: [f64; SECTIONS],
    /// What the coils and the capacitors remember.
    coils: [f64; SECTIONS],
    held: [f64; NODES],
    last: f64,
    nodes: [f64; NODES],
}

impl Line {
    fn new(fs: f64) -> Self {
        let substeps = ((88_000.0 / fs).ceil() as usize).max(1);
        let h = 1.0 / (fs * substeps as f64);
        let coil = h / (2.0 * COIL_H) * 1e3;
        let caps = std::array::from_fn(|k| match k {
            0 => 0.0,
            SECTIONS => 2.0 * LAST_CAP_F / h * 1e3,
            _ => 2.0 * CAP_F / h * 1e3,
        });
        let shunt = |k: usize| caps[k] + DIVIDERS.get(k).map_or(0.0, |(a, b)| 1e3 / (a + b)) + if k == SECTIONS { 1e3 / END_OHM } else { 0.0 };
        let (mut admits, mut pivot) = ([0.0; NODES], [0.0; SECTIONS]);
        admits[SECTIONS] = shunt(SECTIONS);
        for k in (0..SECTIONS).rev() {
            pivot[k] = 1.0 / (coil + admits[k + 1]);
            admits[k] = shunt(k) + coil * admits[k + 1] * pivot[k];
        }
        Self { substeps, coil, caps, admits, pivot, coils: [0.0; SECTIONS], held: [0.0; NODES], last: 0.0, nodes: [0.0; NODES] }
    }

    fn reset(&mut self) {
        (self.coils, self.held, self.last, self.nodes) = ([0.0; SECTIONS], [0.0; NODES], 0.0, [0.0; NODES]);
    }

    /// One sample in; `lift` is the resistor under the return (kΩ).
    #[inline]
    fn step(&mut self, x: f64, lift: f64) {
        let rise = (x - self.last) / self.substeps as f64;
        for n in 1..=self.substeps {
            let input = self.last + rise * n as f64 + 1e-24;
            // From the far end: the current each node draws beyond what its voltage explains.
            let mut own = [0.0; NODES];
            own[SECTIONS] = -self.held[SECTIONS];
            for k in (0..SECTIONS).rev() {
                own[k] = (self.coils[k] * self.admits[k + 1] + self.coil * own[k + 1]) * self.pivot[k] - self.held[k];
            }
            // Then from the input on: the voltages.
            let v = &mut self.nodes;
            v[0] = (input - lift * own[0]) / (1.0 + lift * self.admits[0]);
            for k in 0..SECTIONS {
                v[k + 1] = (self.coil * v[k] + self.coils[k] - own[k + 1]) * self.pivot[k];
                self.coils[k] += 2.0 * self.coil * (v[k] - v[k + 1]);
                self.held[k + 1] = 2.0 * self.caps[k + 1] * v[k + 1] - self.held[k + 1];
            }
        }
        self.last = x;
    }
}

/// The vibrato line and the rotor that scans it.
struct Scanner {
    line: Line,
    /// What each node's divider lets through.
    ratio: [f64; NODES],
    step: u64,
    phase: u64,
    /// How much of the direct sound and of each depth is heard, and how far the return is
    /// lifted: a change crossfades.
    mix: [LinearSmoother; 4],
    lift: LinearSmoother,
    fresh: bool,
}

impl Scanner {
    fn new(fs: f32) -> Self {
        let smoother = || {
            let mut m = LinearSmoother::new_s_curve(0.0);
            m.set_ramp(fs, 25.0);
            m
        };
        Self {
            line: Line::new(f64::from(fs)),
            ratio: std::array::from_fn(|k| DIVIDERS.get(k).map_or(1.0, |(a, b)| b / (a + b))),
            step: (SCANNER_HZ / f64::from(fs) * 2f64.powi(64)) as u64,
            phase: 0,
            mix: std::array::from_fn(|_| smoother()),
            lift: smoother(),
            fresh: true,
        }
    }

    fn reset(&mut self) {
        self.line.reset();
        self.phase = 0;
        self.fresh = true;
    }

    #[inline]
    fn next(&mut self, x: f32, setting: usize) -> f32 {
        // 0 off, then the depth; chorus lifts the return.
        let depth = if setting == 0 { 0 } else { (setting.min(VIBRATOS - 1) - 1) % 3 + 1 };
        let lifted = if setting > 3 { 1.0 } else { 0.0 };
        if self.fresh {
            for (k, m) in self.mix.iter_mut().enumerate() {
                m.reset(if k == depth { 1.0 } else { 0.0 });
            }
            self.lift.reset(lifted);
            self.fresh = false;
        }
        self.lift.set_target(lifted);
        let input = f64::from(x);
        // The line runs whatever the setting, so switching vibrato on finds it full.
        self.line.step(input, f64::from(self.lift.next_value()) * CHORUS_OHM * 1e-3);
        let under = input - self.line.nodes[0];
        // There and back over the nine plates, one crossfading into the next.
        let turn = (self.phase >> 40) as f64 / (1u64 << 24) as f64;
        self.phase = self.phase.wrapping_add(self.step);
        let p = 8.0 * (1.0 - (2.0 * turn - 1.0).abs());
        let i = (p as usize).min(7);
        let f = p - i as f64;
        let mut y = 0.0;
        for (k, m) in self.mix.iter_mut().enumerate() {
            m.set_target(if k == depth { 1.0 } else { 0.0 });
            let g = f64::from(m.next_value());
            if g == 0.0 {
                continue;
            }
            y += g * if k == 0 {
                input
            } else {
                let tap = |i: usize| {
                    let node = TAPS[k - 1][i];
                    self.ratio[node] * self.line.nodes[node]
                };
                VIBRATO_GAIN * (under + tap(i) * (1.0 - f) + tap(i + 1) * f)
            };
        }
        y as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type C = (f64, f64);
    fn mul(a: C, b: C) -> C {
        (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
    }
    fn div(a: C, b: C) -> C {
        let d = b.0 * b.0 + b.1 * b.1;
        ((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d)
    }
    fn add(a: C, b: C) -> C {
        (a.0 + b.0, a.1 + b.1)
    }

    /// Every node at `hz` for 1 V in, from the components by complex impedances: node voltages
    /// against the return, and the return's own.
    fn circuit(hz: f64, lift: f64) -> ([C; NODES], C) {
        let w = std::f64::consts::TAU * hz;
        let shunt = |k: usize| -> C {
            let g = DIVIDERS.get(k).map_or(0.0, |(a, b)| 1.0 / (a + b)) + if k == SECTIONS { 1.0 / END_OHM } else { 0.0 };
            (g, w * if k == 0 { 0.0 } else if k == SECTIONS { LAST_CAP_F } else { CAP_F })
        };
        // From the end back, taking 1 V there.
        let (mut v, mut i) = ([(0.0, 0.0); NODES], shunt(SECTIONS));
        v[SECTIONS] = (1.0, 0.0);
        for k in (0..SECTIONS).rev() {
            v[k] = add(v[k + 1], mul(i, (0.0, w * COIL_H)));
            i = add(i, mul(v[k], shunt(k)));
        }
        let under = mul(i, (lift, 0.0));
        let whole = add(v[0], under);
        (v.map(|v| div(v, whole)), div(under, whole))
    }

    #[test]
    fn the_line_is_its_circuit() {
        for fs in [44_100.0, 48_000.0, 96_000.0] {
            for lift in [0.0, CHORUS_OHM] {
                let mut worst = (0.0f64, 0.0f64);
                for hz in [100.0, 440.0, 1000.0, 2500.0, 4000.0, 6000.0] {
                    let mut line = Line::new(fs);
                    let (n, skip) = (fs as usize / 10, fs as usize / 10);
                    let mut sums = [(0.0, 0.0); NODES];
                    let mut under = (0.0, 0.0);
                    for t in 0..n + skip {
                        let p = std::f64::consts::TAU * hz * t as f64 / fs;
                        line.step(p.cos(), lift * 1e-3);
                        if t >= skip {
                            let r: C = (p.cos() * 2.0 / n as f64, -p.sin() * 2.0 / n as f64);
                            for (s, v) in sums.iter_mut().zip(line.nodes) {
                                *s = add(*s, (r.0 * v, r.1 * v));
                            }
                            let u = p.cos() - line.nodes[0];
                            under = add(under, (r.0 * u, r.1 * u));
                        }
                    }
                    let (want, want_under) = circuit(hz, lift);
                    let off = |a: C, b: C| (a.0 - b.0).hypot(a.1 - b.1);
                    let e = sums.iter().zip(want).map(|(a, b)| off(*a, b)).fold(off(under, want_under), f64::max);
                    if hz <= 2500.0 { worst.0 = worst.0.max(e) } else { worst.1 = worst.1.max(e) }
                }
                println!("{fs} Hz, {lift} ohm: off by {:.4} up to 2.5 kHz, {:.3} up to 6 kHz", worst.0, worst.1);
                assert!(worst.0 < 0.05, "{worst:?}");
            }
        }
    }

    /// Loudness of each setting against the direct sound, over whole turns of the rotor.
    #[test]
    fn the_scanner_is_about_as_loud_as_the_direct_sound() {
        let fs = 48_000.0f32;
        let mut all = Vec::new();
        for setting in 1..VIBRATOS {
            let mut mean = 0.0;
            let pitches = [130.0f64, 210.0, 330.0, 523.0, 830.0, 1320.0, 2093.0];
            for hz in pitches {
                let mut s = Scanner::new(fs);
                let turn = (f64::from(fs) / SCANNER_HZ) as usize;
                let mut e = 0.0;
                for t in 0..3 * turn {
                    let y = s.next((std::f64::consts::TAU * hz * t as f64 / f64::from(fs)).sin() as f32, setting);
                    if t >= turn {
                        e += f64::from(y).powi(2) / turn as f64;
                    }
                }
                mean += 10.0 * e.log10() / pitches.len() as f64;
            }
            println!("setting {setting}: {mean:.2} dB");
            all.push(mean);
        }
        assert!(all.iter().all(|d| d.abs() < 0.5), "{all:?}");
    }

    #[test]
    fn compartments_hold_wheels_of_one_speed() {
        let speed = |w: usize| wheel_hz(w) / if w < 84 { f64::from(2u32 << (w / 12)) } else { 192.0 };
        for w in 0..WHEELS {
            let (shaft, beside) = compartment(w);
            for m in [shaft, beside[0], beside[1]].into_iter().flatten() {
                assert!(m < WHEELS && m != w && (speed(m) - speed(w)).abs() < 1e-9, "{w} {m}");
                let (s, b) = compartment(m);
                assert!([s, b[0], b[1]].contains(&Some(w)), "{w} {m}");
            }
        }
    }
}
