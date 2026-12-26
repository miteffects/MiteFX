//! Drags LEVEL over a real take and times it: each pointer event and draw on the UI's side, and
//! how long until the audio thread has the new gains.
//!
//!     cargo run --profile fasttest -p mite_pitch --example level_bench -- take.f32   (mono, 48 kHz)

#[path = "common/take.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use mite_pitch::PitchShared;
use mite_pitch::dsp::PitchEngine;
use mite_pitch::editor::{ACCENT, LevelDial, PitchView, memory_host};
use mite_ui::kurbo::Point;
use mite_ui::{DrawCx, Modifiers, MouseButton, Theme, ThemeKind, UiEvent, View};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::env::args().nth(1).ok_or("a take, please")?;
    let x: Vec<f32> = std::fs::read(file)?.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let s = common::session("level-bench");
    common::transfer(&mut PitchEngine::new(common::FS as f32), &s, &x, 0);
    let host = memory_host();
    let mut view = PitchView::new(Arc::new(PitchShared { session: s.clone(), sample_rate: mite_core::AtomicF32::new(common::FS as f32) }));
    let theme = Theme::load(ThemeKind::Dark, ACCENT);
    let mut text = mite_ui::Typesetter::new();
    let r = view.level_slider(LevelDial::Amount);
    let mods = Modifiers::default();
    view.tick(&host);
    view.event(&UiEvent::PointerDown { pos: Point::new(r.x0, r.center().y), button: MouseButton::Left, mods }, &host);
    let (mut events, mut draws, mut heard) = (Vec::new(), Vec::new(), Vec::new());
    for k in 1..=60 {
        let pos = Point::new(r.x0 + r.width() * f64::from(k) / 60.0, r.center().y);
        let t = Instant::now();
        view.event(&UiEvent::PointerMove { pos, mods }, &host);
        events.push(t.elapsed());
        s.wait_idle(Duration::from_secs(10));
        heard.push(t.elapsed());
        view.tick(&host);
        let t = Instant::now();
        view.draw(&mut DrawCx { scene: &mut mite_ui::vello::Scene::new(), theme: &theme, text: &mut text, host: &host, size: view.logical_size(), fx: &mut Default::default() });
        draws.push(t.elapsed());
    }
    for (name, mut v) in [("event", events), ("until heard", heard), ("draw", draws)] {
        v.sort();
        println!("{name}: median {:.2} ms, worst {:.2} ms", v[v.len() / 2].as_secs_f64() * 1e3, v[v.len() - 1].as_secs_f64() * 1e3);
    }
    Ok(())
}
