//! The list of kept sounds under the header's button: "Save as…" (or the name being typed), and
//! the sounds.

use mite_ui::kurbo::{Affine, BezPath, Cap, Join, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::paint::glass_panel;
use mite_ui::peniko::{Color, Fill};
use mite_ui::{Align, DrawCx, Key, MouseButton, TextStyle, UiEvent};

const ROW: f64 = 30.0;
/// Rows that are shown at once.
const ROOM: usize = 14;
const NAME_MAX: usize = 28;
/// What Build does without a sound.
const MEASURED: &str = "From your tracks";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    Save,
    Measured,
    Sound(usize),
}

/// What came of an event.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Nothing,
    Close,
    Save(String),
    Load(String),
    Measure,
}

pub struct SoundMenu {
    under: Rect,
    sounds: Vec<String>,
    current: Option<String>,
    rows: Vec<Row>,
    hover: Option<usize>,
    first: usize,
    naming: Option<String>,
}

impl SoundMenu {
    /// `saves`: there is something to keep. `builds`: there is something to build.
    pub fn new(under: Rect, sounds: Vec<String>, current: Option<String>, saves: bool, builds: bool) -> Self {
        let rows = saves.then_some(Row::Save).into_iter().chain(builds.then_some(Row::Measured)).chain((0..sounds.len()).map(Row::Sound)).collect();
        Self { under, sounds, current, rows, hover: None, first: 0, naming: None }
    }

    fn row(&self, line: usize) -> Rect {
        let y = self.under.y1 + 8.0 + line as f64 * ROW;
        Rect::new(self.under.x0, y, self.under.x1, y + ROW)
    }

    /// Where row `i` is (tests).
    pub fn row_point(&self, i: usize) -> Point {
        self.row(i.saturating_sub(self.first)).center()
    }

    fn at(&self, p: Point) -> Option<usize> {
        (0..self.rows.len().saturating_sub(self.first).min(ROOM)).find(|&k| self.row(k).contains(p)).map(|k| k + self.first)
    }

    /// The name suggested is the one loaded: Enter keeps it up to date.
    fn suggestion(&self) -> String {
        self.current.clone().unwrap_or_else(|| (1..).map(|n| format!("My mix {n}")).find(|n| !self.sounds.contains(n)).unwrap_or_default())
    }

    fn save(name: &str) -> Asked {
        if name.trim().is_empty() { Asked::Nothing } else { Asked::Save(name.trim().to_owned()) }
    }

    pub fn event(&mut self, event: &UiEvent) -> Asked {
        match *event {
            UiEvent::PointerMove { pos, .. } => self.hover = self.at(pos),
            UiEvent::PointerLeft => self.hover = None,
            UiEvent::Wheel { lines, .. } => {
                let most = self.rows.len().saturating_sub(ROOM);
                self.first = self.first.saturating_add_signed(if lines > 0.0 { -2 } else { 2 }).min(most);
            }
            UiEvent::KeyDown { key, mods } => match (&mut self.naming, key) {
                (Some(name), Key::Character(c)) if !(mods.ctrl || mods.meta) => {
                    if name.chars().count() < NAME_MAX {
                        name.push(c);
                    }
                }
                (Some(name), Key::Backspace) => {
                    name.pop();
                }
                (Some(name), Key::Enter) => return Self::save(name),
                (Some(_), Key::Escape) => self.naming = None,
                (None, Key::Escape) => return Asked::Close,
                _ => {}
            },
            UiEvent::PointerDown { pos, button: MouseButton::Left, .. } | UiEvent::DoubleClick { pos, .. } => match self.at(pos).map(|i| self.rows[i]) {
                Some(Row::Save) => match &self.naming {
                    Some(name) => return Self::save(name),
                    None => self.naming = Some(self.suggestion()),
                },
                Some(Row::Measured) => return Asked::Measure,
                Some(Row::Sound(i)) => return Asked::Load(self.sounds[i].clone()),
                None => return Asked::Close,
            },
            UiEvent::PointerDown { .. } => return Asked::Close,
            _ => {}
        }
        Asked::Nothing
    }

    /// What the help line says of it.
    pub fn help(&self, builds: bool) -> &'static str {
        match self.hover.and_then(|i| self.rows.get(i)) {
            Some(Row::Save) if self.naming.is_some() => "Type a name, Enter keeps it — a name that is there already is replaced",
            Some(Row::Save) => "Keeps all that was built as it is now: every effect, fader and send",
            Some(Row::Measured) => "Build listens to your tracks and sets everything by them",
            Some(Row::Sound(_)) if builds => "Build starts from this sound",
            Some(Row::Sound(_)) => "Sets all that was built to this sound, in one undo step",
            None => "Sounds you have kept",
        }
    }

    pub fn draw(&self, cx: &mut DrawCx<'_>, accent: Color) {
        let theme = cx.theme;
        let shown = self.rows.len().min(ROOM);
        let bounds = Rect::new(self.under.x0, self.under.y1 + 4.0, self.under.x1, self.row(shown.max(1) - 1).y1 + 4.0);
        if theme.shadows {
            cx.scene.draw_blurred_rounded_rect(Affine::translate((0.0, 10.0)), bounds, Color::from_rgba8(0, 0, 0, 140), 10.0, 16.0);
        }
        glass_panel(cx, RoundedRect::from_rect(bounds, 10.0), theme.blur_menu);
        for (k, row) in self.rows.iter().enumerate().skip(self.first).take(ROOM) {
            let r = self.row(k - self.first).inset((-4.0, -2.0));
            let shape = RoundedRect::from_rect(r, 6.0);
            let hot = self.hover == Some(k);
            if let (Row::Save, Some(name)) = (row, &self.naming) {
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.well, None, &shape);
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, accent, None, &shape);
                let w = cx.text.draw(cx.scene, name, r.x0 + 10.0, r.y0 + 5.0, TextStyle::BODY, theme.text_strong, Align::Left);
                let caret = r.x0 + 11.0 + f64::from(w);
                cx.scene.stroke(&Stroke::new(1.2), Affine::IDENTITY, accent, None, &Line::new((caret, r.y0 + 5.0), (caret, r.y1 - 5.0)));
                let c = Point::new(r.x1 - 16.0, r.center().y);
                let mut tick = BezPath::new();
                tick.move_to((c.x - 5.0, c.y));
                tick.line_to((c.x - 1.5, c.y + 3.5));
                tick.line_to((c.x + 5.0, c.y - 3.5));
                cx.scene.stroke(&Stroke::new(1.6).with_caps(Cap::Round).with_join(Join::Round), Affine::IDENTITY, accent, None, &tick);
                continue;
            }
            let (name, on) = match *row {
                Row::Save => ("Save as…", false),
                Row::Measured => (MEASURED, self.current.is_none()),
                Row::Sound(i) => (self.sounds[i].as_str(), self.current.as_ref() == Some(&self.sounds[i])),
            };
            if on || hot {
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, accent.multiply_alpha(if on { 0.2 } else { 0.12 }), None, &shape);
            }
            let ink = if on { theme.text_strong } else if hot { theme.text_hi } else { theme.text_mid };
            cx.text.draw(cx.scene, name, r.x0 + 10.0, r.y0 + 5.0, TextStyle::BODY.weighted(if *row == Row::Save { 600.0 } else { 500.0 }), ink, Align::Left);
        }
    }
}
