//! Mite Pitch's engine (docs/design/pitch-brief.md §2): a monophonic take analysed into notes, and
//! resynthesised with each note's pitch, drift, timing, length, formant and level as edited.
//! Offline, off the audio thread; allocates freely.
//!
//! - **Analysis:** the pitch every [`HOP_S`] (the McLeod method, `crate::pitch`), voicing, the
//!   level; notes cut where the (vibrato-smoothed) pitch steps or the level dips between
//!   syllables; each note's centre (the median of its steady middle) and drift (the pitch curve
//!   less the centre); pitch marks, one per period at the waveform's main peak.
//! - **Resynthesis (TD-PSOLA):** each output period takes a two-period Hann grain of the input
//!   around the mark nearest the matching input time and lays it down at the new period spacing,
//!   so the pitch moves and the formants stay; a grain is resampled first to move the formants.
//!   A time map from output to input moves and stretches notes. Unvoiced stretches are carried in
//!   short grains. Wherever nothing is edited the input passes exactly (crossfaded into what is).

use crate::pitch::PitchDetector;

/// Analysis hop, s.
pub const HOP_S: f64 = 0.005;
/// The pitch window for voice, s (60 Hz takes 2.4 periods).
pub const WINDOW_S: f64 = 0.04;
pub const MIN_HZ: f64 = 60.0;
pub const MAX_HZ: f64 = 1500.0;
/// Voicing: clarity at least this, level within [`VOICED_RANGE_DB`] of the take's loud level (its
/// frames' 95th percentile; a stem recorded quietly is read as one recorded hot), and above
/// [`FLOOR_DB`] at any rate.
pub const VOICED_CLARITY: f64 = 0.8;
pub const VOICED_RANGE_DB: f64 = 40.0;
pub const FLOOR_DB: f64 = -80.0;
/// A note is cut where the vibrato-smoothed pitch moves this much over [`STEP_SPAN_S`].
pub const STEP_CENTS: f64 = 80.0;
pub const STEP_SPAN_S: f64 = 0.06;
/// The pitch smoothing that hides vibrato from the cutting, s (about one vibrato cycle).
pub const SMOOTH_S: f64 = 0.15;
/// A level dip of this much between two louder points cuts a note (a new syllable), dB.
pub const DIP_DB: f64 = 6.0;
/// Notes shorter than this join a neighbour, s.
pub const MIN_NOTE_S: f64 = 0.025;
/// Where edited audio meets the input, a crossfade this long, s.
pub const FADE_S: f64 = 0.01;
/// Unvoiced grains: this long, laid every half of it, s.
pub const NOISE_GRAIN_S: f64 = 0.01;

/// MIDI note numbers × 100: cents above C−1.
pub fn hz_to_cents(hz: f64) -> f64 {
    6900.0 + 1200.0 * (hz / 440.0).log2()
}

pub fn cents_to_hz(cents: f64) -> f64 {
    440.0 * 2f64.powf((cents - 6900.0) / 1200.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// The pitch, cents (MIDI × 100), when voiced.
    pub cents: Option<f64>,
    pub clarity: f64,
    pub db: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    /// First and last sample (exclusive).
    pub start: usize,
    pub end: usize,
    /// Its pitch centre, cents (MIDI × 100).
    pub cents: f64,
    /// The pitch less the centre, one per frame from `start` (unvoiced frames inside it
    /// filled in), cents.
    pub drift: Vec<f64>,
    /// The slow part of the drift (smoothed over about a vibrato cycle: slides, sags, the
    /// approach), one per frame; the rest (`drift − slow`) is the modulation (vibrato, wobble).
    pub slow: Vec<f64>,
    /// Its RMS, dBFS.
    pub db: f64,
    /// The unpitched sound it carries: just before it (a leading consonant, "s" of "sing") and
    /// just after it (a phrase's final consonant), samples. It moves with the note, unstretched.
    pub lead: usize,
    pub tail: usize,
}

impl Note {
    /// Where its sound begins and ends, its consonants included, samples.
    pub fn span(&self) -> (usize, usize) {
        (self.start.saturating_sub(self.lead), self.end + self.tail)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    pub fs: f64,
    pub hop: usize,
    pub frames: Vec<Frame>,
    pub notes: Vec<Note>,
    /// Pitch marks: one per period through every voiced stretch, sorted, in samples to a
    /// fraction of one (whole samples made every resynthesised period up to a sample long or
    /// short: 11 cents of random jitter at 300 Hz).
    pub marks: Vec<f64>,
    /// The level that counts as sound (the voicing gate), dBFS.
    pub gate_db: f64,
    /// Readings moved by hand (Melodyne's note assignment: the tracker took another harmonic for
    /// a whole note): the samples a note spanned and by how many cents (one of
    /// [`READING_MOVES`]), in the order made.
    pub fixes: Vec<(usize, usize, f64)>,
    /// Each frame's pitch as the analysis read it, before any fix.
    read: Vec<Option<f64>>,
}

impl Analysis {
    /// Moves note `i`'s reading by `cents` (the tracker read another harmonic: one of
    /// [`READING_MOVES`]): its frames, pitch marks and centre follow, the sound as sung stays.
    /// Returns false if there is no such note or the move is not one of them.
    pub fn move_reading(&mut self, x: &[f32], i: usize, cents: f64) -> bool {
        let Some(n) = self.notes.get(i) else {
            return false;
        };
        if cents == 0.0 {
            return true;
        }
        if !READING_MOVES.contains(&cents) {
            return false;
        }
        let (s, e) = (n.start, n.end);
        let mut fixes = self.fixes.clone();
        match fixes.iter().position(|f| f.0 == s && f.1 == e) {
            Some(k) => {
                fixes[k].2 += cents;
                if fixes[k].2.abs() < 0.5 {
                    fixes.remove(k);
                }
            }
            None => fixes.push((s, e, cents)),
        }
        self.set_fixes(x, &fixes)
    }

    /// Sets the fixes (as [`Self::fixes`] holds them): frames and marks worked out again where
    /// one came, went or changed, the notes rebuilt over the same bounds.
    pub fn set_fixes(&mut self, x: &[f32], fixes: &[(usize, usize, f64)]) -> bool {
        let n = self.frames.len();
        if fixes.iter().any(|&(s, e, _)| s >= e || s / self.hop >= n) {
            return false;
        }
        let changed: Vec<(usize, usize)> = self
            .fixes
            .iter()
            .filter(|f| !fixes.contains(f))
            .chain(fixes.iter().filter(|f| !self.fixes.contains(f)))
            .map(|&(s, e, _)| (s, e))
            .collect();
        self.fixes = fixes.to_vec();
        for (s, e) in changed {
            self.refresh(x, s, e);
        }
        let b = self.bounds();
        self.set_bounds(x, &b)
    }

    /// Frames `s..e` (samples) as read plus the fixes over them, and the marks through the
    /// voiced stretch around them found again (a whole take's marks took 200 ms on a 4-minute
    /// vocal; this, a few).
    fn refresh(&mut self, x: &[f32], s: usize, e: usize) {
        let frames = self.frames.len();
        let (f0, f1) = (s / self.hop, e.div_ceil(self.hop).min(frames));
        for f in f0..f1 {
            let t = f * self.hop;
            let moved: f64 = self
                .fixes
                .iter()
                .filter(|fx| {
                    t >= fx.0 / self.hop * self.hop && t < fx.1.div_ceil(self.hop) * self.hop
                })
                .map(|fx| fx.2)
                .sum();
            self.frames[f].cents = self.read[f].map(|c| c + moved);
        }
        let (mut a, mut b) = (f0, f1);
        while a > 0 && self.frames[a - 1].cents.is_some() {
            a -= 1;
        }
        while b < frames && self.frames[b].cents.is_some() {
            b += 1;
        }
        let (from, to) = (a * self.hop, b * self.hop);
        let fresh = marks_between(x, self.fs, self.hop, &self.frames, from, to);
        let lo = self.marks.partition_point(|&m| m < from as f64);
        let hi = self.marks.partition_point(|&m| m < to as f64);
        self.marks.splice(lo..hi, fresh);
    }

    /// The frame holding sample `t`.
    pub fn frame_at(&self, t: f64) -> usize {
        ((t / self.hop as f64).max(0.0) as usize).min(self.frames.len().saturating_sub(1))
    }

    /// The pitch at sample `t`, Hz (interpolated between frames), if voiced there.
    pub fn hz_at(&self, t: f64) -> Option<f64> {
        let f = t / self.hop as f64;
        let i = (f.floor().max(0.0) as usize).min(self.frames.len().saturating_sub(1));
        let j = (i + 1).min(self.frames.len().saturating_sub(1));
        match (self.frames.get(i)?.cents, self.frames.get(j)?.cents) {
            (Some(a), Some(b)) => Some(cents_to_hz(a + (b - a) * (f - i as f64).clamp(0.0, 1.0))),
            (Some(a), None) | (None, Some(a)) => Some(cents_to_hz(a)),
            _ => None,
        }
    }
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Analyses a take (mono) at `fs` into frames, notes and pitch marks.
pub fn analyse(x: &[f32], fs: f64) -> Analysis {
    let hop = ((HOP_S * fs).round() as usize).max(1);
    let win = ((WINDOW_S * fs) as usize).next_power_of_two();
    let mut det = PitchDetector::new(win);
    let n_frames = x.len() / hop + 1;
    let mut buf = vec![0.0f32; win];
    let fill = |buf: &mut [f32], k: usize| {
        let c = k * hop;
        for (i, b) in buf.iter_mut().enumerate() {
            let t = c as isize - (win / 2) as isize + i as isize;
            *b = if t >= 0 && (t as usize) < x.len() {
                x[t as usize]
            } else {
                0.0
            };
        }
    };
    // The levels first: the voicing gate is relative to the take's loud level.
    let levels: Vec<f64> = (0..n_frames)
        .map(|k| {
            fill(&mut buf, k);
            let rms = (buf.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / win as f64).sqrt();
            20.0 * rms.max(1e-12).log10()
        })
        .collect();
    let gate = {
        let mut sorted: Vec<f64> = levels.iter().copied().filter(|d| *d > FLOOR_DB).collect();
        sorted.sort_by(f64::total_cmp);
        let loud = sorted
            .get(sorted.len() * 95 / 100)
            .copied()
            .unwrap_or(FLOOR_DB);
        (loud - VOICED_RANGE_DB).max(FLOOR_DB)
    };
    let mut frames: Vec<Frame> = (0..n_frames)
        .map(|k| {
            fill(&mut buf, k);
            let db = levels[k];
            let p = if db > gate {
                det.detect(&buf, fs)
            } else {
                None
            };
            match p {
                Some(p) if p.clarity >= VOICED_CLARITY && (MIN_HZ..=MAX_HZ).contains(&p.hz) => {
                    Frame {
                        cents: Some(hz_to_cents(p.hz)),
                        clarity: p.clarity,
                        db,
                    }
                }
                Some(p) => Frame {
                    cents: None,
                    clarity: p.clarity,
                    db,
                },
                None => Frame {
                    cents: None,
                    clarity: 0.0,
                    db,
                },
            }
        })
        .collect();
    clean_pitch(&mut frames);
    let mut notes = find_notes(&frames, hop, x, fs);
    // A note holds one octave: frames a whole number of octaves off its majority were the
    // tracker on another harmonic (held 50 ms and more on real takes, so `clean_pitch` keeps
    // them); folded, and the notes found again.
    if one_octave_per_note(&mut frames, &notes, hop) {
        notes = find_notes(&frames, hop, x, fs);
    }
    attach_consonants(&mut notes, &frames, hop, fs, gate);
    let marks = find_marks(x, fs, hop, &frames);
    let read = frames.iter().map(|f| f.cents).collect();
    Analysis {
        fs,
        hop,
        frames,
        notes,
        marks,
        gate_db: gate,
        fixes: Vec::new(),
        read,
    }
}

/// Where a note's reading can be moved by hand, cents: the harmonics a tracker takes for the
/// pitch (a fifth either way between the 2nd and 3rd, an octave, an octave and a fifth, two).
pub const READING_MOVES: [f64; 8] = [
    -2400.0, -1902.0, -1200.0, -702.0, 702.0, 1200.0, 1902.0, 2400.0,
];

/// What the tracker mistakes a voice's pitch for besides octaves (±250 cents): the 3rd harmonic
/// (an octave and a fifth, 1902 cents) and the fifth between the 2nd and 3rd (702), cents and
/// tolerance (on a rough voice the reading wandered over harmonics 2, 3 and 6 within one note).
const HARMONIC_SLIPS: [(f64, f64); 4] = [
    (1902.0, 120.0),
    (-1902.0, 120.0),
    (702.0, 120.0),
    (-702.0, 120.0),
];

/// Folds each note's frames that sit a whole number of octaves (±250 cents) or a
/// [`HARMONIC_SLIPS`] interval off the note's majority onto it. Whether any moved.
fn one_octave_per_note(frames: &mut [Frame], notes: &[Note], hop: usize) -> bool {
    let mut moved = false;
    for n in notes {
        let range = n.start / hop..(n.end / hop).min(frames.len());
        let mut c: Vec<f64> = frames[range.clone()]
            .iter()
            .filter_map(|f| f.cents)
            .collect();
        if c.len() < 3 {
            continue;
        }
        c.sort_by(f64::total_cmp);
        let median = c[c.len() / 2];
        for f in &mut frames[range] {
            if let Some(v) = f.cents {
                let k = ((median - v) / 1200.0).round();
                if k != 0.0 && (v + k * 1200.0 - median).abs() < 250.0 {
                    f.cents = Some(v + k * 1200.0);
                    moved = true;
                } else if let Some(&(d, _)) = HARMONIC_SLIPS
                    .iter()
                    .find(|&&(d, tol)| (v + d - median).abs() < tol)
                {
                    f.cents = Some(v + d);
                    moved = true;
                }
            }
        }
    }
    moved
}

/// The longest octave slip folded back, frames (60 ms at the 5 ms hop): longer, the singer
/// really leapt.
const MAX_SLIP_FRAMES: usize = 12;

/// Octave slips folded back: a stretch of up to [`MAX_SLIP_FRAMES`] that sits a whole number of
/// octaves (±250 cents) off the pitch before it and comes back to it (the tracker locking on the
/// second harmonic or a subharmonic for a few frames: 1–4 frames at a time on real takes, drift
/// spikes of up to 600 cents, kept by any edit). Then lone voiced or unvoiced frames dropped or
/// filled.
fn clean_pitch(frames: &mut [Frame]) {
    let n = frames.len();
    let mut i = 1;
    while i < n {
        let (Some(before), Some(c)) = (frames[i - 1].cents, frames[i].cents) else {
            i += 1;
            continue;
        };
        let octaves = ((before - c) / 1200.0).round();
        if octaves == 0.0 || (c + octaves * 1200.0 - before).abs() > 250.0 {
            i += 1;
            continue;
        }
        // The slipped stretch: frames near `c`, then back near `before` (or the run's end).
        let mut j = i;
        while j < n
            && j - i < MAX_SLIP_FRAMES
            && frames[j].cents.is_some_and(|v| (v - c).abs() < 400.0)
        {
            j += 1;
        }
        let back = j < n && frames[j].cents.is_none_or(|v| (v - before).abs() < 400.0);
        if back && j - i < MAX_SLIP_FRAMES {
            for f in &mut frames[i..j] {
                f.cents = f.cents.map(|v| v + octaves * 1200.0);
            }
        }
        i = j.max(i + 1);
    }
    for i in 1..n.saturating_sub(1) {
        if let (Some(a), Some(c), Some(b)) =
            (frames[i - 1].cents, frames[i].cents, frames[i + 1].cents)
        {
            let around = 0.5 * (a + b);
            for k in [-2400.0, -1200.0, 1200.0, 2400.0] {
                if (c + k - around).abs() < 150.0 && (c - around).abs() > 900.0 {
                    frames[i].cents = Some(c + k);
                }
            }
        }
    }
    for i in 1..n.saturating_sub(1) {
        let (prev, next) = (frames[i - 1].cents, frames[i + 1].cents);
        match (prev, frames[i].cents, next) {
            (None, Some(_), None) => frames[i].cents = None,
            (Some(a), None, Some(b)) if frames[i].db > FLOOR_DB && (a - b).abs() < 100.0 => {
                frames[i].cents = Some(0.5 * (a + b))
            }
            _ => {}
        }
    }
}

fn find_notes(frames: &[Frame], hop: usize, x: &[f32], fs: f64) -> Vec<Note> {
    let n = frames.len();
    let per_s = 1.0 / (hop as f64 / fs);
    let min_len = (MIN_NOTE_S * per_s) as usize;
    let smooth = ((SMOOTH_S * per_s) as usize).max(1);
    let span = ((STEP_SPAN_S * per_s) as usize).max(1);
    // Voiced runs.
    let mut runs = Vec::new();
    let mut k = 0;
    while k < n {
        if frames[k].cents.is_none() {
            k += 1;
            continue;
        }
        let s = k;
        while k < n && frames[k].cents.is_some() {
            k += 1;
        }
        if k - s >= min_len {
            runs.push((s, k));
        }
    }
    let mut cuts_all = Vec::new();
    for &(s, e) in &runs {
        let c: Vec<f64> = (s..e).map(|i| frames[i].cents.unwrap_or(0.0)).collect();
        // Vibrato-smoothed pitch: a moving average over about one cycle.
        let sm: Vec<f64> = (0..c.len())
            .map(|i| {
                let (a, b) = (
                    i.saturating_sub(smooth / 2),
                    (i + smooth / 2 + 1).min(c.len()),
                );
                c[a..b].iter().sum::<f64>() / (b - a) as f64
            })
            .collect();
        let mut cuts = vec![s];
        // Pitch steps: where the smoothed pitch moves most over a span, past the threshold.
        let mv: Vec<f64> = (0..c.len())
            .map(|i| {
                if i >= span / 2 && i + span / 2 < c.len() {
                    (sm[i + span / 2] - sm[i - span / 2]).abs()
                } else {
                    0.0
                }
            })
            .collect();
        for i in 1..c.len().saturating_sub(1) {
            if mv[i] > STEP_CENTS && mv[i] >= mv[i - 1] && mv[i] > mv[i + 1] {
                cuts.push(s + i);
            }
        }
        // Level dips between syllables.
        let lv: Vec<f64> = (s..e).map(|i| frames[i].db).collect();
        let reach = (0.08 * per_s) as usize;
        for i in reach..lv.len().saturating_sub(reach) {
            let left = lv[i - reach..i].iter().cloned().fold(f64::MIN, f64::max);
            let right = lv[i + 1..=i + reach]
                .iter()
                .cloned()
                .fold(f64::MIN, f64::max);
            let local_min = lv[i - 1] >= lv[i] && lv[i + 1] > lv[i];
            if local_min && left - lv[i] > DIP_DB && right - lv[i] > DIP_DB {
                cuts.push(s + i);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        cuts.push(e);
        // Too short: join the neighbour.
        let mut merged = vec![cuts[0]];
        for &b in &cuts[1..] {
            if b - *merged.last().unwrap_or(&s) < min_len && b != e {
                continue;
            }
            if b == e && merged.len() > 1 && b - *merged.last().unwrap_or(&s) < min_len {
                merged.pop();
            }
            merged.push(b);
        }
        for w in merged.windows(2) {
            cuts_all.push((w[0], w[1]));
        }
    }
    cuts_all
        .into_iter()
        .map(|(a, b)| make_note(frames, hop, x, fs, a, b))
        .collect()
}

/// The note over frames `a..b`: its centre, drift (and its slow part), level.
fn make_note(frames: &[Frame], hop: usize, x: &[f32], fs: f64, a: usize, b: usize) -> Note {
    let per_s = fs / hop as f64;
    let smooth = ((SMOOTH_S * per_s) as usize).max(1);
    let len = b - a;
    // The centre: the vibrato-smoothed pitch (a moving average over about a cycle) averaged over
    // the note's middle; a plain median of a vibrato that does not span whole cycles leans to
    // one side.
    let c: Vec<Option<f64>> = (a..b).map(|i| frames[i].cents).collect();
    let sm: Vec<f64> = (len / 5..len - len / 5)
        .filter_map(|i| {
            let (lo, hi) = (i.saturating_sub(smooth / 2), (i + smooth / 2 + 1).min(len));
            let v: Vec<f64> = c[lo..hi].iter().flatten().copied().collect();
            (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
        })
        .collect();
    let centre = if sm.is_empty() {
        median(&mut c.iter().flatten().copied().collect::<Vec<_>>())
    } else {
        sm.iter().sum::<f64>() / sm.len() as f64
    };
    let drift: Vec<f64> = c.iter().map(|c| c.map_or(0.0, |c| c - centre)).collect();
    // The slow part: the drift through two moving averages [`SLOW_S`] long (voiced frames
    // only), which take vibrato (4.5–7 Hz) down by 25 dB or more.
    let w = ((SLOW_S * per_s) as usize).max(1);
    let average = |v: &[f64], voiced: &dyn Fn(usize) -> bool| -> Vec<f64> {
        (0..len)
            .map(|i| {
                let (lo, hi) = (i.saturating_sub(w / 2), (i + w / 2 + 1).min(len));
                let k: Vec<f64> = (lo..hi).filter(|&k| voiced(k)).map(|k| v[k]).collect();
                if k.is_empty() {
                    v[i]
                } else {
                    k.iter().sum::<f64>() / k.len() as f64
                }
            })
            .collect()
    };
    let once = average(&drift, &|k| c[k].is_some());
    let slow = average(&once, &|_| true);
    let (s0, s1) = (a * hop, (b * hop).min(x.len()));
    let rms = (x[s0..s1].iter().map(|v| f64::from(*v).powi(2)).sum::<f64>()
        / (s1 - s0).max(1) as f64)
        .sqrt();
    Note {
        start: s0,
        end: s1,
        cents: centre,
        drift,
        slow,
        db: 20.0 * rms.max(1e-12).log10(),
        lead: 0,
        tail: 0,
    }
}

/// The longest leading and final consonants a note carries, s.
pub const LEAD_MAX_S: f64 = 0.35;
pub const TAIL_MAX_S: f64 = 0.25;

/// Gives each note the unpitched sound around it (frames above the gate with no pitch): before it
/// back to the note before (a leading consonant), and after it (a final consonant) up to where
/// the next note's lead begins.
fn attach_consonants(notes: &mut [Note], frames: &[Frame], hop: usize, fs: f64, gate: f64) {
    let per_s = fs / hop as f64;
    let sound = |k: usize| {
        frames
            .get(k)
            .is_some_and(|f| f.cents.is_none() && f.db > gate)
    };
    let (lead_max, tail_max) = ((LEAD_MAX_S * per_s) as usize, (TAIL_MAX_S * per_s) as usize);
    for i in 0..notes.len() {
        let floor = if i == 0 {
            0
        } else {
            notes[i - 1].end.div_ceil(hop)
        };
        let mut k = notes[i].start / hop;
        let mut n = 0;
        while k > floor && n < lead_max && sound(k - 1) {
            k -= 1;
            n += 1;
        }
        notes[i].lead = n * hop;
    }
    for i in 0..notes.len() {
        let ceil = notes
            .get(i + 1)
            .map_or(frames.len(), |m| m.start.saturating_sub(m.lead) / hop);
        let mut k = notes[i].end.div_ceil(hop);
        let mut n = 0;
        while k < ceil && n < tail_max && sound(k) {
            k += 1;
            n += 1;
        }
        notes[i].tail = n * hop;
    }
}

/// The slow drift: the drift through two moving averages this long, s.
pub const SLOW_S: f64 = 0.22;

/// The shortest part a split leaves, s.
pub const MIN_SPLIT_S: f64 = 0.03;

impl Analysis {
    /// The notes' bounds, samples (what a state keeps of splits and merges).
    pub fn bounds(&self) -> Vec<(usize, usize)> {
        self.notes.iter().map(|n| (n.start, n.end)).collect()
    }

    /// Notes rebuilt over `bounds` (samples, sorted, apart; as [`Self::bounds`] gave them) of the
    /// take `x` this analysed. Returns false (and changes nothing) for bounds that do not fit.
    pub fn set_bounds(&mut self, x: &[f32], bounds: &[(usize, usize)]) -> bool {
        let n = self.frames.len();
        let ok = bounds
            .iter()
            .all(|&(s, e)| s < e && e / self.hop <= n && s % self.hop == 0)
            && bounds.windows(2).all(|w| w[0].1 <= w[1].0);
        if !ok {
            return false;
        }
        let fs = self.fs;
        self.notes = bounds
            .iter()
            .map(|&(s, e)| {
                make_note(
                    &self.frames,
                    self.hop,
                    x,
                    fs,
                    s / self.hop,
                    e.div_ceil(self.hop).min(n),
                )
            })
            .collect();
        attach_consonants(&mut self.notes, &self.frames, self.hop, fs, self.gate_db);
        true
    }

    /// Splits note `i` at sample `at` (to the nearest frame) into two. Returns false if either
    /// part would be shorter than [`MIN_SPLIT_S`].
    pub fn split(&mut self, x: &[f32], i: usize, at: usize) -> bool {
        let Some(n) = self.notes.get(i) else {
            return false;
        };
        let k = ((at as f64 / self.hop as f64).round() as usize) * self.hop;
        let min = (MIN_SPLIT_S * self.fs) as usize;
        if k < n.start + min || k + min > n.end {
            return false;
        }
        let mut b = self.bounds();
        let end = b[i].1;
        b[i].1 = k;
        b.insert(i + 1, (k, end));
        self.set_bounds(x, &b)
    }

    /// Joins note `i` and the next into one (across any gap between them).
    pub fn merge(&mut self, x: &[f32], i: usize) -> bool {
        if i + 1 >= self.notes.len() {
            return false;
        }
        let mut b = self.bounds();
        b[i].1 = b[i + 1].1;
        b.remove(i + 1);
        self.set_bounds(x, &b)
    }
}

/// The key the notes suggest: its tonic (0 = C) and whether minor, by correlating the notes'
/// pitch classes (weighted by length) with the Krumhansl–Kessler profiles.
pub fn detect_key(notes: &[Note]) -> (usize, bool) {
    const MAJOR: [f64; 12] = [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ];
    const MINOR: [f64; 12] = [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ];
    let mut h = [0.0f64; 12];
    for n in notes {
        h[((n.cents / 100.0).round() as i64).rem_euclid(12) as usize] += (n.end - n.start) as f64;
    }
    let corr = |p: &[f64; 12], t: usize| {
        let (mh, mp) = (h.iter().sum::<f64>() / 12.0, p.iter().sum::<f64>() / 12.0);
        let (mut num, mut dh, mut dp) = (0.0, 0.0, 0.0);
        for k in 0..12 {
            let (a, b) = (h[(k + t) % 12] - mh, p[k] - mp);
            num += a * b;
            dh += a * a;
            dp += b * b;
        }
        num / (dh * dp).sqrt().max(1e-12)
    };
    let mut best = (f64::MIN, 0, false);
    for t in 0..12 {
        for (minor, p) in [(false, &MAJOR), (true, &MINOR)] {
            let r = corr(p, t);
            if r > best.0 {
                best = (r, t, minor);
            }
        }
    }
    (best.1, best.2)
}

/// One mark per period through the voiced stretches: the first at the stretch's first period's
/// largest peak, each next one a period on where the waveform around it best matches the waveform
/// around the last (normalised cross-correlation), so every mark sits at the same point of its
/// cycle however the peaks change shape.
fn find_marks(x: &[f32], fs: f64, hop: usize, frames: &[Frame]) -> Vec<f64> {
    marks_between(x, fs, hop, frames, 0, x.len())
}

/// The marks of the voiced stretches starting in `from..to` (samples; `from` on a frame
/// boundary). Each stretch's marks start from its own first frame, never from where the stretch
/// before ended, so a stretch can be marked again alone and come out as a whole take's pass would.
fn marks_between(
    x: &[f32],
    fs: f64,
    hop: usize,
    frames: &[Frame],
    from: usize,
    to: usize,
) -> Vec<f64> {
    let hz_at = |t: usize| {
        let f = (t / hop).min(frames.len() - 1);
        frames[f].cents.map(cents_to_hz)
    };
    let at = |k: isize| {
        if k >= 0 && (k as usize) < x.len() {
            f64::from(x[k as usize])
        } else {
            0.0
        }
    };
    let mut marks = Vec::new();
    let mut t = from;
    while t < to.min(x.len()) {
        let Some(hz) = hz_at(t) else {
            t += hop;
            continue;
        };
        let p = (fs / hz) as usize;
        let first = (t..(t + p).min(x.len()))
            .max_by(|&a, &b| x[a].total_cmp(&x[b]))
            .unwrap_or(t);
        marks.push(first as f64);
        let mut m = first;
        // The mark to a fraction of a sample; `m` is it rounded, where the search goes on from.
        let mut m_frac = first as f64;
        while let Some(hz) = hz_at(m) {
            let p = fs / hz;
            let half = (0.5 * p).round() as isize;
            let (lo, hi) = ((0.8 * p) as isize, (1.25 * p).ceil() as isize);
            let mi = m as isize;
            if (m as f64 + 0.8 * p) as usize >= x.len() {
                break;
            }
            let e0: f64 = (-half..=half).map(|j| at(mi + j).powi(2)).sum();
            let corr = |lag: isize| {
                let (mut xy, mut e1) = (0.0, 0.0);
                for j in -half..=half {
                    let v = at(mi + lag + j);
                    xy += at(mi + j) * v;
                    e1 += v * v;
                }
                xy / (e0 * e1).sqrt().max(1e-20)
            };
            let mut best = (f64::MIN, lo);
            for lag in lo..=hi {
                let r = corr(lag);
                if r > best.0 {
                    best = (r, lag);
                }
            }
            // Between samples: the parabola through the peak and its neighbours.
            let (r0, r1, r2) = (corr(best.1 - 1), best.0, corr(best.1 + 1));
            let curve = r0 - 2.0 * r1 + r2;
            let frac = if curve < -1e-12 { (0.5 * (r0 - r2) / curve).clamp(-0.5, 0.5) } else { 0.0 };
            let next_frac = m_frac + best.1 as f64 + frac;
            let next = next_frac.round().max(0.0) as usize;
            if next >= x.len() || hz_at(next).is_none() {
                break;
            }
            marks.push(next_frac);
            m = next;
            m_frac = next_frac;
        }
        t = (m / hop + 1) * hop;
    }
    marks
}

/// What is done to a note. Neutral: nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoteEdit {
    /// The centre moved by this, cents.
    pub shift_cents: f64,
    /// How much of the slow drift (slides, sags) stays: 1 as sung, 0 none.
    pub drift: f64,
    /// Moved in time by this, samples.
    pub offset: f64,
    /// Its length times this.
    pub stretch: f64,
    /// Formants moved by this, semitones.
    pub formant_semitones: f64,
    pub gain_db: f64,
    /// How much of the modulation (vibrato, wobble) stays: 1 as sung, 0 none.
    pub modulation: f64,
    /// The glide in from the note before (when they are legato, [`LEGATO_S`]): over this long
    /// from the note's start, its shift eases (S-curve) from the note before's shift to its own,
    /// ms; 0: a step.
    pub transition_ms: f64,
    /// How its sound comes in (Melodyne's attack speed), −1…1: 0 as sung; below, softer (a
    /// fade in over up to [`ATTACK_SOFT_S`]); above, sharper (its onset lifted by up to
    /// [`ATTACK_LIFT_DB`], back over [`ATTACK_SHARP_S`]). From where its sound begins, its leading
    /// consonant included. See [`attack_gain`].
    pub attack: f64,
}

/// The longest fade in, at attack −1, s.
pub const ATTACK_SOFT_S: f64 = 0.3;
/// The onset's lift at attack +1, dB, and how long it takes to fall back, s.
pub const ATTACK_LIFT_DB: f64 = 9.0;
pub const ATTACK_SHARP_S: f64 = 0.06;

/// The gain attack `attack` puts on a note's sound `t` s after it begins (the engine and the
/// drawing both use it).
pub fn attack_gain(attack: f64, t: f64) -> f64 {
    let a = attack.clamp(-1.0, 1.0);
    if a < 0.0 {
        let u = (t / (-a * ATTACK_SOFT_S)).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    } else if a > 0.0 {
        let u = (t / ATTACK_SHARP_S).clamp(0.0, 1.0);
        1.0 + a * (10f64.powf(ATTACK_LIFT_DB / 20.0) - 1.0) * (1.0 - u) * (1.0 - u)
    } else {
        1.0
    }
}

/// A gap between two notes shorter than this belongs to both: its pitch, level and formant blend
/// from the one before to the one after (a gap left as sung put a grain or two at the original
/// pitch and level between two shifted notes: a click, +9.9 dB at a seam on a real voice), s.
pub const GAP_JOIN_S: f64 = 0.25;

/// Notes this close are legato: a transition joins them, s.
pub const LEGATO_S: f64 = 0.03;
/// The longest transition, ms.
pub const TRANSITION_MAX_MS: f64 = 500.0;

/// Whether note `i` follows the note before it closely enough to glide in from it.
pub fn legato(a: &Analysis, i: usize) -> bool {
    i > 0
        && i < a.notes.len()
        && (a.notes[i].start as f64 - a.notes[i - 1].end as f64) < LEGATO_S * a.fs
}

/// How far note `i`'s pitch moves at input sample `t_in` (in it), cents: its shift (eased in from
/// the note before's over its transition), its slow drift and modulation scaled. What the
/// resynthesis plays and what the editor draws.
pub fn pitch_offset(a: &Analysis, edits: &[NoteEdit], i: usize, t_in: f64) -> f64 {
    let (n, e) = (&a.notes[i], edits[i]);
    let f = ((t_in - n.start as f64) / a.hop as f64).max(0.0) as usize;
    let d = n
        .drift
        .get(f.min(n.drift.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.0);
    let sl = n
        .slow
        .get(f.min(n.slow.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.0);
    let mut shift = e.shift_cents;
    if e.transition_ms > 0.0 && legato(a, i) {
        let u = (t_in - n.start as f64) / (e.transition_ms * 1e-3 * a.fs);
        if u < 1.0 {
            let u = u.max(0.0);
            let prev = edits[i - 1].shift_cents;
            shift = prev + (shift - prev) * u * u * (3.0 - 2.0 * u);
        }
    }
    shift + (e.drift - 1.0) * sl + (e.modulation - 1.0) * (d - sl)
}

impl Default for NoteEdit {
    fn default() -> Self {
        Self {
            modulation: 1.0,
            transition_ms: 0.0,
            attack: 0.0,
            shift_cents: 0.0,
            drift: 1.0,
            offset: 0.0,
            stretch: 1.0,
            formant_semitones: 0.0,
            gain_db: 0.0,
        }
    }
}

impl NoteEdit {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    fn moves_time(&self) -> bool {
        self.offset != 0.0 || self.stretch != 1.0
    }
}

/// The time map: output sample → input sample, piecewise linear through each note's ends (moved
/// and stretched), the stretches between notes following.
pub struct TimeMap {
    /// (output, input) anchors, increasing in both.
    anchors: Vec<(f64, f64)>,
}

impl TimeMap {
    pub fn new(notes: &[Note], edits: &[NoteEdit], len: usize) -> Self {
        let mut anchors = vec![(0.0, 0.0)];
        for (n, e) in notes.iter().zip(edits) {
            let (s, t) = (n.start as f64, n.end as f64);
            let (lead, tail) = (n.lead as f64, n.tail as f64);
            let last = anchors.last().copied().unwrap_or((0.0, 0.0));
            // Its consonants move with it, unstretched. Kept increasing: a note cannot start
            // before the last anchor.
            let out_s0 = (s - lead + e.offset).max(last.0 + 1.0);
            let out_s = out_s0 + lead;
            let out_e = (out_s + (t - s) * e.stretch).max(out_s + 1.0);
            if s - lead > last.1 {
                if lead > 0.0 {
                    anchors.push((out_s0, s - lead));
                }
                anchors.push((out_s, s));
                anchors.push((out_e, t));
                if tail > 0.0 {
                    anchors.push((out_e + tail, t + tail));
                }
            }
        }
        let last = anchors.last().copied().unwrap_or((0.0, 0.0));
        let tail = len as f64 - last.1;
        anchors.push((last.0 + tail.max(0.0), len as f64));
        Self { anchors }
    }

    /// The output's length, samples.
    pub fn out_len(&self) -> usize {
        self.anchors.last().map_or(0, |a| a.0.ceil() as usize)
    }

    pub fn map(&self, out: f64) -> f64 {
        let i = self
            .anchors
            .partition_point(|a| a.0 <= out)
            .clamp(1, self.anchors.len() - 1);
        let (a, b) = (self.anchors[i - 1], self.anchors[i]);
        if b.0 <= a.0 {
            return a.1;
        }
        a.1 + (out - a.0) / (b.0 - a.0) * (b.1 - a.1)
    }

    /// Whether the map is the identity at `out` (and so it can pass the input).
    fn identity_at(&self, out: f64) -> bool {
        (self.map(out) - out).abs() < 0.5 && (self.map(out + 1.0) - out - 1.0).abs() < 0.5
    }
}

/// Renders the take with `edits` (one per note), the whole of it.
pub fn render(x: &[f32], a: &Analysis, edits: &[NoteEdit]) -> Vec<f32> {
    let out_len = TimeMap::new(&a.notes, edits, x.len()).out_len();
    render_range(x, a, edits, 0..out_len)
}

/// The output samples an edit of note `i` can change (from the note before it to the note after
/// it, with the grains and crossfades around them), as the take's samples.
pub fn affected(a: &Analysis, i: usize, len: usize) -> std::ops::Range<usize> {
    let margin = affect_margin(a.fs);
    let lo = i
        .checked_sub(1)
        .and_then(|j| a.notes.get(j))
        .map_or(0, |n| n.span().0)
        .saturating_sub(margin);
    let hi = a
        .notes
        .get(i + 1)
        .map_or(len, |n| n.span().1)
        .saturating_add(margin)
        .min(len);
    lo..hi
}

fn affect_margin(fs: f64) -> usize {
    (2.0 * fs / MIN_HZ) as usize + ((FADE_S * fs) as usize) * 2
}

/// Output times the grains are laid at whatever came before (a note's start, less
/// [`affect_margin`]), so a render begun at one of them lays the same grains as the whole render.
///
/// Only in a gap: one inside a sounding note (a legato note's, whose margin reaches back into the
/// note before) restarted the grains there, and the shifted note before jumped (a click at its
/// end, up to +9.9 dB at a seam on a real voice).
fn sync_points(a: &Analysis) -> Vec<f64> {
    let m = affect_margin(a.fs);
    let mut s: Vec<f64> = std::iter::once(0.0)
        .chain(a.notes.iter().enumerate().filter_map(|(i, n)| {
            let p = n.span().0.saturating_sub(m);
            let before = i.checked_sub(1).map_or(0, |j| a.notes[j].span().1);
            (p >= before).then_some(p as f64)
        }))
        .collect();
    s.sort_by(f64::total_cmp);
    s.dedup();
    s
}

/// Renders output samples `range` of the take with `edits` (the rest of the output is not
/// worked out): for re-rendering only what an edit changes.
pub fn render_range(
    x: &[f32],
    a: &Analysis,
    edits: &[NoteEdit],
    range: std::ops::Range<usize>,
) -> Vec<f32> {
    let fs = a.fs;
    let map = TimeMap::new(&a.notes, edits, x.len());
    // Grains reach this far (a two-period grain, the formant down an octave): work out a little
    // more on either side, from a sync point.
    let margin = (5.0 * fs / MIN_HZ) as usize + 8;
    let sync = sync_points(a);
    let lo = sync
        .iter()
        .rev()
        .find(|&&p| p <= range.start.saturating_sub(margin) as f64)
        .copied()
        .unwrap_or(0.0) as usize;
    let hi = range.end + margin;
    let span = hi - lo;
    let mut acc = vec![0.0f64; span + 1];
    let mut wsum = vec![0.0f64; span + 1];
    // Which note (if any) an input sample belongs to (the notes are sorted and apart).
    // Which note (its consonants included) an input sample belongs to (the notes are sorted
    // and apart).
    let note_of_in = |t: f64| {
        let i = a.notes.partition_point(|n| (n.span().0 as f64) <= t);
        i.checked_sub(1).filter(|&j| t < a.notes[j].span().1 as f64)
    };
    // A short gap between two notes: the notes either side and how far through it `t` is.
    let gap_of = |t: f64| -> Option<(usize, usize, f64)> {
        let next = a.notes.partition_point(|n| (n.span().0 as f64) <= t);
        let prev = next.checked_sub(1)?;
        let (from, to) = (
            a.notes[prev].span().1 as f64,
            a.notes.get(next)?.span().0 as f64,
        );
        (t >= from && t < to && to - from < GAP_JOIN_S * fs)
            .then(|| (prev, next, (t - from) / (to - from).max(1.0)))
    };
    let noise_len = ((NOISE_GRAIN_S * fs) as usize).max(8);
    let lay = |acc: &mut [f64], wsum: &mut [f64], o: f64, w: f64, v: f64| {
        if o >= lo as f64 && (o as usize) < hi {
            let oi = o as usize - lo;
            acc[oi] += w * v;
            wsum[oi] += w;
        }
    };
    let mut t_out = lo as f64;
    let mut next_sync = sync.partition_point(|&p| p <= t_out);
    // Whether the next voiced grain must first be put on a mark (after unvoiced audio, a sync
    // point, the start): so wherever nothing moves the grains land where they were, and the
    // output is the input.
    let mut anchor = true;
    let max_p = 2.0 * fs / MIN_HZ;
    while (t_out as usize) < hi {
        let mut t_in = map.map(t_out);
        let voiced = a.hz_at(t_in).is_some() && !a.marks.is_empty();
        if voiced && anchor {
            // The first mark from here on: the output time that maps onto it.
            let mk = a.marks.partition_point(|&m| m < t_in);
            if let Some(&m) = a.marks.get(mk) {
                if (m - t_in) < max_p {
                    let slope = (map.map(t_out + 1.0) - t_in).max(1e-6);
                    let target = t_out + (m - t_in) / slope;
                    // The way to the mark is not skipped but filled with the input there (grains
                    // half a grain apart, the last centred half a grain before the mark, so the
                    // weight never sags under the voiced grain's rising edge). Skipped, it left a
                    // hole up to a period and a frame long at every edited note's onset after a
                    // consonant (−73 dB against −36 dB in, on a real voice: a click).
                    let half = noise_len as f64 / 2.0;
                    let last = target - half / 2.0;
                    let mut c = t_out;
                    while c <= last + 0.5 {
                        let c_at = if c + half / 2.0 > last { last } else { c };
                        let c_in = map.map(c_at);
                        let g = note_of_in(c_in).map_or(1.0, |i| {
                            let e = edits[i];
                            10f64.powf(e.gain_db / 20.0)
                                * attack_gain(e.attack, (c_in - a.notes[i].span().0 as f64) / fs)
                        });
                        for j in ((c_at - half).floor() as isize)..=((c_at + half).ceil() as isize) {
                            let d = j as f64 - c_at;
                            let u = d / half;
                            if u.abs() >= 1.0 {
                                continue;
                            }
                            let w = 0.5 + 0.5 * (std::f64::consts::PI * u).cos();
                            lay(&mut acc, &mut wsum, j as f64, w, sample(x, c_in + d) * g);
                        }
                        if c_at >= last {
                            break;
                        }
                        c += half / 2.0;
                    }
                    t_out = target;
                    t_in = map.map(t_out);
                }
            }
            anchor = false;
            if t_out as usize >= hi {
                break;
            }
        }
        let note = note_of_in(t_in);
        let gap = if note.is_none() { gap_of(t_in) } else { None };
        let mut e = note.map_or(NoteEdit::default(), |i| edits[i]);
        if let Some((p, q, u)) = gap {
            // In a short gap: the level and formant of the notes either side, blended.
            let (ep, eq) = (edits[p], edits[q]);
            e.gain_db = ep.gain_db + (eq.gain_db - ep.gain_db) * u;
            e.formant_semitones =
                ep.formant_semitones + (eq.formant_semitones - ep.formant_semitones) * u;
        }
        let attack = note.map_or(1.0, |i| {
            attack_gain(e.attack, (t_in - a.notes[i].span().0 as f64) / fs)
        });
        let gain = 10f64.powf(e.gain_db / 20.0) * attack;
        let mk = a.marks.partition_point(|&m| m < t_in);
        let nearest = [mk.checked_sub(1), (mk < a.marks.len()).then_some(mk)]
            .into_iter()
            .flatten()
            .min_by(|&i, &j| {
                (a.marks[i] - t_in).abs().total_cmp(&(a.marks[j] - t_in).abs())
            });
        // A mark near enough to stand for this moment: past a stretch's last mark (its frames
        // can say voiced a little longer) the nearest is behind, and a grain from it repeated
        // the last period (a buzz at the note's end, 0.84 correlation with a 4 ms echo on a
        // real voice): there the input is copied as unvoiced sound instead.
        let near = |mi: usize| {
            let period = fs / a.hz_at(t_in).unwrap_or(200.0);
            (a.marks[mi] - t_in).abs() <= 0.75 * period
        };
        let nearest = nearest.filter(|&mi| near(mi));
        if let (true, Some(mi)) = (voiced, nearest) {
            let m = a.marks[mi];
            let fallback = fs / a.hz_at(t_in).unwrap_or(200.0);
            // The periods either side of the mark (the grain's halves), where the gap to the
            // neighbouring mark looks like a period: where one voiced stretch's marks meet the
            // next's, two can lie a few samples apart (6.6 where the period is 232 on a real
            // voice), and a grain with so short a half was a spike.
            let period = |d: f64| (d > 0.35 * fallback && d < max_p).then_some(d);
            let left = mi.checked_sub(1).map(|j| m - a.marks[j]).and_then(period);
            let right = a.marks.get(mi + 1).map(|&r| r - m).and_then(period);
            let (hl, hr) = match (left, right) {
                (Some(l), Some(r)) => (l, r),
                (Some(l), None) => (l, l),
                (None, Some(r)) => (r, r),
                (None, None) => (fallback, fallback),
            };
            // The pitch moves by the note's shift and its drift scaled: a ratio on the period.
            let cents = match (note, gap) {
                (Some(i), _) => pitch_offset(a, edits, i, t_in),
                // In a short gap: from where the note before ends to where the next begins.
                (None, Some((p, q, u))) => {
                    let (np, nq) = (&a.notes[p], &a.notes[q]);
                    let from = pitch_offset(a, edits, p, np.end.saturating_sub(1) as f64);
                    let to = pitch_offset(a, edits, q, nq.start as f64);
                    from + (to - from) * u * u * (3.0 - 2.0 * u)
                }
                (None, None) => 0.0,
            };
            let ratio = 2f64.powf(cents / 1200.0);
            let fr = 2f64.powf(e.formant_semitones / 12.0);
            // The grain: the input from the mark before to the mark after (Hann halves),
            // resampled by the formant ratio, centred at t_out.
            // Raised, the output periods are shorter than the input's: grains two input periods
            // long would overlap 2 × ratio deep and their tops, never quite in phase, would
            // average away (−2…−5 dB over 1.6–6 kHz at +3…+7 semitones on a real voice). So a
            // raised grain is two output periods long: the overlap stays 2.
            let shrink = ratio.max(1.0);
            let (ol, or) = (hl / fr / shrink, hr / fr / shrink);
            // Laid on whole output samples, each read from the input at its exact distance from
            // the grain's centre (t_out is fractional): rounded the other way, every grain sat up
            // to a sample off, a random jitter on every period and a blur on the top.
            for j in ((t_out - ol).floor() as isize)..=((t_out + or).ceil() as isize) {
                let d = j as f64 - t_out;
                let u = if d < 0.0 { d / ol } else { d / or };
                if u.abs() >= 1.0 {
                    continue;
                }
                let w = 0.5 + 0.5 * (std::f64::consts::PI * u).cos();
                lay(&mut acc, &mut wsum, j as f64, w, sample(x, m + d * fr) * gain);
            }
            // The next output period: the input's (towards the next mark) over the ratio.
            t_out += hr / ratio;
        } else {
            // Unvoiced: a short grain from the matching input time.
            let half = noise_len as f64 / 2.0;
            for j in ((t_out - half).floor() as isize)..=((t_out + half).ceil() as isize) {
                let d = j as f64 - t_out;
                let u = d / half;
                if u.abs() >= 1.0 {
                    continue;
                }
                let w = 0.5 + 0.5 * (std::f64::consts::PI * u).cos();
                lay(&mut acc, &mut wsum, j as f64, w, sample(x, t_in + d) * gain);
            }
            t_out += half;
            anchor = true;
        }
        // The next grain starts at a sync point rather than step over it.
        if let Some(&p) = sync.get(next_sync) {
            if t_out >= p {
                t_out = p;
                next_sync += 1;
                anchor = true;
            }
        }
    }
    // Wherever nothing is edited, the input itself, crossfaded into what is (decided over the
    // whole span, so the fades are the same however the range is cut).
    let fade = ((FADE_S * fs) as usize).max(1);
    let time_moved: Vec<(f64, f64)> = edits
        .iter()
        .zip(&a.notes)
        .filter(|(e, _)| e.moves_time())
        .map(|(_, n)| {
            (
                n.span().0 as f64 - fade as f64,
                n.span().1 as f64 + fade as f64,
            )
        })
        .collect();
    let neutral: Vec<bool> = (lo..hi)
        .map(|o| {
            let t = o as f64;
            if !map.identity_at(t) {
                return false;
            }
            match note_of_in(t) {
                Some(i) => edits[i].is_neutral(),
                None => match gap_of(t) {
                    // A short gap is edited when either note beside it is.
                    Some((p, q, _)) => {
                        edits[p].is_neutral()
                            && edits[q].is_neutral()
                            && !time_moved.iter().any(|&(s, e)| t >= s && t < e)
                    }
                    None => !time_moved.iter().any(|&(s, e)| t >= s && t < e),
                },
            }
        })
        .collect();
    let mut edited = vec![0.0f64; span];
    let mut last_edit: Option<usize> = None;
    for o in 0..span {
        if !neutral[o] {
            last_edit = Some(o);
        }
        edited[o] = last_edit.map_or(0.0, |l| (1.0 - (o - l) as f64 / fade as f64).max(0.0));
    }
    let mut next_edit: Option<usize> = None;
    for o in (0..span).rev() {
        if !neutral[o] {
            next_edit = Some(o);
        }
        let w = next_edit.map_or(0.0, |n| (1.0 - (n - o) as f64 / fade as f64).max(0.0));
        edited[o] = edited[o].max(w);
    }
    range
        .map(|o| {
            let k = o - lo;
            let w = edited[k];
            let dry = if o < x.len() { f64::from(x[o]) } else { 0.0 };
            let wet = if wsum[k] > 1e-3 {
                acc[k] / wsum[k].max(0.5)
            } else {
                0.0
            };
            (dry * (1.0 - w) + wet * w) as f32
        })
        .collect()
}

/// `x` at a fractional position (cubic Hermite), 0 outside.
fn sample(x: &[f32], t: f64) -> f64 {
    let i = t.floor() as isize;
    let f = t - i as f64;
    let at = |k: isize| {
        if k >= 0 && (k as usize) < x.len() {
            f64::from(x[k as usize])
        } else {
            0.0
        }
    };
    let (y0, y1, y2, y3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * f + c2) * f + c1) * f + y1
}

/// A synthetic sung line for tests and listening: glottal pulses through three formants (an
/// "ah"), each note with vibrato and a breathy consonant before it. Returns the take and each
/// note's (start, end, cents) as sung.
pub mod voice {
    use super::cents_to_hz;

    /// One sung note: its pitch (cents), length, vibrato depth (cents) and rate (Hz), level (dB).
    #[derive(Debug, Clone, Copy)]
    pub struct Sung {
        pub cents: f64,
        pub seconds: f64,
        pub vibrato_cents: f64,
        pub vibrato_hz: f64,
        pub db: f64,
    }

    /// Formants of an "ah": centre (Hz) and bandwidth.
    pub const FORMANTS: [(f64, f64); 3] = [(730.0, 90.0), (1090.0, 110.0), (2440.0, 170.0)];

    struct Reson {
        a1: f64,
        a2: f64,
        g: f64,
        y1: f64,
        y2: f64,
    }

    impl Reson {
        fn new(f: f64, bw: f64, fs: f64) -> Self {
            let r = (-std::f64::consts::PI * bw / fs).exp();
            let a1 = -2.0 * r * (std::f64::consts::TAU * f / fs).cos();
            let a2 = r * r;
            Self {
                a1,
                a2,
                g: 1.0 - r,
                y1: 0.0,
                y2: 0.0,
            }
        }

        fn run(&mut self, x: f64) -> f64 {
            let y = self.g * x - self.a1 * self.y1 - self.a2 * self.y2;
            self.y2 = self.y1;
            self.y1 = y;
            y
        }
    }

    pub fn sing(notes: &[Sung], gap_s: f64, fs: f64) -> (Vec<f32>, Vec<(usize, usize, f64)>) {
        let mut x: Vec<f32> = Vec::new();
        let mut truth = Vec::new();
        let mut seed = 0x1234_5678u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0
        };
        let mut res: Vec<Reson> = FORMANTS
            .iter()
            .map(|&(f, b)| Reson::new(f, b, fs))
            .collect();
        let mut phase = 0.0f64;
        for n in notes {
            // A breathy consonant (filtered noise) in the gap before the note.
            let gap = (gap_s * fs) as usize;
            for i in 0..gap {
                let env = if i > gap / 2 {
                    (1.0 - (i - gap / 2) as f64 / (gap / 2) as f64) * 0.5 + 0.5
                } else {
                    i as f64 / (gap / 2) as f64
                };
                let v = noise() * 0.02 * env * if i > gap / 3 { 1.0 } else { 0.0 };
                x.push(v as f32);
            }
            let len = (n.seconds * fs) as usize;
            let start = x.len();
            let amp = 10f64.powf(n.db / 20.0);
            for i in 0..len {
                let t = i as f64 / fs;
                let c =
                    n.cents + n.vibrato_cents * (std::f64::consts::TAU * n.vibrato_hz * t).sin();
                phase += cents_to_hz(c) / fs;
                // A glottal pulse once a period: a smooth bump, then the formants ring.
                let p = phase.fract();
                let pulse = if p < 0.4 {
                    (std::f64::consts::PI * p / 0.4).sin().powi(2)
                } else {
                    0.0
                };
                let excite = pulse - 0.4 * 0.5;
                let mut y = 0.0;
                for r in &mut res {
                    y += r.run(excite);
                }
                let env =
                    (i as f64 / (0.02 * fs)).min(1.0) * ((len - i) as f64 / (0.03 * fs)).min(1.0);
                x.push((y * amp * env * 4.0 + 0.002 * noise()) as f32);
            }
            truth.push((start, start + len, n.cents));
        }
        x.extend(std::iter::repeat_n(0.0, (0.2 * fs) as usize));
        (x, truth)
    }
}

#[cfg(test)]
mod tests {
    use super::voice::{Sung, sing};
    use super::*;

    const FS: f64 = 48_000.0;

    fn line() -> (Vec<f32>, Vec<(usize, usize, f64)>) {
        let n = |cents: f64, seconds: f64| Sung {
            cents,
            seconds,
            vibrato_cents: 35.0,
            vibrato_hz: 5.5,
            db: -12.0,
        };
        sing(
            &[
                n(5700.0, 0.5),
                n(5940.0, 0.4),
                n(6200.0, 0.6),
                n(5900.0, 0.45),
            ],
            0.08,
            FS,
        )
    }

    /// The pitch spread (standard deviation, cents) over a note's steady middle in a take.
    fn spread(x: &[f32], s: usize, e: usize) -> (f64, f64) {
        let a = analyse(x, FS);
        let (f0, f1) = (
            s / a.hop + (e - s) / a.hop / 4,
            e / a.hop - (e - s) / a.hop / 4,
        );
        let c: Vec<f64> = (f0..f1)
            .filter_map(|f| a.frames.get(f).and_then(|fr| fr.cents))
            .collect();
        let m = c.iter().sum::<f64>() / c.len().max(1) as f64;
        (
            m,
            (c.iter().map(|v| (v - m).powi(2)).sum::<f64>() / c.len().max(1) as f64).sqrt(),
        )
    }

    #[test]
    fn analysis_finds_the_notes_of_a_sung_line() {
        let (x, truth) = line();
        let a = analyse(&x, FS);
        assert_eq!(
            a.notes.len(),
            truth.len(),
            "{:?}",
            a.notes
                .iter()
                .map(|n| (n.start, n.end, n.cents as i64))
                .collect::<Vec<_>>()
        );
        for (n, (s, e, c)) in a.notes.iter().zip(&truth) {
            assert!(
                (n.start as f64 - *s as f64).abs() < 0.015 * FS,
                "start {} vs {s}",
                n.start
            );
            assert!(
                (n.end as f64 - *e as f64).abs() < 0.03 * FS,
                "end {} vs {e}",
                n.end
            );
            assert!((n.cents - c).abs() < 5.0, "centre {:.1} vs {c}", n.cents);
        }
        // Marks a period apart through the first note.
        let p = FS / cents_to_hz(5700.0);
        let marks: Vec<f64> = a
            .marks
            .iter()
            .copied()
            .filter(|&m| m > (truth[0].0 + 2000) as f64 && m < (truth[0].1 - 2000) as f64)
            .collect();
        for w in marks.windows(2) {
            let d = w[1] - w[0];
            assert!(
                (d / p - 1.0).abs() < 0.08,
                "mark spacing {d} vs period {p:.1}"
            );
        }
    }

    #[test]
    fn nothing_edited_is_the_input_exactly() {
        let (x, _) = line();
        let a = analyse(&x, FS);
        let y = render(&x, &a, &vec![NoteEdit::default(); a.notes.len()]);
        assert_eq!(y, x);
    }

    #[test]
    fn a_pitch_edit_lands_and_keeps_the_formants() {
        let (x, truth) = line();
        let a = analyse(&x, FS);
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[2].shift_cents = 300.0;
        let y = render(&x, &a, &edits);
        let (s, e, _) = truth[2];
        let ((was, _), (got, _)) = (spread(&x, s, e), spread(&y, s, e));
        assert!(
            (got - was - 300.0).abs() < 3.0,
            "moved {:.1} cents",
            got - was
        );
        // The formants stay: the spectral centroid moves under 10 % (a resampling shift of three
        // semitones moves it 19 %). Not 0: this voice's glottal pulse scales with its period, so
        // the same line truly sung 3 semitones up has its centroid +37 %; and a raised grain is
        // two output periods long (on a real voice that keeps the top: see melody_artifacts),
        // which widens the envelope a little (+8.5 % here, +5 % with full-length grains).
        let (was, now) = (
            centroid(&x[s + 4800..e - 4800]),
            centroid(&y[s + 4800..e - 4800]),
        );
        assert!(
            (now / was - 1.0).abs() < 0.10,
            "centroid {was:.0} → {now:.0} Hz"
        );
        // Other notes untouched.
        assert_eq!(&y[..truth[1].1], &x[..truth[1].1]);
    }

    #[test]
    fn a_notes_reading_moves_to_another_harmonic_and_back() {
        let (x, _) = line();
        let a = analyse(&x, FS);
        let mut b = a.clone();
        assert!(b.move_reading(&x, 2, 1200.0));
        assert!(
            (b.notes[2].cents - a.notes[2].cents - 1200.0).abs() < 1.0,
            "{} → {}",
            a.notes[2].cents,
            b.notes[2].cents
        );
        assert_eq!(b.notes[1].cents, a.notes[1].cents, "the other notes stay");
        // The marks follow the reading: twice as many through the note.
        let count = |an: &Analysis| {
            an.marks
                .iter()
                .filter(|&&m| m >= (an.notes[2].start + 2000) as f64 && m < (an.notes[2].end - 2000) as f64)
                .count() as f64
        };
        assert!(
            (count(&b) / count(&a) - 2.0).abs() < 0.1,
            "{} → {} marks",
            count(&a),
            count(&b)
        );
        assert_eq!(b.fixes, vec![(a.notes[2].start, a.notes[2].end, 1200.0)]);
        assert!(
            !b.move_reading(&x, 2, 300.0),
            "only to a harmonic the tracker mistakes"
        );
        // Down again: as analysed, and the fix gone.
        assert!(b.move_reading(&x, 2, -1200.0));
        assert_eq!(b, a);
        // The fixes as a session keeps them rebuild the same analysis.
        let mut c = a.clone();
        c.move_reading(&x, 2, -702.0);
        let mut d = a.clone();
        assert!(d.set_fixes(&x, &c.fixes));
        assert_eq!(c, d);
        // And as a whole take's pass marks it.
        let mut whole = c.clone();
        whole.marks = find_marks(&x, FS, c.hop, &c.frames);
        assert_eq!(whole.marks, c.marks);
    }

    #[test]
    fn attack_softens_or_sharpens_a_notes_start_and_leaves_the_rest() {
        let (x, _) = line();
        let a = analyse(&x, FS);
        let n = &a.notes[2];
        let begin = n.span().0;
        let rms = |y: &[f32], from: usize, to: usize| {
            (y[from..to]
                .iter()
                .map(|v| f64::from(*v).powi(2))
                .sum::<f64>()
                / (to - from) as f64)
                .sqrt()
        };
        let onset = |y: &[f32]| rms(y, begin, begin + (0.03 * FS) as usize);
        let later = |y: &[f32]| {
            rms(
                y,
                n.start + (0.35 * FS) as usize,
                n.end - (0.05 * FS) as usize,
            )
        };
        let with = |attack: f64| {
            let mut edits = vec![NoteEdit::default(); a.notes.len()];
            edits[2].attack = attack;
            render(&x, &a, &edits)
        };
        let (soft, sharp) = (with(-1.0), with(1.0));
        assert!(
            onset(&soft) < 0.2 * onset(&x),
            "soft: {} of {}",
            onset(&soft),
            onset(&x)
        );
        assert!(
            onset(&sharp) > 1.6 * onset(&x),
            "sharp: {} of {}",
            onset(&sharp),
            onset(&x)
        );
        for (y, what) in [(&soft, "soft"), (&sharp, "sharp")] {
            let d = 20.0 * (later(y) / later(&x)).log10();
            assert!(d.abs() < 0.5, "{what}: past its start {d:+.2} dB");
        }
        assert_eq!(attack_gain(0.0, 0.0), 1.0);
        assert_eq!(
            attack_gain(-0.5, 0.15),
            1.0,
            "a fade over 150 ms is done by then"
        );
    }

    #[test]
    fn short_octave_slips_fold_back_and_a_held_leap_stays() {
        let f = |c: f64| Frame {
            cents: Some(c),
            clarity: 0.95,
            db: -20.0,
        };
        // 6000 cents, three frames read an octave up (+ a little), back; then two frames an
        // octave down; then a real leap up an octave that holds.
        let mut seq: Vec<f64> = vec![6000.0; 10];
        seq.extend([7210.0, 7190.0, 7205.0]);
        seq.extend(vec![6010.0; 10]);
        seq.extend([4800.0, 4795.0]);
        seq.extend(vec![6000.0; 10]);
        seq.extend(vec![7200.0; 30]);
        let mut frames: Vec<Frame> = seq.iter().map(|&c| f(c)).collect();
        clean_pitch(&mut frames);
        let got: Vec<f64> = frames.iter().map(|fr| fr.cents.unwrap()).collect();
        for (k, v) in got[..35].iter().enumerate() {
            assert!((v - 6000.0).abs() < 30.0, "frame {k}: {v}");
        }
        assert!(
            got[35..].iter().all(|v| (v - 7200.0).abs() < 1.0),
            "the held leap moved: {:?}",
            &got[35..]
        );
    }

    #[test]
    fn modulation_flattens_or_doubles_the_vibrato_and_drift_leaves_it() {
        let (x, truth) = line();
        let a = analyse(&x, FS);
        let (s, e, _) = truth[0];
        let (_, sung) = spread(&x, s, e);
        for (amount, lo, hi) in [(0.0, 0.0, 6.0), (2.0, 1.7 * sung, 2.3 * sung)] {
            let mut edits = vec![NoteEdit::default(); a.notes.len()];
            edits[0].modulation = amount;
            let (_, sd) = spread(&render(&x, &a, &edits), s, e);
            assert!(
                (lo..hi).contains(&sd),
                "modulation {amount}: spread {sd:.1} (sung {sung:.1})"
            );
        }
        // The line sings no slides: without its slow drift the vibrato stays.
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[0].drift = 0.0;
        let (_, sd) = spread(&render(&x, &a, &edits), s, e);
        assert!(
            (0.8 * sung..1.2 * sung).contains(&sd),
            "drift 0: spread {sd:.1} (sung {sung:.1})"
        );
    }

    #[test]
    fn a_transition_glides_from_the_note_before() {
        // Two notes sung legato (no gap), the second moved up a tone.
        let n = |cents: f64, seconds: f64| Sung {
            cents,
            seconds,
            vibrato_cents: 0.0,
            vibrato_hz: 5.5,
            db: -12.0,
        };
        let (x, _) = sing(&[n(5700.0, 0.5), n(5700.0, 0.5)], 0.0, FS);
        let mut a = analyse(&x, FS);
        // Two notes (or one, split in the middle as the user would).
        if a.notes.len() == 1 {
            let mid = (a.notes[0].start + a.notes[0].end) / 2;
            assert!(a.split(&x, 0, mid));
        }
        assert_eq!(a.notes.len(), 2);
        assert!(legato(&a, 1));
        let mut edits = vec![NoteEdit::default(); 2];
        edits[1].shift_cents = 200.0;
        let s1 = a.notes[1].start as f64;
        let at = |e: &[NoteEdit], ms: f64| pitch_offset(&a, e, 1, s1 + ms * 1e-3 * FS);
        // A step without one.
        assert!((at(&edits, 1.0) - 200.0).abs() < 1.0);
        edits[1].transition_ms = 100.0;
        assert!(at(&edits, 0.0).abs() < 1.0, "{}", at(&edits, 0.0));
        assert!((at(&edits, 50.0) - 100.0).abs() < 1.0);
        assert!((at(&edits, 100.0) - 200.0).abs() < 1.0);
        // It plays: the pitch 25 ms into the note is under the target, at 150 ms on it.
        let y = render(&x, &a, &edits);
        let b = analyse(&y, FS);
        let c = |ms: f64| {
            b.frames[((s1 + ms * 1e-3 * FS) / b.hop as f64) as usize]
                .cents
                .unwrap_or(0.0)
        };
        assert!(
            c(25.0) < 5700.0 + 120.0 && c(25.0) > 5700.0 + 5.0,
            "{}",
            c(25.0)
        );
        assert!((c(150.0) - 5900.0).abs() < 10.0, "{}", c(150.0));
        // No more than a step's worth of change from one frame to the next through the glide.
        let jumps = (0..30)
            .map(|k| (c(k as f64 * 5.0 + 5.0) - c(k as f64 * 5.0)).abs())
            .fold(0.0, f64::max);
        assert!(jumps < 60.0, "{jumps}");
    }

    #[test]
    fn consonants_belong_to_the_note_after_them_and_move_with_it() {
        let (x, _) = line();
        let a = analyse(&x, FS);
        // The line puts a breathy consonant in the gap before each note: the notes after the
        // first carry it as their lead (about the audible two thirds of the 80 ms gap).
        for n in &a.notes[1..] {
            let ms = n.lead as f64 / FS * 1000.0;
            assert!((25.0..=80.0).contains(&ms), "lead {ms} ms");
        }
        // Note 2 later by 60 ms: its consonant arrives 60 ms later, as long as it was.
        let n = a.notes[2].clone();
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[2].offset = 0.06 * FS;
        let y = render(&x, &a, &edits);
        // The burst's middle (energy-weighted time) inside the lead, before and after.
        let centre = |v: &[f32], from: usize, to: usize| {
            let (mut num, mut den) = (0.0, 0.0);
            for (k, s) in v.iter().enumerate().take(to).skip(from) {
                let e = f64::from(*s).powi(2);
                num += k as f64 * e;
                den += e;
            }
            num / den.max(1e-30)
        };
        let shift = (0.06 * FS) as usize;
        let was = centre(&x, n.start - n.lead, n.start);
        let now = centre(&y, n.start - n.lead + shift, n.start + shift);
        assert!(
            (now - was - shift as f64).abs() < 0.004 * FS,
            "moved {:.1} ms",
            (now - was) / FS * 1000.0
        );
        let level = |v: &[f32], from: usize, to: usize| {
            (v[from..to]
                .iter()
                .map(|s| f64::from(*s).powi(2))
                .sum::<f64>()
                / (to - from) as f64)
                .sqrt()
        };
        let (a0, a1) = (
            level(&x, n.start - n.lead, n.start),
            level(&y, n.start - n.lead + shift, n.start + shift),
        );
        assert!((a1 / a0 - 1.0).abs() < 0.15, "consonant level {a0} → {a1}");
    }

    #[test]
    fn split_and_merge_rebuild_the_notes() {
        let (x, _) = line();
        let mut a = analyse(&x, FS);
        let before = a.notes.clone();
        let n = &before[2];
        let mid = (n.start + n.end) / 2;
        assert!(a.split(&x, 2, mid));
        assert_eq!(a.notes.len(), before.len() + 1);
        assert_eq!((a.notes[2].start, a.notes[3].end), (n.start, n.end));
        // Both halves sing the same note.
        assert!(
            (a.notes[2].cents - n.cents).abs() < 15.0 && (a.notes[3].cents - n.cents).abs() < 15.0
        );
        // Too near an end: refused.
        assert!(!a.split(&x, 2, a.notes[2].start + 10));
        assert!(a.merge(&x, 2));
        assert_eq!(a.notes, before);
        // Bounds round-trip.
        let b = a.bounds();
        let mut c = analyse(&x, FS);
        assert!(c.set_bounds(&x, &b));
        assert_eq!(c.notes, a.notes);
        assert!(!c.set_bounds(&x, &[(100, 50)]));
    }

    #[test]
    fn the_key_is_found() {
        // A C major scale up and down, the tonic held longest.
        let n = |cents: f64, seconds: f64| Sung {
            cents,
            seconds,
            vibrato_cents: 10.0,
            vibrato_hz: 5.5,
            db: -12.0,
        };
        let steps = [
            0.0, 200.0, 400.0, 500.0, 700.0, 900.0, 1100.0, 1200.0, 700.0, 400.0, 0.0,
        ];
        let line: Vec<Sung> = steps
            .iter()
            .map(|&c| n(6000.0 + c, if c == 0.0 || c == 1200.0 { 0.6 } else { 0.25 }))
            .collect();
        let (x, _) = sing(&line, 0.06, FS);
        let a = analyse(&x, FS);
        assert_eq!(detect_key(&a.notes), (0, false));
        // A minor: the same notes, A held.
        let steps = [
            900.0, 1100.0, 1200.0, 1400.0, 1600.0, 1700.0, 1900.0, 2100.0, 1600.0, 900.0,
        ];
        let line: Vec<Sung> = steps
            .iter()
            .map(|&c| {
                n(
                    5700.0 + c - 900.0,
                    if c == 900.0 || c == 2100.0 { 0.6 } else { 0.25 },
                )
            })
            .collect();
        let (x, _) = sing(&line, 0.06, FS);
        assert_eq!(detect_key(&analyse(&x, FS).notes), (9, true));
    }

    #[test]
    fn timing_and_length_move_and_stretch_a_note() {
        let (x, truth) = line();
        let a = analyse(&x, FS);
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[1].offset = 0.03 * FS;
        edits[1].stretch = 1.4;
        let y = render(&x, &a, &edits);
        let b = analyse(&y, FS);
        let n = b
            .notes
            .iter()
            .min_by(|p, q| {
                (p.cents - truth[1].2)
                    .abs()
                    .total_cmp(&(q.cents - truth[1].2).abs())
            })
            .expect("the note");
        let (s, e, c) = truth[1];
        assert!((n.cents - c).abs() < 5.0);
        assert!(
            (n.start as f64 - (s as f64 + 0.03 * FS)).abs() < 0.02 * FS,
            "start {} vs {}",
            n.start,
            s as f64 + 0.03 * FS
        );
        let want = (e - s) as f64 * 1.4;
        assert!(
            ((n.end - n.start) as f64 / want - 1.0).abs() < 0.12,
            "length {} vs {want}",
            n.end - n.start
        );
    }

    #[test]
    fn formant_and_level_edits() {
        let (x, truth) = line();
        let a = analyse(&x, FS);
        let (s, e, _) = truth[2];
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[2].formant_semitones = 3.0;
        let y = render(&x, &a, &edits);
        // The formants move up (the centroid with them, held back by the harmonics that stay).
        let (was, now) = (
            centroid(&x[s + 4800..e - 4800]),
            centroid(&y[s + 4800..e - 4800]),
        );
        assert!(now > was, "centroid {was:.0} → {now:.0} Hz");
        // In order from −6 to +6 semitones, ±6 by more than 10 % (the synthetic voice's
        // resonators against its harmonics make single steps uneven; a real vocal moves −15,
        // −10, +13, +31 %: examples/melody_quality).
        let at = |f: f64| {
            let mut ed = vec![NoteEdit::default(); a.notes.len()];
            ed[2].formant_semitones = f;
            centroid(&render(&x, &a, &ed)[s + 4800..e - 4800])
        };
        let c: Vec<f64> = [-6.0, -3.0, 0.0, 3.0, 6.0].into_iter().map(at).collect();
        assert!(c.windows(2).all(|w| w[1] > w[0]), "{c:?}");
        assert!(c[0] / was < 0.9 && c[4] / was > 1.1, "{c:?}");
        let ((was, _), (got, _)) = (spread(&x, s, e), spread(&y, s, e));
        assert!(
            (got - was).abs() < 3.0,
            "the pitch stays: {got:.1} vs {was:.1}"
        );
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[2].gain_db = -6.0;
        let y = render(&x, &a, &edits);
        let rms = |v: &[f32]| {
            (v.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
        };
        let d = 20.0 * (rms(&y[s + 4800..e - 4800]) / rms(&x[s + 4800..e - 4800])).log10();
        assert!((d + 6.0).abs() < 0.3, "{d:.2} dB");
    }

    #[test]
    fn a_range_renders_what_the_whole_does_there() {
        let (x, _) = line();
        let a = analyse(&x, FS);
        for i in 1..a.notes.len() {
            let mut edits = vec![NoteEdit::default(); a.notes.len()];
            edits[i].shift_cents = if i % 2 == 0 { -150.0 } else { 150.0 };
            edits[i].drift = 0.5;
            edits[i].formant_semitones = -3.0;
            let whole = render(&x, &a, &edits);
            let r = affected(&a, i, x.len());
            let part = render_range(&x, &a, &edits, r.clone());
            // From a sync point the same grains: the same, sample for sample.
            let worst = part
                .iter()
                .zip(&whole[r.clone()])
                .map(|(p, w)| (p - w).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 1e-4, "{worst}");
            // Outside the affected range nothing changed.
            assert_eq!(&whole[..r.start], &x[..r.start]);
            assert_eq!(&whole[r.end..x.len()], &x[r.end..]);
        }
    }

    #[test]
    fn edited_notes_meet_the_input_without_clicks() {
        let (x, _) = line();
        let a = analyse(&x, FS);
        let mut edits = vec![NoteEdit::default(); a.notes.len()];
        edits[1].shift_cents = -200.0;
        edits[3].gain_db = 4.0;
        let y = render(&x, &a, &edits);
        let d2 = |v: &[f32]| {
            v.windows(3)
                .map(|w| (w[2] - 2.0 * w[1] + w[0]).abs())
                .fold(0.0f32, f32::max)
        };
        assert!(d2(&y) < 2.5 * d2(&x), "{} vs {}", d2(&y), d2(&x));
    }

    #[test]
    fn an_edit_that_moves_nothing_gives_the_input_back_consonants_and_onsets_included() {
        // Every note through the resynthesis (a level edit of a millionth of a dB): the grains
        // must land where they came from. A hole at each onset after a consonant (the jump to the
        // first mark skipped), grains a fraction of a sample off, and the last period repeated
        // past a stretch's last mark all showed here (2026-12-19, user: "often makes weird
        // distortions"; on a real voice 3 % of 10 ms frames were within 10 dB of the input).
        let (x, _) = line();
        let a = analyse(&x, FS);
        let e = NoteEdit { gain_db: 1e-6, ..NoteEdit::default() };
        let y = render(&x, &a, &vec![e; a.notes.len()]);
        let w = (0.01 * FS) as usize;
        for k in (0..x.len() - w).step_by(w) {
            let ein: f64 = x[k..k + w].iter().map(|v| f64::from(*v).powi(2)).sum();
            if ein < 1e-9 * w as f64 {
                continue;
            }
            let er: f64 = x[k..k + w].iter().zip(&y[k..k + w]).map(|(p, q)| f64::from(p - q).powi(2)).sum();
            let db = 10.0 * (er / ein).log10();
            assert!(db < -40.0, "{db:.1} dB of difference at {:.3} s", k as f64 / FS);
        }
    }

    /// The spectral centroid between 200 Hz and 4 kHz, Hz: where the formants put the energy.
    fn centroid(v: &[f32]) -> f64 {
        let n = 16_384.min(v.len().next_power_of_two() / 2);
        let mut an = crate::analyzer::Analyzer::new(n);
        let mut p = vec![0.0f32; an.bins()];
        an.analyze_power(&v[..n], &mut p);
        let bin = FS / n as f64;
        let (mut num, mut den) = (0.0, 0.0);
        for (k, v) in p.iter().enumerate() {
            let f = k as f64 * bin;
            if (200.0..4000.0).contains(&f) {
                num += f * f64::from(*v);
                den += f64::from(*v);
            }
        }
        num / den
    }
}
