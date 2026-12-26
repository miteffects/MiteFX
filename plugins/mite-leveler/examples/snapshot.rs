//! Renders the Mite Leveler editor to a PNG without a host or window, bound to a small document
//! (a made-up voice, or a real take).
//!
//!     cargo run -p mite_leveler --example snapshot -- out.png [scale] [dark|light|hc|cb]
//!
//! `MITE_LEVELER_SNAP_FILE=<mono f32 file at 48 kHz>` shows that take instead;
//! `MITE_LEVELER_SNAP_VIEW=<from>,<to>` that much of the song (s); `MITE_LEVELER_SNAP_POINTER=<x>,<y>`
//! puts the pointer there; `MITE_LEVELER_SNAP_TRIM=<phrase>,<dB>` trims a phrase by hand first.

#[path = "common/doc.rs"]
mod doc;

use std::time::Duration;

use mite_leveler::LevelerShared;
use mite_leveler::editor::{ACCENT, LevelerView};
use mite_leveler::session::Edit;
use mite_ui::render::render_view;
use mite_ui::{Modifiers, Theme, ThemeKind, UiEvent, View};

fn numbers(name: &str) -> Option<Vec<f64>> {
    std::env::var(name).ok().map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "mite-leveler.png".into());
    let scale: f64 = args.next().map_or(Ok(2.0), |s| s.parse())?;
    let theme = match args.next().as_deref() {
        Some("light") => ThemeKind::Light,
        Some("hc") => ThemeKind::HighContrast,
        Some("cb") => ThemeKind::ColorBlind,
        _ => ThemeKind::Dark,
    };
    let (_host, session) = doc::bound();
    if let Some([k, db]) = numbers("MITE_LEVELER_SNAP_TRIM").as_deref() {
        let c = session.tracks()[0].clips[0].clone();
        let p = c.plan.phrases[*k as usize];
        session.edit(c.modification, Edit::Trim { from: p.start, to: p.end, db: *db as f32 });
        session.wait_idle(Duration::from_secs(60));
    }

    let host_params = mite_leveler::editor::memory_host();
    let mut view = LevelerView::new(std::sync::Arc::new(LevelerShared { session }));
    view.tick(&host_params);
    if let Some([a, b]) = numbers("MITE_LEVELER_SNAP_VIEW").as_deref() {
        view.show(*a, *b);
    }
    if let Some([px, py]) = numbers("MITE_LEVELER_SNAP_POINTER").as_deref() {
        view.event(&UiEvent::PointerMove { pos: (*px, *py).into(), mods: Modifiers::default() }, &host_params);
    }
    let theme = Theme::load(theme, ACCENT);
    let image = render_view(&mut view, &host_params, &theme, scale)?;
    let t = std::time::Instant::now();
    let again = 5;
    for _ in 0..again {
        let _ = render_view(&mut view, &host_params, &theme, scale)?;
    }
    println!("{:.1} ms a frame (offscreen, read back)", t.elapsed().as_secs_f64() * 1e3 / f64::from(again));
    let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&image.rgba)?;
    println!("wrote {path} ({}×{})", image.width, image.height);
    Ok(())
}
