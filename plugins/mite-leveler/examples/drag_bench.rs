//! Times the editor over a whole take: the worst event and the worst draw while a phrase and the
//! DETAIL dial are dragged, and how long a dragged phrase takes to be planned and shown.
//! `MITE_LEVELER_SNAP_FILE` as in the snapshot example.
//!
//!     cargo run --profile fasttest -p mite_leveler --example drag_bench

#[path = "common/doc.rs"]
mod doc;

use std::sync::Arc;
use std::time::{Duration, Instant};

use mite_leveler::LevelerShared;
use mite_leveler::editor::{ACCENT, LevelerView, memory_host};
use mite_ui::kurbo::Point;
use mite_ui::{DrawCx, Modifiers, MouseButton, Theme, ThemeKind, UiEvent, View};

fn main() {
    let (_doc, session) = doc::bound();
    let host = memory_host();
    let mut view = LevelerView::new(Arc::new(LevelerShared { session: session.clone() }));
    view.tick(&host);
    let theme = Theme::load(ThemeKind::Dark, ACCENT);
    let mut text = mite_ui::Typesetter::new();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let mut draw = |view: &mut LevelerView| {
        let t = Instant::now();
        view.draw(&mut DrawCx { scene: &mut mite_ui::vello::Scene::new(), theme: &theme, text: &mut text, host: &host, size: view.logical_size(), fx: &mut Default::default() });
        ms(t)
    };
    draw(&mut view);
    let phrase = view.phrase_point(0, 2).expect("a phrase");
    let detail = Point::new(1100.0 - 84.0 - 92.0, 640.0 - 56.0 - 60.0 + 28.0);
    let mods = Modifiers::default();
    for (what, p) in [("phrase", phrase), ("detail", detail)] {
        view.event(&UiEvent::PointerMove { pos: p, mods }, &host);
        view.event(&UiEvent::PointerDown { pos: p, button: MouseButton::Left, mods }, &host);
        let (mut ev, mut dr, mut pl) = (0.0f64, 0.0f64, 0.0f64);
        for k in 1..=60 {
            let t = Instant::now();
            view.event(&UiEvent::PointerMove { pos: p - mite_ui::kurbo::Vec2::new(0.0, f64::from(k)), mods }, &host);
            view.tick(&host);
            ev = ev.max(ms(t));
            session.wait_idle(Duration::from_secs(5));
            pl = pl.max(ms(t));
            dr = dr.max(draw(&mut view));
        }
        view.event(&UiEvent::PointerUp { pos: p, button: MouseButton::Left, mods }, &host);
        println!("{what}: worst event {ev:.2} ms, worst draw {dr:.2} ms, planned within {pl:.1} ms (polled every 5)");
    }
}
