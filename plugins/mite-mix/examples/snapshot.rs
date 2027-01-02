//! Renders the Mite Mix editor to a PNG without a host or window, over a made-up session.
//!
//!     cargo run -p mite_mix --example snapshot -- out.png [scale] [dark|light|hc|cb]
//!
//! `MITE_MIX_SNAP=built` shows it after Build, `=tree` its tracks then, `=menu` a part being chosen.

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
    // `MITE_MIX_BAND=1`: a whole band, its other instruments not heard.
    let desk = if std::env::var_os("MITE_MIX_BAND").is_some() { common::desk(&common::FULL).0 } else { common::playing(&common::BARE, common::kit()).0 };
    let mut view = MixView::new(desk.clone());
    let press = match std::env::var("MITE_MIX_SNAP").as_deref() {
        Ok("built" | "tree") => Some(MixView::build_point()),
        Ok("menu") => Some(view.part_point(5)),
        _ => None,
    };
    if let Some(pos) = press {
        view.event(&UiEvent::PointerDown { pos, button: MouseButton::Left, mods: Modifiers::default() }, &host);
    }
    if std::env::var("MITE_MIX_SNAP").is_ok_and(|s| s != "menu") {
        while desk.listening().is_some() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // (The undo step closes, and the macros say where they are.)
        std::thread::sleep(std::time::Duration::from_millis(1500));
        desk.look();
        view.tick(&host);
        let drag = |view: &mut MixView, at: mite_ui::kurbo::Point, by: f64| {
            view.event(&UiEvent::PointerDown { pos: at, button: MouseButton::Left, mods: Modifiers::default() }, &host);
            view.event(&UiEvent::PointerMove { pos: at - (0.0, by), mods: Modifiers::default() }, &host);
            view.event(&UiEvent::PointerUp { pos: at - (0.0, by), button: MouseButton::Left, mods: Modifiers::default() }, &host);
        };
        // `MITE_MIX_PAGE=1`: the snare.
        let page = std::env::var("MITE_MIX_PAGE").ok().and_then(|p| p.parse().ok()).unwrap_or(0);
        view.event(&UiEvent::PointerDown { pos: MixView::page_point(page), button: MouseButton::Left, mods: Modifiers::default() }, &host);
        drag(&mut view, MixView::dial_point(2), 40.0);
        drag(&mut view, MixView::dial_point(9), -30.0);
        if std::env::var("MITE_MIX_SNAP").as_deref() == Ok("tree") {
            view.event(&UiEvent::PointerDown { pos: MixView::back_point(), button: MouseButton::Left, mods: Modifiers::default() }, &host);
        }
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
