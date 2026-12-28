//! Mite Leveler's editor: one track, its voice as it plays, every gain in reach.
//!
//! - **Waveform:** the track at its new level, lit where the voice is, with the outline of the
//!   take as recorded over it and the gain drawn through it (0 dB in the middle, ±24 dB).
//!   What goes over 0 dBFS is amber.
//! - **Loudness:** each phrase as a bar where it was (dim) and where it is now (lit), against
//!   the target line. The line drags: it is the target.
//! - **By hand:** a phrase drags up and down (Shift: finely), its border follows the pointer in
//!   either lane; double-click: automatic again. Alt-click splits a phrase, on a border it
//!   joins the two. Ctrl-click makes a phrase a breath, or a breath a phrase. Ctrl+Z undoes.
//! - **Timeline:** the wheel zooms around the pointer, Shift-wheel or a sideways drag pans; a
//!   click on the ruler moves the host's playhead, a double-click shows the whole song.
//! - **Dials:** the track's target, amount, detail and breaths. **Tracks:** every track with
//!   Mite Leveler, by name in the header; it opens on its own.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::leveler::{MAX_TRIM_DB, Phrase, Settings};
use mite_ui::kurbo::{Affine, BezPath, Circle, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::peniko::Fill;
use mite_ui::widgets::brand::{draw_mark, draw_title};
use mite_ui::widgets::footer::{Footer, FooterDial, FooterToggle, ToggleGlyph};
use mite_ui::widgets::{Help, KnobKind};
use mite_ui::{Align, DrawCx, Key, MemoryParamHost, MouseButton, ParamHost, TextStyle, UiEvent, View};

use crate::LevelerShared;
use crate::params::BYPASS;
use crate::session::{Clip, Edit, PEAK_HOP, PEAK_STEP, Region, Session, Status, Track};

pub const ACCENT: &str = "leveler";
pub const WIDTH: f64 = 1100.0;
pub const HEIGHT: f64 = 640.0;
const HEADER: f64 = 48.0;
const RULER: f64 = 26.0;
const DIALS: f64 = 60.0;
const FOOTER: f64 = 56.0;
/// The lanes: the waveform over the loudness, a gutter for the scales left of them.
const X0: f64 = 44.0;
const X1: f64 = WIDTH - 16.0;
const TOP: f64 = HEADER + RULER;
const BOTTOM: f64 = HEIGHT - FOOTER - DIALS;
const SPLIT: f64 = BOTTOM - 168.0;
/// The gain line's reach from the waveform's middle, dB.
const GAIN_SPAN: f64 = 24.0;
/// A border is this close to the pointer to be under it, px; the target line too.
const REACH: f64 = 5.0;
/// Where the tracks' names start in the header.
const TABS: f64 = 200.0;

#[allow(clippy::too_many_arguments)] // one line per dial reads best
const fn spec(id: &'static str, name: &'static str, unit: &'static str, min: f32, max: f32, default: f32, decimals: u8) -> ParamSpec {
    ParamSpec { id, name, unit, min, max, default, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals, wheel_step: 0.25, wheel_step_fine: 0.05, display: ParamDisplay::Number }
}

// The track's settings (`mite_dsp::leveler::Settings`), on the editor's own dials: they live with
// the track in the document, not in the host's parameters.
const TARGET: ParamSpec = spec("target", "Target", "", -48.0, -6.0, -20.0, 1);
const AMOUNT: ParamSpec = spec("amount", "Amount", "%", 0.0, 100.0, 80.0, 0);
const DETAIL: ParamSpec = spec("detail", "Detail", "%", 0.0, 100.0, 50.0, 0);
const BREATHS: ParamSpec = spec("breaths", "Breaths", "dB", -40.0, 12.0, 0.0, 1);
const DIAL_SPECS: [ParamSpec; 4] = [TARGET, AMOUNT, DETAIL, BREATHS];
const DIAL_NAMES: [&str; 4] = ["TARGET", "AMOUNT", "DETAIL", "BREATHS"];

fn dial(h: &MemoryParamHost, s: &ParamSpec) -> f32 {
    h.plain(s.id, h.normalized(s.id))
}

/// The dials' settings. `auto`: the automatic target the TARGET dial was put on (none is set by
/// hand); the dial still there, it stays automatic.
fn settings_of(h: &MemoryParamHost, auto: Option<f32>) -> Settings {
    let t = dial(h, &TARGET);
    Settings {
        target_db: if auto.is_some_and(|a| (t - a).abs() < 0.02) { None } else { Some(t) },
        amount: dial(h, &AMOUNT) / 100.0,
        detail: dial(h, &DETAIL) / 100.0,
        breaths_db: dial(h, &BREATHS),
    }
}

/// Puts a track's settings on the dials; returns the automatic target shown, if none is set.
fn load_settings(h: &MemoryParamHost, t: &Track) -> Option<f32> {
    h.set_plain(TARGET.id, t.target_db().clamp(TARGET.min, TARGET.max));
    h.set_plain(AMOUNT.id, t.settings.amount * 100.0);
    h.set_plain(DETAIL.id, t.settings.detail * 100.0);
    h.set_plain(BREATHS.id, t.settings.breaths_db);
    t.settings.target_db.is_none().then(|| dial(h, &TARGET))
}

/// Settings equal but for a dial's rounding.
fn alike(a: &Settings, b: &Settings) -> bool {
    let v = |s: &Settings| [s.target_db.unwrap_or(1.0), s.amount, s.detail, s.breaths_db];
    a.target_db.is_some() == b.target_db.is_some() && v(a).iter().zip(v(b)).all(|(x, y)| (x - y).abs() <= 1e-3 * (1.0 + x.abs()))
}

/// The plugin's parameters as a host in memory holds them (tests, snapshots).
pub fn memory_host() -> MemoryParamHost {
    MemoryParamHost::new().with(ParamSpec { max: 1.0, ..spec(BYPASS.id, BYPASS.name, "", 0.0, 1.0, 0.0, 0) })
}

/// Where the TARGET dial is (the first of the dials; as `Footer::new` lays them out).
fn target_dial() -> Rect {
    let c = Point::new(mite_ui::widgets::dial_centers(WIDTH, &DIAL_SPECS.into_iter().zip(DIAL_NAMES).collect::<Vec<_>>())[0], HEIGHT - FOOTER - DIALS + 28.0);
    Rect::new(c.x - 20.0, c.y - 20.0, c.x + 20.0, c.y + 20.0)
}

/// A phrase in one of the track's regions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct At {
    pub region: usize,
    pub phrase: usize,
}

/// What the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hot {
    None,
    Phrase(At),
    /// The border between a phrase and the next one (phrase indices).
    Border(At, usize),
    Target,
    Ruler,
    /// The lanes, where nobody sings.
    Lane,
    Tab(u64),
}

/// A drag under way.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    /// A pan: where it started (x), the view then, and whether it is on the ruler and still a
    /// click.
    Pan { x: f64, view: (f64, f64), ruler: bool, moved: bool },
    /// Pressed on a phrase: a trim or a pan, as the pointer goes.
    Pressed { pos: Point, clip: u64, from: usize, to: usize, trim: f32 },
    /// A trim: the pointer's last y, the trim so far, dB a pixel.
    Trim { y: f64, clip: u64, from: usize, to: usize, trim: f32, per_px: f64 },
    Target { y: f64, db: f64 },
}

pub struct LevelerView {
    shared: Arc<LevelerShared>,
    seen: u64,
    /// The editor's dials, the host's toggle.
    local: MemoryParamHost,
    dials: Footer,
    footer: Footer,
    /// The track shown, when picked by hand (else the instance's own).
    picked: Option<u64>,
    shown_settings: Option<(u64, Settings)>,
    /// The automatic target TARGET shows (none is set by hand).
    auto_shown: Option<f32>,
    /// The dial being turned has its undo step.
    marked: bool,
    /// Song time across the lanes, s; `None` until there is a song (then the whole of it).
    view: Option<(f64, f64)>,
    /// The loudness lane's range, LUFS (per track: it must not move under a drag).
    range: Option<(u64, f64, f64)>,
    hot: Hot,
    drag: Option<Drag>,
    tabs: Vec<(Rect, u64)>,
    playhead: f64,
}

impl LevelerView {
    pub fn new(shared: Arc<LevelerShared>) -> Self {
        let local = DIAL_SPECS.iter().fold(MemoryParamHost::new(), |h, s| h.with(*s));
        let words = [
            "Where every phrase goes, LUFS: the line in the loudness lane · automatic: the loudness the track already has",
            "How much of the way there (0: as recorded, 100: every phrase equally loud)",
            "How finely the voice is divided: from long phrases to single words",
            "The breaths, from as recorded (a phrase turned up never turns its breaths or its room up)",
        ];
                let dials: Vec<FooterDial> = DIAL_SPECS.iter().zip(words).zip(DIAL_NAMES).map(|((s, w), n)| FooterDial { spec: *s, kind: if s.id == BREATHS.id { KnobKind::Bipolar } else { KnobKind::Unipolar }, name: n, words: w }).collect();
        let dials = Footer::new(HEIGHT - FOOTER - DIALS, (WIDTH, HEIGHT - FOOTER), Vec::new(), dials);
        let toggles = vec![FooterToggle { id: BYPASS.id, glyph: ToggleGlyph::Bypass, words: "Bypass: the track as recorded" }];
        let footer = Footer::new(HEIGHT - FOOTER, (WIDTH, HEIGHT), toggles, Vec::new());
        Self { shared, seen: u64::MAX, local, dials, footer, picked: None, shown_settings: None, auto_shown: None, marked: false, view: None, range: None, hot: Hot::None, drag: None, tabs: Vec::new(), playhead: 0.0 }
    }

    fn session(&self) -> Arc<Session> {
        self.shared.session.clone()
    }

    /// The track shown: the one picked, else the instance's own, else the first.
    fn track<'a>(&self, tracks: &'a [Track]) -> Option<&'a Track> {
        let find = |q: Option<u64>| q.and_then(|q| tracks.iter().find(|t| t.sequence == q));
        find(self.picked).or_else(|| find(self.shared.session.own_track())).or(tracks.first())
    }

    /// Shows song time `from`..`to`, s (tests and tools).
    pub fn show(&mut self, from: f64, to: f64) {
        self.view = Some((from, to));
    }

    fn view(&self) -> (f64, f64) {
        self.view.unwrap_or((0.0, 10.0))
    }

    fn x_of(&self, t: f64) -> f64 {
        let (t0, t1) = self.view();
        X0 + (t - t0) / (t1 - t0) * (X1 - X0)
    }

    fn t_of(&self, x: f64) -> f64 {
        let (t0, t1) = self.view();
        t0 + (x - X0) / (X1 - X0) * (t1 - t0)
    }

    fn song(t: &Track) -> Option<(f64, f64)> {
        let (a, b) = t.regions.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), r| (a.min(r.song_s), b.max(r.song_s + r.len_s)));
        (b > a).then_some((a, b))
    }

    /// Where a phrase shows on the song (what of it its region plays), s.
    fn span(r: &Region, c: &Clip, p: &Phrase) -> Option<(f64, f64)> {
        let at = |s: usize| r.song_s + s as f64 / c.take.analysis.fs - r.from_s;
        let (a, b) = (at(p.start).max(r.song_s), at(p.end).min(r.song_s + r.len_s));
        (b > a).then_some((a, b))
    }

    /// The loudness lane's range, LUFS: every phrase before and after, the target, some air.
    fn range_of(t: &Track) -> (f64, f64) {
        let target = f64::from(t.target_db());
        let (lo, hi) = t.clips.iter().flat_map(|c| c.plan.phrases.iter()).filter(|p| !p.breath).fold((target, target), |(lo, hi), p| {
            let (a, b) = (f64::from(p.level_db), f64::from(p.level_db + p.gain_db));
            (lo.min(a).min(b), hi.max(a).max(b))
        });
        // (One stray whisper must not squeeze the rest.)
        (((lo - 3.0).max(target - 36.0) / 6.0).floor() * 6.0, ((hi + 3.0) / 6.0).ceil() * 6.0)
    }

    fn y_of(&self, db: f64) -> f64 {
        let (_, lo, hi) = self.range.unwrap_or((0, -40.0, -10.0));
        (BOTTOM - 8.0 - (db - lo) / (hi - lo) * (BOTTOM - SPLIT - 16.0)).clamp(SPLIT + 4.0, BOTTOM - 4.0)
    }

    fn db_per_px(&self) -> f64 {
        let (_, lo, hi) = self.range.unwrap_or((0, -40.0, -10.0));
        (hi - lo) / (BOTTOM - SPLIT - 16.0)
    }

    fn gain_y(db: f64) -> f64 {
        let mid = 0.5 * (TOP + SPLIT);
        mid - db.clamp(-GAIN_SPAN, GAIN_SPAN) / GAIN_SPAN * (0.5 * (SPLIT - TOP) - 10.0)
    }

    fn hot_at(&self, p: Point, t: Option<&Track>) -> Hot {
        if p.y < HEADER {
            return self.tabs.iter().find(|(r, _)| r.contains(p)).map_or(Hot::None, |(_, q)| Hot::Tab(*q));
        }
        if !(X0..=X1).contains(&p.x) || p.y >= BOTTOM {
            return Hot::None;
        }
        if p.y < TOP {
            return Hot::Ruler;
        }
        let Some(t) = t else { return Hot::None };
        let at = self.t_of(p.x);
        // A breath inside a phrase comes first; borders before either.
        let mut over: Option<(At, bool)> = None;
        let mut border: Option<(f64, Hot)> = None;
        for (ri, r) in t.regions.iter().enumerate() {
            if at < r.song_s - 1.0 || at > r.song_s + r.len_s + 1.0 {
                continue;
            }
            let Some(c) = t.clip(r.modification) else { continue };
            let mut last: Option<(usize, f64)> = None;
            for (pi, ph) in c.plan.phrases.iter().enumerate() {
                let Some((a, b)) = Self::span(r, c, ph) else { continue };
                let here = At { region: ri, phrase: pi };
                if (a..b).contains(&at) && over.is_none_or(|o| !o.1) {
                    over = Some((here, ph.breath));
                }
                if !ph.breath {
                    if let Some((before, end)) = last {
                        // A pause is a border all over when it is narrow, else at its middle.
                        let (xa, xb) = (self.x_of(end), self.x_of(a));
                        let d = if xb - xa <= 2.0 * REACH { (0.5 * (xa + xb) - p.x).abs() } else { f64::INFINITY };
                        if d <= REACH && border.is_none_or(|(e, _)| d < e) {
                            border = Some((d, Hot::Border(At { region: ri, phrase: before }, pi)));
                        }
                    }
                    last = Some((pi, b));
                }
            }
        }
        if p.y >= SPLIT && (p.y - self.y_of(f64::from(t.target_db()))).abs() <= REACH {
            // The line, but for a phrase's own bar lying on it.
            let on_bar = over.and_then(|(o, _)| Self::phrase(t, o)).is_some_and(|(_, ph)| !ph.breath && (p.y - self.y_of(f64::from(ph.level_db + ph.gain_db))).abs() <= 3.0);
            if !on_bar {
                return Hot::Target;
            }
        }
        match (border, over) {
            (Some((_, b)), _) => b,
            (_, Some((o, _))) => Hot::Phrase(o),
            _ => Hot::Lane,
        }
    }

    fn phrase(t: &Track, at: At) -> Option<(&Clip, Phrase)> {
        let c = t.clip(t.regions.get(at.region)?.modification)?;
        Some((c, *c.plan.phrases.get(at.phrase)?))
    }

    /// The clip and its sample at song time `s` in region `region`.
    fn sample_at(t: &Track, region: usize, s: f64) -> Option<(&Clip, usize)> {
        let r = t.regions.get(region)?;
        let c = t.clip(r.modification)?;
        Some((c, ((s - r.song_s + r.from_s).max(0.0) * c.take.analysis.fs) as usize))
    }

    /// Where phrase `phrase` of region `region` is in the loudness lane (tests and tools).
    pub fn phrase_point(&self, region: usize, phrase: usize) -> Option<Point> {
        let tracks = self.shared.session.tracks();
        let t = self.track(&tracks)?;
        let (c, p) = Self::phrase(t, At { region, phrase })?;
        let (a, b) = Self::span(&t.regions[region], c, &p)?;
        Some(Point::new(self.x_of(0.5 * (a + b)), self.y_of(f64::from(p.level_db + p.gain_db))))
    }

    /// Whether `p` is on the target line (tests and tools).
    pub fn on_target(&self, p: Point) -> bool {
        let tracks = self.shared.session.tracks();
        self.hot_at(p, self.track(&tracks)) == Hot::Target
    }

    fn draw_ruler(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        let (t0, t1) = self.view();
        let span = t1 - t0;
        let step = [0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0].into_iter().find(|s| s / span * (X1 - X0) >= 70.0).unwrap_or(600.0);
        cx.begin_clip(&Rect::new(X0, HEADER, X1, BOTTOM));
        let mut k = (t0 / step).ceil();
        while k * step <= t1 {
            let t = k * step;
            let x = self.x_of(t).round() + 0.5;
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.grid_minor, None, &Line::new((x, TOP - 6.0), (x, BOTTOM)));
            // (Rounded first: 59.999 s is 1:00.)
            let c = (t.abs() * 100.0).round() as i64;
            let sign = if t < -0.005 { "-" } else { "" };
            let label = if step < 1.0 { format!("{sign}{}:{:02}.{:02}", c / 6000, c / 100 % 60, c % 100) } else { format!("{sign}{}:{:02}", c / 6000, c / 100 % 60) };
            let style = TextStyle::LABEL.sized(9.0);
            if x + 4.0 + f64::from(cx.text.measure(&label, style)) <= X1 {
                cx.text.draw(cx.scene, &label, x + 4.0, HEADER + 6.0, style, theme.text_lo, Align::Left);
            }
            k += 1.0;
        }
        cx.end_clip();
    }

    /// The waveform of region `r`: what plays, lit in the phrases; the take as recorded over it.
    fn draw_wave(&self, cx: &mut DrawCx<'_>, r: &Region, c: &Clip, full: f32, bypass: bool) {
        let theme = cx.theme;
        let fs = c.take.analysis.fs;
        let (x0, x1) = (self.x_of(r.song_s).max(X0).floor(), self.x_of(r.song_s + r.len_s).min(X1).ceil());
        if x1 <= x0 {
            return;
        }
        let mid = 0.5 * (TOP + SPLIT);
        let half = (0.5 * (SPLIT - TOP) - 10.0) / f64::from(full);
        let per_px = (self.t_of(x0 + 1.0) - self.t_of(x0)) * fs;
        // The coarsest peaks still finer than a pixel.
        let (mut level, mut hop) = (0, PEAK_HOP);
        while level + 1 < c.take.peaks.len() && (hop * PEAK_STEP) as f64 <= per_px {
            level += 1;
            hop *= PEAK_STEP;
        }
        let peaks = &c.take.peaks[level];
        let n = (x1 - x0) as usize + 1;
        // Each column: its low and high as recorded, and the gain at its middle.
        let cols: Vec<(f64, f32, f32, f32)> = (0..n)
            .map(|i| {
                let x = x0 + i as f64;
                let s = (self.t_of(x) - r.song_s + r.from_s).max(0.0) * fs;
                let a = (s / hop as f64) as usize;
                let b = ((s + per_px) / hop as f64).ceil() as usize;
                let (lo, hi) = peaks.get(a.min(peaks.len())..b.clamp(a + 1, a + 1 + b.saturating_sub(a)).min(peaks.len())).unwrap_or(&[]).iter().fold((0.0f32, 0.0f32), |(l, h), p| (l.min(p.0), h.max(p.1)));
                (x, lo, hi, if bypass { 1.0 } else { c.plan.curve.at(s + 0.5 * per_px) })
            })
            .collect();
        let body = |cols: &[(f64, f32, f32, f32)], gained: bool, top: f32| {
            let y = |v: f32, g: f32| mid - f64::from((if gained { v * g } else { v }).clamp(-top, top)) * half;
            let mut path = BezPath::new();
            for (i, &(x, _, hi, g)) in cols.iter().enumerate() {
                let p = Point::new(x, y(hi, g) - 0.4);
                if i == 0 { path.move_to(p) } else { path.line_to(p) }
            }
            for &(x, lo, _, g) in cols.iter().rev() {
                path.line_to((x, y(lo, g) + 0.4));
            }
            path.close_path();
            path
        };
        // Everything dim, the voice lit, the breaths between the two; over 0 dBFS amber.
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_lo.multiply_alpha(0.5), None, &body(&cols, true, full));
        for breaths in [false, true] {
            let mut clip = BezPath::new();
            for p in c.plan.phrases.iter().filter(|p| p.breath == breaths) {
                if let Some((a, b)) = Self::span(r, c, p) {
                    let (a, b) = (self.x_of(a).max(X0), self.x_of(b).min(X1));
                    if b > a {
                        clip.extend(mite_ui::kurbo::Shape::path_elements(&Rect::new(a, TOP, b.max(a + 1.0), SPLIT), 0.1));
                    }
                }
            }
            if clip.elements().is_empty() {
                continue;
            }
            cx.scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &clip);
            if breaths {
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.display, None, &body(&cols, true, full));
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_hi, None, &body(&cols, true, full));
            } else {
                if cols.iter().any(|c| (c.2 * c.3).max(-c.1 * c.3) > 1.0) {
                    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.warn, None, &body(&cols, true, full));
                }
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.accent, None, &body(&cols, true, full.min(1.0)));
            }
            cx.scene.pop_layer();
        }
        cx.scene.stroke(&Stroke::new(0.8), Affine::IDENTITY, theme.text_hi.multiply_alpha(0.45), None, &body(&cols, false, full));
        // The gain through it.
        if !bypass {
            let mut line = BezPath::new();
            for (i, &(x, _, _, g)) in cols.iter().enumerate() {
                let p = Point::new(x, Self::gain_y(20.0 * f64::from(g).max(1e-6).log10()));
                if i == 0 { line.move_to(p) } else { line.line_to(p) }
            }
            cx.scene.stroke(&Stroke::new(4.0), Affine::IDENTITY, theme.display.multiply_alpha(0.7), None, &line);
            cx.scene.stroke(&Stroke::new(1.8), Affine::IDENTITY, theme.text_strong, None, &line);
        }
    }

    fn draw_phrases(&self, cx: &mut DrawCx<'_>, t: &Track, bypass: bool) {
        let theme = cx.theme;
        let grabbed = match self.drag {
            Some(Drag::Trim { clip, from, .. } | Drag::Pressed { clip, from, .. }) => Some((clip, from)),
            _ => None,
        };
        for (ri, r) in t.regions.iter().enumerate() {
            let Some(c) = t.clip(r.modification) else { continue };
            for (pi, p) in c.plan.phrases.iter().enumerate() {
                let Some((a, b)) = Self::span(r, c, p) else { continue };
                let (xa, xb) = (self.x_of(a), self.x_of(b));
                if xb < X0 || xa > X1 {
                    continue;
                }
                let hot = grabbed == Some((c.modification, p.start)) || (grabbed.is_none() && self.hot == Hot::Phrase(At { region: ri, phrase: pi }));
                if hot {
                    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_strong.multiply_alpha(0.06), None, &Rect::new(xa, TOP, xb, BOTTOM));
                }
                if p.trim_db != 0.0 {
                    // Moved by hand.
                    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_strong, None, &Circle::new((0.5 * (xa.max(X0) + xb.min(X1)), TOP + 7.0), 2.6));
                }
                if p.breath {
                    continue;
                }
                let gain = if bypass { 0.0 } else { p.gain_db };
                let (y0, y1) = (self.y_of(f64::from(p.level_db)), self.y_of(f64::from(p.level_db + gain)));
                let (la, lb) = (xa + 1.0, (xb - 1.0).max(xa + 2.0));
                let moved = if gain >= 0.0 { theme.gain_up } else { theme.gain_reduction };
                if (y1 - y0).abs() > 1.0 {
                    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, moved.multiply_alpha(if hot { 0.34 } else { 0.18 }), None, &Rect::new(la, y0.min(y1), lb, y0.max(y1)));
                }
                cx.scene.stroke(&Stroke::new(1.5), Affine::IDENTITY, theme.text_mid.multiply_alpha(0.8), None, &Line::new((la, y0), (lb, y0)));
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, if hot { theme.text_strong } else { theme.accent }, None, &RoundedRect::new(la, y1 - 2.0, lb, y1 + 2.0, 2.0));
            }
        }
        if let Hot::Border(at, next) = self.hot {
            let ends = Self::phrase(t, at).zip(Self::phrase(t, At { phrase: next, ..at }));
            if let Some(((c, a), (_, b))) = ends {
                let r = &t.regions[at.region];
                if let (Some((_, e)), Some((s, _))) = (Self::span(r, c, &a), Self::span(r, c, &b)) {
                    let x = self.x_of(0.5 * (e + s));
                    cx.scene.stroke(&Stroke::new(2.0), Affine::IDENTITY, theme.text_strong, None, &Line::new((x, TOP), (x, BOTTOM)));
                }
            }
        }
    }

    fn draw_scales(&self, cx: &mut DrawCx<'_>, t: &Track) {
        let theme = cx.theme;
        for db in [-18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0] {
            let y = Self::gain_y(db).round() + 0.5;
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, if db == 0.0 { theme.grid_major } else { theme.grid_minor }, None, &Line::new((X0, y), (X1, y)));
            cx.text.draw(cx.scene, &if db == 0.0 { "0 dB".to_owned() } else { format!("{db:+.0}") }, X0 - 6.0, y - 6.0, TextStyle::LABEL.sized(8.5), theme.text_lo, Align::Right);
        }
        let Some((_, lo, hi)) = self.range else { return };
        let step = if hi - lo > 36.0 { 12.0 } else { 6.0 };
        let mut db = (lo / step).ceil() * step;
        while db <= hi {
            let y = self.y_of(db).round() + 0.5;
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.grid_minor, None, &Line::new((X0, y), (X1, y)));
            // (Not under the target's grip.)
            if (y - self.y_of(f64::from(t.target_db()))).abs() > 9.0 {
                cx.text.draw(cx.scene, &format!("{db:.0}"), X0 - 6.0, y - 6.0, TextStyle::LABEL.sized(8.5), theme.text_lo, Align::Right);
            }
            db += step;
        }
        // The target.
        let y = self.y_of(f64::from(t.target_db()));
        let hot = self.hot == Hot::Target || matches!(self.drag, Some(Drag::Target { .. }));
        cx.scene.stroke(&Stroke::new(if hot { 2.5 } else { 1.5 }), Affine::IDENTITY, theme.text_strong.multiply_alpha(if hot { 1.0 } else { 0.75 }), None, &Line::new((X0, y), (X1, y)));
        let mut grip = BezPath::new();
        grip.move_to((X0 - 9.0, y - 5.0));
        grip.line_to((X0 - 2.0, y));
        grip.line_to((X0 - 9.0, y + 5.0));
        grip.close_path();
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_strong, None, &grip);
    }

    fn help(&self, t: Option<&Track>) -> Help {
        let Some(t) = t else { return Help::default() };
        let phrase = match self.drag {
            // (Splits move indices about under a drag: by its place, then.)
            Some(Drag::Trim { clip, from, .. }) => t.clip(clip).and_then(|c| c.plan.phrases.iter().find(|p| p.start == from).copied()),
            _ => match self.hot {
                Hot::Phrase(at) => Self::phrase(t, at).map(|(_, p)| p),
                _ => None,
            },
        };
        if let Some(p) = phrase {
            let by_hand = if p.trim_db != 0.0 { format!(" ({:+.1} by hand)", p.trim_db) } else { String::new() };
            let peak = p.peak_db + p.gain_db;
            let over = if peak > 0.0 { format!(", peaks {peak:.1} dB over full scale") } else { String::new() };
            return if p.breath {
                Help::default().text("A breath · ").slot(format!("{:+.1} dB", p.gain_db), "−36.0 dB").text(format!("{by_hand} · drag: by hand · double-click: automatic · Ctrl-click: it is voice"))
            } else {
                Help::default().text("Phrase · ").slot(format!("{:+.1} dB", p.gain_db), "−36.0 dB").text(format!("{by_hand} · from {:.1} to {:.1} LUFS{over} · drag: by hand (Shift: finely) · double-click: automatic · Alt-click: split · Ctrl-click: it is a breath", p.level_db, p.level_db + p.gain_db))
            };
        }
        Help::default().text(match self.hot {
            Hot::Border(..) => "Where one phrase ends and the next begins · Alt-click: join them",
            Hot::Target => "The target: drag it · double-click: automatic, the loudness the track already has",
            Hot::Ruler => "Click: play from here · drag: pan · wheel: zoom · double-click: the whole song",
            Hot::Tab(_) => "Show this track",
            _ => "Lit: the voice as it plays · outline: as recorded · line: the gain · below: each phrase's loudness, before and after · wheel: zoom, drag: pan",
        })
    }

    /// Moves the target by hand (the line's drag).
    fn set_target(&mut self, s: &Session, t: &Track, db: f64) {
        let db = (db as f32).clamp(TARGET.min, TARGET.max);
        self.local.set_plain(TARGET.id, db);
        self.auto_shown = None;
        let now = settings_of(&self.local, None);
        self.shown_settings = Some((t.sequence, now));
        s.set_settings(t.sequence, now);
    }

    fn auto_target(&mut self, s: &Session, t: &Track) {
        s.mark();
        s.set_settings(t.sequence, Settings { target_db: None, ..t.settings });
        self.shown_settings = None;
    }
}

impl View for LevelerView {
    fn logical_size(&self) -> (f64, f64) {
        (WIDTH, HEIGHT)
    }

    fn draw(&mut self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        let s = self.session();
        let tracks = s.tracks();
        let track = self.track(&tracks);
        let bypass = cx.host.plain(BYPASS.id, cx.host.normalized(BYPASS.id)) >= 0.5;
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &Rect::new(0.0, 0.0, WIDTH, HEIGHT));
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.display, None, &Rect::new(X0, TOP, X1, BOTTOM));
        self.draw_ruler(cx);
        if let Some(t) = track {
            self.draw_scales(cx, t);
            cx.begin_clip(&Rect::new(X0, TOP, X1, BOTTOM));
            // The scale: the loudest there is, as recorded or as it plays.
            let full = t.clips.iter().flat_map(|c| c.plan.phrases.iter()).map(|p| p.peak_db.max(p.peak_db + p.gain_db)).fold(-60.0f32, f32::max);
            let full = 10f32.powf((full + 0.5) / 20.0);
            for r in &t.regions {
                if let Some(c) = t.clip(r.modification) {
                    self.draw_wave(cx, r, c, full, bypass);
                }
            }
            cx.end_clip();
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((X0, SPLIT), (X1, SPLIT)));
            cx.begin_clip(&Rect::new(X0, TOP, X1, BOTTOM));
            self.draw_phrases(cx, t, bypass);
            cx.end_clip();
        }
        let status = match s.status() {
            Status::Unbound => Some("Not bound to an ARA document: insert Mite Leveler (VST3) on the vocal track, in a host with ARA"),
            Status::Reading => Some("Reading the track from the host…"),
            Status::Listening => Some("Finding the phrases…"),
            Status::Ready if track.is_none() => Some("No clips yet"),
            Status::Ready if track.is_some_and(|t| t.clips.iter().all(|c| c.plan.phrases.is_empty())) => Some("No voice found on this track"),
            Status::Ready => None,
        };
        if let Some(text) = status {
            cx.text.draw(cx.scene, text, 0.5 * (X0 + X1), 0.5 * (TOP + SPLIT) - 8.0, TextStyle::BODY.sized(13.0), theme.text_mid, Align::Center);
        }
        // The playhead.
        let x = self.x_of(self.playhead);
        if (X0..=X1).contains(&x) {
            let ink = if s.playing.load(Ordering::Relaxed) { theme.text_strong } else { theme.text_lo };
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, ink, None, &Line::new((x.round() + 0.5, HEADER + 4.0), (x.round() + 0.5, BOTTOM)));
        }
        // Header: the tracks by name.
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((0.0, HEADER - 0.5), (WIDTH, HEADER - 0.5)));
        draw_mark(cx, 14.0, 11.0, 26.0);
        draw_title(cx, 48.0, 14.0, "Leveler");
        self.tabs.clear();
        let shown = track.map(|t| t.sequence);
        let mut x = TABS;
        for t in tracks.iter() {
            let style = TextStyle::BODY.sized(12.5);
            let w = f64::from(cx.text.measure(&t.name, style)).min(180.0);
            let r = Rect::new(x, 10.0, x + w + 20.0, 38.0);
            if r.x1 > WIDTH - 16.0 {
                break;
            }
            let on = shown == Some(t.sequence);
            if on {
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.control, None, &RoundedRect::from_rect(r, 5.0));
            }
            let ink = if on { theme.text_strong } else if self.hot == Hot::Tab(t.sequence) { theme.text_hi } else { theme.text_mid };
            cx.begin_clip(&Rect::new(r.x0 + 10.0, r.y0, r.x1 - 8.0, r.y1));
            cx.text.draw(cx.scene, &t.name, r.x0 + 10.0, 16.0, style, ink, Align::Left);
            cx.end_clip();
            self.tabs.push((r, t.sequence));
            x = r.x1 + 4.0;
        }
        // The dials.
        self.dials.draw_frame(cx);
        if track.is_some() {
            let mut sub = DrawCx { scene: &mut *cx.scene, theme: cx.theme, text: &mut *cx.text, host: &self.local, size: cx.size, fx: &mut *cx.fx };
            self.dials.draw_controls(&mut sub);
            if self.auto_shown.is_some() {
                let r = target_dial();
                cx.text.draw(cx.scene, "AUTO", r.center().x + 22.0, r.center().y + 14.0, TextStyle::LABEL.sized(8.0), theme.text_lo, Align::Left);
            }
        }
        // Footer: help on the left, the toggle on the right.
        self.footer.draw_frame(cx);
        self.footer.draw_controls(cx);
        let help = self.dials.help(&self.local).or_else(|| self.footer.help(cx.host)).unwrap_or_else(|| self.help(track));
        help.draw(cx, Rect::new(14.0, HEIGHT - FOOTER + 8.0, WIDTH - 180.0, HEIGHT - 8.0));
    }

    fn event(&mut self, event: &UiEvent, host: &dyn ParamHost) -> bool {
        let s = self.session();
        let tracks = s.tracks();
        let track = self.track(&tracks);
        // A double-click on TARGET: automatic again.
        if let (UiEvent::DoubleClick { pos, .. }, Some(t)) = (event, track) {
            if target_dial().contains(*pos) {
                self.auto_target(&s, t);
                return true;
            }
        }
        if self.drag.is_none() && ((track.is_some() && self.dials.event(event, &self.local)) || self.footer.event(event, host)) {
            return true;
        }
        match *event {
            UiEvent::PointerMove { pos, mods } => {
                let fine = if mods.shift { 0.2 } else { 1.0 };
                let bar_px = self.db_per_px();
                match (&mut self.drag, track) {
                    (Some(Drag::Pan { x, view: (t0, t1), moved, .. }), _) => {
                        *moved |= (pos.x - *x).abs() > 3.0;
                        if *moved {
                            let dt = (pos.x - *x) / (X1 - X0) * (*t1 - *t0);
                            self.view = Some((*t0 - dt, *t1 - dt));
                        }
                        return true;
                    }
                    (Some(Drag::Pressed { pos: from, clip, from: a, to: b, trim }), _) => {
                        let (dx, dy) = ((pos.x - from.x).abs(), (pos.y - from.y).abs());
                        if dy > 3.0 && dy >= dx {
                            s.mark();
                            // In each lane the thing itself follows the pointer.
                            let per_px = if from.y < SPLIT { GAIN_SPAN / (0.5 * (SPLIT - TOP) - 10.0) } else { bar_px };
                            self.drag = Some(Drag::Trim { y: from.y, clip: *clip, from: *a, to: *b, trim: *trim, per_px });
                            return self.event(event, host);
                        }
                        if dx > 4.0 {
                            self.drag = Some(Drag::Pan { x: from.x, view: self.view(), ruler: false, moved: true });
                            return self.event(event, host);
                        }
                        return false;
                    }
                    (Some(Drag::Trim { y, clip, from, to, trim, per_px }), _) => {
                        *trim = (f64::from(*trim) + (*y - pos.y) * *per_px * fine).clamp(-f64::from(MAX_TRIM_DB), f64::from(MAX_TRIM_DB)) as f32;
                        *y = pos.y;
                        s.edit(*clip, Edit::Trim { from: *from, to: *to, db: *trim });
                        return true;
                    }
                    (Some(Drag::Target { y, db }), Some(t)) => {
                        *db = (*db + (*y - pos.y) * bar_px * fine).clamp(f64::from(TARGET.min), f64::from(TARGET.max));
                        *y = pos.y;
                        let db = *db;
                        self.set_target(&s, t, db);
                        return true;
                    }
                    _ => {}
                }
                let hot = self.hot_at(pos, track);
                std::mem::replace(&mut self.hot, hot) != hot
            }
            UiEvent::PointerLeft => std::mem::replace(&mut self.hot, Hot::None) != Hot::None,
            UiEvent::PointerDown { pos, button: MouseButton::Left, mods } => {
                self.hot = self.hot_at(pos, track);
                match (self.hot, track) {
                    (Hot::Tab(q), _) => {
                        self.picked = Some(q);
                        self.view = None;
                        self.range = None;
                        true
                    }
                    (Hot::Phrase(at), Some(t)) => {
                        let Some((c, p)) = Self::phrase(t, at) else { return false };
                        if mods.alt && !p.breath {
                            if let Some((_, k)) = Self::sample_at(t, at.region, self.t_of(pos.x)) {
                                s.mark();
                                s.edit(c.modification, Edit::Split { at: c.take.analysis.quietest_near(k) });
                            }
                        } else if mods.ctrl {
                            s.mark();
                            s.edit(c.modification, Edit::Kind { from: p.start, to: p.end, breath: !p.breath });
                        } else if !mods.alt {
                            self.drag = Some(Drag::Pressed { pos, clip: c.modification, from: p.start, to: p.end, trim: p.trim_db });
                        }
                        true
                    }
                    (Hot::Border(at, next), Some(t)) if mods.alt => {
                        if let Some(((c, a), (_, b))) = Self::phrase(t, at).zip(Self::phrase(t, At { phrase: next, ..at })) {
                            s.mark();
                            s.edit(c.modification, Edit::Join { from: a.start, end: a.end, start: b.start, to: b.end });
                        }
                        true
                    }
                    (Hot::Target, Some(t)) => {
                        s.mark();
                        self.drag = Some(Drag::Target { y: pos.y, db: f64::from(t.target_db()) });
                        true
                    }
                    (Hot::Ruler | Hot::Lane | Hot::Border(..), _) => {
                        self.drag = Some(Drag::Pan { x: pos.x, view: self.view(), ruler: self.hot == Hot::Ruler, moved: false });
                        true
                    }
                    _ => false,
                }
            }
            UiEvent::PointerUp { pos, .. } => {
                let drag = self.drag.take();
                if let Some(Drag::Pan { ruler: true, moved: false, .. }) = drag {
                    if let Some(inst) = s.ara() {
                        inst.document.request_position(self.t_of(pos.x).max(0.0));
                    }
                }
                self.hot = self.hot_at(pos, track);
                drag.is_some()
            }
            UiEvent::DoubleClick { pos, .. } => match (self.hot_at(pos, track), track) {
                (Hot::Phrase(at), Some(t)) => {
                    if let Some((c, p)) = Self::phrase(t, at) {
                        s.mark();
                        s.edit(c.modification, Edit::Reset { from: p.start, to: p.end });
                    }
                    true
                }
                (Hot::Target, Some(t)) => {
                    self.auto_target(&s, t);
                    true
                }
                (Hot::Ruler, Some(t)) => {
                    self.view = Self::song(t);
                    true
                }
                _ => false,
            },
            UiEvent::Wheel { pos, lines, mods } => {
                if !(X0..=X1).contains(&pos.x) || !(HEADER..BOTTOM).contains(&pos.y) || self.drag.is_some() {
                    return false;
                }
                let (t0, t1) = self.view();
                if mods.shift {
                    let dt = -f64::from(lines) * 0.1 * (t1 - t0);
                    self.view = Some((t0 + dt, t1 + dt));
                } else {
                    let at = self.t_of(pos.x);
                    let span = ((t1 - t0) * 0.8f64.powf(f64::from(lines))).clamp(0.05, 7200.0);
                    let f = (at - t0) / (t1 - t0);
                    self.view = Some((at - f * span, at - f * span + span));
                }
                self.hot = self.hot_at(pos, track);
                true
            }
            UiEvent::KeyDown { key: Key::Character(c), mods } if mods.ctrl && matches!(c, 'z' | 'Z' | 'y' | 'Y') => {
                if self.drag.is_none() {
                    if matches!(c, 'y' | 'Y') || mods.shift { s.redo() } else { s.undo() }
                }
                true
            }
            _ => false,
        }
    }

    fn tick(&mut self, _host: &dyn ParamHost) -> bool {
        let s = self.session();
        let v = s.version.load(Ordering::Acquire);
        let mut redraw = v != self.seen;
        self.seen = v;
        let tracks = s.tracks();
        let playing = s.playing.load(Ordering::Relaxed);
        let playhead = s.playhead.load(Ordering::Relaxed) as f64 / s.host_rate().max(1.0);
        let moved = playhead != self.playhead;
        let was = std::mem::replace(&mut self.playhead, playhead);
        if let Some(t) = self.track(&tracks) {
            if self.view.is_none() {
                self.view = Self::song(t);
                redraw = true;
            }
            // The view follows the song a page at a time, while it plays through it.
            if let Some((t0, t1)) = self.view.filter(|_| playing && self.drag.is_none()) {
                if was <= t1 && playhead > t1 && playhead - was < 0.5 {
                    self.view = Some((playhead, playhead + t1 - t0));
                }
            }
            // The loudness lane's range follows, but never under a drag.
            if self.drag.is_none() && !self.dials.busy() {
                let (lo, hi) = Self::range_of(t);
                let now = Some((t.sequence, lo, hi));
                redraw |= now != self.range;
                self.range = now;
            }
            // The dials follow the track; a turn writes to it.
            let busy = self.dials.busy();
            self.marked &= busy;
            let now = settings_of(&self.local, self.auto_shown);
            let reload = match self.shown_settings {
                Some((q, shown)) if q == t.sequence && now != shown => {
                    if !self.marked {
                        s.mark();
                        self.marked = busy;
                    }
                    s.set_settings(q, now);
                    if now.target_db.is_some() {
                        self.auto_shown = None;
                    }
                    self.shown_settings = Some((q, now));
                    redraw = true;
                    false
                }
                // Changed elsewhere (undo, another editor), or the automatic target moved.
                Some((q, shown)) if q == t.sequence => {
                    let auto = self.auto_shown.is_some_and(|a| (a - t.auto_db.clamp(TARGET.min, TARGET.max)).abs() > 0.02);
                    !busy && self.drag.is_none() && (!alike(&t.settings, &shown) || auto)
                }
                _ => true,
            };
            if reload {
                self.auto_shown = load_settings(&self.local, t);
                self.shown_settings = Some((t.sequence, settings_of(&self.local, self.auto_shown)));
                redraw = true;
            }
        }
        redraw || moved
    }
}
