//! Times the editor while a mic is dragged: the worst event (its kernel and its picture made
//! anew) and the worst draw.
//!
//!     cargo run --profile fasttest -p mite_align --example drag_bench

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::Instant;

use mite_align::editor::{ACCENT, AlignView, memory_host};
use mite_ui::kurbo::Vec2;
use mite_ui::{DrawCx, Modifiers, MouseButton, Theme, ThemeKind, UiEvent, View};

fn main() {
    let rig = common::Rig::aligned(12.0);
    let host = memory_host();
    let mut view = AlignView::new(rig.members[0].clone());
    let theme = Theme::load(ThemeKind::Dark, ACCENT);
    let mut text = mite_ui::Typesetter::new();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let mods = Modifiers::default();
    let p = view.row_points(1)[0];
    let (mut ev, mut dr) = (Vec::new(), Vec::new());
    view.event(&UiEvent::PointerDown { pos: p, button: MouseButton::Left, mods }, &host);
    for k in 1..=200 {
        let t = Instant::now();
        view.event(&UiEvent::PointerMove { pos: p + Vec2::new(f64::from(k), 0.0), mods }, &host);
        ev.push(ms(t));
        let t = Instant::now();
        view.draw(&mut DrawCx { scene: &mut mite_ui::vello::Scene::new(), theme: &theme, text: &mut text, host: &host, size: view.logical_size(), fx: &mut Default::default() });
        dr.push(ms(t));
    }
    for (what, mut v) in [("event", ev), ("draw", dr)] {
        v.sort_by(f64::total_cmp);
        println!("{what}: median {:.2} ms, worst {:.2} ms", v[v.len() / 2], v[v.len() - 1]);
    }
}
