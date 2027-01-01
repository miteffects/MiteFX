//! Renders the Mite Mix editor to a PNG without a host or window, over a made-up session.
//!
//!     cargo run -p mite_mix --example snapshot -- out.png [scale] [dark|light|hc|cb]
//!
//! `MITE_MIX_SNAP=built` shows it after Build, `MITE_MIX_SNAP=menu` with a part being chosen.

#[path = "../tests/common/mod.rs"]
mod common;

use mite_mix::editor::{MixView, ACCENT};
use mite_ui::render::render_view;
use mite_ui::{MemoryParamHost, Modifiers, MouseButton, Theme, ThemeKind, UiEvent, View};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "mite-mix.png".into());
    let scale: f64 = args.next().map_or(Ok(2.0), |s| s.parse())?;
    let theme = match args.next().as_deref() {
        Some("light") => ThemeKind::Light,
        Some("hc") => ThemeKind::HighContrast,
        Some("cb") => ThemeKind::ColorBlind,
        _ => ThemeKind::Dark,
    };
    let host = MemoryParamHost::new();
    let mut view = MixView::new(common::desk(&common::BARE).0);
    let press = match std::env::var("MITE_MIX_SNAP").as_deref() {
        Ok("built") => Some(MixView::build_point()),
        Ok("menu") => Some(view.part_point(5)),
        _ => None,
    };
    if let Some(pos) = press {
        view.event(&UiEvent::PointerDown { pos, button: MouseButton::Left, mods: Modifiers::default() }, &host);
    }
    view.tick(&host);
    let image = render_view(&mut view, &host, &Theme::load(theme, ACCENT), scale)?;
    let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&image.rgba)?;
    println!("wrote {path} ({}×{})", image.width, image.height);
    Ok(())
}
