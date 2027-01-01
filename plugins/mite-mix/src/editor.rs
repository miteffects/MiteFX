//! Mite Mix's window: on the left the project's tracks and what each is taken for, on the right the
//! project as Build would leave it, what is new lit, or the macros of a drum that is built.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mite_session::{Part, Place};
use mite_dsp::eq::analog_response_db;
use mite_ui::kurbo::{Affine, BezPath, Circle, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::paint::{glow_fill, glow_stroke, raised};
use mite_ui::peniko::{Color, Fill};
use mite_ui::widgets::brand::{draw_mark, draw_title};
use mite_ui::widgets::dropdown::{Dropdown, DropdownEvent};
use mite_ui::widgets::knob::{Knob, KnobKind};
use mite_ui::widgets::Help;
use mite_ui::{Align, DrawCx, Key, MouseButton, ParamHost, TextStyle, UiEvent, View};

use crate::desk::{Desk, Picture};
use crate::macros::{Board, BAND, COUNT, SAYS, SNARE};

pub const ACCENT: &str = "utility";
pub const WIDTH: f64 = 860.0;
pub const HEIGHT: f64 = 600.0;
const HEADER: f64 = 48.0;
const HELP: f64 = 28.0;
const FOOT: f64 = 56.0;
const ROW: f64 = 25.0;
const TOP: f64 = HEADER + 34.0;
const BOTTOM: f64 = HEIGHT - HELP - FOOT;
const MIDDLE: f64 = 400.0;
const BUILD: Rect = Rect::new(WIDTH - 156.0, BOTTOM + 11.0, WIDTH - 20.0, BOTTOM + 45.0);
const REBUILD: Rect = Rect::new(BUILD.x0 - 148.0, BUILD.y0, BUILD.x0 - 12.0, BUILD.y1);
/// A drum's page: the way back, its EQ and its dials.
const BACK: Rect = Rect::new(MIDDLE + 12.0, HEADER + 6.0, MIDDLE + 110.0, HEADER + 30.0);
const CURVE: Rect = Rect::new(MIDDLE + 24.0, TOP + 2.0, WIDTH - 24.0, TOP + 162.0);
const DIAL: f64 = 66.0;
/// The curve's range: ±this, dB, and 20 Hz…20 kHz.
const RANGE_DB: f64 = 18.0;
const LOW_HZ: f64 = 20.0;
const DECADES: f64 = 3.0;
/// Text is placed by the top of its line: this far above the middle of its row.
const LINE: f64 = 7.5;
/// How often the project is asked whether it has changed.
const LOOK: Duration = Duration::from_millis(250);

/// What a track can be said to be, and last that it is none of these.
const PARTS: [&str; 15] = ["Kick", "Snare", "Tom", "Hat, ride", "Overhead", "Drum room", "Percussion", "Bass", "Guitar", "Lead guitar", "Acoustic guitar", "Keys", "Vocal", "Backing vocal", "Leave alone"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    Part(usize),
    Track,
    After(usize),
    Build,
    Rebuild,
    /// A track that has macros, on either side.
    Open,
    Back,
    Dial(usize),
    /// A macro's band on the curve.
    Node(usize),
}

/// The macros as the dials see them: a parameter each, in dB from what was built.
struct Macros<'a>(&'a Arc<Desk>);

impl Macros<'_> {
    fn of(id: &str) -> usize {
        SNARE.iter().position(|s| s.id == id).unwrap_or(0)
    }
}

impl ParamHost for Macros<'_> {
    fn normalized(&self, id: &str) -> f32 {
        let i = Self::of(id);
        let s = SNARE[i];
        s.normalize(self.0.stands(i).unwrap_or(0.0).clamp(s.min, s.max))
    }
    fn plain(&self, id: &str, normalized: f32) -> f32 {
        // (The middle is exactly what was built.)
        let v = SNARE[Self::of(id)].denormalize(normalized);
        if v.abs() < 1e-3 { 0.0 } else { v }
    }
    fn normalize(&self, id: &str, plain: f32) -> f32 {
        SNARE[Self::of(id)].normalize(plain)
    }
    fn default_normalized(&self, _: &str) -> f32 {
        0.5
    }
    fn begin_gesture(&self, id: &str) {
        self.0.take(Self::of(id), self.plain(id, self.normalized(id)));
    }
    fn set_normalized(&self, id: &str, normalized: f32) {
        self.0.turn(Self::of(id), self.plain(id, normalized));
    }
    fn end_gesture(&self, id: &str) {
        self.0.let_go(Self::of(id));
    }
}

pub struct MixView {
    desk: Arc<Desk>,
    shown: Arc<Picture>,
    /// The desk's count when `shown` was taken, and when it was last drawn. (An answer that comes
    /// between the two is not taken for drawn.)
    taken: u32,
    drawn: Option<u32>,
    looked: Option<Instant>,
    /// Lines scrolled away on the left and on the right.
    first: [usize; 2],
    over: Option<Over>,
    menu: Option<(usize, Dropdown)>,
    board: Option<Arc<Board>>,
    /// Whether the macros are open; `None`: as soon as there is nothing to build.
    open: Option<bool>,
    dials: [Knob; COUNT],
    /// The band in the hand: its macro, where the hand was, and where the macro is.
    node: Option<(usize, f64, f32)>,
    /// It was Rebuild that was pressed last.
    rebuilds: bool,
}

impl Drop for MixView {
    fn drop(&mut self) {
        self.desk.window_gone();
    }
}

fn dial(i: usize) -> Knob {
    let at = Point::new(MIDDLE + 92.0 + 138.0 * (i % 3) as f64, CURVE.y1 + 62.0 + 110.0 * (i / 3) as f64);
    let mut k = Knob::new(SNARE[i], SNARE[i].name, KnobKind::Bipolar, at, DIAL);
    k.label = ["BODY", "CRACK", "WIRES", "RING", "SMASH", "ROOM"][i];
    k
}

fn hz_at(x: f64) -> f64 {
    LOW_HZ * 10f64.powf(DECADES * (x - CURVE.x0) / CURVE.width())
}

fn x_of(hz: f64) -> f64 {
    CURVE.x0 + CURVE.width() * (hz / LOW_HZ).log10() / DECADES
}

fn y_of(db: f64) -> f64 {
    (CURVE.center().y - db / RANGE_DB * CURVE.height() / 2.0).clamp(CURVE.y0 + 2.0, CURVE.y1 - 2.0)
}

/// Lines that fit.
fn room() -> usize {
    ((BOTTOM - TOP - 6.0) / ROW) as usize
}

impl MixView {
    pub fn new(desk: Arc<Desk>) -> Self {
        Self { taken: desk.changes(), shown: desk.picture(), desk, drawn: None, looked: None, first: [0; 2], over: None, menu: None, board: None, open: None, dials: std::array::from_fn(dial), node: None, rebuilds: false }
    }

    /// A track is a source when it holds no others and is fed by none: those have a part.
    fn source(&self, i: usize) -> bool {
        self.shown.tracks.get(i).is_some_and(|t| !t.is_folder && !t.is_return)
    }

    fn part_rect(&self, i: usize) -> Rect {
        let y = TOP + (i as f64 - self.first[0] as f64) * ROW;
        Rect::new(MIDDLE - 160.0, y + 2.0, MIDDLE - 20.0, y + ROW - 2.0)
    }

    /// Where a track's part is (tests, pictures).
    pub fn part_point(&self, i: usize) -> Point {
        self.part_rect(i).center()
    }

    pub fn build_point() -> Point {
        BUILD.center()
    }

    pub fn rebuild_point() -> Point {
        REBUILD.center()
    }

    /// Where macro `i`'s dial is.
    pub fn dial_point(i: usize) -> Point {
        dial(i).center
    }

    /// Where the way back from the macros is.
    pub fn back_point() -> Point {
        BACK.center()
    }

    /// Where macro `i`'s band is on the curve.
    pub fn node_point(&self, i: usize) -> Option<Point> {
        let b = self.board.as_ref().filter(|b| b.stands[i].is_some())?.bands.get(BAND[i]?)?;
        Some(Point::new(x_of(b.freq), y_of(b.gain_db)))
    }

    /// Whether the macros are what the right side shows.
    pub fn shows_macros(&self) -> bool {
        self.board.is_some() && self.open.unwrap_or(self.shown.plan.is_empty())
    }

    /// Whether track `i` of the list has macros.
    fn has_macros(&self, i: usize) -> bool {
        self.board.as_ref().is_some_and(|b| b.track == i)
    }

    fn lines(&self, side: usize) -> usize {
        [self.shown.tracks.len(), self.shown.order.len()][side]
    }

    fn scroll(&mut self, side: usize, by: isize) -> bool {
        let first = self.first[side].saturating_add_signed(by).min(self.lines(side).saturating_sub(room()));
        std::mem::replace(&mut self.first[side], first) != first
    }

    fn at(&self, p: Point) -> Option<Over> {
        if BUILD.contains(p) {
            return Some(Over::Build);
        }
        if REBUILD.contains(p) && self.desk.can_rebuild() {
            return Some(Over::Rebuild);
        }
        if p.x > MIDDLE && self.shows_macros() {
            if BACK.contains(p) {
                return Some(Over::Back);
            }
            let near = (0..COUNT).filter_map(|i| Some((i, self.node_point(i)?.distance(p)))).filter(|n| n.1 < 11.0).min_by(|a, b| a.1.total_cmp(&b.1));
            return near.map(|n| Over::Node(n.0)).or_else(|| (0..COUNT).find(|&i| self.dials[i].bounds().contains(p)).map(Over::Dial));
        }
        if !(TOP..BOTTOM).contains(&p.y) || !(0.0..WIDTH).contains(&p.x) {
            return None;
        }
        let side = usize::from(p.x > MIDDLE);
        let line = ((p.y - TOP) / ROW) as usize;
        let i = line + self.first[side];
        if line >= room() || i >= self.lines(side) {
            return None;
        }
        Some(match side {
            0 if self.source(i) && self.part_rect(i).contains(p) => Over::Part(i),
            0 if self.has_macros(i) => Over::Open,
            0 => Over::Track,
            _ if matches!(self.shown.order[i].0, Place::Old(t) if self.has_macros(t)) => Over::Open,
            _ => Over::After(i),
        })
    }

    fn unsure(&self) -> usize {
        (0..self.shown.tracks.len()).filter(|&i| self.source(i) && self.shown.tracks[i].is.is_some_and(|g| !g.sure)).count()
    }

    fn help(&self) -> String {
        match self.over {
            Some(Over::Part(i)) if self.shown.tracks[i].is.is_some_and(|g| !g.sure) => "A guess — click to say what it is".into(),
            Some(Over::Part(_)) => "What this track is — click to change it".into(),
            Some(Over::Track) => "Your tracks, as they are now".into(),
            Some(Over::After(i)) => match self.shown.order.get(i) {
                Some((Place::New(n), _)) => self.shown.plan.new[*n].chain.effects().join("  ›  "),
                _ => "Yours, with everything on it".into(),
            },
            Some(Over::Open) => "Its macros".into(),
            Some(Over::Back) => "All tracks".into(),
            Some(Over::Dial(i) | Over::Node(i)) if self.board.as_ref().is_none_or(|b| b.stands[i].is_none()) => format!("{}: {} — not on these tracks yet, Rebuild puts it there", SNARE[i].name, SAYS[i]),
            Some(Over::Dial(i) | Over::Node(i)) => format!("{}: {} — double click: as built", SNARE[i].name, SAYS[i]),
            Some(Over::Rebuild) if self.desk.listening().is_none() => "Listens again and sets Mite Mix's own effects anew — faders, sends and your effects stay, undo brings the old ones back".into(),
            Some(Over::Rebuild) => "Listening to your tracks — click to stop, nothing has changed yet".into(),
            Some(Over::Build) if self.desk.listening().is_some() => "Listening to your tracks — click to stop, nothing has changed yet".into(),
            Some(Over::Build) => "Listens, then adds what is lit, in one undo step — nothing of yours is changed".into(),
            None => "Mite Mix — sets up the mix, never touches the sound".into(),
        }
    }

    fn draw_tracks(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        for (i, t) in self.shown.tracks.iter().enumerate().skip(self.first[0]).take(room()) {
            let y = TOP + (i - self.first[0]) as f64 * ROW + ROW / 2.0;
            let depth = std::iter::successors(t.folder, |f| self.shown.tracks[*f].folder).count();
            let x = 20.0 + 14.0 * depth.min(6) as f64;
            let source = self.source(i);
            fitted(cx, &t.name, x, y, self.part_rect(i).x0 - x - 10.0, if source { theme.text_hi } else { theme.text_mid }, if t.is_folder { 700.0 } else { 500.0 });
            if self.has_macros(i) {
                self.draw_more(cx, MIDDLE - 28.0, y);
            }
            if !source {
                continue;
            }
            let r = self.part_rect(i);
            let (hot, asks) = (self.over == Some(Over::Part(i)), t.is.is_some_and(|g| !g.sure));
            let edge = if asks { theme.warn } else if hot { theme.text_mid } else { theme.panel_control_border };
            raised(cx.scene, RoundedRect::from_rect(r, 6.0), theme.panel_control, edge, false);
            let ink = match t.is { None => theme.text_lo, Some(_) if asks => theme.warn, Some(_) => theme.text_hi };
            cx.text.draw(cx.scene, t.is.map_or("—", |g| g.part.name()), r.x0 + 10.0, y - LINE, TextStyle::BODY, ink, Align::Left);
            if asks {
                cx.text.draw(cx.scene, "?", r.x1 - 10.0, y - LINE, TextStyle::BODY.weighted(800.0), theme.warn, Align::Right);
            }
        }
    }

    fn draw_after(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        let p = &self.shown;
        for (line, (place, depth)) in p.order.iter().enumerate().skip(self.first[1]).take(room()) {
            let y = TOP + (line - self.first[1]) as f64 * ROW + ROW / 2.0;
            let x = MIDDLE + 24.0 + 18.0 * *depth as f64;
            // The folder's line down to each of its tracks.
            if *depth > 0 {
                let l = x - 12.0;
                // Up to the track before it in the same folder, or to the folder's own name.
                let above = (0..line).rev().find(|&k| p.order[k].1 <= *depth).unwrap_or(0);
                let gap = if p.order[above].1 < *depth { 9.0 } else { 0.0 };
                let from = (y - (line - above) as f64 * ROW + gap).max(TOP);
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((l, from), (l, y)));
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((l, y), (l + 7.0, y)));
            }
            match *place {
                Place::Old(i) => {
                    if self.has_macros(i) {
                        self.draw_more(cx, WIDTH - 30.0, y);
                    }
                    let kit = if p.plan.kit.contains(&i) { 64.0 } else { 0.0 };
                    fitted(cx, &p.tracks[i].name, x, y, WIDTH - 20.0 - x - kit, theme.text_mid, 500.0);
                    if kit > 0.0 {
                        cx.text.draw(cx.scene, "+ Mite Kit", WIDTH - 24.0, y - LINE, TextStyle::BODY.weighted(500.0), theme.gain_up, Align::Right);
                    }
                }
                Place::New(i) => {
                    let n = &p.plan.new[i];
                    let dot = RoundedRect::from_rect(Rect::from_center_size((x + 3.0, y), (6.0, 6.0)), 3.0);
                    glow_fill(cx, &dot, theme.gain_up, 4.0);
                    let w = cx.text.draw(cx.scene, n.name, x + 13.0, y - LINE, TextStyle::BODY.weighted(700.0), theme.text_hi, Align::Left);
                    let from: Vec<&str> = p.plan.sends.iter().filter(|s| s.to == *place).map(|s| match s.from { Place::Old(i) => p.tracks[i].name.as_str(), Place::New(i) => p.plan.new[i].name }).collect();
                    let from = if from.is_empty() { String::new() } else { format!("‹ {}", from.join(", ")) };
                    let left = x + 13.0 + f64::from(w) + 12.0;
                    fitted(cx, &from, left, y, WIDTH - 20.0 - left, theme.gain_up, 500.0);
                }
            }
        }
    }

    /// Marks a track whose macros can be opened.
    fn draw_more(&self, cx: &mut DrawCx<'_>, x: f64, y: f64) {
        let mut p = BezPath::new();
        p.move_to((x - 2.5, y - 4.0));
        p.line_to((x + 2.0, y));
        p.line_to((x - 2.5, y + 4.0));
        let ink = if self.over == Some(Over::Open) || self.shows_macros() { cx.theme.text_hi } else { cx.theme.gain_up };
        cx.scene.stroke(&Stroke::new(1.8).with_caps(mite_ui::kurbo::Cap::Round).with_join(mite_ui::kurbo::Join::Round), Affine::IDENTITY, ink, None, &p);
    }

    fn draw_macros(&self, cx: &mut DrawCx<'_>, board: &Board) {
        let theme = cx.theme;
        let mut back = BezPath::new();
        let y = HEADER + 19.0;
        back.move_to((MIDDLE + 29.0, y - 4.0));
        back.line_to((MIDDLE + 24.5, y));
        back.line_to((MIDDLE + 29.0, y + 4.0));
        let ink = if self.over == Some(Over::Back) { theme.text_hi } else { theme.text_mid };
        cx.scene.stroke(&Stroke::new(1.8).with_caps(mite_ui::kurbo::Cap::Round).with_join(mite_ui::kurbo::Join::Round), Affine::IDENTITY, ink, None, &back);
        cx.text.draw(cx.scene, "SNARE", MIDDLE + 38.0, HEADER + 12.0, TextStyle::LABEL, ink, Align::Left);

        let frame = RoundedRect::from_rect(CURVE, 8.0);
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &frame);
        for hz in [100.0, 1000.0, 10_000.0] {
            let x = x_of(hz);
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((x, CURVE.y0), (x, CURVE.y1)));
            cx.text.draw(cx.scene, if hz < 1000.0 { "100" } else if hz < 10_000.0 { "1k" } else { "10k" }, x + 4.0, CURVE.y1 - 15.0, TextStyle::LABEL, theme.text_lo, Align::Left);
        }
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((CURVE.x0, CURVE.center().y), (CURVE.x1, CURVE.center().y)));
        let steps = CURVE.width() as usize / 2;
        let (mut curve, mut under) = (BezPath::new(), BezPath::new());
        under.move_to((CURVE.x0, CURVE.center().y));
        let mut inside = false;
        for k in 0..=steps {
            let x = CURVE.x0 + CURVE.width() * k as f64 / steps as f64;
            let db: f64 = board.bands.iter().filter(|b| b.enabled).map(|b| analog_response_db(b, hz_at(x))).sum();
            let p = (x, y_of(db));
            under.line_to(p);
            // (Where it leaves the picture the line ends.)
            if db.abs() < RANGE_DB - 0.3 {
                if inside { curve.line_to(p) } else { curve.move_to(p) }
                inside = true;
            } else {
                inside = false;
            }
        }
        under.line_to((CURVE.x1, CURVE.center().y));
        under.close_path();
        cx.scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &frame);
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.accent.multiply_alpha(0.14), None, &under);
        cx.scene.pop_layer();
        glow_stroke(cx, &curve, 2.0, theme.accent, theme.accent, 2.5);

        let lit = |i: usize| matches!(self.over, Some(Over::Dial(k) | Over::Node(k)) if k == i) || self.node.is_some_and(|n| n.0 == i) || self.dials[i].is_dragging();
        for i in 0..COUNT {
            if let Some(p) = self.node_point(i) {
                let (r, ink) = if lit(i) { (6.5, theme.text_hi) } else { (4.5, theme.accent) };
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &Circle::new(p, r + 2.0));
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, ink, None, &Circle::new(p, r));
            }
        }
        let macros = Macros(&self.desk);
        for (i, k) in self.dials.iter().enumerate() {
            let there = board.stands[i].is_some();
            if !there {
                cx.scene.push_layer(Fill::NonZero, mite_ui::peniko::BlendMode::default(), 0.3, Affine::IDENTITY, &k.bounds().inflate(12.0, 12.0));
            }
            k.draw(&mut DrawCx { scene: cx.scene, theme: cx.theme, text: cx.text, host: &macros, size: cx.size, fx: cx.fx });
            if !there {
                cx.scene.pop_layer();
            }
        }
    }

    /// A hand on the curve or on a dial.
    fn macro_event(&mut self, event: &UiEvent) -> bool {
        let desk = self.desk.clone();
        let host = Macros(&desk);
        match (*event, self.node) {
            (UiEvent::PointerMove { pos, mods }, Some((i, y, v))) => {
                let per_px = 2.0 * RANGE_DB / CURVE.height() * if mods.fine() { 0.1 } else { 1.0 };
                let to = (v + ((y - pos.y) * per_px) as f32).clamp(SNARE[i].min, SNARE[i].max);
                self.node = Some((i, pos.y, to));
                host.set_normalized(SNARE[i].id, SNARE[i].normalize(to));
                return true;
            }
            (UiEvent::PointerUp { button: MouseButton::Left, .. }, Some((i, ..))) => {
                self.node = None;
                host.end_gesture(SNARE[i].id);
                return true;
            }
            (UiEvent::PointerDown { pos, button: MouseButton::Left, .. }, None) => {
                if let Some(Over::Node(i)) = self.at(pos) {
                    host.begin_gesture(SNARE[i].id);
                    self.node = Some((i, pos.y, host.plain(SNARE[i].id, host.normalized(SNARE[i].id))));
                    return true;
                }
            }
            (UiEvent::DoubleClick { pos, .. }, _) => {
                if let Some(Over::Node(i)) = self.at(pos) {
                    self.node = None;
                    host.begin_gesture(SNARE[i].id);
                    host.set_normalized(SNARE[i].id, 0.5);
                    host.end_gesture(SNARE[i].id);
                    return true;
                }
            }
            (_, Some(_)) => return false,
            _ => {}
        }
        let Some(board) = self.board.clone() else { return false };
        // (All of them hear of it, so that one left by the pointer goes dark.)
        (0..COUNT).filter(|&i| board.stands[i].is_some()).fold(false, |any, i| self.dials[i].event(event, &host) | any)
    }

    fn holds(&self) -> bool {
        self.node.is_some() || self.dials.iter().any(|k| k.is_dragging() || k.is_typing())
    }

    fn draw_bar(&self, cx: &mut DrawCx<'_>, side: usize, x: f64) {
        let lines = self.lines(side);
        if lines > room() {
            let (top, h) = (TOP, BOTTOM - TOP - 6.0);
            let at = |k: usize| top + h * k as f64 / lines as f64;
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, cx.theme.text_lo, None, &RoundedRect::new(x, at(self.first[side]), x + 3.0, at(self.first[side] + room()), 1.5));
        }
    }
}

/// `text` on the line with its middle at `y`, cut short where there is no more `room`.
fn fitted(cx: &mut DrawCx<'_>, text: &str, x: f64, y: f64, room: f64, color: Color, weight: f32) {
    let style = TextStyle::BODY.weighted(weight);
    let all = text.chars().count();
    let shown = (0..=all).rev().map(|n| if n == all { text.to_owned() } else { text.chars().take(n).collect::<String>().trim_end().to_owned() + "…" }).find(|t| f64::from(cx.text.measure(t, style)) <= room);
    if let Some(t) = shown {
        cx.text.draw(cx.scene, &t, x, y - LINE, style, color, Align::Left);
    }
}

impl View for MixView {
    fn logical_size(&self) -> (f64, f64) {
        (WIDTH, HEIGHT)
    }

    fn draw(&mut self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        self.drawn = Some(self.taken);
        let line = |cx: &mut DrawCx<'_>, a: (f64, f64), b: (f64, f64)| cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, cx.theme.line, None, &Line::new(a, b));
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &Rect::new(0.0, 0.0, WIDTH, HEIGHT));
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.display, None, &Rect::new(0.0, HEADER, WIDTH, BOTTOM));
        draw_mark(cx, 14.0, 11.0, 26.0);
        draw_title(cx, 48.0, 14.0, "Mix");
        line(cx, (0.0, HEADER - 0.5), (WIDTH, HEADER - 0.5));
        line(cx, (0.0, BOTTOM - 0.5), (WIDTH, BOTTOM - 0.5));
        line(cx, (MIDDLE, HEADER), (MIDDLE, BOTTOM));
        cx.text.draw(cx.scene, "TRACKS", 20.0, HEADER + 12.0, TextStyle::LABEL, theme.text_lo, Align::Left);
        self.draw_tracks(cx);
        match self.board.clone().filter(|_| self.shows_macros()) {
            Some(board) => self.draw_macros(cx, &board),
            None => {
                cx.text.draw(cx.scene, "AFTER BUILD", MIDDLE + 24.0, HEADER + 12.0, TextStyle::LABEL, theme.text_lo, Align::Left);
                self.draw_after(cx);
                self.draw_bar(cx, 1, WIDTH - 9.0);
            }
        }
        self.draw_bar(cx, 0, MIDDLE - 9.0);

        let new = self.shown.plan.new.len() + self.shown.plan.kit.len();
        let (note, unsure) = (self.desk.note(), self.unsure());
        let (says, ink) = match () {
            () if !self.desk.has_host() => ("Mite Mix works in REAPER only".to_owned(), theme.warn),
            () if !note.is_empty() => (note, theme.text_hi),
            () if unsure > 0 => (format!("{unsure} to check"), theme.warn),
            () if new == 0 => ("Nothing to add".to_owned(), theme.text_mid),
            () => (String::new(), theme.text_mid),
        };
        let again = self.desk.can_rebuild();
        fitted(cx, &says, 20.0, BUILD.center().y, if again { REBUILD.x0 } else { BUILD.x0 } - 40.0, ink, 600.0);
        let listening = self.desk.listening();
        let mut button = |r: Rect, name: &str, can: bool, over: Over| {
            raised(cx.scene, RoundedRect::from_rect(r, 8.0), theme.panel_control, if can { theme.gain_up } else { theme.panel_control_border }, theme.shadows);
            let listens = listening.filter(|_| self.rebuilds == (over == Over::Rebuild));
            if let Some(done) = listens {
                let filled = Rect { x1: r.x0 + r.width() * f64::from(done), ..r };
                cx.scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &RoundedRect::from_rect(r.inset(-1.0), 7.0));
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.gain_up.multiply_alpha(0.3), None, &filled);
                cx.scene.pop_layer();
            }
            if can && self.over == Some(over) {
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.gain_up.multiply_alpha(0.16), None, &RoundedRect::from_rect(r, 8.0));
            }
            cx.text.draw(cx.scene, if listens.is_some() { "Listening" } else { name }, r.center().x, r.center().y - 8.5, TextStyle::BODY.sized(13.5).weighted(700.0), if can { theme.text_hi } else { theme.text_disabled }, Align::Center);
        };
        button(BUILD, "Build", new > 0, Over::Build);
        if again {
            button(REBUILD, "Rebuild", true, Over::Rebuild);
        }

        Help::default().text(self.help()).draw(cx, Rect::new(0.0, HEIGHT - HELP, WIDTH, HEIGHT));
        if let Some((_, menu)) = &self.menu {
            menu.draw(cx, theme.accent, |_, _, _, _| {});
        }
    }

    fn event(&mut self, event: &UiEvent, _host: &dyn ParamHost) -> bool {
        if let Some((i, menu)) = &mut self.menu {
            let i = *i;
            if matches!(event, UiEvent::KeyDown { key: Key::Escape, .. }) {
                self.menu = None;
                return true;
            }
            match menu.event(event) {
                DropdownEvent::Open => {}
                DropdownEvent::Closed => self.menu = None,
                DropdownEvent::Picked(k) => {
                    self.menu = None;
                    self.desk.say(i, Part::ALL.get(k).copied());
                    self.shown = self.desk.picture();
                }
            }
            return true;
        }
        if self.shows_macros() && self.macro_event(event) {
            if let (UiEvent::PointerMove { pos, .. }, false) = (event, self.holds()) {
                self.over = self.at(*pos);
            }
            return true;
        }
        match *event {
            UiEvent::PointerMove { .. } if self.holds() => false,
            UiEvent::PointerMove { pos, .. } => {
                let over = self.at(pos);
                std::mem::replace(&mut self.over, over) != over
            }
            UiEvent::PointerLeft => self.over.take().is_some(),
            UiEvent::Wheel { pos, lines, .. } => {
                let moved = self.scroll(usize::from(pos.x > MIDDLE), if lines > 0.0 { -3 } else { 3 });
                self.over = self.at(pos);
                moved
            }
            UiEvent::PointerDown { pos, button: MouseButton::Left, .. } | UiEvent::DoubleClick { pos, .. } => match self.at(pos) {
                Some(Over::Part(i)) => {
                    let now = self.shown.tracks[i].is.map_or(PARTS.len() - 1, |g| Part::ALL.iter().position(|p| *p == g.part).unwrap_or(0));
                    self.menu = Some((i, Dropdown::new(self.part_rect(i), &PARTS, now, (HEADER, HEIGHT - HELP)).without_icons()));
                    true
                }
                Some(Over::Open) => {
                    self.open = Some(true);
                    self.over = None;
                    true
                }
                Some(Over::Back) => {
                    self.open = Some(false);
                    self.over = None;
                    true
                }
                Some(Over::Build | Over::Rebuild) if self.desk.listening().is_some() => {
                    self.desk.stop();
                    true
                }
                Some(Over::Rebuild) => {
                    self.rebuilds = true;
                    self.desk.rebuild(self.shown.clone());
                    true
                }
                Some(Over::Build) => {
                    self.rebuilds = false;
                    self.open = None;
                    self.desk.build(self.shown.clone());
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn tick(&mut self, _host: &dyn ParamHost) -> bool {
        if self.looked.is_none_or(|t| t.elapsed() > LOOK) {
            self.looked = Some(Instant::now());
            self.desk.look();
        }
        // (The count first: what changes after it is for the next time.)
        self.taken = self.desk.changes();
        self.board = self.desk.board();
        let now = self.desk.picture();
        if !Arc::ptr_eq(&now, &self.shown) {
            // (A menu of a list that is no more.)
            if now.seen != self.shown.seen {
                self.menu = None;
                self.over = None;
            }
            self.shown = now;
            self.scroll(0, 0);
            self.scroll(1, 0);
        }
        self.drawn != Some(self.taken)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_menu_lists_every_part_in_order() {
        let names: Vec<&str> = mite_session::Part::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(names, super::PARTS[..names.len()]);
    }
}
