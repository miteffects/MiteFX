//! The Organ editor driven through events, against a stand-in host.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use mite_organ::editor::{memory_host, OrganView, Pill, ACCENT};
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
        let r = OrganView::key(n);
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
