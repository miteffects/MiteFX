//! Mite Mix's window: on the left the project's tracks and what each is taken for, on the right the
//! project as Build would leave it, what is new lit, or the macros of a drum that is built.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mite_session::{Part, Place};
use mite_ui::kurbo::{Affine, BezPath, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::paint::{glow_fill, icon_button, raised};
use mite_ui::peniko::{Color, Fill};
use mite_ui::widgets::brand::{draw_mark, draw_title};
use mite_ui::widgets::dropdown::{Dropdown, DropdownEvent};
use mite_ui::widgets::knob::{Knob, KnobKind};
use mite_ui::widgets::Help;
use mite_ui::{Align, DrawCx, Key, MouseButton, ParamHost, TextStyle, UiEvent, View};

use crate::desk::{Desk, Picture, NOTHING};
use crate::menu::{Asked, SoundMenu};
use crate::macros::{Board, KINDS, MICS};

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
/// The kept sounds.
const SOUND: Rect = Rect::new(WIDTH - 232.0, 9.0, WIDTH - 20.0, 39.0);
/// A drum's page: the way back and its dials.
const BACK: Rect = Rect::new(MIDDLE + 12.0, HEADER + 6.0, MIDDLE + 32.0, HEADER + 32.0);
const DIAL: f64 = 78.0;
/// So many of [`KINDS`] are drums.
const DRUMS: usize = 4;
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
    Sound,
    /// A track that has macros, on either side.
    /// A drum's macros, by its place in [`KINDS`].
    Open(usize),
    Back,
    Dial(usize),
}

/// The macros as the dials see them: a parameter each.
struct Macros<'a>(&'a Arc<Desk>, usize);

impl Macros<'_> {
    fn of(&self, id: &str) -> (usize, usize) {
        (self.1, KINDS[self.1].dials.iter().position(|s| s.id == id).unwrap_or(0))
    }

    fn spec(&self, id: &str) -> mite_core::ParamSpec {
        KINDS[self.1].dials[self.of(id).1]
    }
}

impl ParamHost for Macros<'_> {
    fn normalized(&self, id: &str) -> f32 {
        let s = self.spec(id);
        s.normalize(self.0.stands(self.of(id)).unwrap_or(0.0).clamp(s.min, s.max))
    }
    fn plain(&self, id: &str, normalized: f32) -> f32 {
        // (At 0 exactly nothing is done.)
        let v = self.spec(id).denormalize(normalized);
        if v.abs() < 1e-3 { 0.0 } else { v }
    }
    fn normalize(&self, id: &str, plain: f32) -> f32 {
        self.spec(id).normalize(plain)
    }
    fn default_normalized(&self, id: &str) -> f32 {
        let s = self.spec(id);
        s.normalize(s.default)
    }
    fn begin_gesture(&self, id: &str) {
        self.0.take(self.of(id), self.plain(id, self.normalized(id)));
    }
    fn set_normalized(&self, id: &str, normalized: f32) {
        self.0.turn(self.of(id), self.plain(id, normalized));
    }
    fn end_gesture(&self, id: &str) {
        self.0.let_go(self.of(id));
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
    sounds: Option<SoundMenu>,
    boards: Arc<Vec<Board>>,
    /// The drum whose macros are shown, by its place in [`KINDS`].
    page: usize,
    /// Whether the macros are open; `None`: as soon as there is nothing to build.
    open: Option<bool>,
    dials: Vec<Vec<Knob>>,
    /// It was Rebuild that was pressed last.
    rebuilds: bool,
}

impl Drop for MixView {
    fn drop(&mut self) {
        self.desk.window_gone();
    }
}

const GUITARS: [&str; 11] = ["TIGHT", "BODY", "MUD", "HONK", "BITE", "FIZZ", "AIR", "DRIVE", "SQUEEZE", "SPACE", "ECHO"];
const VOICES: [&str; 12] = ["LOW CUT", "CHEST", "BOX", "HARSH", "FRONT", "AIR", "ESS", "SQUEEZE", "FAT", "DOUBLE", "ECHO", "SPACE"];

fn dial(page: usize, i: usize) -> Knob {
    let spec = KINDS[page].dials[i];
    let at = Point::new(MIDDLE + 74.0 + 104.0 * (i % 4) as f64, TOP + 70.0 + 138.0 * (i / 4) as f64);
    let mut k = Knob::new(spec, spec.name, if spec.min < 0.0 { KnobKind::Bipolar } else { KnobKind::Unipolar }, at, DIAL);
    let names: [&[&str]; KINDS.len()] = [&["WEIGHT", "THUMP", "BOX", "KNOCK", "CLICK", "EDGE", "SUB"], &["BODY", "BOX", "CRACK", "SNAP", "SIZZLE", "RING", "WIRES"], &["WEIGHT", "BODY", "BOX", "KNOCK", "STICK", "EDGE", "FLOOR"], &["KIT", "BOX", "HARSH", "PING", "AIR", "WASH", "DRIVE", "GLUE", "SMASH", "ROOM"], &["DEEP", "WEIGHT", "MUD", "GROWL", "PICK", "STRING", "AMP", "DRIVE", "SQUEEZE", "DIRT"], &GUITARS, &GUITARS, &["TIGHT", "BOOM", "BOX", "WOOD", "HARSH", "PICK", "AIR", "DRIVE", "SQUEEZE", "SPACE", "ECHO"], &["LOW CUT", "BODY", "MUD", "NOSE", "HARSH", "FRONT", "AIR", "DRIVE", "SQUEEZE", "SPACE"], &VOICES, &VOICES];
    k.label = names[page].get(i).copied().unwrap_or_else(|| ["DRIVE", "PUNCH", "SMASH", "ROOM"][i - 7]);
    k
}

/// Lines that fit.
fn room() -> usize {
    ((BOTTOM - TOP - 6.0) / ROW) as usize
}

impl MixView {
    pub fn new(desk: Arc<Desk>) -> Self {
        Self { taken: desk.changes(), shown: desk.picture(), desk, drawn: None, looked: None, first: [0; 2], over: None, menu: None, sounds: None, boards: Arc::default(), page: 0, open: None, dials: (0..KINDS.len()).map(|p| (0..KINDS[p].dials.len()).map(|i| dial(p, i)).collect()).collect(), rebuilds: false }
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

    pub fn sound_point() -> Point {
        SOUND.center()
    }

    /// Where row `i` of the open list of sounds is.
    pub fn sound_row_point(&self, i: usize) -> Option<Point> {
        self.sounds.as_ref().map(|m| m.row_point(i))
    }

    fn open_sounds(&mut self) {
        let builds = !self.shown.plan.is_empty();
        let sounds = self.desk.sounds();
        let saves = self.desk.can_rebuild();
        if saves || !sounds.is_empty() {
            self.sounds = Some(SoundMenu::new(SOUND, sounds, self.desk.sound().map(|s| s.0), saves, builds));
        } else {
            self.desk.look();
        }
    }

    fn sounds_event(&mut self, event: &UiEvent) {
        let Some(menu) = &mut self.sounds else { return };
        let asked = menu.event(event);
        if asked != Asked::Nothing {
            self.sounds = None;
        }
        match asked {
            Asked::Nothing | Asked::Close => {}
            Asked::Save(name) => self.desk.keep(&name),
            Asked::Load(name) => self.desk.load(self.shown.clone(), &name),
            Asked::Measure => self.desk.no_sound(),
        }
    }

    fn draw_sound(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        let sound = self.desk.sound();
        let ink = icon_button(cx.scene, theme, SOUND, theme.panel_control, self.over == Some(Over::Sound), self.sounds.is_some(), theme.gain_up);
        let (name, lit) = sound.as_ref().map_or(("Sounds", false), |s| (s.0.as_str(), true));
        fitted(cx, name, SOUND.x0 + 14.0, SOUND.center().y, SOUND.width() - 54.0, if lit { theme.text_hi } else { ink }, 600.0);
        if sound.as_ref().is_some_and(|s| s.1) {
            // The sound has moved on from the one kept.
            let w = f64::from(cx.text.measure(name, TextStyle::BODY.weighted(600.0))).min(SOUND.width() - 54.0);
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.gain_up, None, &mite_ui::kurbo::Circle::new((SOUND.x0 + 21.0 + w, SOUND.center().y), 2.5));
        }
        let c = Point::new(SOUND.x1 - 16.0, SOUND.center().y);
        let mut p = BezPath::new();
        p.move_to((c.x - 4.0, c.y - 2.0));
        p.line_to((c.x, c.y + 2.0));
        p.line_to((c.x + 4.0, c.y - 2.0));
        cx.scene.stroke(&Stroke::new(1.5).with_caps(mite_ui::kurbo::Cap::Round).with_join(mite_ui::kurbo::Join::Round), Affine::IDENTITY, ink, None, &p);
    }

    pub fn rebuild_point() -> Point {
        REBUILD.center()
    }

    /// Where macro `i`'s dial is.
    pub fn dial_point(i: usize) -> Point {
        dial(0, i).center
    }

    /// Where the way back from the macros is.
    pub fn back_point() -> Point {
        BACK.center()
    }

    /// Where the name of `KINDS[page]` is over the macros.
    pub fn page_point(page: usize) -> Point {
        Self::page_rect(page).center()
    }

    /// The drums in one row, everything else under them.
    fn page_rect(page: usize) -> Rect {
        let (x, y) = if page < DRUMS { (62.0 * page as f64, 6.0) } else { (58.0 * (page - DRUMS) as f64, 30.0) };
        Rect::new(MIDDLE + 32.0 + x, HEADER + y, MIDDLE + 90.0 + x, HEADER + y + 24.0)
    }

    fn board(&self) -> Option<&Board> {
        self.boards.iter().find(|b| b.kind == self.page)
    }

    /// Whether the macros are what the right side shows.
    pub fn shows_macros(&self) -> bool {
        self.board().is_some() && self.open.unwrap_or(self.shown.plan.is_empty())
    }

    /// Whether track `i` of the list has macros.
    fn has_macros(&self, i: usize) -> Option<usize> {
        self.boards.iter().find(|b| b.track == i).map(|b| b.kind)
    }

    fn lines(&self, side: usize) -> usize {
        [self.shown.tracks.len(), self.shown.order.len()][side]
    }

    fn scroll(&mut self, side: usize, by: isize) -> bool {
        let first = self.first[side].saturating_add_signed(by).min(self.lines(side).saturating_sub(room()));
        std::mem::replace(&mut self.first[side], first) != first
    }

    fn at(&self, p: Point) -> Option<Over> {
        if SOUND.contains(p) {
            return Some(Over::Sound);
        }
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
            if let Some(b) = self.boards.iter().find(|b| Self::page_rect(b.kind).contains(p)) {
                return Some(Over::Open(b.kind));
            }
            return (0..KINDS[self.page].dials.len()).find(|&i| self.dials[self.page][i].bounds().contains(p)).map(Over::Dial);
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
            0 => self.has_macros(i).map_or(Over::Track, Over::Open),
            _ => match self.shown.order[i].0 { Place::Old(t) => self.has_macros(t), Place::New(_) => None }.map_or(Over::After(i), Over::Open),
        })
    }

    fn unsure(&self) -> usize {
        (0..self.shown.tracks.len()).filter(|&i| self.source(i) && self.shown.tracks[i].is.is_some_and(|g| !g.sure)).count()
    }

    fn help(&self) -> String {
        if let Some(m) = &self.sounds {
            return m.help(!self.desk.can_rebuild()).into();
        }
        match self.over {
            Some(Over::Part(i)) if self.shown.tracks[i].is.is_some_and(|g| !g.sure) => "A guess — click to say what it is".into(),
            Some(Over::Part(_)) => "What this track is — click to change it".into(),
            Some(Over::Track) => "Your tracks, as they are now".into(),
            Some(Over::After(i)) => match self.shown.order.get(i) {
                Some((Place::New(n), _)) => self.shown.plan.new[*n].chain.effects().join("  ›  "),
                _ => "Yours, with everything on it".into(),
            },
            Some(Over::Open(_)) => "Its macros".into(),
            Some(Over::Sound) if !self.desk.can_rebuild() && self.desk.sounds().is_empty() => "Once something is built, all you set can be kept here for another project".into(),
            Some(Over::Sound) => "Keep all that was built as it is now, or load a sound you kept".into(),
            Some(Over::Back) => "All tracks".into(),
            Some(Over::Dial(i)) if self.board().is_none_or(|b| b.stands[i].is_none()) => format!("{}: {} — {}", KINDS[self.page].dials[i].name, KINDS[self.page].says[i], if MICS.contains(&KINDS[self.page].dials[i].id) { "there is none" } else if self.board().is_some_and(|b| self.desk.by_hand().contains(&b.track)) { "not on these tracks yet, Rebuild puts it there at 0 and leaves the rest as you set it" } else { "not on these tracks yet, Rebuild puts it there" }),
            Some(Over::Dial(i)) => format!("{}: {} — at {} nothing is done, double click takes it there", KINDS[self.page].dials[i].name, KINDS[self.page].says[i], if KINDS[self.page].dials[i].unit == "Hz" { "20 Hz" } else { "0" }),
            Some(Over::Rebuild) if self.desk.listening().is_none() && !self.desk.has_to_rebuild() => NOTHING.into(),
            Some(Over::Rebuild) if self.desk.listening().is_none() => "Listens again and sets anew what you have not set by hand — with Shift: everything but faders and sends".into(),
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
            if let Some(k) = self.has_macros(i) {
                self.draw_more(cx, k, MIDDLE - 28.0, y);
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
                    if let Some(k) = self.has_macros(i) {
                        self.draw_more(cx, k, WIDTH - 30.0, y);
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
    fn draw_more(&self, cx: &mut DrawCx<'_>, kind: usize, x: f64, y: f64) {
        let mut p = BezPath::new();
        p.move_to((x - 2.5, y - 4.0));
        p.line_to((x + 2.0, y));
        p.line_to((x - 2.5, y + 4.0));
        let ink = if self.over == Some(Over::Open(kind)) || (self.shows_macros() && self.page == kind) { cx.theme.text_hi } else { cx.theme.gain_up };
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
        for b in self.boards.iter() {
            let ink = if b.kind == self.page { theme.text_hi } else if self.over == Some(Over::Open(b.kind)) { theme.text_mid } else { theme.text_lo };
            cx.text.draw(cx.scene, &KINDS[b.kind].name.to_uppercase(), Self::page_rect(b.kind).x0 + 6.0, Self::page_rect(b.kind).y0 + 6.0, TextStyle::LABEL, ink, Align::Left);
        }

        let macros = Macros(&self.desk, self.page);
        for (i, k) in self.dials[self.page].iter().enumerate() {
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

    /// A hand on a dial.
    fn macro_event(&mut self, event: &UiEvent) -> bool {
        let desk = self.desk.clone();
        let host = Macros(&desk, self.page);
        let Some(board) = self.board().cloned() else { return false };
        // (All of them hear of it, so that one left by the pointer goes dark.)
        (0..KINDS[self.page].dials.len()).filter(|&i| board.stands[i].is_some()).fold(false, |any, i| self.dials[self.page][i].event(event, &host) | any)
    }

    fn holds(&self) -> bool {
        self.dials.iter().flatten().any(|k| k.is_dragging() || k.is_typing())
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
        self.draw_sound(cx);
        line(cx, (0.0, HEADER - 0.5), (WIDTH, HEADER - 0.5));
        line(cx, (0.0, BOTTOM - 0.5), (WIDTH, BOTTOM - 0.5));
        line(cx, (MIDDLE, HEADER), (MIDDLE, BOTTOM));
        cx.text.draw(cx.scene, "TRACKS", 20.0, HEADER + 12.0, TextStyle::LABEL, theme.text_lo, Align::Left);
        self.draw_tracks(cx);
        match self.board().cloned().filter(|_| self.shows_macros()) {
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
            button(REBUILD, "Rebuild", listening.is_some() || self.desk.has_to_rebuild(), Over::Rebuild);
        }

        Help::default().text(self.help()).draw(cx, Rect::new(0.0, HEIGHT - HELP, WIDTH, HEIGHT));
        if let Some((_, menu)) = &self.menu {
            menu.draw(cx, theme.accent, |_, _, _, _| {});
        }
        if let Some(menu) = &self.sounds {
            menu.draw(cx, theme.gain_up);
        }
    }

    fn event(&mut self, event: &UiEvent, _host: &dyn ParamHost) -> bool {
        if self.sounds.is_some() {
            self.sounds_event(event);
            return true;
        }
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
                Some(Over::Open(kind)) => {
                    self.page = kind;
                    self.open = Some(true);
                    self.over = None;
                    true
                }
                Some(Over::Sound) => {
                    self.open_sounds();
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
                    self.desk.rebuild(self.shown.clone(), matches!(*event, UiEvent::PointerDown { mods, .. } | UiEvent::DoubleClick { mods, .. } if mods.shift));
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
        self.boards = self.desk.boards();
        // (A page whose drum is gone, or was never there.)
        if let (None, Some(b)) = (self.board(), self.boards.first()) {
            self.page = b.kind;
        }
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

    /// Each dial is called what it does.
    #[test]
    fn every_dial_has_its_own_name() {
        for (p, k) in super::KINDS.iter().enumerate() {
            for (i, d) in k.dials.iter().enumerate() {
                assert_eq!(super::dial(p, i).label, d.name.to_uppercase(), "{}", k.name);
            }
        }
    }
}
