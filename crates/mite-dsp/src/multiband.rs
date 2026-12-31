//! The multiband dynamics behind Mite Multiband (docs/design/multiband-brief.md §1): the shared
//! LR4 crossover (`crate::crossover`, bands summing to an allpass) into up to six bands, each with
//! one of Comp's stages (`crate::dynamics::Compressor`: any quadrant, threshold on the band's
//! input), a band gain, bypass, mute and solo; detected on the band itself or on the external
//! sidechain, EQ'd and split by the same crossovers.
//!
//! - **Mix and Delta** are against the dry signal through the same crossover (the allpass sum of
//!   the bands, delayed by the lookahead), so a partial mix never combs (BLUEPRINT §4.2).
//! - **Bypass** plays the input itself, delayed by the latency.
//! - **Band Delta** (any band's): only those bands are heard, each as what its dynamics changed
//!   (the band after them minus the band before, delayed alike).
//! - **Listen** plays the key as the external bands' detectors hear it: the sidechain after the
//!   sidechain EQ (split and summed, so an allpass of it).
//! - A structure change (a crossover on or off) restructures the split (`Split::restructure`
//!   carries the filter states, so the sum stays continuous); a new band's dynamics start from
//!   rest. Crossover frequencies glide in log terms.
//!
//! Nothing allocates outside [`Multiband::new`].

use crate::crossover::{Cross, FREQ_MAX, FREQ_MIN, Layout, Split};
use crate::dynamics::{CompSettings, Compressor, Detector, Stage, Style, stage_gain_db};
use crate::eq::{BandSettings, MAX_SECTIONS, Sections, design};
use crate::filter::Tdf2;
use crate::output::DryDelay;
use crate::auto_gain::{Measured, PARTS, Sample};
use crate::{LinearSmoother, MINUS_INFINITY_DB, db_to_gain, gain_to_db};

pub const BANDS: usize = 6;
pub const CROSSOVERS: usize = BANDS - 1;
pub const DEFAULT_CROSSOVERS: [f32; CROSSOVERS] = [120.0, 500.0, 2000.0, 6000.0, 12_000.0];
/// The sidechain EQ's bands (Gate's).
pub const KEY_BANDS: usize = 6;
/// Longest chunk processed at once.
const CHUNK: usize = 256;
/// [`Core::silent`] of a slot at rest.
const AT_REST: usize = usize::MAX;
/// A band's gain glides this long: auto gain moves it by up to 24 dB with the threshold, and in
/// Comp's 20 ms that clicked.
const MAKEUP_MS: f32 = 60.0;
/// Crossover glide per sample (log frequency), output glides and switch fades.
const GLIDE: f64 = 0.002;
const GLIDE_MS: f32 = 20.0;
const SWITCH_MS: f32 = 10.0;

/// One band.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MbBand {
    /// The band's dynamics (one of Comp's stages; `on` false: the band passes untouched).
    pub stage: Stage,
    pub gain_db: f32,
    pub bypass: bool,
    pub mute: bool,
    pub solo: bool,
    /// Detect on the external sidechain (EQ'd and split like the audio).
    pub external: bool,
    /// Hear only what this band's dynamics change.
    pub delta: bool,
}

impl Default for MbBand {
    fn default() -> Self {
        Self {
            stage: Stage::default(),
            gain_db: 0.0,
            bypass: false,
            mute: false,
            solo: false,
            external: false,
            delta: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MbSettings {
    /// Each crossover slot's frequency, Hz, or `None` while it is off.
    pub crossovers: [Option<f32>; CROSSOVERS],
    pub bands: [MbBand; BANDS],
    pub lookahead_ms: f32,
    /// Stereo link of every band's detector, 0…1.
    pub link: f32,
    /// The sidechain EQ (applied to the external key before it is split).
    pub key_eq: [BandSettings; KEY_BANDS],
    /// 0…1.
    pub mix: f32,
    pub out_db: f32,
    pub delta: bool,
    pub bypass: bool,
    /// Hear the EQ'd sidechain instead (monitoring).
    pub listen: bool,
    /// Each band's auto makeup: what its dynamics take from music at a working level, given back
    /// ([`band_makeup_db`]; a function of the settings alone).
    pub auto_gain: bool,
    /// Added to each band's auto makeup, dB: what a measurement of the sound itself corrects
    /// (`auto_gain`).
    pub auto_offset_db: [f32; BANDS],
    /// The bands split without turning the phase ([`crate::linear_split`]). Its owner does the
    /// split and plays the bands through [`Multiband::process_bands`]; nothing here reads it.
    pub linear_phase: bool,
}

impl Default for MbSettings {
    fn default() -> Self {
        Self {
            crossovers: [None; CROSSOVERS],
            bands: [MbBand::default(); BANDS],
            lookahead_ms: 0.0,
            link: 1.0,
            key_eq: [BandSettings::default(); KEY_BANDS],
            mix: 1.0,
            out_db: 0.0,
            delta: false,
            bypass: false,
            listen: false,
            auto_gain: false,
            auto_offset_db: [0.0; BANDS],
            linear_phase: false,
        }
    }
}

/// What a block did, per band slot and overall.
#[derive(Debug, Clone, Copy)]
pub struct MbTelemetry {
    pub in_peak_db: [f32; 2],
    pub out_peak_db: [f32; 2],
    /// Each band's peak going in (the louder channel), dBFS.
    pub band_in_db: [f32; BANDS],
    /// Each band's gain change at its most (signed, dB: cut ≤ 0 or lift ≥ 0, whichever is larger).
    pub band_gain_db: [f32; BANDS],
    /// Each band's detector level at its highest (the detector its stage uses), dBFS: what its
    /// threshold is compared with.
    pub band_det_db: [f32; BANDS],
    /// Each band's auto makeup at the end of the block, dB (0 while auto gain is off).
    pub band_auto_db: [f32; BANDS],
}

impl Default for MbTelemetry {
    fn default() -> Self {
        Self {
            in_peak_db: [MINUS_INFINITY_DB; 2],
            out_peak_db: [MINUS_INFINITY_DB; 2],
            band_in_db: [MINUS_INFINITY_DB; BANDS],
            band_gain_db: [0.0; BANDS],
            band_det_db: [MINUS_INFINITY_DB; BANDS],
            band_auto_db: [0.0; BANDS],
        }
    }
}

impl MbTelemetry {
    /// This and the stretch after it as one: the peaks of both, the gains at their most.
    fn merged(&self, next: &Self) -> Self {
        let mut t = *next;
        let raise = |to: &mut [f32], from: &[f32]| to.iter_mut().zip(from).for_each(|(a, b)| *a = a.max(*b));
        raise(&mut t.in_peak_db, &self.in_peak_db);
        raise(&mut t.out_peak_db, &self.out_peak_db);
        raise(&mut t.band_in_db, &self.band_in_db);
        raise(&mut t.band_det_db, &self.band_det_db);
        for (a, b) in t.band_gain_db.iter_mut().zip(&self.band_gain_db) {
            if b.abs() > a.abs() {
                *a = *b;
            }
        }
        t
    }
}

/// Which bands are heard: the soloed ones if any, else all but the muted.
pub fn audible(s: &MbSettings, layout: &Layout<BANDS>) -> [bool; BANDS] {
    let live = |b: usize| layout.position(b).is_some();
    let any_solo = (0..BANDS).any(|b| live(b) && s.bands[b].solo);
    std::array::from_fn(|b| {
        live(b)
            && if any_solo {
                s.bands[b].solo
            } else {
                !s.bands[b].mute
            }
    })
}

/// The music auto gain is worked out for: its level over the whole range, dBFS RMS, and the
/// corner its spectrum falls away above (pink below it), Hz. A mix before its limiter: fitted to
/// the user's own, which reach the plugin at −23 to −26 dBFS (at −20 they came out 3 dB louder).
const PROGRAM_DB: f32 = -26.0;
const PROGRAM_CORNER_HZ: f32 = 3500.0;
/// Where the power of such music lies about its RMS level: a normal spread, dB. (Power sits in the
/// loud moments, so its mean is above the RMS level by `0.115·σ²`.)
const PROGRAM_SPREAD_DB: f32 = 4.5;
/// What a peak detector reads above an RMS one on it, dB.
const PROGRAM_CREST_DB: f32 = 3.0;

/// The level such music has between `lo` and `hi` Hz, dBFS RMS.
pub fn program_level_db(lo: f32, hi: f32) -> f32 {
    // Power per ln f is 1 / (1 + (f/corner)²), whose integral is −½·ln(1 + (corner/f)²).
    let integral = |f: f32| -0.5 * (PROGRAM_CORNER_HZ / f.max(1.0)).powi(2).ln_1p();
    let share = (integral(hi) - integral(lo)) / (integral(FREQ_MAX) - integral(FREQ_MIN));
    PROGRAM_DB + 10.0 * share.max(1e-6).log10()
}

/// Auto gain for a band playing `stage` between `lo` and `hi` Hz, dB: the power its curve takes
/// from music at a working level there. Comp's law (a share of the cut at 0 dBFS) is wrong for a
/// band: one never gets near 0 dBFS, so bands that lost 1 dB were lifted by 5 to 9 (user,
/// 2026-12-26). Fixed, as every auto gain here: the same passage always sounds the same.
pub fn band_makeup_db(stage: &Stage, lo: f32, hi: f32) -> f32 {
    if !stage.on {
        return 0.0;
    }
    let crest = if stage.detector == Detector::Peak { PROGRAM_CREST_DB } else { 0.0 };
    let mean = program_level_db(lo, hi) + 0.115 * PROGRAM_SPREAD_DB * PROGRAM_SPREAD_DB + crest;
    let (mut kept, mut all) = (0.0f32, 0.0f32);
    for k in -4..=4 {
        let z = 0.5 * k as f32;
        let w = (-0.5 * z * z).exp();
        kept += w * db_to_gain(stage_gain_db(stage, mean + z * PROGRAM_SPREAD_DB, 0.0)).powi(2);
        all += w;
    }
    (-10.0 * (kept / all).max(1e-9).log10()).clamp(-24.0, 24.0)
}

/// What auto gain adds to band `b` with these settings, dB.
fn band_auto_db(s: &MbSettings, b: usize) -> f32 {
    if !s.auto_gain || s.bands[b].bypass {
        return 0.0;
    }
    band_law_db(s, b) + s.auto_offset_db[b]
}

/// [`band_makeup_db`] of band `b` in its region.
fn band_law_db(s: &MbSettings, b: usize) -> f32 {
    let layout = Layout::<BANDS>::new(&s.crossovers);
    let (lo, hi) = layout.region(b, &s.crossovers).unwrap_or((FREQ_MIN, FREQ_MAX));
    band_makeup_db(&s.bands[b].stage, lo, hi)
}

impl Measured for MbSettings {
    const FULL_RANGE: bool = true;

    fn question(&self) -> Self {
        let bands = std::array::from_fn(|b| MbBand { gain_db: 0.0, mute: false, solo: false, delta: false, ..self.bands[b] });
        Self { bands, mix: 1.0, out_db: 0.0, delta: false, bypass: false, listen: false, auto_gain: false, auto_offset_db: [0.0; BANDS], linear_phase: false, ..*self }
    }

    fn law_db(&self) -> [f32; PARTS] {
        std::array::from_fn(|b| if self.bands[b].bypass { 0.0 } else { band_law_db(self, b) })
    }

    /// Each band by itself, against what went into it: the balance between them stays too.
    fn makeup_db(&self, sound: &Sample) -> [Option<f32>; PARTS] {
        let s = self.question();
        let mut core = Core::new(sound.rate);
        core.reset(&s);
        let (layout, cross) = (core.layout, core.cross);
        let split = |splits: &mut Split<BANDS>, x: &[mite_core::Pages<f32>], eq: Option<(&[Sections; KEY_BANDS], &mut KeyFilters)>| {
            let mut out: Vec<Vec<Vec<f32>>> = vec![vec![Vec::with_capacity(x[0].len()); x.len()]; BANDS];
            let mut eq = eq;
            for (c, x) in x.iter().enumerate() {
                for &x in x.iter() {
                    let mut y = f64::from(x);
                    if let Some((sections, filters)) = &mut eq {
                        for (sections, filters) in sections.iter().zip(&mut filters[c]) {
                            for (st, coeffs) in filters.iter_mut().zip(sections.as_slice()) {
                                y = st.process(coeffs, y);
                            }
                        }
                    }
                    for (out, v) in out.iter_mut().zip(by_slot(splits, c, y, &layout, &cross)) {
                        out[c].push(v as f32);
                    }
                }
            }
            out
        };
        let bands = split(&mut core.split, &sound.main, None);
        let keys = if sound.key.is_empty() { Vec::new() } else { split(&mut core.key_split, &sound.key, Some((&core.key_sections, &mut core.key_filters))) };
        std::array::from_fn(|b| {
            layout.position(b)?;
            let cs = comp_settings(&s, b);
            if !cs.stages[0].on {
                return Some(0.0);
            }
            let comp = &mut core.comps[b];
            comp.reset(&cs);
            let mut out = bands[b].clone();
            let n = out[0].len();
            // An external key with nothing on it is silence.
            let silence = vec![0.0; CHUNK];
            for at in (0..n).step_by(CHUNK) {
                let end = (at + CHUNK).min(n);
                let key: [&[f32]; 2] = std::array::from_fn(|c| keys.get(b).map_or(&silence[..end - at], |k| &k[c.min(k.len() - 1)][at..end]));
                let mut parts = out.iter_mut().map(|c| &mut c[at..end]);
                match (parts.next(), parts.next()) {
                    (Some(l), Some(r)) => { comp.process(&mut [l, r], cs.external_key.then_some(&key[..]), &cs); }
                    (Some(m), None) => { comp.process(&mut [m], cs.external_key.then_some(&key[..1]), &cs); }
                    _ => {}
                }
            }
            sound.lost_db(&bands[b], &out, comp.latency()).map(|db| db.min(24.0))
        })
    }
}

/// The band's compressor settings: its stage (off while bypassed), its gain as makeup.
fn comp_settings(s: &MbSettings, b: usize) -> CompSettings {
    comp_settings_at(s, b, s.lookahead_ms)
}

fn comp_settings_at(s: &MbSettings, b: usize, lookahead_ms: f32) -> CompSettings {
    let band = &s.bands[b];
    let mut stages = [Stage::default(); crate::dynamics::STAGES];
    stages[0] = Stage {
        on: band.stage.on && !band.bypass,
        ..band.stage
    };
    CompSettings {
        stages,
        style: Style::default(),
        link: s.link,
        lookahead_ms,
        makeup_db: if band.bypass { 0.0 } else { band.gain_db + band_auto_db(s, b) },
        external_key: band.external,
        ..CompSettings::default()
    }
}

/// One sample of channel `c` through `split`, by band slot (slots `layout` leaves out are 0).
#[inline]
fn by_slot(
    split: &mut Split<BANDS>,
    c: usize,
    x: f64,
    layout: &Layout<BANDS>,
    cross: &[Cross],
) -> [f64; BANDS] {
    let mut sig = [0.0f64; BANDS];
    split.process(c, x, layout, cross, &mut sig);
    let mut out = [0.0f64; BANDS];
    for p in 0..=layout.n {
        out[layout.owners[p]] = sig[p];
    }
    out
}

/// The processor: one [`Core`] at work, and a second that a band made or removed crossfades to.
///
/// The band's audio changes hands there, from one compressor's gain to another's, all at once: a
/// step of whatever they differ by (+54 dB over the music in the §10 switch test). So the other
/// core takes over the state, splits it the new way, and is faded in once what was delayed under
/// the old split has played out.
pub struct Multiband {
    cores: Vec<Core>,
    active: usize,
    /// The old core still plays under its crossovers: samples since the change.
    changing: Option<(usize, [Option<f32>; CROSSOVERS])>,
    fade_len: usize,
    was: [Vec<f32>; 2],
}

impl Multiband {
    /// Allocates.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            cores: vec![Core::new(sample_rate), Core::new(sample_rate)],
            active: 0,
            changing: None,
            fade_len: ((SWITCH_MS * 0.001 * sample_rate) as usize).max(1),
            was: [vec![0.0; CHUNK], vec![0.0; CHUNK]],
        }
    }

    /// Clears the state and snaps every glide to `s`. No allocation.
    pub fn reset(&mut self, s: &MbSettings) {
        self.changing = None;
        self.cores[self.active].reset(s);
    }

    /// The latency (the lookahead), samples.
    pub fn latency(&self) -> usize {
        self.cores[self.active].latency()
    }

    /// The band layout in force.
    pub fn layout(&self) -> Layout<BANDS> {
        self.cores[self.active].layout
    }

    /// As [`Self::process`], on bands already split: `bands` (every slot's, at least as long as
    /// `channels`) add up to `channels`. A band made or removed fades in or out in `bands`, so
    /// every slot plays all the time and nothing is handed from one to another.
    pub fn process_bands(&mut self, channels: &mut [&mut [f32]], bands: &[[&[f32]; 2]; BANDS], key: Option<&[&[f32]]>, s: &MbSettings) -> MbTelemetry {
        self.changing = None;
        self.cores[self.active].process(channels, key, s, Some(bands))
    }

    /// Processes `channels` (one or two) in place; `key` is the sidechain (silent without it).
    pub fn process(&mut self, channels: &mut [&mut [f32]], key: Option<&[&[f32]]>, s: &MbSettings) -> MbTelemetry {
        let n_ch = channels.len().min(2);
        let len = channels.iter().take(2).map(|c| c.len()).min().unwrap_or(0);
        let mut total: Option<MbTelemetry> = None;
        let mut start = 0;
        while start < len {
            // The bands that exist now; a further change waits for the crossfade.
            let now = self.cores[self.active].crossovers;
            let made_or_removed = (0..CROSSOVERS).any(|k| now[k].is_some() != s.crossovers[k].is_some());
            let mut s = *s;
            if made_or_removed {
                if self.changing.is_some() {
                    s.crossovers = now;
                } else {
                    let (a, b) = self.cores.split_at_mut(1);
                    let (from, to) = if self.active == 0 { (&a[0], &mut b[0]) } else { (&b[0], &mut a[0]) };
                    to.copy_from(from);
                    self.active = 1 - self.active;
                    self.changing = Some((0, now));
                }
            }
            let Some((at, old)) = self.changing else {
                // The whole of the block that is left, in place.
                let mut rest: [&mut [f32]; 2] = [&mut [], &mut []];
                for (r, c) in rest.iter_mut().zip(channels.iter_mut()) {
                    *r = &mut c[start..len];
                }
                let key = key.map(|k| [tail(k, 0, start), tail(k, 1, start)]);
                let t = self.cores[self.active].process(&mut rest[..n_ch], key.as_ref().map(|k| &k[..]), &s, None);
                return total.map_or(t, |sum| sum.merged(&t));
            };
            let n = (len - start).min(CHUNK);
            let key = key.map(|k| [tail(k, 0, start), tail(k, 1, start)]);
            let key = key.as_ref().map(|k| &k[..]);
            for (w, c) in self.was.iter_mut().zip(channels.iter()) {
                w[..n].copy_from_slice(&c[start..start + n]);
            }
            {
                let [a, b] = &mut self.was;
                let mut parts: [&mut [f32]; 2] = [&mut a[..n], &mut b[..n]];
                self.cores[1 - self.active].process(&mut parts[..n_ch], key, &MbSettings { crossovers: old, ..s }, None);
            }
            let mut parts: [&mut [f32]; 2] = [&mut [], &mut []];
            for (r, c) in parts.iter_mut().zip(channels.iter_mut()) {
                *r = &mut c[start..start + n];
            }
            let t = self.cores[self.active].process(&mut parts[..n_ch], key, &s, None);
            total = Some(total.map_or(t, |sum| sum.merged(&t)));
            let wait = self.latency();
            for i in 0..n {
                let u = ((at + i).saturating_sub(wait) as f32 / self.fade_len as f32).min(1.0);
                let u = u * u * (3.0 - 2.0 * u);
                for (c, w) in parts.iter_mut().zip(&self.was).take(n_ch) {
                    c[i] = w[i] * (1.0 - u) + c[i] * u;
                }
            }
            self.changing = (at + n < wait + self.fade_len).then_some((at + n, old));
            start += n;
        }
        total.unwrap_or_default()
    }
}

/// Channel `c` (or the only one) of the key from `start` on.
fn tail<'a>(key: &[&'a [f32]], c: usize, start: usize) -> &'a [f32] {
    let k: &'a [f32] = key.get(c).or(key.first()).copied().unwrap_or(&[]);
    k.get(start..).unwrap_or(&[])
}

/// Where each band's fader goes (solo, mute, and with a band Delta on only those bands), and
/// whether what is heard is what the dynamics change.
fn faders(s: &MbSettings, layout: &Layout<BANDS>) -> ([f32; BANDS], f32) {
    let heard = audible(s, layout);
    let any_delta = (0..BANDS).any(|b| heard[b] && s.bands[b].delta);
    (std::array::from_fn(|b| if heard[b] && (!any_delta || s.bands[b].delta) { 1.0 } else { 0.0 }), if any_delta { 1.0 } else { 0.0 })
}

/// The sidechain EQ's states, per channel.
type KeyFilters = [[[Tdf2; MAX_SECTIONS]; KEY_BANDS]; 2];

struct Core {
    /// The crossovers it splits at (which are on says which bands exist).
    crossovers: [Option<f32>; CROSSOVERS],
    fs: f64,
    layout: Layout<BANDS>,
    split: Split<BANDS>,
    key_split: Split<BANDS>,
    cross: [Cross; CROSSOVERS],
    log_freq: [f64; CROSSOVERS],
    /// A crossover set past a neighbour: the split jumps to the new order and frequencies, and
    /// each band's input crossfades from the old split (held as it was) into it, `reorder` going
    /// 0…1. The bands keep their compressors throughout.
    reorder: Option<f64>,
    reorder_step: f64,
    old_layout: Layout<BANDS>,
    old_split: Split<BANDS>,
    old_key_split: Split<BANDS>,
    old_cross: [Cross; CROSSOVERS],
    comps: Vec<Compressor>,
    key_sections: [Sections; KEY_BANDS],
    key_designed: [BandSettings; KEY_BANDS],
    key_filters: KeyFilters,
    /// Band audio and band key per slot and channel, one chunk.
    band: Vec<[Vec<f32>; 2]>,
    key: Vec<[Vec<f32>; 2]>,
    /// The allpass sum before the dynamics (for mix and Delta) and the input (for bypass).
    dry_ap: DryDelay,
    dry_in: DryDelay,
    /// Each band before its dynamics, delayed alike (band Delta), and the EQ'd key's sum (Listen).
    dry_band: Vec<DryDelay>,
    key_sum: [Vec<f32>; 2],
    sum_scratch: [Vec<f32>; 2],
    mix: LinearSmoother,
    out: LinearSmoother,
    delta: LinearSmoother,
    bypass: LinearSmoother,
    /// A lookahead change: fade out, reset every band at the new lookahead, fade back in.
    dip: LinearSmoother,
    lookahead_ms: f32,
    /// Each band's fader (solo, mute) and its Delta, and Listen, as they fade.
    heard: [LinearSmoother; BANDS],
    parts: LinearSmoother,
    listen: LinearSmoother,
    /// With the bands split already: a slot without a band is at rest once it has been silent
    /// this long (samples), and wakes with its first sound. Running on silence, an upward stage
    /// lifted it all the way, and the band made there burst in (the §10 switch test, 2026-12-28).
    silent: [usize; BANDS],
}

impl Core {
    /// Allocates.
    pub fn new(sample_rate: f32) -> Self {
        let fs = f64::from(sample_rate);
        let max = (crate::dynamics::MAX_LOOKAHEAD_MS * 0.001 * sample_rate).ceil() as usize + 2;
        let mut m = Self {
            crossovers: [None; CROSSOVERS],
            fs,
            layout: Layout::new(&[None; CROSSOVERS]),
            split: Split::default(),
            key_split: Split::default(),
            cross: DEFAULT_CROSSOVERS.map(|f| Cross::new(f64::from(f), fs)),
            log_freq: DEFAULT_CROSSOVERS.map(|f| f64::from(f).ln()),
            reorder: None,
            reorder_step: 1.0 / (f64::from(SWITCH_MS) * 0.001 * fs),
            old_layout: Layout::new(&[None; CROSSOVERS]),
            old_split: Split::default(),
            old_key_split: Split::default(),
            old_cross: DEFAULT_CROSSOVERS.map(|f| Cross::new(f64::from(f), fs)),
            comps: (0..BANDS).map(|_| Compressor::new(sample_rate)).collect(),
            key_sections: [Sections::default(); KEY_BANDS],
            key_designed: [BandSettings::default(); KEY_BANDS],
            key_filters: [[[Tdf2::default(); MAX_SECTIONS]; KEY_BANDS]; 2],
            band: (0..BANDS)
                .map(|_| [vec![0.0; CHUNK], vec![0.0; CHUNK]])
                .collect(),
            key: (0..BANDS)
                .map(|_| [vec![0.0; CHUNK], vec![0.0; CHUNK]])
                .collect(),
            dry_ap: DryDelay::new(max, CHUNK),
            dry_in: DryDelay::new(max, CHUNK),
            dry_band: (0..BANDS).map(|_| DryDelay::new(max, CHUNK)).collect(),
            key_sum: [vec![0.0; CHUNK], vec![0.0; CHUNK]],
            sum_scratch: [vec![0.0; CHUNK], vec![0.0; CHUNK]],
            mix: LinearSmoother::new(1.0),
            out: LinearSmoother::new(1.0),
            delta: LinearSmoother::new_s_curve(0.0),
            bypass: LinearSmoother::new_s_curve(0.0),
            dip: LinearSmoother::new_s_curve(1.0),
            lookahead_ms: 0.0,
            heard: std::array::from_fn(|_| LinearSmoother::new_s_curve(1.0)),
            parts: LinearSmoother::new_s_curve(0.0),
            listen: LinearSmoother::new_s_curve(0.0),
            silent: [0; BANDS],
        };
        for sm in [&mut m.mix, &mut m.out] {
            sm.set_ramp(sample_rate, GLIDE_MS);
        }
        for sm in [&mut m.delta, &mut m.bypass, &mut m.dip, &mut m.parts, &mut m.listen].into_iter().chain(&mut m.heard) {
            sm.set_ramp(sample_rate, SWITCH_MS);
        }
        // The only allocation: each band's delay lines.
        let s = MbSettings::default();
        for (b, c) in m.comps.iter_mut().enumerate() {
            c.prepare(sample_rate, &comp_settings(&s, b));
            c.set_makeup_ramp(MAKEUP_MS);
        }
        m.reset(&s);
        m
    }

    /// Clears the state and snaps every glide to `s`. No allocation.
    #[allow(clippy::needless_range_loop)] // crossover slots index three arrays
    pub fn reset(&mut self, s: &MbSettings) {
        self.layout = Layout::new(&s.crossovers);
        self.crossovers = s.crossovers;
        self.split.reset();
        self.key_split.reset();
        self.reorder = None;
        for k in 0..CROSSOVERS {
            let f = s.crossovers[k].unwrap_or(DEFAULT_CROSSOVERS[k]);
            self.log_freq[k] = f64::from(f).ln();
            self.cross[k] = Cross::new(f64::from(f), self.fs);
        }
        self.lookahead_ms = s.lookahead_ms;
        for (b, c) in self.comps.iter_mut().enumerate() {
            c.reset(&comp_settings(s, b));
        }
        self.dip.reset(1.0);
        self.key_filters = [[[Tdf2::default(); MAX_SECTIONS]; KEY_BANDS]; 2];
        self.design_key(s, true);
        self.dry_ap.reset();
        self.dry_in.reset();
        for d in &mut self.dry_band {
            d.reset();
        }
        self.set_delays();
        self.mix.reset(s.mix);
        self.out.reset(db_to_gain(s.out_db));
        self.delta.reset(if s.delta { 1.0 } else { 0.0 });
        self.bypass.reset(if s.bypass { 1.0 } else { 0.0 });
        let faders = faders(s, &self.layout);
        for (f, on) in self.heard.iter_mut().zip(faders.0) {
            f.reset(on);
        }
        self.parts.reset(faders.1);
        self.listen.reset(if s.listen { 1.0 } else { 0.0 });
        self.silent = std::array::from_fn(|b| if self.layout.position(b).is_none() { AT_REST } else { 0 });
    }

    /// Takes over everything `other` (built alike) holds but its work buffers. No allocation.
    fn copy_from(&mut self, other: &Core) {
        self.crossovers = other.crossovers;
        self.layout = other.layout;
        self.split = other.split;
        self.key_split = other.key_split;
        self.cross = other.cross;
        self.log_freq = other.log_freq;
        self.reorder = other.reorder;
        self.old_layout = other.old_layout;
        self.old_split = other.old_split;
        self.old_key_split = other.old_key_split;
        self.old_cross = other.old_cross;
        self.comps.iter_mut().zip(&other.comps).for_each(|(a, b)| a.copy_from(b));
        self.key_sections = other.key_sections;
        self.key_designed = other.key_designed;
        self.key_filters = other.key_filters;
        self.dry_ap.copy_from(&other.dry_ap);
        self.dry_in.copy_from(&other.dry_in);
        self.dry_band.iter_mut().zip(&other.dry_band).for_each(|(a, b)| a.copy_from(b));
        self.mix = other.mix.clone();
        self.out = other.out.clone();
        self.delta = other.delta.clone();
        self.bypass = other.bypass.clone();
        self.dip = other.dip.clone();
        self.lookahead_ms = other.lookahead_ms;
        self.heard = other.heard.clone();
        self.parts = other.parts.clone();
        self.listen = other.listen.clone();
        self.silent = other.silent;
    }

    fn design_key(&mut self, s: &MbSettings, force: bool) {
        for (i, band) in s.key_eq.iter().enumerate() {
            if force || *band != self.key_designed[i] {
                self.key_sections[i] = design(band, self.fs);
                self.key_designed[i] = *band;
            }
        }
    }

    fn set_delays(&mut self) {
        let l = self.latency();
        self.dry_ap.set_delay(l);
        self.dry_in.set_delay(l);
        for d in &mut self.dry_band {
            d.set_delay(l);
        }
    }

    /// The latency (the lookahead), samples.
    pub fn latency(&self) -> usize {
        self.comps[0].latency()
    }

    /// Processes `channels` (one or two) in place; `key` is the sidechain (silent without it);
    /// `split`, the bands when they come split already ([`Multiband::process_bands`]).
    #[allow(clippy::needless_range_loop)] // channels, slots and positions indexed together
    pub fn process(
        &mut self,
        channels: &mut [&mut [f32]],
        key: Option<&[&[f32]]>,
        s: &MbSettings,
        split: Option<&[[&[f32]; 2]; BANDS]>,
    ) -> MbTelemetry {
        let mut t = MbTelemetry::default();
        let n_ch = channels.len().min(2);
        if n_ch == 0 {
            return t;
        }
        let len = channels.iter().map(|c| c.len()).min().unwrap_or(0);
        self.design_key(s, false);
        self.crossovers = s.crossovers;
        let before = self.layout;
        let mut layout = Layout::new(&s.crossovers);
        if layout.reordered(&self.layout) {
            if self.reorder.is_none() {
                // Gliding there, the crossover would pass through orders where the music sat in
                // the wrong band (re-sorted at once, a band still split at 20 kHz: +19 dB, the
                // §10 step test, 2026-11-24).
                self.old_layout = self.layout;
                self.old_split = self.split;
                self.old_key_split = self.key_split;
                self.old_cross = self.cross;
                for k in 0..CROSSOVERS {
                    if let Some(f) = s.crossovers[k] {
                        let f = f.clamp(FREQ_MIN, FREQ_MAX);
                        self.log_freq[k] = f64::from(f).ln();
                        self.cross[k] = Cross::new(f64::from(f), self.fs);
                    }
                }
                self.split.retune();
                self.key_split.retune();
                self.reorder = Some(0.0);
                self.layout = layout;
            } else {
                // One at a time: the next waits for this crossfade.
                layout = self.layout;
            }
        } else if layout != self.layout {
            // A structure change: carry the split's states over, start new bands from rest.
            self.reorder = None;
            for k in 0..CROSSOVERS {
                let was_on = self.layout.crossovers[..self.layout.n].contains(&k);
                if !was_on && let Some(f) = s.crossovers[k] {
                    self.log_freq[k] = f64::from(f).ln();
                    self.cross[k] = Cross::new(f64::from(f), self.fs);
                }
            }
            // A merged band hands what it delayed to the band that takes its region (its lower
            // crossover's frequency, still held in `log_freq`), so nothing goes missing for the
            // lookahead's length.
            for slot in 1..BANDS {
                if split.is_none() && self.layout.position(slot).is_some() && layout.position(slot).is_none() {
                    let to = layout.band_at(
                        &s.crossovers,
                        (self.log_freq[slot - 1].exp() * 1.001) as f32,
                    );
                    if to != slot {
                        let (lo, hi) = self.comps.split_at_mut(slot.max(to));
                        let (dst, src) = if to < slot {
                            (&mut lo[to], &hi[0])
                        } else {
                            (&mut hi[0], &lo[slot])
                        };
                        dst.absorb_delayed(src);
                        let (lo, hi) = self.dry_band.split_at_mut(slot.max(to));
                        let (dst, src) = if to < slot {
                            (&mut lo[to], &hi[0])
                        } else {
                            (&mut hi[0], &lo[slot])
                        };
                        dst.absorb(src);
                    }
                }
            }
            let parents = self.split.restructure(&self.layout, &layout, &s.crossovers);
            self.key_split
                .restructure(&self.layout, &layout, &s.crossovers);
            // A new band starts from rest, its delays empty (the band it came from plays out the
            // whole region it had delayed).
            for (slot, parent) in parents.iter().enumerate() {
                if split.is_none() && parent.is_some() {
                    self.comps[slot].reset(&comp_settings(s, slot));
                    self.dry_band[slot].reset();
                }
            }
            self.layout = layout;
        }
        // The slots that play: the layout's, or with the bands split already, all.
        let mut slots: [usize; BANDS] = std::array::from_fn(|b| b);
        let live = if split.is_some() { BANDS } else { layout.n + 1 };
        if split.is_none() {
            slots[..live].copy_from_slice(&layout.owners[..live]);
        }
        let slots = &slots[..live];
        let faders = faders(s, &layout);
        let alone = faders.1 > 0.0 || layout.bands().iter().any(|&b| s.bands[b].solo);
        for (b, f) in self.heard.iter_mut().enumerate() {
            f.set_target(faders.0[b]);
            if split.is_some() {
                // What a removed band still plays out.
                if layout.position(b).is_none() {
                    f.set_target(if alone { 0.0 } else { 1.0 });
                }
            } else if before.position(b).is_none() {
                // A new band: as loud as it is to be from its first sample.
                f.reset(faders.0[b]);
            }
        }
        self.parts.set_target(faders.1);
        self.listen.set_target(if s.listen { 1.0 } else { 0.0 });
        let any_external =
            s.listen || self.listen.current() != 0.0 || (0..BANDS).any(|b| layout.position(b).is_some() && s.bands[b].external);
        let key_len = key.map_or(0, |k| k.iter().map(|c| c.len()).min().unwrap_or(0));
        self.mix.set_target(s.mix);
        self.out.set_target(db_to_gain(s.out_db));
        self.delta.set_target(if s.delta { 1.0 } else { 0.0 });
        self.bypass.set_target(if s.bypass { 1.0 } else { 0.0 });
        let mut peak_in = [0.0f32; 2];
        let mut peak_out = [0.0f32; 2];
        let mut band_in = [0.0f32; BANDS];
        let mut start = 0;
        while start < len {
            // A lookahead change: fade out, switch, fade back in. The bands keep their state:
            // their delay lines are always written, so the new lookahead reads real audio (a
            // reset emptied them, and the sound jumped back in a lookahead after the switch,
            // half way up the fade: the §10 ramp test).
            if s.lookahead_ms != self.lookahead_ms {
                self.dip.set_target(0.0);
                if self.dip.current() == 0.0 {
                    self.lookahead_ms = s.lookahead_ms;
                    for (b, c) in self.comps.iter_mut().enumerate() {
                        c.follow_lookahead(&comp_settings(s, b));
                    }
                    self.set_delays();
                    self.dip.set_target(1.0);
                }
            }
            let n = (len - start).min(CHUNK);
            let end = start + n;
            // 1. Glide the crossovers; split the audio (and the key) into the band slots.
            for i in 0..n {
                for k in 0..CROSSOVERS {
                    if let Some(f) = s.crossovers[k] {
                        let target = f64::from(f.clamp(FREQ_MIN, FREQ_MAX)).ln();
                        let d = target - self.log_freq[k];
                        if d.abs() > 1e-6 {
                            self.log_freq[k] = if d.abs() < 1e-4 {
                                target
                            } else {
                                self.log_freq[k] + GLIDE * d
                            };
                            self.cross[k] = Cross::new(self.log_freq[k].exp(), self.fs);
                        }
                    }
                }
                let fade = self.reorder.map(|t| t * t * (3.0 - 2.0 * t));
                for c in 0..n_ch {
                    let x = channels[c][start + i];
                    peak_in[c] = peak_in[c].max(x.abs());
                    let mut v = match split {
                        Some(bands) => std::array::from_fn(|b| f64::from(bands[b][c][start + i])),
                        None => by_slot(&mut self.split, c, f64::from(x), &layout, &self.cross),
                    };
                    if let Some(u) = fade.filter(|_| split.is_none()) {
                        let o = by_slot(
                            &mut self.old_split,
                            c,
                            f64::from(x),
                            &self.old_layout,
                            &self.old_cross,
                        );
                        for b in 0..BANDS {
                            v[b] = o[b] + u * (v[b] - o[b]);
                        }
                    }
                    let mut sum = 0.0f64;
                    for &slot in slots {
                        self.band[slot][c][i] = v[slot] as f32;
                        band_in[slot] = band_in[slot].max(v[slot].abs() as f32);
                        sum += v[slot];
                    }
                    self.sum_scratch[c][i] = sum as f32;
                    if any_external {
                        let kx = match key {
                            Some(k) if !k.is_empty() && start + i < key_len => {
                                k[c.min(k.len() - 1)][start + i]
                            }
                            _ => 0.0,
                        };
                        let mut y = f64::from(kx);
                        for (b, sections) in self.key_sections.iter().enumerate() {
                            for (st, coeffs) in
                                self.key_filters[c][b].iter_mut().zip(sections.as_slice())
                            {
                                y = st.process(coeffs, y);
                            }
                        }
                        let mut v = by_slot(&mut self.key_split, c, y, &layout, &self.cross);
                        if let Some(u) = fade {
                            let o = by_slot(
                                &mut self.old_key_split,
                                c,
                                y,
                                &self.old_layout,
                                &self.old_cross,
                            );
                            for b in 0..BANDS {
                                v[b] = o[b] + u * (v[b] - o[b]);
                            }
                        }
                        let mut ks = 0.0f64;
                        for p in 0..=layout.n {
                            let slot = layout.owners[p];
                            self.key[slot][c][i] = v[slot] as f32;
                            ks += v[slot];
                        }
                        self.key_sum[c][i] = ks as f32;
                    }
                }
                if let Some(t) = self.reorder {
                    let t = t + self.reorder_step;
                    self.reorder = (t < 1.0).then_some(t);
                }
            }
            self.dry_ap.write(
                &self.sum_scratch[0][..n],
                (n_ch == 2).then(|| &self.sum_scratch[1][..n]),
            );
            self.dry_in.write(
                &channels[0][start..end],
                (n_ch == 2).then(|| &channels[1][start..end]),
            );
            // Every live band's dry path stays current (a Delta switched on, or a merge, reads it).
            for &slot in slots {
                let [a, b] = &self.band[slot];
                self.dry_band[slot].write(&a[..n], (n_ch == 2).then(|| &b[..n]));
            }
            // 2. Each band's dynamics, in place on its slot.
            for &slot in slots {
                let cs = comp_settings_at(s, slot, self.lookahead_ms);
                let mut from = 0;
                if split.is_some() {
                    let sound = (0..n).find(|&i| (0..n_ch).any(|c| self.band[slot][c][i] != 0.0));
                    if self.silent[slot] == AT_REST {
                        // Until its first sound.
                        let Some(i) = sound else { continue };
                        from = i;
                        self.silent[slot] = 0;
                        self.comps[slot].reset(&cs);
                    } else if layout.position(slot).is_none() && sound.is_none() {
                        self.silent[slot] += n;
                        if self.silent[slot] > self.latency() + CHUNK {
                            self.silent[slot] = AT_REST;
                        }
                    } else {
                        self.silent[slot] = 0;
                    }
                }
                let [a, b] = &mut self.band[slot];
                let mut parts: [&mut [f32]; 2] = [&mut a[from..n], &mut b[from..n]];
                let [ka, kb] = &self.key[slot];
                let keys: [&[f32]; 2] = [&ka[from..n], &kb[from..n]];
                let tel = self.comps[slot].process(
                    &mut parts[..n_ch],
                    cs.external_key.then_some(&keys[..n_ch]),
                    &cs,
                );
                t.band_det_db[slot] = t.band_det_db[slot]
                    .max(tel.detector_levels_db[s.bands[slot].stage.detector as usize]);
                t.band_auto_db[slot] = cs.makeup_db - if s.bands[slot].bypass { 0.0 } else { s.bands[slot].gain_db };
                for c in 0..n_ch {
                    let (cut, lift) = (tel.cut_db[c], tel.lift_db[c]);
                    let g = if -cut >= lift { cut } else { lift };
                    if g.abs() > t.band_gain_db[slot].abs() {
                        t.band_gain_db[slot] = g;
                    }
                }
            }
            // 3. The sum of what is heard, then mix, Delta and bypass against the dry paths.
            for i in 0..n {
                let (mix, delta, bypass) = (
                    self.mix.next_value(),
                    self.delta.next_value(),
                    self.bypass.next_value(),
                );
                let out = self.out.next_value() * self.dip.next_value();
                let (parts, listen) = (self.parts.next_value(), self.listen.next_value());
                let mut fader = [0.0f32; BANDS];
                for &slot in slots {
                    fader[slot] = self.heard[slot].next_value();
                }
                for c in 0..n_ch {
                    let mut wet = 0.0f32;
                    for &slot in slots {
                        if fader[slot] != 0.0 {
                            let v = self.band[slot][c][i];
                            let v = if parts == 0.0 { v } else { v - parts * self.dry_band[slot].read(c, i) };
                            wet += fader[slot] * v;
                        }
                    }
                    let dry = self.dry_ap.read(c, i);
                    let mixed = dry * (1.0 - mix) + wet * mix;
                    let y = (mixed * (1.0 - delta) + (wet - dry) * delta) * out;
                    let y = y * (1.0 - bypass) + self.dry_in.read(c, i) * bypass;
                    let y = if listen == 0.0 { y } else { y * (1.0 - listen) + self.key_sum[c][i] * listen };
                    channels[c][start + i] = y;
                    peak_out[c] = peak_out[c].max(y.abs());
                }
            }
            self.dry_ap.advance(n);
            self.dry_in.advance(n);
            for &slot in slots {
                self.dry_band[slot].advance(n);
            }
            start = end;
        }
        for c in 0..2 {
            let src = c.min(n_ch - 1);
            t.in_peak_db[c] = gain_to_db(peak_in[src]);
            t.out_peak_db[c] = gain_to_db(peak_out[src]);
        }
        for b in 0..BANDS {
            t.band_in_db[b] = gain_to_db(band_in[b]);
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dynamics::Quadrant;

    const FS: f32 = 48000.0;

    fn noise(n: usize, db: f32) -> Vec<f32> {
        let a = db_to_gain(db);
        let mut seed = 0x9E37_79B9u32;
        (0..n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                a * ((seed as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    fn run(m: &mut Multiband, s: &MbSettings, x: &[f32], block: usize) -> Vec<f32> {
        let (mut l, mut r) = (x.to_vec(), x.to_vec());
        for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
            m.process(&mut [a, b], None, s);
        }
        l
    }

    fn three_bands() -> MbSettings {
        let mut s = MbSettings::default();
        s.crossovers[0] = Some(200.0);
        s.crossovers[1] = Some(3000.0);
        s
    }

    #[test]
    fn one_band_and_neutral_is_the_input_delayed_bit_for_bit() {
        let s = MbSettings {
            lookahead_ms: 2.0,
            ..MbSettings::default()
        };
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let x = noise(9600, -12.0);
        let y = run(&mut m, &s, &x, 333);
        let d = m.latency();
        assert_eq!(d, 96);
        for i in d..x.len() {
            assert_eq!(y[i], x[i - d], "sample {i}");
        }
    }

    #[test]
    fn inert_bands_sum_flat_and_mix_never_combs() {
        // Neutral bands: the allpass sum. Its spectrum is flat, so its power equals the input's.
        for mix in [1.0, 0.5, 0.0] {
            let s = MbSettings {
                mix,
                ..three_bands()
            };
            let mut m = Multiband::new(FS);
            m.reset(&s);
            let x = noise(48000, -12.0);
            let y = run(&mut m, &s, &x, 256);
            let p = |v: &[f32]| v[9600..].iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
            let ratio_db = 10.0 * (p(&y) / p(&x[..x.len()])).log10() - 10.0 * (1.0f64).log10();
            assert!(ratio_db.abs() < 0.1, "mix {mix}: {ratio_db} dB");
        }
    }

    #[test]
    fn a_band_compresses_only_its_region() {
        // Compress the middle band hard (slot 1: crossover slot 0 owns band slot 1); a low tone
        // (band slot 0) passes, a 1 kHz tone drops.
        let mut s = three_bands();
        s.bands[1].stage = Stage {
            on: true,
            quadrant: Quadrant::Compress,
            threshold_db: -40.0,
            ratio: 20.0,
            knee_db: 0.0,
            range_db: 60.0,
            ..Stage::default()
        };
        let tone = |f: f32| -> Vec<f32> {
            (0..48000)
                .map(|i| 0.3 * (std::f32::consts::TAU * f * i as f32 / FS).sin())
                .collect()
        };
        let level = |v: &[f32]| {
            10.0 * (v[24000..]
                .iter()
                .map(|s| f64::from(*s).powi(2))
                .sum::<f64>()
                / 24000.0)
                .log10()
        };
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let low = tone(60.0);
        let y = run(&mut m, &s, &low, 256);
        assert!(
            (level(&y) - level(&low)).abs() < 0.3,
            "the low band is untouched: {} vs {}",
            level(&y),
            level(&low)
        );
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let mid = tone(1000.0);
        let y = run(&mut m, &s, &mid, 256);
        assert!(
            level(&y) < level(&mid) - 10.0,
            "the middle band is compressed: {} vs {}",
            level(&y),
            level(&mid)
        );
    }

    #[test]
    fn solo_and_mute_pick_what_is_heard() {
        let mut s = three_bands();
        s.bands[0].solo = true;
        let layout = Layout::new(&s.crossovers);
        assert_eq!(
            audible(&s, &layout),
            [true, false, false, false, false, false]
        );
        s.bands[0].solo = false;
        s.bands[1].mute = true;
        assert_eq!(
            audible(&s, &layout),
            [true, false, true, false, false, false]
        );
    }

    #[test]
    fn bypass_is_the_input_and_delta_is_what_changed() {
        let mut s = three_bands();
        s.bands[0].stage = Stage {
            on: true,
            quadrant: Quadrant::Compress,
            threshold_db: -30.0,
            ratio: 4.0,
            ..Stage::default()
        };
        let x = noise(24000, -6.0);
        let mut m = Multiband::new(FS);
        m.reset(&MbSettings { bypass: true, ..s });
        let y = run(&mut m, &MbSettings { bypass: true, ..s }, &x, 256);
        assert_eq!(y, x);
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let wet = run(&mut m, &s, &x, 256);
        let mut m = Multiband::new(FS);
        m.reset(&MbSettings { delta: true, ..s });
        let d = run(&mut m, &MbSettings { delta: true, ..s }, &x, 256);
        // Delta + the allpass dry = the wet signal.
        let mut m = Multiband::new(FS);
        let neutral = MbSettings {
            bands: [MbBand::default(); BANDS],
            ..s
        };
        m.reset(&neutral);
        let dry = run(&mut m, &neutral, &x, 256);
        for i in 0..x.len() {
            assert!((d[i] + dry[i] - wet[i]).abs() < 1e-5, "sample {i}");
        }
    }

    #[test]
    fn band_delta_is_what_that_band_changed() {
        // Band 1 compressed; its Delta is its output minus its input, delayed alike: with the
        // other bands' Delta off they are not heard.
        let mut s = three_bands();
        s.lookahead_ms = 1.0;
        s.bands[0].stage = Stage {
            on: true,
            quadrant: Quadrant::Compress,
            threshold_db: -40.0,
            ratio: 8.0,
            ..Stage::default()
        };
        let x = noise(24000, -6.0);
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let mut solo = s;
        solo.bands[0].solo = true;
        let mut m2 = Multiband::new(FS);
        m2.reset(&solo);
        let wet = run(&mut m2, &solo, &x, 256);
        let mut bypassed = solo;
        bypassed.bands[0].bypass = true;
        let mut m3 = Multiband::new(FS);
        m3.reset(&bypassed);
        let dry = run(&mut m3, &bypassed, &x, 256);
        let mut delta = s;
        delta.bands[0].delta = true;
        m.reset(&delta);
        let d = run(&mut m, &delta, &x, 256);
        for i in 0..x.len() {
            assert!(
                (d[i] - (wet[i] - dry[i])).abs() < 1e-5,
                "sample {i}: {} vs {}",
                d[i],
                wet[i] - dry[i]
            );
        }
        assert!(
            d.iter().any(|v| v.abs() > 1e-3),
            "the band does change something"
        );
    }

    #[test]
    fn listen_plays_the_eqd_key() {
        let s = MbSettings {
            listen: true,
            ..three_bands()
        };
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let (mut l, mut r) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
        let key = noise(4800, -12.0);
        let k: [&[f32]; 2] = [&key, &key];
        m.process(&mut [&mut l, &mut r], Some(&k), &s);
        let p = |v: &[f32]| v[2400..].iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
        assert!(
            (10.0 * (p(&l) / p(&key)).log10()).abs() < 0.3,
            "the key's level, through the allpass"
        );
    }

    #[test]
    fn a_band_can_appear_and_merge_while_playing() {
        let mut s = MbSettings::default();
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let x = noise(48000, -12.0);
        let (mut l, mut r) = (x.clone(), x.clone());
        for (k, (a, b)) in l.chunks_mut(512).zip(r.chunks_mut(512)).enumerate() {
            s.crossovers[0] = (k % 20 >= 10).then_some(300.0);
            s.crossovers[3] = (k % 14 >= 7).then_some(5000.0);
            m.process(&mut [a, b], None, &s);
        }
        assert!(l.iter().all(|v| v.is_finite() && v.abs() < 2.0));
    }

    /// Music-like: noise with the reference's spectrum whose level wanders, at `db` RMS.
    fn program(n: usize, db: f32) -> Vec<f32> {
        // Pink (Kellet), then two poles' worth of falling highs, then a slow swell of the level.
        let (mut b, mut y) = ([0.0f32; 3], 0.0f32);
        let pole = (-std::f32::consts::TAU * PROGRAM_CORNER_HZ / FS).exp();
        let mut out: Vec<f32> = noise(n, -12.0)
            .into_iter()
            .enumerate()
            .map(|(i, w)| {
                b[0] = 0.99765 * b[0] + 0.0990460 * w;
                b[1] = 0.96300 * b[1] + 0.2965164 * w;
                b[2] = 0.57000 * b[2] + 1.0526913 * w;
                y = pole * y + (1.0 - pole) * (b[0] + b[1] + b[2] + 0.1848 * w);
                y * db_to_gain(6.0 * (std::f32::consts::TAU * 0.7 * i as f32 / FS).sin())
            })
            .collect();
        let rms = (out.iter().map(|v| v * v).sum::<f32>() / n as f32).sqrt();
        out.iter_mut().for_each(|v| *v *= db_to_gain(db) / rms);
        out
    }

    fn rms_db(v: &[f32]) -> f32 {
        10.0 * (v.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / v.len() as f64).log10() as f32
    }

    #[test]
    fn auto_gain_keeps_the_level_of_music() {
        // The user's own bands (2026-12-26: "it explodes with like +5 db"), and gentler ones.
        let hard = [(-28.6, 1.9, 0.0), (-22.9, 3.7, 9.0), (-20.2, 5.1, 15.1), (-36.2, 4.8, 14.8)];
        let soft = [(-24.0, 2.0, 6.0), (-22.0, 1.8, 6.0), (-26.0, 1.6, 6.0), (-30.0, 2.0, 6.0)];
        let x = program(8 * 48000, PROGRAM_DB);
        for bands in [hard, soft] {
            let mut s = MbSettings { auto_gain: true, ..Default::default() };
            s.crossovers[0] = Some(159.0);
            s.crossovers[1] = Some(505.0);
            s.crossovers[2] = Some(2971.0);
            for (b, (threshold_db, ratio, knee_db)) in s.bands.iter_mut().zip(bands) {
                b.stage = Stage { on: true, quadrant: Quadrant::Compress, threshold_db, ratio, knee_db, range_db: 60.0, ..Stage::default() };
            }
            let mut m = Multiband::new(FS);
            m.reset(&s);
            let change = rms_db(&run(&mut m, &s, &x, 256)[48000..]) - rms_db(&x[48000..]);
            println!("{change:+.2} dB");
            assert!(change.abs() < 1.5, "{change}");
        }
    }

    #[test]
    fn auto_gain_adds_nothing_to_a_band_whose_threshold_music_stays_under() {
        // A top band (5.5 kHz up) under a −12 dB threshold: hardly touched, so hardly lifted.
        let stage = |threshold_db| Stage { on: true, quadrant: Quadrant::Compress, threshold_db, ratio: 4.0, knee_db: 6.0, range_db: 60.0, ..Stage::default() };
        assert!(band_makeup_db(&stage(-12.0), 5526.0, FREQ_MAX) < 0.05);
        // Deeper always gives more, and an upward band is turned down.
        let mut last = 0.0;
        for t in 0..=60 {
            let g = band_makeup_db(&stage(-t as f32), 159.0, 505.0);
            assert!(g >= last && g < 24.1, "{t}: {g} after {last}");
            last = g;
        }
        let up = Stage { quadrant: Quadrant::UpCompress, ..stage(-20.0) };
        assert!(band_makeup_db(&up, 159.0, 505.0) < -0.5);
        assert_eq!(band_makeup_db(&Stage { on: false, ..stage(-60.0) }, 20.0, 159.0), 0.0);
    }

    #[test]
    fn auto_gain_leaves_a_bypassed_band_alone_and_reports_the_makeup() {
        let mut s = MbSettings {
            auto_gain: true,
            ..three_bands()
        };
        s.bands[0].stage = Stage {
            on: true,
            quadrant: Quadrant::Compress,
            threshold_db: -60.0,
            ratio: 6.0,
            ..Stage::default()
        };
        s.bands[1].bypass = true;
        let mut m = Multiband::new(FS);
        m.reset(&s);
        let x = noise(48000, -12.0);
        let (mut l, mut r) = (x.clone(), x.clone());
        let mut t = MbTelemetry::default();
        for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            t = m.process(&mut [a, b], None, &s);
        }
        assert!(
            t.band_auto_db[0] > 3.0,
            "band 1 made up: {}",
            t.band_auto_db[0]
        );
        assert_eq!(t.band_auto_db[1], 0.0, "bypassed");
    }

    /// The lowest and highest level of the 1 ms windows of `y` after `from`, against a tone of
    /// amplitude `a`.
    fn window_levels(y: &[f32], from: usize, a: f32) -> (f32, f32) {
        let w = 48;
        let (mut lo, mut hi) = (f32::MAX, 0.0f32);
        for chunk in y[from..].chunks_exact(w) {
            let rms = (chunk.iter().map(|v| v * v).sum::<f32>() / w as f32).sqrt();
            let rel = rms / (a * std::f32::consts::FRAC_1_SQRT_2);
            lo = lo.min(rel);
            hi = hi.max(rel);
        }
        (lo, hi)
    }

    #[test]
    fn lookahead_carries_a_band_made_or_merged() {
        // A tone in the region a crossover splits off and gives back: with lookahead, the band
        // that held it plays out what it delayed (a split), and a merged band's delay is handed
        // to the band that takes its region (no gap for the lookahead's length).
        for look in [5.0, 20.0] {
            for delta in [false, true] {
                let mut s = MbSettings {
                    lookahead_ms: look,
                    ..MbSettings::default()
                };
                if delta {
                    // Every band's Delta with a fixed gain: the tone times (g − 1), through the
                    // bands' dry paths.
                    for b in &mut s.bands {
                        b.delta = true;
                        b.gain_db = 6.0;
                    }
                }
                let mut m = Multiband::new(FS);
                m.reset(&s);
                let a = 0.25f32;
                let x: Vec<f32> = (0..48000)
                    .map(|i| a * (2.0 * std::f32::consts::PI * 2000.0 * i as f32 / FS).sin())
                    .collect();
                let (mut l, mut r) = (x.clone(), x.clone());
                for (k, (bl, br)) in l.chunks_mut(256).zip(r.chunks_mut(256)).enumerate() {
                    // Split at 300 Hz from block 40 to 100, then merged back.
                    s.crossovers[0] = (40..100).contains(&k).then_some(300.0);
                    m.process(&mut [bl, br], None, &s);
                }
                let gain = if delta { db_to_gain(6.0) - 1.0 } else { 1.0 };
                let (lo, hi) = window_levels(&l, 9600, a * gain);
                assert!(
                    lo > 0.94 && hi < 1.06,
                    "look {look} delta {delta}: windows {lo}…{hi}"
                );
            }
        }
    }
}
