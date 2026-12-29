//! A tonewheel organ (docs/design/organ-brief.md): 91 wheels that never stop turning, each a
//! near-sine at the pitch its gears give it, wired through nine contacts under every key to nine
//! drawbars. A key does not start a sound, it connects one: what it hears depends on where the
//! wheels are, and the contacts close one after another, which is the key click.
//!
//! - **Wheels** ([`wheel_hz`]): 20 turns a second through the twelve gear pairs, 2–192 teeth.
//!   Their phases are counted, not accumulated, so a wheel nobody plays costs nothing.
//! - **Contacts:** each closes at its own moment (faster keys closer together), with a ramp and a
//!   bounce set by Click. Several contacts on one wheel share its output (loudness robbing).
//! - **Percussion:** the 2nd or 3rd harmonic of the keys held, on one decay for the whole manual,
//!   which recharges only once every key is up.
//! - **Scanner:** an 18-section delay line whose taps a rotor sweeps there and back 6.9 times a
//!   second (V1–V3), or that mixed with the dry sound (C1–C3).
//!
//! Everything runs on the engine's own clock in ticks of about 1/6000 s, so the output does not
//! depend on the host's blocks. No latency.

use crate::LinearSmoother;

pub const WHEELS: usize = 91;
pub const KEYS: usize = 61;
pub const DRAWBARS: usize = 9;
/// The manual's lowest key (MIDI C2) and highest (C7).
pub const FIRST_NOTE: u8 = 36;
pub const LAST_NOTE: u8 = FIRST_NOTE + KEYS as u8 - 1;
/// The pitch of wheel 0, as a MIDI note (C1): wheel `w` sounds note `24 + w`.
pub const FIRST_WHEEL_NOTE: usize = 24;

/// Driving and driven gear teeth, C to B.
const GEARS: [(u32, u32); 12] = [(85, 104), (71, 82), (67, 73), (105, 108), (103, 100), (84, 77), (74, 64), (98, 80), (96, 74), (88, 64), (67, 46), (108, 70)];
/// Where each drawbar lies above the key's 16′ (semitones): 16′ 5⅓′ 8′ 4′ 2⅔′ 2′ 1⅗′ 1⅓′ 1′.
const OFFSETS: [usize; DRAWBARS] = [0, 19, 12, 24, 31, 36, 40, 43, 48];
/// The drawbars percussion borrows its harmonic from (4′, 2⅔′), and the one it silences (1′).
const PERC_BARS: [usize; 2] = [3, 4];
const PERC_MUTES: usize = 8;

/// One drawbar full out on one key (peak).
const FULL_LEVEL: f32 = 0.06;
const TICK_HZ: f32 = 6000.0;
const MAX_TICK: usize = 128;
/// The last contact of the slowest and the fastest press, after the first (ms).
const SPREAD_MS: (f32, f32) = (14.0, 3.0);
/// A contact's ramp with Click at 0 and at 100 % (ms).
const RAMP_MS: (f32, f32) = (9.0, 0.17);
/// What a second contact takes from a wheel both draw on.
const ROBBING: f32 = 0.15;
/// Percussion's time to −60 dB, slow and fast (s), and its recharge (time constant, s).
const PERC_T60: (f32, f32) = (4.0, 1.0);
const PERC_CHARGE_S: f32 = 0.025;
/// Percussion's level over a full drawbar, normal and soft; and the drawbars under normal.
const PERC_LEVEL: (f32, f32) = (1.6, 0.8);
const PERC_DUCK: f32 = 0.708;

const SCANNER_HZ: f64 = 6.87;
const SECTIONS: usize = 18;
/// The whole line's delay (s) and each section's low-pass (Hz: −3 dB at about 6 kHz at its end).
const LINE_S: f32 = 1.1e-3;
const SECTION_HZ: f32 = 30_000.0;
const SECTION_LEN: usize = 32;
/// The line sections each vibrato setting's nine scanner plates are wired to.
const TAPS: [[usize; 9]; 3] = [[0, 1, 2, 3, 4, 5, 6, 7, 8], [0, 1, 2, 4, 6, 8, 9, 10, 12], [0, 1, 3, 6, 11, 12, 15, 17, 18]];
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

/// A drawbar's gain at `position` (0…8): 3 dB a step, off at 0.
pub fn drawbar_gain(position: f32) -> f32 {
    let p = if position.is_finite() { position.clamp(0.0, 8.0) } else { 0.0 };
    if p >= 1.0 { 10f32.powf(-3.0 * (8.0 - p) / 20.0) } else { p * 10f32.powf(-21.0 / 20.0) }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrganSettings {
    /// 0…8 each, 16′ to 1′.
    pub drawbars: [f32; DRAWBARS],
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
        Self { drawbars: [8.0, 8.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], vibrato: 0, percussion: false, perc_third: true, perc_soft: false, perc_fast: true, click: 0.45, leakage: 0.25 }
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

#[derive(Clone, Copy, Default)]
struct Wheel {
    /// A turn's share per sample (2⁶⁴ is one period), and where it starts.
    step: u64,
    start: u64,
    /// The rotation per sample.
    rot: (f32, f32),
    /// Its output, and its third harmonic (low wheels are not quite sines).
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
    keys: [KeyState; KEYS],
    /// Each wheel's gain on the main bus and on percussion's: at the tick's start and its end.
    main: [[f32; WHEELS]; 2],
    perc: [[f32; WHEELS]; 2],
    bars: [f32; DRAWBARS],
    leakage: f32,
    /// Percussion's level, its harmonic (0: 2nd, 1: 3rd), the drawbars' duck, the 1′ bar's gate.
    perc_level: f32,
    perc_mix: f32,
    duck: f32,
    ninth: f32,
    envelope: f32,
    fresh: bool,
    main_out: [f32; MAX_TICK],
    perc_out: [f32; MAX_TICK],
    scanner: Scanner,
}

fn hash(a: usize, b: usize) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x9e37_79b9) ^ (b as u32 + 1).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 13;
    (h >> 8) as f32 / (1u32 << 24) as f32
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
                // The filters behind the pickups ease the top off, and no two wheels are alike.
                level: 10f32.powf((-2.5 * (w as f32 / 90.0).powi(3) + 1.2 * (hash(w, 5) - 0.5)) / 20.0),
                third: if w < 48 { 0.012 * (1.0 - w as f32 / 48.0) } else { 0.0 },
            }
        });
        let mut o = Self {
            sample_rate: fs as f32,
            tick: ((fs as f32 / TICK_HZ).round() as usize).clamp(1, MAX_TICK),
            clock: 0,
            pos: 0,
            wheels,
            keys: [KeyState::default(); KEYS],
            main: [[0.0; WHEELS]; 2],
            perc: [[0.0; WHEELS]; 2],
            bars: [0.0; DRAWBARS],
            leakage: 0.0,
            perc_level: 0.0,
            perc_mix: 0.0,
            duck: 1.0,
            ninth: 1.0,
            envelope: 1.0,
            fresh: true,
            main_out: [0.0; MAX_TICK],
            perc_out: [0.0; MAX_TICK],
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
        self.keys = [KeyState::default(); KEYS];
        self.main = [[0.0; WHEELS]; 2];
        self.perc = [[0.0; WHEELS]; 2];
        self.envelope = 1.0;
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

    /// Presses MIDI note `note` (outside the manual: nothing). `velocity` 0…1 is only how fast
    /// the key goes down: an organ has no loud and soft.
    pub fn note_on(&mut self, note: u8, velocity: f32) {
        if (FIRST_NOTE..=LAST_NOTE).contains(&note) {
            let key = usize::from(note - FIRST_NOTE);
            if !self.keys[key].down {
                self.spread(key, velocity, true);
            }
        }
    }

    pub fn note_off(&mut self, note: u8) {
        if (FIRST_NOTE..=LAST_NOTE).contains(&note) {
            let key = usize::from(note - FIRST_NOTE);
            if self.keys[key].down {
                self.spread(key, 0.7, false);
            }
        }
    }

    pub fn is_down(&self, key: usize) -> bool {
        self.keys.get(key).is_some_and(|k| k.down)
    }

    /// What each wheel puts out now (0…: one full drawbar is 1).
    pub fn wheel_level(&self, w: usize) -> f32 {
        self.main[1][w] + self.perc[1][w]
    }

    /// Moves the contacts, the drawbars and percussion on by a tick and works out what each
    /// wheel gives at its end.
    fn control(&mut self, s: &OrganSettings) {
        let dt = self.tick as f32 / self.sample_rate;
        let k = if self.fresh { 1.0 } else { 1.0 - (-dt / 0.006).exp() };
        let click = s.click.clamp(0.0, 1.0);
        for (b, p) in self.bars.iter_mut().zip(s.drawbars) {
            glide(b, drawbar_gain(p), k);
        }
        glide(&mut self.leakage, 0.045 * s.leakage.clamp(0.0, 1.0), k);
        glide(&mut self.perc_level, if !s.percussion { 0.0 } else if s.perc_soft { PERC_LEVEL.1 } else { PERC_LEVEL.0 }, k);
        glide(&mut self.perc_mix, if s.perc_third { 1.0 } else { 0.0 }, k);
        glide(&mut self.duck, if s.percussion && !s.perc_soft { PERC_DUCK } else { 1.0 }, k);
        glide(&mut self.ninth, if s.percussion { 0.0 } else { 1.0 }, k);
        self.fresh = false;

        let ramp = dt * 1000.0 / (RAMP_MS.0 * (RAMP_MS.1 / RAMP_MS.0).powf(click));
        let ms = dt * 1000.0;
        let mut sounding = false;
        for (n, key) in self.keys.iter_mut().enumerate() {
            if key.moving {
                (key.moving, key.sounding) = (false, false);
                for (bar, c) in key.contacts.iter_mut().enumerate() {
                    if c.wait > 0 {
                        c.wait -= 1;
                        key.moving = true;
                    } else {
                        if key.down != c.closed {
                            c.closed = key.down;
                            c.age = 0;
                        }
                        c.ramp = if c.closed { (c.ramp + ramp).min(1.0) } else { (c.ramp - ramp).max(0.0) };
                        // Two bounces, each its own length, as deep as Click.
                        let t = f32::from(c.age) * ms;
                        let own = hash(n + 200, bar);
                        let open = c.closed && ((0.35..0.7 + 0.4 * own).contains(&t) || (1.5..1.7 + 0.3 * own).contains(&t));
                        c.gate = c.ramp * c.ramp * (3.0 - 2.0 * c.ramp) * if open { 1.0 - click * (0.5 + 0.4 * own) } else { 1.0 };
                        c.age = c.age.saturating_add(1);
                        key.moving |= t < 2.5 || c.ramp != if c.closed { 1.0 } else { 0.0 };
                    }
                    key.sounding |= c.gate > 0.0 || c.wait > 0;
                }
            }
            sounding |= key.sounding;
        }

        // One capacitor for the whole manual: it empties while a key holds it, and fills again
        // only once they are all up (so a legato line has one percussion, its first note's).
        self.envelope = if sounding {
            let t60 = if s.perc_fast { PERC_T60.1 } else { PERC_T60.0 };
            self.envelope * (-6.908 * dt / t60).exp()
        } else {
            1.0 - (1.0 - self.envelope) * (-dt / PERC_CHARGE_S).exp()
        };

        self.main[0] = self.main[1];
        self.perc[0] = self.perc[1];
        let (mut drawn, mut perc, mut load) = ([0.0f32; WHEELS], [0.0f32; WHEELS], [0.0f32; WHEELS]);
        if sounding {
            for (n, key) in self.keys.iter().enumerate().filter(|(_, k)| k.sounding) {
                for (bar, c) in key.contacts.iter().enumerate().filter(|(_, c)| c.gate > 0.0) {
                    let w = wheel_of(n, bar);
                    let ninth = if bar == PERC_MUTES { self.ninth } else { 1.0 };
                    drawn[w] += c.gate * self.bars[bar] * ninth * self.duck;
                    load[w] += c.gate;
                }
                for (bar, mix) in PERC_BARS.into_iter().zip([1.0 - self.perc_mix, self.perc_mix]) {
                    perc[wheel_of(n, bar)] += key.contacts[bar].gate * mix;
                }
            }
        }
        let leak = self.leakage;
        let level = self.perc_level * self.envelope;
        for w in 0..WHEELS {
            let robbed = 1.0 / (1.0 + ROBBING * (load[w] - 1.0).max(0.0));
            self.main[1][w] = drawn[w] * robbed;
            self.perc[1][w] = perc[w] * level;
        }
        // Wheels four octaves apart share a shaft, two octaves apart a compartment: each pickup
        // hears a little of the others.
        if leak > 0.0 && sounding {
            let own = self.main[1];
            for (w, g) in self.main[1].iter_mut().enumerate() {
                let at = |i: Option<usize>| i.and_then(|i| own.get(i)).copied().unwrap_or(0.0);
                *g += leak * (at(w.checked_sub(48)) + at(Some(w + 48)) + 0.6 * (at(w.checked_sub(24)) + at(Some(w + 24))) + 0.35 * (at(w.checked_sub(1)) + at(Some(w + 1))));
            }
        }
    }

    /// Renders one tick into `main_out` and `perc_out`.
    fn render_tick(&mut self) {
        let n = self.tick;
        self.main_out[..n].fill(0.0);
        self.perc_out[..n].fill(0.0);
        let per = 1.0 / n as f32;
        for (w, wheel) in self.wheels.iter().enumerate() {
            let (m0, m1, p0, p1) = (self.main[0][w], self.main[1][w], self.perc[0][w], self.perc[1][w]);
            if m0 == 0.0 && m1 == 0.0 && p0 == 0.0 && p1 == 0.0 {
                continue;
            }
            let phase = wheel.start.wrapping_add(wheel.step.wrapping_mul(self.clock));
            let (s0, c0) = ((phase >> 11) as f64 / (1u64 << 53) as f64 * std::f64::consts::TAU).sin_cos();
            let (mut s, mut c) = (s0 as f32, c0 as f32);
            let (rs, rc) = wheel.rot;
            let scale = wheel.level * FULL_LEVEL;
            let (mut m, dm) = (m0 * scale, (m1 - m0) * scale * per);
            let (mut p, dp) = (p0 * scale, (p1 - p0) * scale * per);
            let percussive = p0 != 0.0 || p1 != 0.0;
            for i in 0..n {
                let x = s + wheel.third * s * (3.0 - 4.0 * s * s);
                self.main_out[i] += m * x;
                if percussive {
                    self.perc_out[i] += p * x;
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
                // Percussion joins after the scanner: it has no vibrato.
                *y = self.scanner.next(self.main_out[i], s.vibrato) + self.perc_out[i];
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

/// The vibrato line and the rotor that scans it.
struct Scanner {
    ring: [[f32; SECTION_LEN]; SECTIONS],
    at: usize,
    /// A section's whole-sample delay, its allpass (the fraction) and its low-pass.
    whole: usize,
    allpass: f32,
    pole: f32,
    ap: [(f32, f32); SECTIONS],
    lp: [f32; SECTIONS],
    step: u64,
    phase: u64,
    /// How much of each setting is heard: a change crossfades.
    mix: [LinearSmoother; VIBRATOS],
    fresh: bool,
}

impl Scanner {
    fn new(fs: f32) -> Self {
        let pole = 1.0 - (-std::f32::consts::TAU * SECTION_HZ / fs).exp();
        // The low-pass delays too: the allpass and the ring make up the rest.
        let want = (LINE_S / SECTIONS as f32 * fs - (1.0 - pole) / pole).max(0.55);
        let whole = ((want - 0.5).floor().max(0.0) as usize).min(SECTION_LEN - 1);
        let fraction = want - whole as f32;
        Self {
            ring: [[0.0; SECTION_LEN]; SECTIONS],
            at: 0,
            whole,
            allpass: (1.0 - fraction) / (1.0 + fraction),
            pole,
            ap: [(0.0, 0.0); SECTIONS],
            lp: [0.0; SECTIONS],
            step: (SCANNER_HZ / f64::from(fs) * 2f64.powi(64)) as u64,
            phase: 0,
            mix: std::array::from_fn(|_| {
                let mut m = LinearSmoother::new_s_curve(0.0);
                m.set_ramp(fs, 25.0);
                m
            }),
            fresh: true,
        }
    }

    fn reset(&mut self) {
        self.ring = [[0.0; SECTION_LEN]; SECTIONS];
        self.at = 0;
        self.ap = [(0.0, 0.0); SECTIONS];
        self.lp = [0.0; SECTIONS];
        self.phase = 0;
        self.fresh = true;
    }

    #[inline]
    fn next(&mut self, x: f32, setting: usize) -> f32 {
        let setting = setting.min(VIBRATOS - 1);
        if self.fresh {
            for (k, m) in self.mix.iter_mut().enumerate() {
                m.reset(if k == setting { 1.0 } else { 0.0 });
            }
            self.fresh = false;
        }
        // The line runs whatever the setting, so switching vibrato on finds it full.
        let mut line = [0.0f32; SECTIONS + 1];
        line[0] = x;
        for k in 0..SECTIONS {
            self.ring[k][self.at] = line[k];
            let d = self.ring[k][(self.at + SECTION_LEN - self.whole) % SECTION_LEN];
            let (x1, y1) = self.ap[k];
            let y = self.allpass * (d - y1) + x1;
            self.ap[k] = (d, y);
            self.lp[k] += self.pole * (y - self.lp[k]) + 1e-20;
            line[k + 1] = self.lp[k];
        }
        self.at = (self.at + 1) % SECTION_LEN;
        // There and back over the nine plates, one crossfading into the next.
        let turn = (self.phase >> 40) as f32 / (1u64 << 24) as f32;
        self.phase = self.phase.wrapping_add(self.step);
        let p = 8.0 * (1.0 - (2.0 * turn - 1.0).abs());
        let i = (p as usize).min(7);
        let f = p - i as f32;
        let mut y = 0.0;
        for (k, m) in self.mix.iter_mut().enumerate() {
            m.set_target(if k == setting { 1.0 } else { 0.0 });
            let g = m.next_value();
            if g == 0.0 {
                continue;
            }
            y += g * match k {
                0 => x,
                _ => {
                    let taps = &TAPS[(k - 1) % 3];
                    let wet = line[taps[i]] * (1.0 - f) + line[taps[i + 1]] * f;
                    if k <= 3 { wet } else { 0.5 * (x + wet) }
                }
            };
        }
        y
    }
}
