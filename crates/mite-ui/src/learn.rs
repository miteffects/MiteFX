//! MIDI learn in the window: a socket beside the version under the plugin's name opens it; then
//! touch a control, move a knob on the controller, and the two are linked.
//!
//! Views need nothing for it. While it is open the window hands them a host that watches what
//! they write, and the control that moved most in a gesture is the one meant (an EQ node writes
//! its frequency and its gain).

use std::cell::RefCell;

use vello::kurbo::{Affine, Arc, BezPath, Cap, Circle, Point, Rect, RoundedRect, Shape, Stroke, Vec2};
use vello::peniko::{Color, Fill};
use vello::Scene;

use crate::host::ParamHost;
use crate::paint::{glass_panel, glow_stroke, raised_shadow};
use crate::text::{Align, TextStyle};
use crate::view::{DrawCx, Key, MouseButton, UiEvent, View};

/// The links as the window sees them ([`ParamHost::midi`]). Parameters go by their IDs.
pub trait MidiLinks {
    /// Every link, by controller.
    fn links(&self) -> Vec<(u8, String)>;
    /// What a parameter is called.
    fn name(&self, id: &str) -> String;
    /// The parameter the next controller to move will be linked to.
    fn armed(&self) -> Option<String>;
    fn arm(&self, id: Option<&str>);
    fn unlink(&self, id: &str);
    /// Counts every change, also those a controller made.
    fn changes(&self) -> u32;
}

/// The socket's size in the title.
pub(crate) const SOCKET: f64 = 10.0;
const W: f64 = 236.0;
const ROW: f64 = 24.0;
const PAD: f64 = 8.0;
/// Text is placed by the top of its line: this far from the middle of its row.
const BASE: f64 = -7.5;
/// Links shown at once; the wheel reaches the others.
const SHOWN: usize = 9;
/// More parameters than this written by one gesture is a preset or a reset, not a control.
const CONTROL_PARAMS: usize = 4;

/// The window's side of it.
#[derive(Debug, Default)]
pub struct Learn {
    open: bool,
    /// How far each parameter has travelled in this gesture.
    moved: RefCell<Vec<(String, f32)>>,
    /// The one armed in this gesture (a controller may have taken it since).
    picked: Option<String>,
    /// A button went down on the view and is still held.
    dragging: bool,
    first: usize,
    hover: Option<Point>,
    seen: u32,
}

impl Learn {
    pub(crate) fn opened(open: bool) -> Self {
        Self { open, ..Self::default() }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether a link changed since the last frame (a controller made one, on the audio thread).
    pub fn stale(&self, host: &dyn ParamHost) -> bool {
        self.open && host.midi().is_some_and(|m| m.changes() != self.seen)
    }

    /// Passes `event` to the view, unless it is the socket's or the panel's. `socket` is where the
    /// title drew the one (`None`: no title, or a host without MIDI). Returns whether to redraw.
    pub fn event(&mut self, socket: Option<Rect>, size: (f64, f64), view: &mut dyn View, host: &dyn ParamHost, event: &UiEvent) -> bool {
        let (Some(midi), Some(socket)) = (host.midi(), socket) else {
            self.open = false;
            return view.event(event, host);
        };
        let pos = match *event {
            UiEvent::PointerMove { pos, .. } | UiEvent::PointerDown { pos, .. } | UiEvent::PointerUp { pos, .. } | UiEvent::DoubleClick { pos, .. } | UiEvent::Wheel { pos, .. } | UiEvent::Type { pos, .. } => Some(pos),
            UiEvent::PointerLeft | UiEvent::KeyDown { .. } => None,
        };
        let press = matches!(event, UiEvent::PointerDown { button: MouseButton::Left, .. } | UiEvent::DoubleClick { .. });
        let on_socket = !self.dragging && pos.is_some_and(|p| socket.inflate(5.0, 5.0).contains(p));
        if press && on_socket {
            self.open = !self.open;
            self.first = 0;
            self.picked = None;
            midi.arm(None);
            return true;
        }
        if !self.open {
            return view.event(event, host);
        }
        if matches!(event, UiEvent::KeyDown { key: Key::Escape, .. }) {
            self.close(host);
            return true;
        }
        let links = midi.links();
        let panel = panel(socket, size, links.len());
        let inside = !self.dragging && pos.is_some_and(|p| panel.contains(p));
        let was = std::mem::replace(&mut self.hover, pos.filter(|_| inside));
        if inside {
            match *event {
                UiEvent::Wheel { lines, .. } => self.scroll(if lines > 0.0 { -1 } else { 1 }, links.len()),
                UiEvent::PointerDown { pos, button: MouseButton::Left, .. } | UiEvent::DoubleClick { pos, .. } => {
                    if let Some((_, id)) = self.row_at(panel, pos).and_then(|k| links.get(k)).filter(|_| pos.x > panel.x1 - 28.0) {
                        midi.unlink(id);
                        self.scroll(0, links.len() - 1);
                    }
                }
                _ => {}
            }
            if was.is_none() {
                view.event(&UiEvent::PointerLeft, host);
            }
            return true;
        }
        match event {
            UiEvent::PointerDown { .. } | UiEvent::DoubleClick { .. } => {
                self.dragging = true;
                self.gesture();
            }
            UiEvent::Wheel { .. } | UiEvent::KeyDown { .. } | UiEvent::Type { .. } => self.gesture(),
            _ => {}
        }
        let changed = view.event(event, &Watching { inner: host, moved: &self.moved });
        if matches!(event, UiEvent::PointerUp { .. }) {
            self.dragging = false;
        }
        let meant = self.meant();
        if meant.is_some() && meant != self.picked {
            midi.arm(meant.as_deref());
            self.picked = meant;
            return true;
        }
        changed || was.is_some()
    }

    pub fn close(&mut self, host: &dyn ParamHost) {
        self.open = false;
        self.dragging = false;
        if let Some(midi) = host.midi() {
            midi.arm(None);
        }
    }

    fn gesture(&mut self) {
        self.moved.borrow_mut().clear();
        self.picked = None;
    }

    /// The parameter this gesture is about.
    fn meant(&self) -> Option<String> {
        let moved = self.moved.borrow();
        if moved.len() > CONTROL_PARAMS {
            return None;
        }
        moved.iter().filter(|m| m.1 > 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).map(|m| m.0.clone())
    }

    fn scroll(&mut self, by: isize, links: usize) {
        self.first = self.first.saturating_add_signed(by).min(links.saturating_sub(SHOWN));
    }

    fn row_at(&self, panel: Rect, p: Point) -> Option<usize> {
        let row = ((p.y - panel.y0 - PAD) / ROW).floor() as isize - 1;
        usize::try_from(row).ok().filter(|r| *r < SHOWN).map(|r| r + self.first)
    }

    /// Over the view: the panel, while open.
    pub fn draw(&mut self, cx: &mut DrawCx<'_>, socket: Option<Rect>) {
        let (Some(midi), Some(socket), true) = (cx.host.midi(), socket, self.open) else { return };
        let theme = cx.theme;
        self.seen = midi.changes();
        let links = midi.links();
        self.scroll(0, links.len());
        let panel = panel(socket, cx.size, links.len());
        let shape = RoundedRect::from_rect(panel, 10.0);
        raised_shadow(cx.scene, shape);
        glass_panel(cx, shape, theme.blur_panel);

        let (left, right) = (panel.x0 + PAD + 4.0, panel.x1 - PAD - 4.0);
        let middle = |row: usize| panel.y0 + PAD + ROW * (row as f64 + 0.5);
        let armed = midi.armed();
        match &armed {
            Some(id) => {
                let hint = "move a knob";
                let w = f64::from(cx.text.measure(hint, TextStyle::BODY));
                cx.text.draw(cx.scene, hint, right, middle(0) + BASE, TextStyle::BODY, theme.text_mid, Align::Right);
                fitted(cx, &midi.name(id), left, middle(0) + BASE, right - left - w - 10.0, TextStyle::BODY.weighted(700.0), theme.accent);
            }
            None => {
                cx.text.draw(cx.scene, "Touch a control", left, middle(0) + BASE, TextStyle::BODY, theme.text_mid, Align::Left);
            }
        }
        for (row, (cc, id)) in links.iter().skip(self.first).take(SHOWN).enumerate() {
            let y = middle(row + 1);
            let hot = self.hover.and_then(|p| self.row_at(panel, p)) == Some(row + self.first);
            if hot {
                let r = Rect::new(panel.x0 + 4.0, y - ROW / 2.0 + 1.0, panel.x1 - 4.0, y + ROW / 2.0 - 1.0);
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_hi.multiply_alpha(0.06), None, &RoundedRect::from_rect(r, 6.0));
            }
            let ink = if armed.as_ref() == Some(id) { theme.accent } else { theme.text_hi };
            fitted(cx, &midi.name(id), left, y + BASE, right - left - 74.0, TextStyle::BODY, ink);
            cx.text.draw(cx.scene, &format!("CC {cc}"), right - 20.0, y + BASE, TextStyle::READOUT, theme.text_mid, Align::Right);
            let x = Point::new(right - 5.0, y);
            let over = hot && self.hover.is_some_and(|p| p.x > panel.x1 - 28.0);
            let mut cross = BezPath::new();
            for d in [Vec2::new(3.0, 3.0), Vec2::new(3.0, -3.0)] {
                cross.move_to(x - d);
                cross.line_to(x + d);
            }
            cx.scene.stroke(&Stroke::new(1.4).with_caps(Cap::Round), Affine::IDENTITY, if over { theme.danger } else if hot { theme.text_mid } else { theme.text_lo }, None, &cross);
        }
        // More above or below than fits: where in the list this is.
        if links.len() > SHOWN {
            let track = Rect::new(panel.x1 - 4.0, panel.y0 + PAD + ROW, panel.x1 - 2.0, panel.y1 - PAD);
            let at = |k: usize| track.y0 + track.height() * k as f64 / links.len() as f64;
            let bar = Rect::new(track.x0, at(self.first), track.x1, at(self.first + SHOWN));
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.text_lo, None, &RoundedRect::from_rect(bar, 1.0));
        }
    }
}

/// The panel under the socket, for `links` links.
fn panel(socket: Rect, size: (f64, f64), links: usize) -> Rect {
    let h = 2.0 * PAD + ROW * (1 + links.min(SHOWN)) as f64;
    let (x, y) = (socket.x0 - 6.0, socket.y1 + 8.0);
    Rect::new(x, y, (x + W).min(size.0 - 4.0), y + h)
}

/// `text`, cut short with an ellipsis where it is wider than `room`.
fn fitted(cx: &mut DrawCx<'_>, text: &str, x: f64, y: f64, room: f64, style: TextStyle, color: Color) {
    let mut shown = text.to_owned();
    while f64::from(cx.text.measure(&shown, style)) > room && shown.chars().count() > 2 {
        let keep = shown.trim_end_matches('…').chars().count() - 1;
        shown = text.chars().take(keep).collect::<String>().trim_end().to_owned() + "…";
    }
    cx.text.draw(cx.scene, &shown, x, y, style, color, Align::Left);
}

/// The MIDI socket in the title, its left edge at `x`, centred on `y`. Lit while learning.
pub(crate) fn draw_socket(cx: &mut DrawCx<'_>, x: f64, y: f64) {
    let Some(midi) = cx.host.midi() else { return };
    let at = Rect::new(x, y - SOCKET / 2.0, x + SOCKET, y + SOCKET / 2.0);
    cx.fx.socket = Some(at);
    let theme = cx.theme;
    let c = at.center();
    let ring = Circle::new(c, SOCKET / 2.0 - 0.5);
    let color = if cx.fx.learning || !midi.links().is_empty() { theme.accent } else { theme.text_mid };
    if cx.fx.learning {
        glow_stroke(cx, &ring, 1.1, color, color, 4.0);
    } else {
        cx.scene.stroke(&Stroke::new(1.1), Affine::IDENTITY, color, None, &ring);
    }
    pins(cx.scene, c, color);
}

/// Five pins on the lower half turn, as on the real socket.
fn pins(scene: &mut Scene, c: Point, color: Color) {
    let arc = Arc::new(c, (2.7, 2.7), 0.0, std::f64::consts::PI, 0.0);
    for k in 0..5 {
        let p = arc.center + Vec2::from_angle(std::f64::consts::PI * f64::from(k) / 4.0) * arc.radii.x;
        scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &Circle::new(p - Vec2::new(0.0, 0.8), 0.6).to_path(0.05));
    }
}

/// The host while learning: everything passes through, and how far each parameter went is noted.
struct Watching<'a> {
    inner: &'a dyn ParamHost,
    moved: &'a RefCell<Vec<(String, f32)>>,
}

impl ParamHost for Watching<'_> {
    fn normalized(&self, id: &str) -> f32 {
        self.inner.normalized(id)
    }
    fn plain(&self, id: &str, normalized: f32) -> f32 {
        self.inner.plain(id, normalized)
    }
    fn normalize(&self, id: &str, plain: f32) -> f32 {
        self.inner.normalize(id, plain)
    }
    fn default_normalized(&self, id: &str) -> f32 {
        self.inner.default_normalized(id)
    }
    fn begin_gesture(&self, id: &str) {
        self.inner.begin_gesture(id);
    }
    fn set_normalized(&self, id: &str, normalized: f32) {
        let by = (normalized - self.inner.normalized(id)).abs();
        let mut moved = self.moved.borrow_mut();
        match moved.iter_mut().find(|m| m.0 == id) {
            Some(m) => m.1 += by,
            None if by > 0.0 => moved.push((id.to_owned(), by)),
            None => {}
        }
        drop(moved);
        self.inner.set_normalized(id, normalized);
    }
    fn end_gesture(&self, id: &str) {
        self.inner.end_gesture(id);
    }
    fn midi(&self) -> Option<&dyn MidiLinks> {
        self.inner.midi()
    }
}

/// A host with links of its own, for tests and pictures.
pub struct DemoMidi<'a> {
    inner: &'a dyn ParamHost,
    links: RefCell<Vec<(u8, String)>>,
    armed: RefCell<Option<String>>,
    changes: std::cell::Cell<u32>,
}

impl<'a> DemoMidi<'a> {
    pub fn new(inner: &'a dyn ParamHost, links: &[(u8, &str)]) -> Self {
        Self { inner, links: RefCell::new(links.iter().map(|(cc, id)| (*cc, (*id).to_owned())).collect()), armed: RefCell::default(), changes: std::cell::Cell::new(0) }
    }

    /// A controller moves.
    pub fn controller(&self, cc: u8) {
        if let Some(id) = self.armed.take() {
            self.links.borrow_mut().retain(|l| l.0 != cc && l.1 != id);
            self.links.borrow_mut().push((cc, id));
            self.changes.set(self.changes.get() + 1);
        }
    }
}

impl MidiLinks for DemoMidi<'_> {
    fn links(&self) -> Vec<(u8, String)> {
        self.links.borrow().clone()
    }
    fn name(&self, id: &str) -> String {
        id.to_owned()
    }
    fn armed(&self) -> Option<String> {
        self.armed.borrow().clone()
    }
    fn arm(&self, id: Option<&str>) {
        *self.armed.borrow_mut() = id.map(str::to_owned);
        self.changes.set(self.changes.get() + 1);
    }
    fn unlink(&self, id: &str) {
        self.links.borrow_mut().retain(|l| l.1 != id);
        self.changes.set(self.changes.get() + 1);
    }
    fn changes(&self) -> u32 {
        self.changes.get()
    }
}

impl ParamHost for DemoMidi<'_> {
    fn normalized(&self, id: &str) -> f32 {
        self.inner.normalized(id)
    }
    fn plain(&self, id: &str, normalized: f32) -> f32 {
        self.inner.plain(id, normalized)
    }
    fn normalize(&self, id: &str, plain: f32) -> f32 {
        self.inner.normalize(id, plain)
    }
    fn default_normalized(&self, id: &str) -> f32 {
        self.inner.default_normalized(id)
    }
    fn begin_gesture(&self, id: &str) {
        self.inner.begin_gesture(id);
    }
    fn set_normalized(&self, id: &str, normalized: f32) {
        self.inner.set_normalized(id, normalized);
    }
    fn end_gesture(&self, id: &str) {
        self.inner.end_gesture(id);
    }
    fn midi(&self) -> Option<&dyn MidiLinks> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::MemoryParamHost;
    use crate::view::Modifiers;
    use mite_core::{ParamDisplay, ParamScale, ParamSpec};

    /// Left half: an EQ node (freq across, gain up). Right half: a press loads a preset.
    #[derive(Default)]
    struct Node {
        from: Option<Point>,
        heard: Vec<UiEvent>,
    }

    impl View for Node {
        fn logical_size(&self) -> (f64, f64) {
            (600.0, 400.0)
        }
        fn draw(&mut self, _: &mut DrawCx<'_>) {}
        fn event(&mut self, event: &UiEvent, host: &dyn ParamHost) -> bool {
            self.heard.push(*event);
            match *event {
                UiEvent::PointerDown { pos, .. } if pos.x > 500.0 => ["freq", "gain", "q", "mix", "out"].iter().for_each(|id| crate::write_if_changed(host, id, 0.9)),
                UiEvent::PointerDown { pos, .. } => self.from = Some(pos),
                UiEvent::PointerMove { pos, .. } => {
                    if let Some(from) = self.from {
                        host.set_normalized("freq", 0.5 + ((pos.x - from.x) / 400.0) as f32);
                        host.set_normalized("gain", 0.5 + ((pos.y - from.y) / 400.0) as f32);
                    }
                }
                UiEvent::PointerUp { .. } => self.from = None,
                _ => return false,
            }
            true
        }
    }

    const SOCKET_AT: Rect = Rect::new(52.0, 27.0, 62.0, 37.0);

    struct Rig<'a> {
        learn: Learn,
        view: Node,
        host: DemoMidi<'a>,
    }

    impl Rig<'_> {
        fn send(&mut self, e: UiEvent) {
            self.learn.event(Some(SOCKET_AT), (600.0, 400.0), &mut self.view, &self.host, &e);
        }
        fn down(&mut self, x: f64, y: f64) {
            self.send(UiEvent::PointerDown { pos: Point::new(x, y), button: MouseButton::Left, mods: Modifiers::default() });
        }
        fn to(&mut self, x: f64, y: f64) {
            self.send(UiEvent::PointerMove { pos: Point::new(x, y), mods: Modifiers::default() });
        }
        fn up(&mut self, x: f64, y: f64) {
            self.send(UiEvent::PointerUp { pos: Point::new(x, y), button: MouseButton::Left, mods: Modifiers::default() });
        }
    }

    fn memory() -> MemoryParamHost {
        ["freq", "gain", "q", "mix", "out"].into_iter().fold(MemoryParamHost::new(), |h, id| h.with(ParamSpec { id, name: id, unit: "", min: 0.0, max: 1.0, default: 0.5, scale: ParamScale::Linear, smoothing_ms: 0.0, decimals: 2, wheel_step: 0.1, wheel_step_fine: 0.01, display: ParamDisplay::Number }))
    }

    #[test]
    fn touch_then_move_a_knob_links_what_moved_most() {
        let memory = memory();
        let mut r = Rig { learn: Learn::default(), view: Node::default(), host: DemoMidi::new(&memory, &[]) };
        r.down(300.0, 200.0);
        r.to(300.0, 260.0);
        r.up(300.0, 260.0);
        assert_eq!(r.host.armed(), None, "closed: a control is only a control");
        r.down(57.0, 32.0);
        assert!(r.learn.is_open());
        r.down(300.0, 200.0);
        r.to(310.0, 280.0);
        assert_eq!(r.host.armed().as_deref(), Some("gain"));
        r.host.controller(74);
        r.to(310.0, 290.0);
        r.up(310.0, 290.0);
        assert_eq!((r.host.links(), r.host.armed()), (vec![(74, "gain".to_owned())], None), "the rest of the drag does not ask again");
        r.down(300.0, 200.0);
        r.to(390.0, 290.0);
        r.up(390.0, 290.0);
        assert_eq!(r.host.armed().as_deref(), Some("freq"));
        r.send(UiEvent::KeyDown { key: Key::Escape, mods: Modifiers::default() });
        assert_eq!((r.learn.is_open(), r.host.armed()), (false, None));
    }

    #[test]
    fn a_preset_is_not_a_control() {
        let memory = memory();
        let mut r = Rig { learn: Learn::default(), view: Node::default(), host: DemoMidi::new(&memory, &[]) };
        r.down(57.0, 32.0);
        r.down(550.0, 200.0);
        assert_eq!(r.host.armed(), None);
    }

    #[test]
    fn the_panel_keeps_its_clicks_and_its_cross_unlinks() {
        let memory = memory();
        let mut r = Rig { learn: Learn::default(), view: Node::default(), host: DemoMidi::new(&memory, &[(1, "freq"), (2, "gain")]) };
        r.down(57.0, 32.0);
        let p = panel(SOCKET_AT, (600.0, 400.0), 2);
        let second = p.y0 + PAD + ROW * 2.5;
        r.down(p.x0 + 20.0, second);
        assert_eq!(r.host.links().len(), 2, "a row itself does nothing");
        r.down(p.x1 - 14.0, second);
        assert_eq!(r.host.links(), [(1, "freq".to_owned())]);
        assert_eq!(r.view.heard, [UiEvent::PointerLeft], "the view hears only that the pointer left");
    }

    #[test]
    fn a_drag_that_began_on_a_control_goes_on_across_the_panel() {
        let memory = memory();
        let mut r = Rig { learn: Learn::default(), view: Node::default(), host: DemoMidi::new(&memory, &[]) };
        r.down(57.0, 32.0);
        r.down(300.0, 200.0);
        r.to(100.0, 60.0);
        r.up(100.0, 60.0);
        assert!(matches!(r.view.heard[..], [UiEvent::PointerDown { .. }, UiEvent::PointerMove { .. }, UiEvent::PointerUp { .. }]));
    }
}
