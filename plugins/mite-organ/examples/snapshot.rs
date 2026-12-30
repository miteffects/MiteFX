//! Renders the Mite Organ editor to a PNG with a chord held on the real engine first, so the
//! wheels, keys and meter are genuine.
//!
//!     cargo run -p mite_organ --example snapshot -- out.png [scale] [dark|light|hc|cb]
//!
//! SNAPSHOT_VARIANT: default, full (every drawbar, chorus, percussion), idle (nothing played). SNAPSHOT_HOVER=x,y hovers a point.

use std::sync::Arc;

use mite_dsp::organ::Part;
use mite_organ::dsp::OrganEngine;
use mite_organ::editor::{memory_host, output, settings, speaker, OrganView, ACCENT};
use mite_organ::params::BARS;
use mite_organ::OrganShared;
use mite_ui::kurbo::Point;
use mite_ui::render::render_view;
use mite_ui::{Modifiers, Theme, ThemeKind, UiEvent, View};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "mite-organ.png".into());
    let scale: f64 = args.next().map_or(Ok(1.5), |s| s.parse())?;
    let theme = match args.next().as_deref() {
        Some("light") => ThemeKind::Light,
        Some("hc") => ThemeKind::HighContrast,
        Some("cb") => ThemeKind::ColorBlind,
        _ => ThemeKind::Dark,
    };
    let host = memory_host();
    let mut engine = OrganEngine::new(48_000.0);
    let variant = std::env::var("SNAPSHOT_VARIANT").unwrap_or_default();
    if variant == "full" {
        for (bar, v) in BARS.iter().zip([8.0, 6.0, 8.0, 8.0, 5.0, 4.0, 3.0, 4.5, 6.0]) {
            host.set_plain(bar.id, v);
        }
        engine.note_on(Part::Lower, 33, 0.8);
        host.set_plain("vibrato", 6.0);
        host.set_plain("percussion", 1.0);
    }
    let shared = Arc::new(OrganShared::new());
    if variant != "idle" {
        [69u8, 74, 77].into_iter().for_each(|n| engine.note_on(Part::Upper, n, 0.8));
        [53u8, 59, 64].into_iter().for_each(|n| engine.note_on(Part::Lower, n, 0.8));
        engine.note_on(Part::Pedals, 43, 0.8);
    }
    let (mut l, mut r) = (vec![0.0f32; 9600], vec![0.0f32; 9600]);
    engine.process(&mut [&mut l, &mut r], 0..9600, &settings(&host), &speaker(&host), &output(&host), &shared);
    engine.publish(&shared);
    let mut view = OrganView::new(shared.clone());
    view.tick(&host);
    let theme_obj = Theme::load(theme, ACCENT);
    render_view(&mut view, &host, &theme_obj, 1.0)?;
    if let Ok(p) = std::env::var("SNAPSHOT_HOVER") {
        if let Some((x, y)) = p.split_once(',') {
            view.event(&UiEvent::PointerMove { pos: Point::new(x.trim().parse()?, y.trim().parse()?), mods: Modifiers::default() }, &host);
        }
    }
    let image = render_view(&mut view, &host, &theme_obj, scale)?;
    let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&image.rgba)?;
    println!("wrote {path} ({}×{})", image.width, image.height);
    Ok(())
}
