//! The Organ editor driven through events, against a stand-in host.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use mite_organ::editor::{memory_host, OrganView, Pill, ACCENT};
use mite_dsp::organ::Part;
use mite_organ::params::*;
use mite_organ::OrganShared;
use mite_ui::kurbo::Point;
use mite_ui::{DrawCx, Key, MemoryParamHost, Modifiers, MouseButton, ParamHost, Theme, ThemeKind, UiEvent, View};

const MODS: Modifiers = Modifiers { shift: false, alt: false, ctrl: false, meta: false };

fn plain(host: &MemoryParamHost, id: &str) -> f32 {
    host.plain(id, host.normalized(id))
}

fn setup() -> (OrganView, MemoryParamHost, Arc<OrganShared>) {
    let dir = std::env::temp_dir().join(format!("mitefx-organ-editor-{}", std::process::id()));
    let shared = Arc::new(OrganShared::new());
    let mut view = OrganView::new(shared.clone()).with_preset_dir(dir);
    let host = memory_host();
    view.tick(&host);
    let theme = Theme::load(ThemeKind::Dark, ACCENT);
    let mut text = mite_ui::Typesetter::new();
    view.draw(&mut DrawCx { scene: &mut mite_ui::vello::Scene::new(), theme: &theme, text: &mut text, host: &host, size: view.logical_size(), fx: &mut Default::default() });
    (view, host, shared)
}

fn drag(view: &mut OrganView, host: &MemoryParamHost, from: Point, to: Point, mods: Modifiers) {
    view.event(&UiEvent::PointerMove { pos: from, mods }, host);
    view.event(&UiEvent::PointerDown { pos: from, button: MouseButton::Left, mods }, host);
    for k in 1..=8 {
        view.event(&UiEvent::PointerMove { pos: from.lerp(to, f64::from(k) / 8.0), mods }, host);
    }
    view.event(&UiEvent::PointerUp { pos: to, button: MouseButton::Left, mods }, host);
}

#[test]
fn a_drawbar_is_pulled_down_for_more_and_stops_at_numbers() {
    let (mut view, host, _) = setup();
    let id = BARS[3].id;
    let from = OrganView::handle(3, 0.0).center();
    let to = OrganView::handle(3, 5.3).center();
    drag(&mut view, &host, from, to, MODS);
    assert_eq!(plain(&host, id), 5.0);
    // Shift goes between.
    let from = OrganView::handle(3, 5.0).center();
    drag(&mut view, &host, from, OrganView::handle(3, 6.4).center(), Modifiers { shift: true, ..MODS });
    assert!((plain(&host, id) - 6.4).abs() < 0.01);
    // Past the end it stays at 8, and one undo takes the whole drag back.
    drag(&mut view, &host, OrganView::handle(3, 6.4).center(), Point::new(300.0, 2000.0), MODS);
    assert_eq!(plain(&host, id), 8.0);
    view.event(&UiEvent::KeyDown { key: Key::Character('z'), mods: Modifiers { ctrl: true, ..MODS } }, &host);
    assert!((plain(&host, id) - 6.4).abs() < 0.01);
}

#[test]
fn the_pills_switch_vibrato_and_percussion() {
    let (mut view, host, _) = setup();
    let mut click = |p: Pill| {
        let at = OrganView::pill(p).center();
        drag(&mut view, &host, at, at, MODS);
    };
    click(Pill::Vibrato(6));
    click(Pill::Percussion);
    click(Pill::Harmonic(0));
    click(Pill::Fast);
    assert_eq!(plain(&host, VIBRATO.id), 6.0);
    assert_eq!(plain(&host, PERCUSSION.id), 1.0);
    assert_eq!(plain(&host, HARMONIC.id), 0.0);
    assert_eq!(plain(&host, FAST.id), 0.0);
}

#[test]
fn the_pointer_plays_the_manual_and_never_leaves_a_key_down() {
    let (mut view, host, shared) = setup();
    let held = || shared.pointer_key.load(Ordering::Relaxed);
    let low = |n: usize| {
        let r = OrganView::key(Part::Upper, n);
        Point::new(r.center().x, r.y1 - 3.0)
    };
    let press = UiEvent::PointerDown { pos: low(60), button: MouseButton::Left, mods: MODS };
    view.event(&UiEvent::PointerMove { pos: low(60), mods: MODS }, &host);
    view.event(&press, &host);
    assert_eq!(held(), 60);
    view.event(&UiEvent::PointerMove { pos: low(61), mods: MODS }, &host);
    assert_eq!(held(), 61);
    view.event(&UiEvent::PointerUp { pos: low(61), button: MouseButton::Left, mods: MODS }, &host);
    assert_eq!(held(), 0);
    view.event(&press, &host);
    view.event(&UiEvent::PointerLeft, &host);
    assert_eq!(held(), 0);
    view.event(&press, &host);
    drop(view);
    assert_eq!(held(), 0);
}

fn click(view: &mut OrganView, host: &MemoryParamHost, at: Point) {
    drag(view, host, at, at, MODS);
}

#[test]
fn every_keyboard_and_every_drawbar_is_its_own() {
    let (mut view, host, shared) = setup();
    for (k, part) in Part::ALL.into_iter().enumerate() {
        let r = OrganView::key(part, 48);
        view.event(&UiEvent::PointerDown { pos: Point::new(r.center().x, r.y1 - 2.0), button: MouseButton::Left, mods: MODS }, &host);
        assert_eq!(shared.pointer_key.load(Ordering::Relaxed), 128 * k as u32 + 48);
        view.event(&UiEvent::PointerUp { pos: r.center(), button: MouseButton::Left, mods: MODS }, &host);
    }
    for (i, bar) in BARS.iter().enumerate() {
        let from = OrganView::handle(i, bar.default);
        assert!((0..BARS.len()).all(|j| j == i || from.intersect(OrganView::handle(j, bar.default)).area() <= 0.0));
        drag(&mut view, &host, from.center(), OrganView::handle(i, 2.0).center(), MODS);
        assert_eq!(plain(&host, bar.id), 2.0, "{}", bar.id);
    }
}

#[test]
fn a_drawbar_a_controller_moved_is_taken_from_where_it_stands() {
    let (mut view, host, shared) = setup();
    shared.bars[12].store(5.0);
    view.tick(&host);
    drag(&mut view, &host, OrganView::handle(12, 5.0).center(), OrganView::handle(12, 6.0).center(), MODS);
    assert_eq!(plain(&host, BARS[12].id), 6.0);
    // Pulled to where its parameter already stands: handed back instead.
    shared.bars[13].store(5.0);
    shared.released.store(0, Ordering::Relaxed);
    view.tick(&host);
    view.event(&UiEvent::DoubleClick { pos: OrganView::handle(13, 5.0).center(), mods: MODS }, &host);
    assert_eq!(shared.released.load(Ordering::Relaxed), 1 << 13);
    assert_eq!(plain(&host, BARS[13].id), 0.0);
}

#[test]
fn a_preset_key_pulls_nine_drawbars_and_one_undo_puts_them_back() {
    let (mut view, host, shared) = setup();
    let lower = |host: &MemoryParamHost| (9..18).map(|i| plain(host, BARS[i].id) as u8).collect::<Vec<_>>();
    let before = lower(&host);
    let at = OrganView::key(Part::Lower, 33);
    click(&mut view, &host, Point::new(at.center().x, at.y1 - 2.0));
    assert_eq!(lower(&host), [4, 2, 7, 8, 6, 6, 2, 4, 4]);
    assert_eq!(shared.pointer_key.load(Ordering::Relaxed), 0);
    view.event(&UiEvent::KeyDown { key: Key::Character('z'), mods: Modifiers { ctrl: true, ..MODS } }, &host);
    assert_eq!(lower(&host), before);
    // B hands the manual's drawbars back, and only its.
    shared.released.store(0, Ordering::Relaxed);
    let b = OrganView::key(Part::Lower, 35);
    click(&mut view, &host, Point::new(b.center().x, b.y1 - 2.0));
    assert_eq!(shared.released.load(Ordering::Relaxed), 0x1ff << 9);
}
