//! Mite Kit's editor: every mic of the kit on one timeline, on one hit.
//!
//! - **Lanes:** each mic around one drum's hardest hit: lit where it now plays, its outline as
//!   recorded. A click on a lane shows its own drum's hit. A sideways drag moves the mic
//!   (Shift: finely); a double-click puts it where it was found to belong. The wheel zooms.
//! - **Beside a lane:** what the mic is (by its track's name, or picked), its shift, its polarity
//!   and its phase. An amber mark is a place that is not sure: a click takes it.
//! - **ALIGN** listens to every mic while the song plays. **The switch** plays the whole kit as
//!   recorded, at the level it comes (never matched). Ctrl+Z undoes.
//! - **Timing | Drums:** the second page cuts the drums to their own hits ([`crate::drums`]).

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use mite_core::{ParamDisplay, ParamScale, ParamSpec};
use mite_dsp::conv::{Convolver, KernelLayout, KernelSet};
use mite_ui::kurbo::{Affine, BezPath, Circle, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::peniko::{Color, Fill};
use mite_ui::vello::Scene;
use mite_ui::widgets::Help;
use mite_ui::widgets::brand::{draw_mark, draw_title};
use mite_ui::widgets::dropdown::{Dropdown, DropdownEvent};
use mite_ui::widgets::footer::{Footer, FooterToggle, ToggleGlyph};
use mite_ui::{Align, DrawCx, Key, MemoryParamHost, MouseButton, ParamHost, TextStyle, UiEvent, View};

use crate::dsp::{centre, latency, MAX_SHIFT_MS};
use crate::kit::{Excerpt, Member, Mic, Stage, EXCERPT_PRE_MS};
use crate::params::{BYPASS, LIVE};
use crate::roles::{Is, ROLES, ROLE_NAMES};
use crate::drums::Drums;

pub const ACCENT: &str = "align";
pub const WIDTH: f64 = 1100.0;
pub const HEIGHT: f64 = 640.0;
const HEADER: f64 = 48.0;
const RULER: f64 = 26.0;
const FOOTER: f64 = 56.0;
const TOP: f64 = HEADER + RULER;
const BOTTOM: f64 = HEIGHT - FOOTER;
/// The lanes; the names and roles left of them, the buttons right.
const X0: f64 = 270.0;
const X1: f64 = 930.0;
const ROLE_X: f64 = 142.0;
const LANE_MAX: f64 = 64.0;
const LANE_MIN: f64 = 34.0;
const ALIGN: Rect = Rect::new(WIDTH - 126.0, 9.0, WIDTH - 16.0, 39.0);
const PAGES: [Rect; 2] = [Rect::new(144.0, 9.0, 216.0, 39.0), Rect::new(222.0, 9.0, 294.0, 39.0)];
const COMPARE: Rect = Rect::new(WIDTH - 262.0, 9.0, WIDTH - 136.0, 39.0);

const ON_OFF: ParamSpec = ParamSpec { id: BYPASS.id, name: BYPASS.name, unit: "", min: 0.0, max: 1.0, default: 0.0, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals: 0, wheel_step: 0.25, wheel_step_fine: 0.05, display: ParamDisplay::Number };

/// The plugin's parameters as a host in memory holds them (tests, snapshots).
pub fn memory_host() -> MemoryParamHost {
    MemoryParamHost::new().with(ON_OFF).with(ParamSpec { id: LIVE.id, name: LIVE.name, ..ON_OFF })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hot {
    None,
    Align,
    Compare,
    Page(usize),
    Role(usize),
    Lane(usize),
    Shift(usize),
    Polarity(usize),
    Phase(usize),
}

/// A lane's waveform as last drawn, and what it was made from.
struct Wave {
    mic: Mic,
    source: Arc<Vec<Excerpt>>,
    drum: String,
    before: Vec<f32>,
    after: Vec<f32>,
    rate: f32,
    drawn: RefCell<Option<Drawn>>,
}

/// A lane's paths around y = 0, as long as the view and the height stay.
struct Drawn {
    view: (f64, f64),
    height: f64,
    /// As recorded and as it plays: the body and its line.
    before: [BezPath; 2],
    after: [BezPath; 2],
}

struct Row {
    member: Arc<Member>,
    is: Is,
    name: String,
    mic: Mic,
    wave: Option<Wave>,
}

struct Drag {
    member: Arc<Member>,
    x: f64,
    shift: f64,
    moved: bool,
}

pub struct AlignView {
    me: Arc<Member>,
    seen: Option<u64>,
    rows: Vec<Row>,
    /// The drum whose hit is shown.
    drum: String,
    /// Time across the lanes, ms from the hit.
    view: (f64, f64),
    scroll: usize,
    hot: Hot,
    drag: Option<Drag>,
    menu: Option<(Arc<Member>, Dropdown)>,
    footer: Footer,
    /// Without latency ([`LIVE`]).
    live: bool,
    /// The Drums page, and whether it is shown.
    pub drums: Drums,
    cutting: bool,
    /// What the edits since ALIGN ask for.
    asks: Option<String>,
}

impl AlignView {
    pub fn new(me: Arc<Member>) -> Self {
        let toggles = vec![FooterToggle { id: LIVE.id, glyph: ToggleGlyph::Live, words: "Zero latency, for while you still record: time and polarity only, phase waits" }, FooterToggle { id: BYPASS.id, glyph: ToggleGlyph::Bypass, words: "Bypass: this mic as recorded, at the same latency" }];
        let footer = Footer::new(BOTTOM, (WIDTH, HEIGHT), toggles, Vec::new());
        let drums = Drums::new(me.clone(), Rect::new(0.0, TOP, WIDTH, BOTTOM));
        let mut v = Self { drums, cutting: false, asks: None, me, seen: None, rows: Vec::new(), drum: String::new(), view: (-4.0, 16.0), scroll: 0, hot: Hot::None, drag: None, menu: None, footer, live: false };
        v.refresh();
        v
    }

    /// Reads the kit again; a waveform is filtered again only when its mic changed.
    /// The pictures are of what is heard.
    fn hear(&mut self, host: &dyn ParamHost) {
        if live(host) != self.live {
            self.live = !self.live;
            self.seen = None;
        }
    }

    fn refresh(&mut self) {
        let v = self.me.kit.version();
        if self.seen == Some(v) {
            return;
        }
        self.seen = Some(v);
        if self.drag.as_ref().is_some_and(|d| d.member.is_gone()) {
            self.drag = None;
        }
        if self.menu.as_ref().is_some_and(|(m, _)| m.is_gone()) {
            self.menu = None;
        }
        let mut old = std::mem::take(&mut self.rows);
        let mics = self.me.kit.mics(&self.me);
        self.drums.refresh(&mics);
        self.asks = self.me.kit.asks(&self.me);
        // The drum shown, else the first that has a picture.
        let has = |d: &str| mics.iter().any(|(m, _)| m.excerpts().iter().any(|e| e.drum == d));
        if !has(&self.drum) {
            self.drum = mics.iter().find_map(|(_, is)| match is { Is::Close(d) if has(d) => Some(d.clone()), _ => None }).unwrap_or_default();
        }
        for (member, is) in mics {
            let (mic, source) = (member.mic(), member.excerpts());
            let heard = if self.live { mic.without_latency() } else { mic.clone() };
            let kept = old.iter_mut().find(|r| Arc::ptr_eq(&r.member, &member)).and_then(|r| r.wave.take());
            let wave = match kept {
                Some(w) if w.drum == self.drum && Arc::ptr_eq(&w.source, &source) && w.mic == heard => Some(w),
                _ => source.iter().find(|e| e.drum == self.drum).map(|e| Wave { after: played(&heard, e), before: e.audio.clone(), rate: e.rate, drum: e.drum.clone(), mic: heard.clone(), source: source.clone(), drawn: RefCell::new(None) }),
            };
            self.rows.push(Row { name: member.name(), member, is, mic, wave });
        }
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(self.shown()));
    }

    fn lane_h(&self) -> f64 {
        ((BOTTOM - TOP) / self.rows.len().max(1) as f64).clamp(LANE_MIN, LANE_MAX)
    }

    fn shown(&self) -> usize {
        ((BOTTOM - TOP) / self.lane_h()) as usize
    }

    /// Row `i`'s band.
    fn lane(&self, i: usize) -> Rect {
        let h = self.lane_h();
        let y = TOP + (i - self.scroll) as f64 * h;
        Rect::new(0.0, y, WIDTH, y + h)
    }

    fn visible(&self) -> std::ops::Range<usize> {
        self.scroll..(self.scroll + self.shown()).min(self.rows.len())
    }

    fn x_of(&self, ms: f64) -> f64 {
        X0 + (ms - self.view.0) / (self.view.1 - self.view.0) * (X1 - X0)
    }

    fn ms_per_px(&self) -> f64 {
        (self.view.1 - self.view.0) / (X1 - X0)
    }

    fn role_rect(r: Rect) -> Rect {
        Rect::new(ROLE_X, r.center().y - 13.0, X0 - 10.0, r.center().y + 13.0)
    }

    fn shift_rect(r: Rect) -> Rect {
        Rect::new(X1 + 6.0, r.center().y - 13.0, X1 + 86.0, r.center().y + 13.0)
    }

    fn button(r: Rect, k: usize) -> Rect {
        let x = X1 + 92.0 + 34.0 * k as f64;
        Rect::new(x, r.center().y - 13.0, x + 28.0, r.center().y + 13.0)
    }

    fn moves(row: &Row) -> bool {
        row.is != Is::Reference
    }

    /// The middle of row `i`'s lane, its role and its polarity button (tests and tools).
    pub fn row_points(&self, i: usize) -> [Point; 3] {
        let r = self.lane(i);
        [Point::new(self.x_of(0.0), r.center().y), Self::role_rect(r).center(), Self::button(r, 0).center()]
    }

    /// The middle of choice `k` in the open list (tests and tools).
    pub fn menu_point(&self, k: usize) -> Option<Point> {
        self.menu.as_ref().and_then(|(_, d)| d.item_rects().get(k).map(|r| r.center()))
    }

    fn hot_at(&self, p: Point) -> Hot {
        if ALIGN.contains(p) {
            return Hot::Align;
        }
        if COMPARE.contains(p) {
            return Hot::Compare;
        }
        if let Some(k) = PAGES.iter().position(|r| r.contains(p)) {
            return Hot::Page(k);
        }
        if self.cutting {
            return Hot::None;
        }
        for i in self.visible() {
            let r = self.lane(i);
            if !r.contains(p) {
                continue;
            }
            if Self::role_rect(r).contains(p) {
                return Hot::Role(i);
            }
            if Self::moves(&self.rows[i]) {
                if Self::shift_rect(r).contains(p) {
                    return Hot::Shift(i);
                }
                for (k, hot) in [Hot::Polarity(i), Hot::Phase(i)].into_iter().enumerate() {
                    if Self::button(r, k).contains(p) {
                        return hot;
                    }
                }
            }
            if p.x < X1 {
                return Hot::Lane(i);
            }
        }
        Hot::None
    }

    fn change(&self, m: &Arc<Member>, f: impl FnOnce(&mut Mic)) {
        self.me.kit.mark(&self.me);
        m.set(f);
    }

    fn draw_ruler(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        let step = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0].into_iter().find(|s| s / self.ms_per_px() >= 52.0).unwrap_or(50.0);
        let mut k = (self.view.0 / step).ceil();
        while k * step <= self.view.1 {
            let (ms, x) = (k * step, self.x_of(k * step).round() + 0.5);
            let zero = k.abs() < 0.5;
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, if zero { theme.grid_major } else { theme.grid_minor }, None, &Line::new((x, TOP - 5.0), (x, BOTTOM)));
            let label = if step < 1.0 { format!("{ms:.1}") } else { format!("{ms:.0}") };
            let label = if zero { "0 ms".to_owned() } else { label };
            let half = f64::from(cx.text.measure(&label, TextStyle::LABEL.sized(9.0))) / 2.0;
            if x - half >= X0 && x + half <= X1 {
                cx.text.draw(cx.scene, &label, x, HEADER + 5.0, TextStyle::LABEL.sized(9.0), theme.text_lo, Align::Center);
            }
            k += 1.0;
        }
    }

    /// The waveform `x` around y = 0 in a lane `height` high, `full` at its edge.
    fn wave(&self, x: &[f32], rate: f32, height: f64, full: f32, closed: bool) -> BezPath {
        let mid = 0.0;
        let scale = (0.5 * height - 4.0) / f64::from(full.max(1e-9));
        let per_ms = f64::from(rate) * 1e-3;
        let zero = f64::from(EXCERPT_PRE_MS) * per_ms;
        let at = |px: f64| zero + (self.view.0 + (px - X0) * self.ms_per_px()) * per_ms;
        let y = |v: f32| mid - f64::from(v.clamp(-full, full)) * scale;
        let sample = |s: f64| {
            let i = s.floor();
            let get = |i: f64| if i >= 0.0 { x.get(i as usize).copied().unwrap_or(0.0) } else { 0.0 };
            let f = (s - i) as f32;
            get(i) * (1.0 - f) + get(i + 1.0) * f
        };
        let mut path = BezPath::new();
        if closed {
            path.move_to((X0, mid));
        }
        let n = ((X1 - X0) * 2.0) as usize;
        for k in 0..=n {
            let px = X0 + k as f64 * 0.5;
            // The largest it reaches within the step: nothing between two points is lost.
            let (a, b) = (at(px), at(px + 0.5));
            let mut v = sample(a);
            for i in (a.ceil() as i64)..(b.floor() as i64 + 1) {
                let w = usize::try_from(i).ok().and_then(|i| x.get(i)).copied().unwrap_or(0.0);
                if w.abs() > v.abs() { v = w }
            }
            let p = Point::new(px, y(v));
            if k == 0 && !closed { path.move_to(p) } else { path.line_to(p) }
        }
        if closed {
            path.line_to((X1, mid));
            path.close_path();
        }
        path
    }

    fn draw_row(&self, cx: &mut DrawCx<'_>, i: usize, raw: bool) {
        let theme = cx.theme;
        let row = &self.rows[i];
        let r = self.lane(i);
        let mid = r.center().y;
        let mine = matches!(&row.is, Is::Close(d) if *d == self.drum);
        let ink = match row.is {
            Is::Reference => theme.text_strong,
            Is::Close(_) => theme.accent,
            Is::Leave => theme.text_lo,
        };
        if matches!(self.hot, Hot::Lane(k) if k == i) {
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_strong.multiply_alpha(0.05), None, &Rect::new(0.0, r.y0, X1, r.y1));
        }
        if mine {
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.accent, None, &RoundedRect::new(4.0, r.y0 + 8.0, 7.0, r.y1 - 8.0, 1.5));
        }
        // The name, the instance's own the brightest.
        let own = Arc::ptr_eq(&row.member, &self.me);
        let name = if row.name.is_empty() { "Unnamed track" } else { &row.name };
        cx.begin_clip(&Rect::new(14.0, r.y0, ROLE_X - 8.0, r.y1));
        cx.text.draw(cx.scene, name, 14.0, mid - 8.0, TextStyle::BODY.sized(12.5).weighted(if own { 700.0 } else { 500.0 }), if own { theme.text_strong } else { theme.text_hi }, Align::Left);
        cx.end_clip();
        // What it is.
        let b = Self::role_rect(r);
        let hot = self.hot == Hot::Role(i);
        let open = self.menu.as_ref().is_some_and(|(m, _)| Arc::ptr_eq(m, &row.member));
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, if hot || open { theme.panel_control } else { theme.control }, None, &RoundedRect::from_rect(b, 6.0));
        cx.text.draw(cx.scene, row.is.label(), b.x0 + 10.0, mid - 7.0, TextStyle::BODY.sized(11.5), if row.is == Is::Leave { theme.text_mid } else { ink }, Align::Left);
        let (cxv, mut chevron) = (b.x1 - 12.0, BezPath::new());
        chevron.move_to((cxv - 3.5, mid - 1.5));
        chevron.line_to((cxv, mid + 2.0));
        chevron.line_to((cxv + 3.5, mid - 1.5));
        cx.scene.stroke(&Stroke::new(1.4), Affine::IDENTITY, theme.text_mid, None, &chevron);
        // The lane.
        cx.begin_clip(&Rect::new(X0, r.y0, X1, r.y1));
        match &row.wave {
            Some(w) => {
                let mut drawn = w.drawn.borrow_mut();
                if drawn.as_ref().is_none_or(|d| d.view != self.view || d.height != r.height()) {
                    let full = w.before.iter().chain(&w.after).fold(0.0f32, |m, v| m.max(v.abs()));
                    let paths = |x: &[f32]| [true, false].map(|closed| self.wave(x, w.rate, r.height(), full, closed));
                    *drawn = Some(Drawn { view: self.view, height: r.height(), before: paths(&w.before), after: paths(&w.after) });
                }
                if let Some(d) = &*drawn {
                    let at = Affine::translate((0.0, mid));
                    let (lit, dim) = if raw { (&d.before, &d.after) } else { (&d.after, &d.before) };
                    cx.scene.fill(Fill::NonZero, at, ink.multiply_alpha(0.28), None, &lit[0]);
                    if row.is != Is::Leave && w.before != w.after {
                        cx.scene.stroke(&Stroke::new(1.0), at, theme.text_mid.multiply_alpha(0.55), None, &dim[1]);
                    }
                    cx.scene.stroke(&Stroke::new(1.5), at, ink, None, &lit[1]);
                }
            }
            None => {
                // No picture yet: how far it moves, from where it was recorded.
                let (a, b) = (self.x_of(0.0), self.x_of(f64::from(row.mic.shift_ms)));
                cx.scene.stroke(&Stroke::new(3.0), Affine::IDENTITY, ink.multiply_alpha(0.5), None, &Line::new((a, mid), (b, mid)));
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, ink, None, &Circle::new((b, mid), 4.5));
            }
        }
        cx.end_clip();
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((0.0, r.y1), (WIDTH, r.y1)));
        if !Self::moves(row) {
            return;
        }
        // The shift; amber when it is not sure where the mic belongs.
        let s = Self::shift_rect(r);
        let question = row.mic.open_question();
        if self.hot == Hot::Shift(i) {
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.control, None, &RoundedRect::from_rect(s, 6.0));
        }
        cx.text.draw(cx.scene, &ms(row.mic.shift_ms), s.x1 - 8.0, mid - 8.0, TextStyle::BODY.sized(12.0), theme.text_hi, Align::Right);
        if question {
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.warn, None, &Circle::new((s.x0 + 7.0, mid), 3.5));
        }
        // Polarity and phase.
        let turned = row.mic.turned && !row.mic.phase.is_empty();
        for (k, (hot, on)) in [(Hot::Polarity(i), row.mic.inverted), (Hot::Phase(i), turned)].into_iter().enumerate() {
            let b = Self::button(r, k);
            let ink = mite_ui::paint::icon_button(cx.scene, theme, b, theme.panel_control, self.hot == hot, on, theme.accent);
            let ink = if k == 1 && row.mic.phase.is_empty() { theme.text_lo } else { ink };
            if k == 0 { draw_polarity(cx.scene, b.center(), ink) } else { draw_phase(cx.scene, b.center(), ink) }
        }
    }

    fn help(&self) -> Help {
        let say = |s: &str| Help::default().text(s);
        let row = |i: usize| &self.rows[i];
        if let Some(d) = &self.drag {
            return Help::default().text("Moved by ").slot(ms(d.member.mic().shift_ms), "−8.00 ms").text(" · Shift: finely");
        }
        match self.hot {
            Hot::Align if self.me.kit.progress().stage == Stage::Reading => say("Stop: every mic stays where it is"),
            Hot::Align if self.me.kit.running() => say("Stop here, and use what was heard"),
            Hot::Align => say(if self.me.reads_items() {
                "Read every mic's track, the whole song, put each in its place and find every drum's own hits · no need to play · every mic needs its own Mite Kit, first on its track"
            } else {
                "Listen to every mic while the song plays, then put each in its place · about 10 s, with every drum struck · every mic needs its own Mite Kit, first on its track"
            }),
            Hot::Compare => say("The whole kit as it was recorded, or aligned · the level stays as it comes · renders are always aligned"),
            Hot::Page(0) => say("Timing: where each mic belongs"),
            Hot::Page(_) => say("Drums: each cut to its own hits"),
            Hot::Role(i) if row(i).mic.role == crate::roles::Role::Auto => say("What this mic is, by its track's name · click to say it yourself · the reference stays; the others move to it"),
            Hot::Role(_) => say("What this mic is, as you said · the reference stays; the others move to it"),
            Hot::Shift(i) => match &row(i).mic.found {
                Some(f) if row(i).mic.open_question() => say(&format!("Not sure: it may belong at {}{}, by {} hits · click: put it there", ms(f.shift_ms), if f.inverted { ", flipped" } else { "" }, f.hits)),
                Some(f) => say(&format!("Later than recorded · found at {}{}, by {} hits · click: back there", ms(f.shift_ms), if f.inverted { ", flipped" } else { "" }, f.hits)),
                None => say("Later than recorded · drag the lane to move it"),
            },
            Hot::Polarity(_) => say("Polarity: flipped or not · switch the track's own polarity button off, or it is flipped twice"),
            Hot::Phase(i) if row(i).mic.phase.is_empty() => say("Phase: what the shift leaves, turned back below 3 kHz · Align finds it"),
            Hot::Phase(_) => say("Phase: what the shift leaves, turned back below 3 kHz"),
            Hot::Lane(i) if Self::moves(row(i)) => say("Lit: as it plays · outline: as recorded · drag: move it · double-click: where it belongs · click: its own drum's hit · wheel: zoom"),
            Hot::Lane(_) => say("The reference: the others line up with it · wheel: zoom"),
            Hot::None if self.cutting => self.drums.help(),
            Hot::None => say("One Mite Kit on every mic, first on its track · Align: all of them at once · switch the tracks' own polarity buttons off"),
        }
    }
}

fn live(host: &dyn ParamHost) -> bool {
    host.normalized(LIVE.id) >= 0.5
}

/// An excerpt as it plays after `mic`, at the reference's time (the latency taken out).
fn played(mic: &Mic, e: &Excerpt) -> Vec<f32> {
    const BLOCK: usize = 1024;
    let h = mic.kernel(e.rate);
    let late = BLOCK + centre(e.rate);
    let mut conv = Convolver::new(BLOCK, h.len(), 1);
    conv.replace(Box::new(KernelSet::new(BLOCK, KernelLayout::Shared, &[h], 0)));
    let mut x = e.audio.clone();
    x.resize(e.audio.len() + late, 0.0);
    let mut none = vec![0.0; x.len()];
    conv.process(&mut x, &mut none);
    x.split_off(late)
}

fn ms(v: f32) -> String {
    let v = if v.abs() < 0.005 { 0.0 } else { v };
    format!("{}{:.2} ms", if v < 0.0 { "−" } else { "" }, v.abs())
}

/// Ø.
fn draw_polarity(scene: &mut Scene, c: Point, ink: Color) {
    scene.stroke(&Stroke::new(1.5), Affine::IDENTITY, ink, None, &Circle::new(c, 5.0));
    scene.stroke(&Stroke::new(1.5), Affine::IDENTITY, ink, None, &Line::new((c.x - 5.5, c.y + 7.0), (c.x + 5.5, c.y - 7.0)));
}

/// Two waves, one a little after the other.
fn draw_phase(scene: &mut Scene, c: Point, ink: Color) {
    for (dx, a) in [(-1.5, 1.0f32), (2.5, 0.5)] {
        let mut p = BezPath::new();
        for k in 0..=16 {
            let t = f64::from(k) / 16.0;
            let q = Point::new(c.x - 8.0 + 13.0 * t + dx, c.y - 5.0 * (t * std::f64::consts::TAU).sin());
            if k == 0 { p.move_to(q) } else { p.line_to(q) }
        }
        scene.stroke(&Stroke::new(1.5), Affine::IDENTITY, ink.multiply_alpha(a), None, &p);
    }
}

impl View for AlignView {
    fn logical_size(&self) -> (f64, f64) {
        (WIDTH, HEIGHT)
    }

    fn draw(&mut self, cx: &mut DrawCx<'_>) {
        self.hear(cx.host);
        self.refresh();
        let theme = cx.theme;
        let kit = self.me.kit;
        let raw = kit.as_recorded.load(Ordering::Relaxed);
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &Rect::new(0.0, 0.0, WIDTH, HEIGHT));
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.display, None, &if self.cutting { Rect::new(crate::drums::X0, TOP, crate::drums::X1, BOTTOM) } else { Rect::new(X0, TOP, X1, BOTTOM) });
        if self.cutting {
            self.drums.draw(cx);
        } else {
            self.draw_ruler(cx);
            for i in self.visible() {
                self.draw_row(cx, i, raw);
            }
        }
        // Header.
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((0.0, HEADER - 0.5), (WIDTH, HEADER - 0.5)));
        draw_mark(cx, 14.0, 11.0, 26.0);
        draw_title(cx, 48.0, 14.0, "Kit");
        let p = kit.progress();
        let text = match p.stage {
            Stage::Idle => self.asks.clone().unwrap_or_else(|| p.said.to_owned()),
            Stage::Waiting => "Play the song, where every drum is struck".to_owned(),
            Stage::Listening => format!("Listening, {:.0} s · {} of {} mics sure", p.seconds, p.sure, p.of),
            Stage::Reading => format!("Reading the song, {:.0} %", p.read * 100.0),
            Stage::Working => "Working it out…".to_owned(),
        };
        cx.text.draw(cx.scene, &text, 0.5 * (PAGES[1].x1 + COMPARE.x0), 16.0, TextStyle::BODY.sized(12.5), if p.stage != Stage::Idle { theme.text_strong } else if self.asks.is_some() { theme.warn } else { theme.text_mid }, Align::Center);
        let busy = p.stage != Stage::Idle;
        for (k, label) in ["Timing", "Drums"].into_iter().enumerate() {
            let ink = mite_ui::paint::icon_button(cx.scene, theme, PAGES[k], theme.panel_control, self.hot == Hot::Page(k), self.cutting == (k == 1), theme.accent);
            cx.text.draw(cx.scene, label, PAGES[k].center().x, PAGES[k].center().y - 8.0, TextStyle::BODY.sized(12.5).weighted(700.0), ink, Align::Center);
        }
        for (r, hot, on, label) in [(COMPARE, Hot::Compare, raw, "As recorded"), (ALIGN, Hot::Align, busy, if busy { "Stop" } else { "Align" })] {
            let ink = mite_ui::paint::icon_button(cx.scene, theme, r, theme.panel_control, self.hot == hot, on, if hot == Hot::Compare { theme.warn } else { theme.accent });
            cx.text.draw(cx.scene, label, r.center().x, r.center().y - 8.0, TextStyle::BODY.sized(12.5).weighted(700.0), ink, Align::Center);
        }
        // Footer.
        self.footer.draw_frame(cx);
        self.footer.draw_controls(cx);
        let rate = self.me.rate.load();
        let help = self.footer.help(cx.host).unwrap_or_else(|| self.help());
        let right = self.footer.toggle_rect(LIVE.id).map_or(WIDTH - 220.0, |r| r.x0 - 12.0);
        help.draw(cx, Rect::new(14.0, BOTTOM + 8.0, right, HEIGHT - 8.0));
        self.footer.draw_latency(cx, WIDTH - 110.0, if live(cx.host) { 0.0 } else { latency(rate) as f64 / f64::from(rate) * 1e3 });
        if let Some((_, d)) = &self.menu {
            d.draw(cx, theme.accent, |_, _, _, _| {});
        }
    }

    fn event(&mut self, event: &UiEvent, host: &dyn ParamHost) -> bool {
        self.refresh();
        if let Some((m, d)) = &mut self.menu {
            match d.event(event) {
                DropdownEvent::Open => {}
                DropdownEvent::Picked(i) => {
                    let m = m.clone();
                    self.menu = None;
                    let is = |v: &Self| v.me.kit.mics(&v.me).into_iter().find(|(x, _)| Arc::ptr_eq(x, &m)).map(|(_, is)| is);
                    let was = is(self);
                    self.change(&m, |mic| mic.role = ROLES[i]);
                    // (The hits were another drum's: no lane would show what is cut.)
                    if is(self) != was {
                        m.set(|mic| mic.cut.forget());
                    }
                }
                DropdownEvent::Closed => self.menu = None,
            }
            if matches!(event, UiEvent::KeyDown { key: Key::Escape, .. }) {
                self.menu = None;
            }
            return true;
        }
        if self.drag.is_none() && self.footer.event(event, host) {
            return true;
        }
        if self.cutting {
            let hot = match *event {
                UiEvent::PointerMove { pos, .. } | UiEvent::PointerDown { pos, .. } | UiEvent::Wheel { pos, .. } | UiEvent::DoubleClick { pos, .. } | UiEvent::Type { pos, .. } => self.hot_at(pos),
                UiEvent::PointerLeft => Hot::None,
                _ => self.hot,
            };
            let lit = std::mem::replace(&mut self.hot, hot) != hot;
            // (A drag begun on the page goes on wherever it leads.)
            if (hot == Hot::None || self.drums.is_held()) && self.drums.event(event) {
                // (What it changed is seen at once.)
                self.refresh();
                return true;
            }
            if lit && matches!(event, UiEvent::PointerMove { .. }) {
                return true;
            }
        }
        match *event {
            UiEvent::PointerMove { pos, mods } => {
                let per_px = self.ms_per_px() * if mods.shift { 0.1 } else { 1.0 };
                if let Some(d) = &mut self.drag {
                    let dx = pos.x - d.x;
                    if !d.moved && dx.abs() <= 3.0 {
                        return false;
                    }
                    if !std::mem::replace(&mut d.moved, true) {
                        self.me.kit.mark(&self.me);
                    }
                    d.x = pos.x;
                    let max = f64::from(MAX_SHIFT_MS);
                    d.shift = (d.shift + dx * per_px).clamp(-max, max);
                    let shift = d.shift as f32;
                    d.member.set(|m| m.shift_ms = shift);
                    return true;
                }
                let hot = self.hot_at(pos);
                std::mem::replace(&mut self.hot, hot) != hot
            }
            UiEvent::PointerLeft => std::mem::replace(&mut self.hot, Hot::None) != Hot::None,
            UiEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                self.hot = self.hot_at(pos);
                let member = |v: &Self, i: usize| v.rows[i].member.clone();
                match self.hot {
                    Hot::None => return false,
                    Hot::Align => self.me.kit.align(&self.me),
                    Hot::Page(k) => self.cutting = k == 1,
                    Hot::Compare => {
                        self.me.kit.as_recorded.fetch_xor(true, Ordering::Relaxed);
                        self.me.kit.changed();
                    }
                    Hot::Role(i) => {
                        let current = ROLES.iter().position(|r| *r == self.rows[i].mic.role).unwrap_or(0);
                        self.menu = Some((member(self, i), Dropdown::new(Self::role_rect(self.lane(i)), ROLE_NAMES, current, (HEADER, BOTTOM))));
                    }
                    Hot::Shift(i) => {
                        if self.rows[i].mic.found.is_some() {
                            self.change(&member(self, i), Mic::take_found);
                        }
                    }
                    Hot::Polarity(i) => self.change(&member(self, i), |m| m.inverted = !m.inverted),
                    Hot::Phase(i) => {
                        if !self.rows[i].mic.phase.is_empty() {
                            self.change(&member(self, i), |m| m.turned = !m.turned);
                        }
                    }
                    Hot::Lane(i) => {
                        if let Is::Close(d) = &self.rows[i].is {
                            self.drum.clone_from(d);
                            self.seen = None;
                        }
                        if Self::moves(&self.rows[i]) {
                            self.drag = Some(Drag { member: member(self, i), x: pos.x, shift: f64::from(self.rows[i].mic.shift_ms), moved: false });
                        }
                    }
                }
                true
            }
            UiEvent::PointerUp { pos, .. } => {
                let drag = self.drag.take();
                self.hot = self.hot_at(pos);
                drag.is_some()
            }
            UiEvent::DoubleClick { pos, .. } => {
                if let Hot::Lane(i) = self.hot_at(pos) {
                    if Self::moves(&self.rows[i]) {
                        self.drag = None;
                        let m = self.rows[i].member.clone();
                        self.change(&m, |m| if m.found.is_some() { m.take_found() } else { m.as_recorded() });
                    }
                    return true;
                }
                false
            }
            UiEvent::Wheel { pos, lines, mods } => {
                if self.cutting || self.drag.is_some() || !(HEADER..BOTTOM).contains(&pos.y) {
                    return false;
                }
                // Over the lanes it zooms around the pointer, beside them it scrolls.
                if (X0..=X1).contains(&pos.x) {
                    let (a, b) = self.view;
                    let (at, span) = (a + (pos.x - X0) * self.ms_per_px(), b - a);
                    let (lo, hi) = (-40.0, 70.0);
                    let new = if mods.shift { span } else { (span * 0.8f64.powf(f64::from(lines))).clamp(2.0, hi - lo) };
                    let from = if mods.shift { a - f64::from(lines) * 0.1 * span } else { at - (at - a) / span * new };
                    let from = from.min(hi - new).max(lo);
                    self.view = (from, from + new);
                } else {
                    let last = self.rows.len().saturating_sub(self.shown());
                    self.scroll = if lines > 0.0 { self.scroll.saturating_sub(1) } else { (self.scroll + 1).min(last) };
                }
                self.hot = self.hot_at(pos);
                true
            }
            UiEvent::KeyDown { key: Key::Character(c), mods } if mods.ctrl && matches!(c, 'z' | 'Z' | 'y' | 'Y') => {
                if self.drag.is_none() && !(self.cutting && self.drums.is_held()) {
                    self.me.kit.undo(&self.me, matches!(c, 'y' | 'Y') || mods.shift);
                }
                true
            }
            _ => false,
        }
    }

    fn tick(&mut self, host: &dyn ParamHost) -> bool {
        self.hear(host);
        // (Asked first: it follows the song even when something else changed.)
        let plays = self.drums.tick() && self.cutting;
        plays || self.seen != Some(self.me.kit.version())
    }
}
