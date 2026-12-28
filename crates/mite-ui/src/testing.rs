//! The editor gates every plugin runs (BLUEPRINT §10), against its view and a stand-in host,
//! without a window or a GPU: what a user does to an editor, thousands of times over.
//!
//! - [`monkey`]: random presses, drags, wheels, keys and typed values. Nothing panics, every
//!   write is a finite value inside a gesture, and every gesture ends.
//! - [`text_faults`]: text off the window, text over other text or a dial, text too small to read.
//! - [`typing_faults`]: dials that take no typed value, or one meant for a preset's name.
//! - [`silent_controls`]: places where the wheel or a click changes a parameter but the help
//!   strip says nothing about it.
//!
//! [`ux_tests!`](crate::ux_tests) makes them a plugin's `tests/ux.rs`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

use vello::kurbo::Point;
use vello::Scene;

use crate::host::{MemoryParamHost, ParamHost};
use crate::text::{DrawnText, Record, Typesetter};
use crate::tokens::{Theme, ThemeKind};
use crate::typing::Typing;
use crate::view::{DrawCx, Key, Modifiers, MouseButton, UiEvent, View};

/// The smallest text an editor may draw (design px).
pub const MIN_TEXT: f32 = 7.5;

static SANDBOXED: AtomicBool = AtomicBool::new(false);

/// Whether this process runs the editor gates: no dialog or browser opens.
pub fn sandboxed() -> bool {
    SANDBOXED.load(Ordering::Relaxed)
}

/// Points every folder a plugin writes to (presets, settings, downloads, exports) at an empty
/// temporary one and keeps dialogs and browsers shut: the gates press Save, Export and the like.
pub fn sandbox() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("mitefx-ux-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary home");
        for name in ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
            // SAFETY: before any view or thread of the plugin's exists in this test process; every
            // test calls this first, and the others wait on the Once.
            unsafe { std::env::set_var(name, &dir) };
        }
        SANDBOXED.store(true, Ordering::Relaxed);
    });
}

/// A host that notes every misuse of the parameter gestures (BLUEPRINT §5 rule 11).
pub struct GestureHost {
    inner: MemoryParamHost,
    known: BTreeSet<&'static str>,
    open: RefCell<BTreeMap<String, u32>>,
    faults: RefCell<BTreeSet<String>>,
    written: RefCell<BTreeSet<String>>,
}

impl GestureHost {
    pub fn new(inner: MemoryParamHost) -> Self {
        let known = inner.ids().into_iter().collect();
        Self { inner, known, open: RefCell::default(), faults: RefCell::default(), written: RefCell::default() }
    }

    fn fault(&self, what: String) {
        self.faults.borrow_mut().insert(what);
    }

    /// Every parameter's value, normalised.
    fn values(&self) -> Vec<f32> {
        self.known.iter().map(|id| self.inner.normalized(id)).collect()
    }
}

impl ParamHost for GestureHost {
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
        if !self.known.contains(id) {
            self.fault(format!("{id}: a gesture on an unknown parameter"));
        }
        let mut open = self.open.borrow_mut();
        let n = open.entry(id.to_owned()).or_default();
        *n += 1;
        if *n > 1 {
            self.fault(format!("{id}: begun twice"));
        }
    }
    fn set_normalized(&self, id: &str, v: f32) {
        if self.open.borrow().get(id).is_none_or(|n| *n == 0) {
            self.fault(format!("{id}: written outside a gesture"));
        }
        if !v.is_finite() || !(-1e-4..=1.0001).contains(&v) {
            self.fault(format!("{id}: written as {v}"));
        }
        self.written.borrow_mut().insert(id.to_owned());
        self.inner.set_normalized(id, v);
    }
    fn end_gesture(&self, id: &str) {
        match self.open.borrow_mut().get_mut(id) {
            Some(n) if *n > 0 => *n -= 1,
            _ => self.fault(format!("{id}: ended without a beginning")),
        }
    }
}

/// xorshift32.
struct Random(u32);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / f64::from(u32::MAX)
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f64) as usize).min(n - 1)
    }
}

/// A view being driven: its host, theme and what its last frame wrote.
struct Bench<'a, V: View> {
    view: V,
    host: GestureHost,
    theme: &'a Theme,
    text: Typesetter,
}

impl<'a, V: View> Bench<'a, V> {
    fn new((view, host): (V, MemoryParamHost), theme: &'a Theme) -> Self {
        let mut text = Typesetter::new();
        text.record = Some(Record::default());
        let mut b = Self { view, host: GestureHost::new(host), theme, text };
        b.frame();
        b.frame();
        b
    }

    fn frame(&mut self) -> Record {
        self.view.tick(&self.host);
        let size = self.view.logical_size();
        let mut scene = Scene::new();
        self.view.draw(&mut DrawCx { scene: &mut scene, theme: self.theme, text: &mut self.text, host: &self.host, size, fx: &mut Default::default() });
        self.text.record.replace(Record::default()).unwrap_or_default()
    }

    fn send(&mut self, event: UiEvent) {
        self.view.event(&event, &self.host);
    }

    /// The pointer comes to `pos` (twice: a mouse never reports a single move, and a view may
    /// spend the first on the dial it left).
    fn hover(&mut self, pos: Point) {
        for _ in 0..2 {
            self.send(UiEvent::PointerMove { pos, mods: Modifiers::default() });
        }
    }

    fn click(&mut self, pos: Point, button: MouseButton) {
        let mods = Modifiers::default();
        self.send(UiEvent::PointerDown { pos, button, mods });
        self.send(UiEvent::PointerUp { pos, button, mods });
    }
}

/// What [`monkey`] found.
pub struct Monkey {
    pub faults: Vec<String>,
    /// Parameters nothing it did ever wrote.
    pub untouched: Vec<String>,
}

/// `runs` fresh editors, each driven through `steps` random actions and closed.
pub fn monkey<V: View>(make: &dyn Fn() -> (V, MemoryParamHost), accent: &str, runs: u32, steps: u32) -> Monkey {
    let theme = Theme::load(ThemeKind::Dark, accent);
    let mut faults = BTreeSet::new();
    let mut untouched: Option<BTreeSet<String>> = None;
    for run in 0..runs {
        let mut b = Bench::new(make(), &theme);
        let (w, h) = b.view.logical_size();
        let mut r = Random(0x9e37_79b9 ^ (run + 1).wrapping_mul(0x85eb_ca6b));
        let mut typing = Typing::default();
        for step in 0..steps {
            let pos = Point::new(r.next() * w, r.next() * h);
            let mods = Modifiers { shift: r.below(6) == 0, alt: r.below(6) == 0, ..Default::default() };
            b.send(UiEvent::PointerMove { pos, mods });
            match r.below(12) {
                0..=2 => b.click(pos, MouseButton::Left),
                3..=5 => {
                    b.send(UiEvent::PointerDown { pos, button: MouseButton::Left, mods });
                    let far = Point::new(pos.x + (r.next() - 0.5) * 500.0, pos.y + (r.next() - 0.5) * 500.0);
                    for k in 1..=4 {
                        b.send(UiEvent::PointerMove { pos: pos.lerp(far, f64::from(k) / 4.0), mods });
                    }
                    // Now and then the pointer leaves the window with the button down.
                    if r.below(8) == 0 {
                        b.send(UiEvent::PointerLeft);
                    }
                    b.send(UiEvent::PointerUp { pos: far, button: MouseButton::Left, mods });
                }
                6 | 7 => b.send(UiEvent::Wheel { pos, lines: (r.next() * 6.0 - 3.0) as f32, mods }),
                8 => {
                    b.click(pos, MouseButton::Left);
                    b.send(UiEvent::DoubleClick { pos, mods });
                    b.send(UiEvent::PointerUp { pos, button: MouseButton::Left, mods });
                }
                9 => b.click(pos, MouseButton::Right),
                10 => {
                    for key in [Key::Character('-'), Key::Character('7'), Key::Character('.'), Key::Character('5'), Key::Enter] {
                        typing.key(&mut b.view, &b.host, pos, key, Modifiers::default());
                    }
                }
                _ => {
                    let keys = [Key::Escape, Key::Escape, Key::Delete, Key::Backspace, Key::Enter, Key::Up, Key::Down, Key::Left, Key::Right, Key::PageUp, Key::PageDown, Key::Character('z'), Key::Character('y'), Key::Character('a')];
                    let key = keys[r.below(keys.len())];
                    let ctrl = matches!(key, Key::Character('z' | 'y'));
                    b.send(UiEvent::KeyDown { key, mods: Modifiers { ctrl, ..Default::default() } });
                }
            }
            if step % 4 == 0 {
                b.frame();
            }
            let open: Vec<String> = b.host.open.borrow().iter().filter(|(_, n)| **n > 0).map(|(id, _)| id.clone()).collect();
            for id in open {
                b.host.fault(format!("{id}: a gesture left open once the button was up"));
                b.host.open.borrow_mut().insert(id, 0);
            }
        }
        b.frame();
        faults.append(&mut b.host.faults.borrow_mut());
        let written = b.host.written.borrow();
        let left: BTreeSet<String> = b.host.known.iter().filter(|id| !written.contains(**id)).map(|id| (*id).to_owned()).collect();
        untouched = Some(untouched.map_or(left.clone(), |u| &u & &left));
    }
    Monkey { faults: faults.into_iter().collect(), untouched: untouched.unwrap_or_default().into_iter().collect() }
}

/// What is wrong with the texts of the editor as it opens.
pub fn text_faults<V: View>(make: &dyn Fn() -> (V, MemoryParamHost), accent: &str) -> Vec<String> {
    let theme = Theme::load(ThemeKind::Dark, accent);
    let mut b = Bench::new(make(), &theme);
    let (w, h) = b.view.logical_size();
    let frame = b.frame();
    let texts: Vec<DrawnText> = frame.texts.into_iter().filter(|t| !t.text.trim().is_empty()).collect();
    let mut bad = Vec::new();
    for (i, t) in texts.iter().enumerate() {
        let at = format!("{:?} at {:.0}, {:.0}", t.text, t.ink.x0, t.ink.y0);
        if t.ink.x0 < 0.0 || t.ink.x1 > w || t.ink.y0 < 0.0 || t.ink.y1 > h {
            bad.push(format!("{at}: off the window"));
        }
        if t.size < MIN_TEXT {
            bad.push(format!("{at}: {:.1} px is too small to read", t.size));
        }
        // A dial's own value lies in its middle; anything else keeps off its face.
        for (c, radius) in &frame.dials {
            let near = Point::new(c.x.clamp(t.ink.x0, t.ink.x1), c.y.clamp(t.ink.y0, t.ink.y1));
            if near.distance(*c) < *radius && (t.ink.center().x - c.x).abs() > 1.0 {
                bad.push(format!("{at}: over the dial at {:.0}, {:.0}", c.x, c.y));
            }
        }
        for u in &texts[i + 1..] {
            let over = t.ink.intersect(u.ink);
            if over.width() > 1.0 && over.height() > 1.0 && t.text != u.text {
                bad.push(format!("{at}: runs into {:?} by {:.0} px", u.text, over.width()));
            }
        }
    }
    bad
}

/// Dials that take no typed value, and dials that take one while the preset list is open (then
/// the keys are a name's).
pub fn typing_faults<V: View>(make: &dyn Fn() -> (V, MemoryParamHost), accent: &str) -> Vec<String> {
    let theme = Theme::load(ThemeKind::Dark, accent);
    let dials = Bench::new(make(), &theme).frame().dials;
    let mut bad = Vec::new();
    for (at, _) in &dials {
        let mut b = Bench::new(make(), &theme);
        let mut typing = Typing::default();
        let mut key = |b: &mut Bench<V>, key| typing.key(&mut b.view, &b.host, *at, key, Modifiers::default());
        b.hover(*at);
        if !key(&mut b, Key::Character('1')) || !key(&mut b, Key::Enter) {
            bad.push(format!("the dial at {:.0}, {:.0} takes no typed value", at.x, at.y));
        }
        // The preset list, where a plugin has one.
        b.click(Point::new(320.0, 28.0), MouseButton::Left);
        b.hover(*at);
        let open = b.frame().texts.iter().any(|t| t.text.starts_with("Save"));
        if open && key(&mut b, Key::Character('1')) {
            bad.push(format!("the dial at {:.0}, {:.0} takes what is typed into the preset list", at.x, at.y));
        }
    }
    bad
}

/// Points of a `grid` px raster where the wheel, or a click, changes a parameter while the help
/// strip reads as it does with the pointer away: one line per parameter, with where.
pub fn silent_controls<V: View>(make: &dyn Fn() -> (V, MemoryParamHost), accent: &str, grid: f64) -> Vec<String> {
    let theme = Theme::load(ThemeKind::Dark, accent);
    let mut b = Bench::new(make(), &theme);
    let (w, h) = b.view.logical_size();
    b.send(UiEvent::PointerLeft);
    let idle = b.frame().help;
    let mut bad: BTreeMap<String, (String, Point)> = BTreeMap::new();
    let (nx, ny) = ((w / grid) as usize, (h / grid) as usize);
    for iy in 0..ny {
        for ix in 0..nx {
            let pos = Point::new((ix as f64 + 0.5) * grid, (iy as f64 + 0.5) * grid);
            let mods = Modifiers::default();
            b.hover(pos);
            if b.frame().help != idle {
                continue;
            }
            for wheel in [true, false] {
                let before = b.host.values();
                if wheel {
                    b.send(UiEvent::Wheel { pos, lines: 1.0, mods });
                    b.send(UiEvent::Wheel { pos, lines: -2.0, mods });
                } else {
                    b.click(pos, MouseButton::Left);
                }
                let after = b.host.values();
                let changed: Vec<&str> = b.host.known.iter().zip(before.iter().zip(&after)).filter(|(_, (x, y))| x != y).map(|(id, _)| *id).collect();
                for id in &changed {
                    bad.entry((*id).to_owned()).or_insert((if wheel { "wheel" } else { "click" }.to_owned(), pos));
                }
                // A click may open or move things without writing: start over after any.
                if !changed.is_empty() || !wheel {
                    b = Bench::new(make(), &theme);
                    b.hover(pos);
                    b.frame();
                }
            }
        }
    }
    bad.into_iter().map(|(id, (how, p))| format!("{id}: {how} at {:.0}, {:.0}", p.x, p.y)).collect()
}

/// The editor gates for a plugin crate's `tests/ux.rs`. `make` builds the view and its stand-in
/// host (called many times over).
///
/// ```ignore
/// mite_ui::ux_tests!(mite_gate::editor::ACCENT, || (GateView::new(Arc::new(GateShared::new())), memory_host()));
/// ```
#[macro_export]
macro_rules! ux_tests {
    ($accent:expr, $make:expr $(,)?) => {
        #[test]
        fn a_monkey_at_the_editor_breaks_no_gesture() {
            $crate::testing::sandbox();
            let m = $crate::testing::monkey(&$make, $accent, 6, 1500);
            assert!(m.faults.is_empty(), "{}", m.faults.join("\n"));
            println!("never written: {}", m.untouched.join(" "));
        }

        #[test]
        fn every_text_is_on_the_window_apart_and_readable() {
            $crate::testing::sandbox();
            let bad = $crate::testing::text_faults(&$make, $accent);
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }

        #[test]
        fn every_dial_takes_a_typed_value() {
            $crate::testing::sandbox();
            let bad = $crate::testing::typing_faults(&$make, $accent);
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }

        #[test]
        fn the_help_strip_names_every_control() {
            $crate::testing::sandbox();
            let bad = $crate::testing::silent_controls(&$make, $accent, 14.0);
            assert!(bad.is_empty(), "nothing said about:\n{}", bad.join("\n"));
        }
    };
}
