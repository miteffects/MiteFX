//! The editor driven as a user would: a phrase dragged, reset, undone; the target line dragged
//! and made automatic; a dial turned; phrases joined and split; pan and zoom.

mod common;

use std::sync::Arc;

use common::*;
use mite_leveler::LevelerShared;
use mite_leveler::editor::{LevelerView, memory_host};
use mite_leveler::session::Session;
use mite_ui::kurbo::Point;
use mite_ui::{Key, MemoryParamHost, Modifiers, MouseButton, UiEvent, View};

struct Rig {
    s: Arc<Session>,
    view: LevelerView,
    params: MemoryParamHost,
    _host: mite_ara::testing::TestHost,
}

impl Rig {
    fn new() -> Self {
        let (host, rg, _) = lead();
        let s = bound(&host, 7, &[rg]);
        let view = LevelerView::new(Arc::new(LevelerShared { session: s.clone() }));
        let mut r = Self { s, view, params: memory_host(), _host: host };
        r.tick();
        r
    }

    fn tick(&mut self) {
        for _ in 0..3 {
            self.view.tick(&self.params);
            settle(&self.s);
        }
        self.view.tick(&self.params);
    }

    fn drag(&mut self, from: Point, to: Point, mods: Modifiers) {
        let p = &self.params;
        self.view.event(&UiEvent::PointerMove { pos: from, mods }, p);
        self.view.event(&UiEvent::PointerDown { pos: from, button: MouseButton::Left, mods }, p);
        for k in 1..=10 {
            let pos = from + (to - from) * (f64::from(k) / 10.0);
            self.view.event(&UiEvent::PointerMove { pos, mods }, p);
            self.view.tick(p);
        }
        self.view.event(&UiEvent::PointerUp { pos: to, button: MouseButton::Left, mods }, p);
        self.tick();
    }

    fn double(&mut self, pos: Point) {
        self.view.event(&UiEvent::DoubleClick { pos, mods: Modifiers::default() }, &self.params);
        self.tick();
    }

    fn trim(&self, k: usize) -> f32 {
        self.s.tracks()[0].clips[0].plan.phrases[k].trim_db
    }

    fn target(&self) -> Option<f32> {
        self.s.tracks()[0].settings.target_db
    }

    fn count(&self) -> usize {
        self.s.tracks()[0].clips[0].plan.phrases.len()
    }
}

const NONE: Modifiers = Modifiers { shift: false, ctrl: false, alt: false, meta: false };

#[test]
fn a_phrase_follows_the_pointer_and_comes_back() {
    let mut r = Rig::new();
    let p = r.view.phrase_point(0, 1).expect("phrase 1");
    // The loudness lane's scale, from two phrases' places in it.
    let at = |r: &Rig, k: usize| {
        let ph = r.s.tracks()[0].clips[0].plan.phrases[k];
        (f64::from(ph.level_db + ph.gain_db), r.view.phrase_point(0, k).expect("a phrase").y)
    };
    let ((d0, y0), (d1, y1)) = (at(&r, 1), at(&r, 2));
    let per_px = (d1 - d0) / (y0 - y1);
    r.drag(p, p - (0.0, 30.0).into_vec(), NONE);
    let up = r.trim(1);
    // Its bar went where the pointer did.
    assert!((f64::from(up) - 30.0 * per_px).abs() < 0.05, "{up} dB for 30 px of {per_px}");
    assert_eq!((r.trim(0), r.trim(2)), (0.0, 0.0), "only that one");
    // One step back, one forward.
    let key = |c: char, shift: bool| UiEvent::KeyDown { key: Key::Character(c), mods: Modifiers { ctrl: true, shift, alt: false, meta: false } };
    r.view.event(&key('z', false), &r.params);
    r.tick();
    assert_eq!(r.trim(1), 0.0);
    r.view.event(&key('z', true), &r.params);
    r.tick();
    assert_eq!(r.trim(1), up);
    let p = r.view.phrase_point(0, 1).expect("phrase 1");
    r.double(p);
    assert_eq!(r.trim(1), 0.0);
}

#[test]
fn a_sideways_drag_pans_and_edits_nothing() {
    let mut r = Rig::new();
    let p = r.view.phrase_point(0, 2).expect("phrase 2");
    r.drag(p, p + (80.0, 4.0).into_vec(), NONE);
    assert_eq!(r.trim(2), 0.0);
    let now = r.view.phrase_point(0, 2).expect("phrase 2");
    assert!((now.x - p.x - 80.0).abs() < 1.0, "{now:?} from {p:?}");
}

#[test]
fn an_untouched_editor_writes_nothing() {
    let mut r = Rig::new();
    for _ in 0..5 {
        r.tick();
    }
    let inst = r.s.ara().expect("bound");
    assert!(inst.document.snapshot().modifications.values().all(|m| m.state.is_empty()), "opening the editor changed the project");
}

#[test]
fn the_target_line_drags_and_a_double_click_is_automatic() {
    let mut r = Rig::new();
    assert_eq!(r.target(), None);
    let auto = r.s.tracks()[0].auto_db;
    // In the pause after phrase 0, on the line (found by trying: it has no phrase on it).
    let x = 0.5 * (r.view.phrase_point(0, 0).unwrap().x + r.view.phrase_point(0, 1).unwrap().x);
    let y = (357..523).map(f64::from).find(|y| r.view.on_target(Point::new(x, *y))).expect("the target line") + 4.0;
    r.drag(Point::new(x, y), Point::new(x, y - 20.0), NONE);
    let up = r.target().expect("set by hand");
    assert!(up > auto + 1.0, "{up} from {auto}");
    let y = (357..523).map(f64::from).find(|y| r.view.on_target(Point::new(x, *y))).expect("the target line") + 4.0;
    r.double(Point::new(x, y));
    assert_eq!(r.target(), None);
}

#[test]
fn a_dial_turn_is_one_undo_step() {
    let mut r = Rig::new();
    // AMOUNT, the second of the four.
    let c = Point::new(1100.0 - 84.0 - 92.0 * 2.0, 640.0 - 56.0 - 60.0 + 28.0);
    r.drag(c, c + (0.0, 40.0).into_vec(), NONE);
    let a = r.s.tracks()[0].settings.amount;
    assert!(a < 0.75, "{a}");
    r.s.undo();
    r.tick();
    assert_eq!(r.s.tracks()[0].settings.amount, 0.8);
    r.tick();
    assert_eq!(r.s.tracks()[0].settings.amount, 0.8, "the dial follows the undo");
}

#[test]
fn alt_click_splits_and_joins_ctrl_click_makes_a_breath() {
    let mut r = Rig::new();
    let n = r.count();
    let p = r.view.phrase_point(0, 2).expect("phrase 2");
    let alt = Modifiers { alt: true, ..NONE };
    r.drag(p, p, alt);
    assert_eq!(r.count(), n + 1, "split");
    let (a, b) = (r.view.phrase_point(0, 2).unwrap(), r.view.phrase_point(0, 3).unwrap());
    let ph = r.s.tracks()[0].clips[0].plan.phrases.clone();
    let (la, lb) = ((ph[2].end - ph[2].start) as f64, (ph[3].end - ph[3].start) as f64);
    let border = a.x + (b.x - a.x) * la / (la + lb);
    r.drag(Point::new(border, 200.0), Point::new(border, 200.0), alt);
    assert_eq!(r.count(), n, "joined");
    let p = r.view.phrase_point(0, 0).expect("phrase 0");
    r.drag(p, p, Modifiers { ctrl: true, ..NONE });
    assert!(r.s.tracks()[0].clips[0].plan.phrases[0].breath);
}

trait IntoVec {
    fn into_vec(self) -> mite_ui::kurbo::Vec2;
}
impl IntoVec for (f64, f64) {
    fn into_vec(self) -> mite_ui::kurbo::Vec2 {
        self.into()
    }
}
