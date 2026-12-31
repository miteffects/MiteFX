//! The Drums page: every drum's whole track, lit where it sounds, dim where it is cut. A drum of
//! several mics is one lane (its first mic's), and they are cut as one.
//!
//! - **A mark on top** is a hit: filled, it sounds; hollow, it is left out; amber, it is near the
//!   line. A click on it (or under it) turns it over.
//! - **KEEP** moves the line (the hits go one by one, the least likely first), **LENGTH** how long
//!   each sounds, **BLEED** what is left between them, **DIPS** how far another drum landing in a
//!   tom's ring is turned down. All of them while the song plays.
//! - The wheel zooms, a drag moves along the song.
//!
//! Levels are drawn in dB: bleed 30 dB under a hit is what the page is about.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_ui::kurbo::{Affine, BezPath, Circle, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::peniko::Fill;
use mite_ui::widgets::Help;
use mite_ui::widgets::knob::{Knob, KnobKind};
use mite_ui::{Align, DrawCx, MouseButton, ParamHost, TextStyle, UiEvent};

use crate::cut::{Cut, DIPS_MOST, KEEP_DB, LENGTH, OFTEN_DB, SILENT_DB};
use crate::follow::Seg;
use crate::kit::{Member, Picture, PEAK_S};
use crate::roles::Is;

const fn dial(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32, default: f32, scale: ParamScale, wheel: f32) -> ParamSpec {
    ParamSpec { id, name, unit, min, max, default, scale, smoothing_ms: 0.0, decimals: 0, wheel_step: wheel, wheel_step_fine: wheel * 0.2, display: ParamDisplay::Number }
}

const DIALS: [ParamSpec; 4] = [
    dial("keep", "Keep", "dB", -KEEP_DB, KEEP_DB, 0.0, ParamScale::Linear, 1.0),
    dial("length", "Length", "%", 100.0 * LENGTH.0, 100.0 * LENGTH.1, 100.0, ParamScale::Log, 5.0),
    dial("bleed", "Bleed", "dB", SILENT_DB, 0.0, SILENT_DB, ParamScale::Linear, 1.0),
    dial("dips", "Dips", "%", 0.0, 100.0 * DIPS_MOST, 100.0, ParamScale::Linear, 5.0),
];
const LABELS: [&str; 4] = ["KEEP", "LENGTH", "BLEED", "DIPS"];
/// The lanes; the dials stand right of them.
pub const X0: f64 = 150.0;
pub const X1: f64 = 876.0;
const LANE_MAX: f64 = 172.0;
/// The lowest level drawn, dB under the track's loudest.
const RANGE_DB: f32 = 54.0;
/// The longest song drawn, s.
const LONGEST_S: f64 = 4.0 * 3600.0;
/// The closest look, s across.
const CLOSEST_S: f64 = 0.25;
/// Marks of what is left out crowd a long view: only from this near on, s across.
const MARKS_S: f64 = 40.0;
/// Marks closer than this on the whole are a line, not marks: only what asks for a look is shown.
const MARK_PX: f64 = 9.0;
const REACH_PX: f64 = 8.0;

/// One drum's cut as the dials see it.
struct Dials<'a> {
    me: &'a Arc<Member>,
    mics: &'a [Arc<Member>],
    tom: bool,
}

fn spec(id: &str) -> &'static ParamSpec {
    DIALS.iter().find(|s| s.id == id).unwrap_or(&DIALS[0])
}

impl ParamHost for Dials<'_> {
    fn normalized(&self, id: &str) -> f32 {
        let cut = self.mics[0].mic().cut;
        spec(id).normalize(match id { "keep" => cut.keep, "length" => 100.0 * cut.length, "bleed" => cut.bleed, _ => 100.0 * cut.dips })
    }
    fn plain(&self, id: &str, normalized: f32) -> f32 {
        spec(id).denormalize(normalized)
    }
    fn normalize(&self, id: &str, plain: f32) -> f32 {
        spec(id).normalize(plain)
    }
    fn default_normalized(&self, id: &str) -> f32 {
        spec(id).normalize(if id == "bleed" && !self.tom { OFTEN_DB } else { spec(id).default })
    }
    fn begin_gesture(&self, _: &str) {
        self.me.kit.mark(self.me);
    }
    fn set_normalized(&self, id: &str, normalized: f32) {
        let v = spec(id).denormalize(normalized.clamp(0.0, 1.0));
        for m in self.mics {
            m.set(|m| match id { "keep" => m.cut.keep = v, "length" => m.cut.length = v / 100.0, "bleed" => m.cut.bleed = v, _ => m.cut.dips = v / 100.0 });
        }
    }
    fn end_gesture(&self, _: &str) {}
}

/// A lane's paths around y = 0, as long as the view, the height and the cut stay.
struct Drawn {
    view: (f64, f64),
    height: f64,
    whole: BezPath,
    sounds: BezPath,
}

struct Lane {
    mics: Vec<Arc<Member>>,
    tom: bool,
    name: String,
    drum: String,
    cut: Cut,
    picture: Arc<Picture>,
    /// Where its items went since they were read.
    segs: Option<Vec<Seg>>,
    /// The hits where they are now, in order: when, and which.
    hits: Vec<(f64, usize)>,
    /// From here on, s, every [`PEAK_S`]: the peaks (none: not known) and the gain, as it is now.
    from: f64,
    peaks: Vec<f32>,
    gain: Vec<f32>,
    loudest: f32,
    /// (DIPS is for toms.)
    dials: Vec<Knob>,
    drawn: RefCell<Option<Drawn>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hot {
    None,
    Switch(usize),
    /// Of a lane, one of [`Lane::hits`].
    Hit(usize, usize),
    Lane,
    Dial(usize),
}

struct Pan {
    x: f64,
    moved: bool,
}

/// The page, in `area`.
pub struct Drums {
    me: Arc<Member>,
    area: Rect,
    x: (f64, f64),
    lanes: Vec<Lane>,
    /// The song's stretch there is, and the one shown, s.
    song: (f64, f64),
    view: (f64, f64),
    hot: Hot,
    pan: Option<Pan>,
    /// Where the playhead was last looked at.
    at: f64,
}

/// The peaks where their items are now: `n` from `from` s on.
fn moved(picture: &Picture, segs: &[Seg], from: f64, n: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; n];
    for s in segs.iter().filter(|s| s.was.is_some()) {
        let (a, b) = (((s.from - from) / PEAK_S).ceil().max(0.0) as usize, (((s.to - from) / PEAK_S) as usize).min(n));
        for (k, o) in out.iter_mut().enumerate().take(b).skip(a) {
            let was = |k: usize| s.was_at(from + k as f64 * PEAK_S).map_or(0, |w| ((w - picture.from) / PEAK_S).round().max(0.0) as usize);
            // (Every peak it goes through, at more than its old speed.)
            let (x, y) = (was(k), was(k + 1));
            *o = picture.peaks.get(x..y.max(x + 1).min(picture.peaks.len())).unwrap_or_default().iter().copied().fold(*o, f32::max);
        }
    }
    out
}

fn clock(t: f64, step: f64) -> String {
    let t = t.max(0.0);
    let (m, s) = ((t / 60.0).floor(), t % 60.0);
    if step < 0.1 { format!("{m:.0}:{s:05.2}") } else if step < 1.0 { format!("{m:.0}:{s:04.1}") } else { format!("{m:.0}:{s:02.0}") }
}

impl Drums {
    pub fn new(me: Arc<Member>, area: Rect) -> Self {
        Self { me, area, x: (X0, X1), lanes: Vec::new(), song: (0.0, 0.0), view: (0.0, 0.0), hot: Hot::None, pan: None, at: f64::NAN }
    }

    /// The kit changed.
    pub fn refresh(&mut self, mics: &[(Arc<Member>, Is)]) {
        let mut old = std::mem::take(&mut self.lanes);
        let mut kit: Vec<(&Is, Vec<Arc<Member>>)> = Vec::new();
        for (member, is) in mics.iter().filter(|(_, is)| is.is_drum()) {
            match kit.iter_mut().find(|(d, _)| *d == is) {
                Some((_, mics)) => mics.push(member.clone()),
                None => kit.push((is, vec![member.clone()])),
            }
        }
        for (is, mut members) in kit {
            // (A mic with nothing on its track says nothing of its drum.)
            members.sort_by_key(|m| !m.mic().cut.ready());
            let member = &members[0];
            let (cut, picture, segs) = (member.mic().cut, member.picture(), member.segs());
            let kept = old.iter().position(|l| l.drum == is.label()).map(|i| old.swap_remove(i));
            let mut lane = kept.unwrap_or_else(|| Lane {
                mics: Vec::new(), tom: is.is_tom(), name: String::new(), drum: String::new(), cut: Cut::default(), picture: Arc::default(), segs: None, hits: Vec::new(), from: 0.0, peaks: Vec::new(), gain: Vec::new(), loudest: 0.0,
                dials: (0..if is.is_tom() { 4 } else { 3 }).map(|k| Knob::new(DIALS[k], LABELS[k], if k == 0 { KnobKind::Bipolar } else { KnobKind::Unipolar }, Point::ZERO, 46.0)).collect(),
                drawn: RefCell::new(None),
            });
            // (A drum of one mic goes by its track's name.)
            lane.name = if members.len() == 1 { member.name() } else { is.label().to_owned() };
            is.label().clone_into(&mut lane.drum);
            if lane.cut != cut || !Arc::ptr_eq(&lane.picture, &picture) || lane.segs != segs || lane.gain.is_empty() {
                // (A saved project knows its hits, not its waveforms: the hits stand for them.)
                let (from, n) = match &segs {
                    Some(s) => {
                        let (a, b) = (s.first().map_or(0.0, |s| s.from), s.iter().map(|s| s.to).fold(0.0, f64::max));
                        (a, ((b - a).clamp(0.0, LONGEST_S) / PEAK_S) as usize)
                    }
                    None if picture.peaks.is_empty() => (cut.from, ((cut.to - cut.from) / PEAK_S) as usize),
                    None => (picture.from, picture.peaks.len()),
                };
                (lane.from, lane.gain) = (from, vec![1.0; n]);
                if let Some(g) = cut.gain_along((1.0 / PEAK_S) as f32, segs.as_deref()) {
                    g.fill((from / PEAK_S).round() as i64, &mut lane.gain);
                }
                lane.peaks = match &segs {
                    Some(s) if !picture.peaks.is_empty() => moved(&picture, s, from, n),
                    _ => picture.peaks.clone(),
                };
                lane.hits = cut.placed(segs.as_deref());
                lane.loudest = picture.peaks.iter().copied().fold(0.0, f32::max);
                (lane.cut, lane.picture, lane.segs) = (cut, picture, segs);
                *lane.drawn.borrow_mut() = None;
            }
            lane.mics = members;
            self.lanes.push(lane);
        }
        let ready = || self.lanes.iter().filter(|l| l.cut.to > l.cut.from && !l.gain.is_empty());
        let song = (ready().map(|l| l.from).fold(f64::MAX, f64::min), ready().map(|l| l.from + l.gain.len() as f64 * PEAK_S).fold(0.0, f64::max));
        let song = if song.1 > song.0 { song } else { (0.0, 0.0) };
        if song != self.song {
            // (An item moved at the song's end does not take the user from where they look.)
            let whole = self.view == self.song || self.song.1 <= self.song.0;
            self.song = song;
            if whole || song.1 <= song.0 {
                self.view = song;
            } else {
                self.move_view(self.view.0, self.view.1 - self.view.0);
            }
        }
        // (What the pointer was on may be gone.)
        if let Hot::Hit(i, _) | Hot::Switch(i) = self.hot {
            if self.lanes.get(i).is_none_or(|l| matches!(self.hot, Hot::Hit(_, k) if k >= l.hits.len())) {
                self.hot = Hot::None;
            }
        }
        let rects: Vec<Rect> = (0..self.lanes.len()).map(|i| self.lane(i)).collect();
        for (lane, r) in self.lanes.iter_mut().zip(rects) {
            for (k, d) in lane.dials.iter_mut().enumerate() {
                d.center = Point::new(self.x.1 + 33.0 + 53.0 * k as f64, r.center().y - 7.0);
            }
        }
    }

    fn lane(&self, i: usize) -> Rect {
        let h = (self.area.height() / self.lanes.len().max(1) as f64).min(LANE_MAX);
        let y = self.area.y0 + i as f64 * h;
        Rect::new(self.area.x0, y, self.area.x1, y + h)
    }

    fn switch(r: Rect) -> Rect {
        Rect::new(14.0, r.center().y + 8.0, 74.0, r.center().y + 34.0)
    }

    fn per_px(&self) -> f64 {
        (self.view.1 - self.view.0) / (self.x.1 - self.x.0)
    }

    fn x_of(&self, t: f64) -> f64 {
        self.x.0 + (t - self.view.0) / self.per_px().max(1e-9)
    }

    /// Which of the lane's [`Lane::hits`] have a mark in this view.
    fn marks(&self, lane: &Lane) -> Vec<usize> {
        let (cut, near) = (&lane.cut, self.view.1 - self.view.0 < MARKS_S);
        let of = |k: usize| &cut.hits[lane.hits[k].1];
        let seen: Vec<usize> = (0..lane.hits.len()).filter(|k| (self.view.0..=self.view.1).contains(&lane.hits[*k].0)).collect();
        let kept = seen.iter().filter(|k| cut.kept(of(**k))).count();
        let crowded = kept as f64 * MARK_PX > self.x.1 - self.x.0;
        seen.into_iter().filter(|k| {
            let h = of(*k);
            cut.unsure(h) || h.hand.is_some() || near || !crowded && cut.kept(h)
        }).collect()
    }

    /// The middle of lane `i`'s mark of its hit `k` (tests and tools).
    pub fn mark_point(&self, i: usize, k: usize) -> Point {
        Point::new(self.x_of(self.lanes[i].hits[k].0), self.lane(i).y0 + 11.0)
    }

    /// Lane `i`'s switch and its dials (tests and tools).
    pub fn control_points(&self, i: usize) -> Vec<Point> {
        std::iter::once(Self::switch(self.lane(i)).center()).chain(self.lanes[i].dials.iter().map(|d| d.center)).collect()
    }

    /// Where lane `i`'s hits are now, s (tests and tools).
    pub fn hit_times(&self, i: usize) -> Vec<f64> {
        self.lanes[i].hits.iter().map(|h| h.0).collect()
    }

    pub fn span(&self) -> (f64, f64) {
        self.view
    }

    fn hot_at(&self, p: Point) -> Hot {
        for (i, lane) in self.lanes.iter().enumerate() {
            let r = self.lane(i);
            if !r.contains(p) {
                continue;
            }
            if Self::switch(r).contains(p) {
                return Hot::Switch(i);
            }
            if let Some(k) = lane.dials.iter().position(|d| d.bounds().contains(p)) {
                return Hot::Dial(k);
            }
            if (self.x.0..self.x.1).contains(&p.x) && lane.cut.ready() {
                let near = self.marks(lane).into_iter().map(|k| (k, (self.x_of(lane.hits[k].0) - p.x).abs())).min_by(|a, b| a.1.total_cmp(&b.1));
                return match near {
                    Some((k, d)) if d <= REACH_PX => Hot::Hit(i, k),
                    _ => Hot::Lane,
                };
            }
        }
        Hot::None
    }

    fn move_view(&mut self, from: f64, span: f64) {
        let whole = self.song.1 - self.song.0;
        let span = span.clamp(CLOSEST_S.min(whole), whole);
        // (Not `clamp`: of the whole song, `end - (end - start)` may round to just before `start`,
        // and it panics on that.)
        let from = from.min(self.song.1 - span).max(self.song.0);
        self.view = (from, from + span);
    }

    /// Turns a hit over, on every mic of its drum.
    fn turn(&self, i: usize, k: usize) {
        let lane = &self.lanes[i];
        let hit = lane.cut.hits[lane.hits[k].1];
        let keep = !lane.cut.kept(&hit);
        self.me.kit.mark(&self.me);
        for m in &lane.mics {
            m.set(|m| {
                let line = m.cut.keep;
                for h in m.cut.hits.iter_mut().filter(|h| (h.at - hit.at).abs() < 0.02) {
                    // (Back to what the ears say: nothing said by hand.)
                    h.hand = (keep != (h.over + line > 0.0)).then_some(keep);
                }
            });
        }
    }

    /// Where the song plays; whether that asks for a new picture.
    pub fn tick(&mut self) -> bool {
        let at = f64::from_bits(self.me.playing_at.load(Ordering::Relaxed));
        let was = std::mem::replace(&mut self.at, at);
        // Played over the right edge: the next page.
        let span = self.view.1 - self.view.0;
        if at >= self.view.1 && was < self.view.1 && was >= self.view.0 && self.pan.is_none() {
            self.move_view(self.view.1, span);
            return true;
        }
        at.to_bits() != was.to_bits() && (at.is_nan() != was.is_nan() || ((at - was) / self.per_px().max(1e-9)).abs() > 0.25)
    }

    fn paths(&self, lane: &Lane, height: f64) -> [BezPath; 2] {
        let from = lane.from;
        let half = 0.5 * height - 24.0;
        let y = |v: f32| {
            let db = 20.0 * (v / lane.loudest.max(1e-9)).max(1e-9).log10();
            half * f64::from((1.0 + db / RANGE_DB).clamp(0.0, 1.0))
        };
        let peaks = &lane.peaks;
        let n = (self.x.1 - self.x.0) as usize;
        let mut tops = [Vec::with_capacity(n + 1), Vec::with_capacity(n + 1)];
        for px in 0..=n {
            let t = self.view.0 + px as f64 * self.per_px() - from;
            let a = (t / PEAK_S).max(0.0) as usize;
            let b = (((t + self.per_px()) / PEAK_S).max(0.0) as usize).max(a + 1).min(lane.gain.len());
            let (mut whole, mut sounds) = (0.0f32, 0.0f32);
            for i in a.min(b)..b {
                if peaks.is_empty() {
                    sounds = sounds.max(lane.gain[i]);
                } else {
                    whole = whole.max(peaks[i]);
                    sounds = sounds.max(peaks[i] * lane.gain[i]);
                }
            }
            tops[0].push(y(whole));
            tops[1].push(if peaks.is_empty() { 0.6 * half * f64::from(sounds) } else { y(sounds) });
        }
        tops.map(|v| {
            let mut p = BezPath::new();
            p.move_to((self.x.0, 0.0));
            v.iter().enumerate().for_each(|(i, h)| p.line_to((self.x.0 + i as f64, -h)));
            v.iter().enumerate().rev().for_each(|(i, h)| p.line_to((self.x.0 + i as f64, *h)));
            p.close_path();
            p
        })
    }

    pub fn draw(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        let (x0, x1) = self.x;
        if self.lanes.is_empty() {
            cx.text.draw(cx.scene, "No drums yet: put Mite Kit on their tracks", 0.5 * (x0 + x1), self.area.center().y - 8.0, TextStyle::BODY.sized(13.0), theme.text_mid, Align::Center);
            return;
        }
        // The song's time.
        if self.view.1 > self.view.0 {
            let step = [0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0].into_iter().find(|s| s / self.per_px() >= 58.0).unwrap_or(300.0);
            let mut k = (self.view.0 / step).ceil();
            while k * step <= self.view.1 {
                let x = self.x_of(k * step).round() + 0.5;
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.grid_minor, None, &Line::new((x, self.area.y0 - 5.0), (x, self.area.y1)));
                let label = clock(k * step, step);
                let half = f64::from(cx.text.measure(&label, TextStyle::LABEL.sized(9.0))) / 2.0;
                if x - half >= x0 && x + half <= x1 {
                    cx.text.draw(cx.scene, &label, x, self.area.y0 - 21.0, TextStyle::LABEL.sized(9.0), theme.text_lo, Align::Center);
                }
                k += 1.0;
            }
        }
        for (i, lane) in self.lanes.iter().enumerate() {
            self.draw_lane(cx, i, lane);
        }
        if (self.view.0..self.view.1).contains(&self.at) {
            let x = self.x_of(self.at);
            cx.scene.stroke(&Stroke::new(1.5), Affine::IDENTITY, theme.text_strong, None, &Line::new((x, self.area.y0), (x, self.lane(self.lanes.len() - 1).y1)));
        }
    }

    fn draw_lane(&self, cx: &mut DrawCx<'_>, i: usize, lane: &Lane) {
        let theme = cx.theme;
        let r = self.lane(i);
        let mid = r.center().y;
        let own = lane.mics.iter().any(|m| Arc::ptr_eq(m, &self.me));
        // (A kick or a snare is off until it is found and asked for.)
        let on = lane.cut.on && (lane.tom || lane.cut.ready());
        cx.begin_clip(&Rect::new(14.0, r.y0, self.x.0 - 10.0, r.y1));
        let name = if lane.name.is_empty() { "Unnamed track" } else { &lane.name };
        cx.text.draw(cx.scene, name, 14.0, mid - 16.0, TextStyle::BODY.sized(13.0).weighted(if own { 700.0 } else { 500.0 }), if own { theme.text_strong } else { theme.text_hi }, Align::Left);
        cx.end_clip();
        let b = Self::switch(r);
        let ink = mite_ui::paint::icon_button(cx.scene, theme, b, theme.panel_control, self.hot == Hot::Switch(i), on, theme.accent);
        cx.text.draw(cx.scene, "Cut", b.center().x, b.center().y - 8.0, TextStyle::BODY.sized(12.0).weighted(700.0), ink, Align::Center);
        let dials = Dials { me: &self.me, mics: &lane.mics, tom: lane.tom };
        {
            let mut cx = DrawCx { scene: cx.scene, theme: cx.theme, text: cx.text, host: &dials, size: cx.size, fx: cx.fx };
            lane.dials.iter().for_each(|d| d.draw(&mut cx));
        }
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((0.0, r.y1), (r.x1, r.y1)));
        if !lane.cut.ready() {
            let say = if lane.cut.to > lane.cut.from { "Not struck in this song" } else if !self.me.reads_items() { "Found where the song can be read without playing it: in REAPER" } else { "Press Align: it finds this drum's hits" };
            cx.text.draw(cx.scene, say, 0.5 * (self.x.0 + self.x.1), mid - 8.0, TextStyle::BODY.sized(12.5), theme.text_mid, Align::Center);
            return;
        }
        cx.begin_clip(&Rect::new(self.x.0, r.y0, self.x.1, r.y1));
        {
            let mut drawn = lane.drawn.borrow_mut();
            if drawn.as_ref().is_none_or(|d| d.view != self.view || d.height != r.height()) {
                let [whole, sounds] = self.paths(lane, r.height());
                *drawn = Some(Drawn { view: self.view, height: r.height(), whole, sounds });
            }
            if let Some(d) = &*drawn {
                let at = Affine::translate((0.0, mid + 8.0));
                cx.scene.fill(Fill::NonZero, at, theme.text_lo.multiply_alpha(0.35), None, &d.whole);
                cx.scene.fill(Fill::NonZero, at, theme.accent.multiply_alpha(if lane.cut.on { 0.85 } else { 0.4 }), None, &d.sounds);
            }
        }
        for k in self.marks(lane) {
            let (at, h) = (lane.hits[k].0, &lane.cut.hits[lane.hits[k].1]);
            let c = Point::new(self.x_of(at), r.y0 + 11.0);
            let (kept, unsure, hot) = (lane.cut.kept(h), lane.cut.unsure(h), self.hot == Hot::Hit(i, k));
            let ink = if unsure { theme.warn } else if kept { theme.accent } else { theme.text_mid };
            if hot {
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, ink.multiply_alpha(0.8), None, &Line::new((c.x, c.y), (c.x, r.y1 - 6.0)));
            }
            let size = if hot { 5.0 } else { 3.5 };
            if kept {
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, ink, None, &Circle::new(c, size));
            } else {
                cx.scene.stroke(&Stroke::new(1.3), Affine::IDENTITY, ink, None, &Circle::new(c, size - 0.6));
            }
            if h.hand.is_some() {
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.text_strong, None, &RoundedRect::from_rect(Rect::from_center_size(c, (12.0, 12.0)), 3.0));
            }
        }
        cx.end_clip();
    }

    pub fn help(&self) -> Help {
        let say = |s: &str| Help::default().text(s);
        match self.hot {
            Hot::Switch(_) => say("Cut: only this drum's own hits sound, or the track as recorded"),
            Hot::Hit(i, k) => {
                let cut = &self.lanes[i].cut;
                let h = &cut.hits[self.lanes[i].hits[k].1];
                say(match (cut.kept(h), cut.unsure(h)) {
                    (true, false) => "A hit of this drum · click: leave it out",
                    (true, true) => "Kept, but not sure it is this drum · click: leave it out",
                    (false, true) => "Left out, but it may be this drum · click: keep it",
                    (false, false) => "Left out: another drum, or this one ringing along · click: keep it",
                })
            }
            Hot::Dial(0) => say("Keep: up, softer and less certain hits sound too; down, only the clearest · turn it while the song plays"),
            Hot::Dial(1) => say("Length: how long each hit holds and fades"),
            Hot::Dial(2) => say("Bleed: what is left between the hits · all the way down: silence · kick and snare sound more natural with some left"),
            Hot::Dial(_) => say("Dips: how far a snare landing in the tom's ring is turned down · 0 %: not at all"),
            _ => say("Lit: what sounds · dim: what is cut · click a mark to keep or leave a hit · wheel: zoom · drag: along the song"),
        }
    }

    /// A dial is turned, or the song dragged.
    pub fn is_held(&self) -> bool {
        self.pan.is_some() || self.lanes.iter().any(|l| l.dials.iter().any(|d| d.is_dragging() || d.is_typing()))
    }

    pub fn event(&mut self, event: &UiEvent) -> bool {
        let me = self.me.clone();
        let busy = self.pan.is_some();
        if !busy {
            for lane in &mut self.lanes {
                let host = Dials { me: &me, mics: &lane.mics, tom: lane.tom };
                for d in &mut lane.dials {
                    if d.event(event, &host) {
                        if let UiEvent::PointerMove { pos, .. } = *event {
                            self.hot = self.hot_at(pos);
                        }
                        return true;
                    }
                }
            }
        }
        match *event {
            UiEvent::PointerMove { pos, .. } => {
                let per_px = self.per_px();
                if let Some(p) = &mut self.pan {
                    let dx = pos.x - p.x;
                    if !p.moved && dx.abs() <= 3.0 {
                        return false;
                    }
                    p.moved = true;
                    p.x = pos.x;
                    let (a, b) = self.view;
                    self.move_view(a - dx * per_px, b - a);
                    return true;
                }
                let hot = self.hot_at(pos);
                std::mem::replace(&mut self.hot, hot) != hot
            }
            UiEvent::PointerLeft => std::mem::replace(&mut self.hot, Hot::None) != Hot::None,
            UiEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                self.hot = self.hot_at(pos);
                match self.hot {
                    Hot::Switch(i) => {
                        let lane = &self.lanes[i];
                        if lane.tom || lane.cut.ready() {
                            self.me.kit.mark(&self.me);
                            lane.mics.iter().for_each(|m| m.set(|m| m.cut.on = !lane.cut.on));
                        }
                    }
                    Hot::Hit(..) | Hot::Lane => self.pan = Some(Pan { x: pos.x, moved: false }),
                    _ => return false,
                }
                true
            }
            UiEvent::PointerUp { pos, .. } => {
                let Some(pan) = self.pan.take() else { return false };
                if let (false, Hot::Hit(i, k)) = (pan.moved, self.hot) {
                    if i < self.lanes.len() && k < self.lanes[i].hits.len() {
                        self.turn(i, k);
                    }
                }
                self.hot = self.hot_at(pos);
                true
            }
            UiEvent::Wheel { pos, lines, mods } if (self.x.0..=self.x.1).contains(&pos.x) && self.area.contains(pos) => {
                if self.pan.is_some() || self.view.1 <= self.view.0 {
                    return false;
                }
                let (a, b) = self.view;
                let span = b - a;
                if mods.shift {
                    self.move_view(a - f64::from(lines) * 0.1 * span, span);
                } else {
                    let whole = self.song.1 - self.song.0;
                    let new = (span * 0.8f64.powf(f64::from(lines))).clamp(CLOSEST_S.min(whole), whole);
                    let at = a + (pos.x - self.x.0) * self.per_px();
                    self.move_view(at - (at - a) / span * new, new);
                }
                self.hot = self.hot_at(pos);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mite_ui::Modifiers;

    /// (2026-12-31: it took REAPER down.) Wherever in the song the drums begin, the whole of it
    /// can be looked at: `end - (end - start)` is not always `start`.
    #[test]
    fn the_whole_song_can_be_looked_at_wherever_it_begins() {
        let kit: &'static crate::kit::Kit = Box::leak(Box::default());
        let mut d = Drums::new(Arc::new(Member::new(kit)), Rect::new(0.0, 74.0, 1100.0, 584.0));
        let mut rounded = 0;
        for k in 0..20_000 {
            let from = 12.730_881_701_776_67 + f64::from(k) * 0.013_773_1;
            d.song = (from, from + 180.0 + f64::from(k % 977) * 0.317_31);
            let whole = d.song.1 - d.song.0;
            rounded += usize::from(d.song.1 - whole < d.song.0);
            d.move_view(d.song.0 - 1.0, whole);
            assert!(d.view.0 >= d.song.0 && d.view.1 > d.view.0);
            for lines in [2.0, -9.0, -9.0] {
                d.event(&UiEvent::Wheel { pos: (500.0, 200.0).into(), lines, mods: Modifiers::default() });
            }
            assert!(d.view.0 >= d.song.0 && (d.view.1 - d.song.1).abs() < 1e-6);
        }
        assert!(rounded > 100, "the case is not met: {rounded}");
    }
}
