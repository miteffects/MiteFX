//! A drum's track cut to its own hits (`mite_dsp::strikes`): what was found, what the user makes of
//! it, and the gain it comes to. Everything is in seconds of the song, so it holds at any rate.

use mite_dsp::strikes::{Curve, Dip, Heard, Stretch};
use serde::{Deserialize, Serialize};

use crate::follow::Seg;

/// How far the KEEP dial moves the line, dB; LENGTH, times; DIPS, times.
pub const KEEP_DB: f32 = 24.0;
pub const LENGTH: (f32, f32) = (0.25, 4.0);
pub const DIPS_MOST: f32 = 2.0;
/// BLEED at this, dB, is silence. Kick and snare sound too often for that: hats and room would
/// come and go with every hit. They begin at [`OFTEN_DB`], and off.
pub const SILENT_DB: f32 = -60.0;
pub const OFTEN_DB: f32 = -10.0;
/// Nobody plays more hits in a song; a file may say it.
const MOST: usize = 20_000;
/// A hit found again is the same one within this, s.
const SAME_S: f64 = 0.03;
/// Where what was read ends, the track opens over this, s.
const EDGE_S: f64 = 0.01;
/// Before and after an item its gain comes and goes over this, s, where another one sounds.
const JOIN_S: f64 = 0.003;

/// One hit the drum may have been struck at.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hit {
    pub at: f64,
    /// It holds this long, then fades this long, s.
    pub hold: f32,
    pub fade: f32,
    /// Over the line by this, dB.
    pub over: f32,
    /// Kept or left out by the user's hand.
    pub hand: Option<bool>,
}

/// Something landing in the ring: how far down to its level, dB, every
/// `mite_dsp::strikes::DIP_STEP_S`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Under {
    pub at: f64,
    pub db: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cut {
    pub on: bool,
    /// The dials: the line's move, dB (up: more is kept); the lengths, times; the dips, times.
    pub keep: f32,
    pub length: f32,
    pub dips: f32,
    /// What is left between the hits, dB.
    pub bleed: f32,
    /// The stretch of the song that was read; outside it nothing is cut.
    pub from: f64,
    pub to: f64,
    pub hits: Vec<Hit>,
    pub under: Vec<Under>,
}

impl Default for Cut {
    fn default() -> Self {
        Self { on: true, keep: 0.0, length: 1.0, dips: 1.0, bleed: SILENT_DB, from: 0.0, to: 0.0, hits: Vec::new(), under: Vec::new() }
    }
}

fn round(v: f64, steps: f64) -> f64 {
    (v * steps).round() / steps
}

impl Cut {
    /// What a file may say and we may not.
    pub fn checked(mut self) -> Self {
        let within = |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
        self.keep = within(self.keep, -KEEP_DB, KEEP_DB, 0.0);
        self.length = within(self.length, LENGTH.0, LENGTH.1, 1.0);
        self.dips = within(self.dips, 0.0, DIPS_MOST, 1.0);
        self.bleed = within(self.bleed, SILENT_DB, 0.0, SILENT_DB);
        let time = |t: f64| t.is_finite() && (0.0..1e6).contains(&t);
        if !time(self.from) || !time(self.to) {
            (self.from, self.to) = (0.0, 0.0);
        }
        self.hits.retain(|h| time(h.at) && h.over.is_finite());
        self.under.retain(|u| time(u.at) && u.db.len() <= 256);
        self.hits.truncate(MOST);
        self.under.truncate(MOST);
        for h in &mut self.hits {
            (h.hold, h.fade) = (within(h.hold, 0.0, 10.0, 0.2), within(h.fade, 0.0, 10.0, 0.2));
        }
        self.under.iter_mut().flat_map(|u| &mut u.db).for_each(|v| *v = within(*v, -60.0, 0.0, 0.0));
        self.hits.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.under.sort_by(|a, b| a.at.total_cmp(&b.at));
        self
    }

    /// The track was read and has a hit to go by. (A tom nobody struck is left as it is: better
    /// bleed than a tom the ears missed altogether.)
    pub fn ready(&self) -> bool {
        self.to > self.from && !self.hits.is_empty()
    }

    /// The mic is on another drum now, or on none: what was found is not its own. The dials stay.
    pub fn forget(&mut self) {
        *self = Self { on: true, keep: self.keep, length: self.length, dips: self.dips, bleed: self.bleed, ..Self::default() };
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn acts(&self) -> bool {
        self.on && self.ready()
    }

    pub fn kept(&self, h: &Hit) -> bool {
        h.hand.unwrap_or(h.over + self.keep > 0.0)
    }

    /// Near the line, and nobody has said.
    pub fn unsure(&self, h: &Hit) -> bool {
        h.hand.is_none() && (h.over + self.keep).abs() < 3.0
    }

    /// Takes what was heard on `x` (a mic on `drum`), which starts `from` samples into the song;
    /// what the user said of a hit stays, and so do the dials. `rare`: a tom.
    pub fn found(&mut self, heard: &Heard, x: &[f32], drum: usize, rare: bool, from: i64, rate: f32) {
        // (Found for the first time: until then its switch does nothing, so nobody asked yet. A dial
        // may have been turned.)
        if !rare && self.to <= self.from {
            self.on = false;
            if self.bleed <= SILENT_DB {
                self.bleed = OFTEN_DB;
            }
        }
        let song = |n: usize| round((from + n as i64) as f64 / f64::from(rate), 1e5);
        let mut open = Vec::new();
        let hits: Vec<Hit> = heard.strikes.iter().filter(|s| s.drum == drum).map(|s| {
            let l = heard.stretch(drum, s.at);
            // (As far as the longest LENGTH: what lands there is known before it is asked for.)
            open.push((l.at, l.at + ((l.closed - l.at) as f32 * LENGTH.1) as usize));
            let s_of = |n: usize| round(n as f64 / f64::from(rate), 1e4) as f32;
            let at = song(s.at);
            let hand = self.hits.iter().filter(|h| h.hand.is_some()).min_by(|a, b| (a.at - at).abs().total_cmp(&(b.at - at).abs())).filter(|h| (h.at - at).abs() < SAME_S).and_then(|h| h.hand);
            Hit { at, hold: s_of(l.until - l.at), fade: s_of(l.closed - l.until), over: round(f64::from(s.over_db), 10.0) as f32, hand }
        }).collect();
        // (In a kick's or a snare's short ring nothing is turned down.)
        if !rare {
            open.clear();
        }
        self.under = heard.dips(x, &open).into_iter().map(|d| Under { at: song(d.at), db: d.db.iter().map(|v| round(f64::from(*v), 10.0) as f32).collect() }).collect();
        self.hits = hits;
        (self.from, self.to) = (song(0).max(0.0), song(x.len()).max(0.0));
    }

    /// [`Self::gain`], with the items gone where `segs` say; `None`: they are where they were.
    pub fn gain_along(&self, rate: f32, segs: Option<&[Seg]>) -> Option<SongGain> {
        let mut g = self.gain(rate)?;
        g.places = segs.map(|s| Places::new(s, &g, rate));
        Some(g)
    }

    /// The hits where they are now, each with its number; one that was copied more than once.
    pub fn placed(&self, segs: Option<&[Seg]>) -> Vec<(f64, usize)> {
        let hits = || self.hits.iter().enumerate();
        let Some(segs) = segs else { return hits().map(|(k, h)| (h.at, k)).collect() };
        let mut out: Vec<(f64, usize)> = segs.iter().filter(|s| s.was.is_some()).flat_map(|s| {
            let from = self.hits.partition_point(|h| h.at < s.was.unwrap_or(0.0) - 0.02);
            hits().skip(from).take_while(|(_, h)| s.was_at(s.to).is_some_and(|w| h.at < w)).filter_map(|(k, h)| s.now_at(h.at).map(|t| (t, k)))
        }).collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Takes the hits along to where they are now: what was said of them is asked for there.
    pub fn go_along(&mut self, segs: Option<&[Seg]>) {
        if segs.is_some() {
            self.hits = self.placed(segs).into_iter().take(MOST).map(|(at, k)| Hit { at, ..self.hits[k] }).collect();
        }
    }

    /// The gain it comes to at `rate`; `None`: the track passes as it is.
    pub fn gain(&self, rate: f32) -> Option<SongGain> {
        if !self.acts() {
            return None;
        }
        let r = f64::from(rate);
        let n = |t: f64| (t * r).round().max(0.0) as usize;
        let hits: Vec<Stretch> = self.hits.iter().filter(|h| self.kept(h)).map(|h| {
            let (hold, fade) = (f64::from(h.hold * self.length), f64::from(h.fade * self.length));
            Stretch { at: n(h.at), until: n(h.at + hold), closed: n(h.at + hold + fade) }
        }).collect();
        let under: Vec<Dip> = self.under.iter().map(|u| Dip { at: n(u.at), db: u.db.clone() }).collect();
        let floor = if self.bleed <= SILENT_DB { 0.0 } else { 10f32.powf(self.bleed / 20.0) };
        Some(SongGain { floor, curve: Curve::new(&hits, &under, self.dips, rate), from: n(self.from) as i64, to: n(self.to) as i64, edge: ((EDGE_S * r) as i64).max(1), places: None })
    }
}

/// The gain over the song, 1 where the song was not read.
#[derive(Debug, Clone, PartialEq)]
pub struct SongGain {
    curve: Curve,
    floor: f32,
    from: i64,
    to: i64,
    edge: i64,
    places: Option<Places>,
}

/// A stretch of the song in samples: where it was, how fast it goes through that, and the gain at
/// its two ends.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    from: i64,
    to: i64,
    was: Option<f64>,
    slope: f64,
    ends: (f32, f32),
}

/// Where the items are now, in order.
#[derive(Debug, Clone, PartialEq)]
struct Places {
    all: Vec<Place>,
    /// The latest end so far.
    ends: Vec<i64>,
    join: i64,
}

impl Places {
    fn new(segs: &[Seg], gain: &SongGain, rate: f32) -> Self {
        let r = f64::from(rate);
        let mut all: Vec<Place> = segs.iter().map(|s| {
            let (from, to) = ((s.from * r).round() as i64, (s.to * r).round() as i64);
            // (At one speed, whole samples stay whole.)
            let was = s.was.map(|w| if (s.slope - 1.0).abs() < 1e-9 { (w * r - (s.from * r - from as f64)).round() } else { w * r });
            Place { from, to, was, slope: s.slope, ends: (1.0, 1.0) }
        }).filter(|p| p.to > p.from).collect();
        for p in &mut all {
            p.ends = (gain.of_place(p, p.from), gain.of_place(p, p.to - 1));
        }
        let mut last = i64::MIN;
        let ends = all.iter().map(|p| { last = last.max(p.to); last }).collect();
        Self { all, ends, join: ((JOIN_S * r) as i64).max(1) }
    }
}

impl SongGain {
    /// The gain at song samples `from..from + out.len()`, the items as they are now: what is new
    /// passes, and so does what comes where no item is. Allocation-free.
    pub fn fill(&self, from: i64, out: &mut [f32]) {
        const PART: usize = 64;
        let Some(places) = &self.places else { return self.fill_as_read(from, out) };
        for (k, out) in out.chunks_mut(PART).enumerate() {
            let from = from.saturating_add((k * PART) as i64);
            let to = from.saturating_add(out.len() as i64);
            let mut on_item = [false; PART];
            out.fill(0.0);
            let near = places.all.partition_point(|p| p.from < to.saturating_add(places.join));
            for k in (0..near).rev() {
                if places.ends[k] <= from.saturating_sub(places.join) {
                    break;
                }
                let p = &places.all[k];
                let mut its = [1.0f32; PART];
                if let (Some(was), true) = (p.was, p.from < to && p.to > from) {
                    if p.slope == 1.0 {
                        self.fill_as_read(was as i64 + (from - p.from), &mut its[..out.len()]);
                    } else {
                        its.iter_mut().zip(from..to).for_each(|(g, n)| *g = self.of_place(p, n));
                    }
                }
                for (i, n) in (from..to).enumerate() {
                    let g = if n < p.from {
                        p.ends.0 * (1.0 - (p.from - n) as f32 / places.join as f32).max(0.0)
                    } else if n >= p.to {
                        p.ends.1 * (1.0 - (n - p.to + 1) as f32 / places.join as f32).max(0.0)
                    } else {
                        on_item[i] = true;
                        its[i]
                    };
                    out[i] = out[i].max(g);
                }
            }
            out.iter_mut().zip(&on_item).filter(|(_, on)| !**on).for_each(|(g, _)| *g = 1.0);
        }
    }

    fn of_place(&self, p: &Place, n: i64) -> f32 {
        let Some(was) = p.was else { return 1.0 };
        let mut g = [1.0];
        self.fill_as_read((was + (n - p.from) as f64 * p.slope).round() as i64, &mut g);
        g[0]
    }

    /// The gain at song samples `from..from + out.len()` as the song was read.
    fn fill_as_read(&self, from: i64, out: &mut [f32]) {
        self.curve.fill(from, out);
        out.iter_mut().for_each(|g| *g = self.floor + (1.0 - self.floor) * *g);
        let last = from.saturating_add(out.len() as i64);
        if from >= self.from + self.edge && last <= self.to - self.edge {
            return;
        }
        for (i, g) in out.iter_mut().enumerate() {
            let n = from.saturating_add(i as i64);
            let inside = (n.saturating_sub(self.from)).min(self.to.saturating_sub(n)).clamp(0, self.edge);
            *g = g.max(1.0 - inside as f32 / self.edge as f32);
        }
    }
}
