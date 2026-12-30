//! Renders the Mite Kit editor to a PNG without a host or window: a made-up kit, aligned.
//!
//!     cargo run -p mite_kit --example snapshot -- out.png [scale] [dark|light|hc|cb]
//!
//! `MITE_KIT_SNAP_FRESH=1` shows it before ALIGN; `MITE_KIT_SNAP_POINTER=<x>,<y>` puts the
//! pointer there, `MITE_KIT_SNAP_CLICK=<x>,<y>` clicks there (`<x>,<y>,<x>,<y>`: one after
//! the other), `MITE_KIT_SNAP_WHEEL=<x>,<y>,<lines>` turns the wheel; `MITE_KIT_SNAP_FILES=
//! <name>=<mono f32>,…` aligns these takes instead (`MITE_KIT_SNAP_RATE`, else 48 kHz).

#[path = "../tests/common/mod.rs"]
mod common;

use common::{Rig, MICS};
use mite_kit::editor::{ACCENT, AlignView};
use mite_ui::render::render_view;
use mite_ui::{Modifiers, MouseButton, Theme, ThemeKind, UiEvent, View};

fn numbers(name: &str) -> Option<Vec<f64>> {
    std::env::var(name).ok().map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
}

fn rig() -> Rig {
    if let Ok(files) = std::env::var("MITE_KIT_SNAP_FILES") {
        let (names, takes): (Vec<String>, Vec<Vec<f32>>) = files.split(',').map(|f| {
            let (name, path) = f.split_once('=').expect("name=file");
            (name.to_owned(), std::fs::read(path).expect("audio").chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4"))).collect())
        }).unzip();
        let rate = numbers("MITE_KIT_SNAP_RATE").map_or(common::FS, |r| r[0] as f32);
        let rig = Rig::in_project(&names.iter().map(String::as_str).collect::<Vec<_>>(), takes, rate, 0, true);
        let t = std::time::Instant::now();
        rig.kit.align(&rig.members[0]);
        rig.wait();
        println!("read and worked out in {:.1} s", t.elapsed().as_secs_f32());
        return rig;
    }
    if std::env::var("MITE_KIT_SNAP_FRESH").is_ok() {
        return Rig::new(&MICS.iter().map(|m| m.0).collect::<Vec<_>>());
    }
    Rig::read(24.0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "mite-kit.png".into());
    let scale: f64 = args.next().map_or(Ok(2.0), |s| s.parse())?;
    let theme = match args.next().as_deref() {
        Some("light") => ThemeKind::Light,
        Some("hc") => ThemeKind::HighContrast,
        Some("cb") => ThemeKind::ColorBlind,
        _ => ThemeKind::Dark,
    };
    let rig = rig();
    for (m, is) in rig.kit.mics(&rig.members[0]) {
        let mic = m.mic();
        println!("{:<12} {:<12} {:5.2} ms {} {:?}", m.name(), is.label(), mic.shift_ms, if mic.inverted { '−' } else { '+' }, mic.found.map(|f| (f.sure, f.hits, f.shift_ms, f.inverted)));
    }
    println!("{}", rig.kit.progress().said);
    let host_params = mite_kit::editor::memory_host();
    let mut view = AlignView::new(rig.members[0].clone());
    view.tick(&host_params);
    let mods = Modifiers::default();
    let theme = Theme::load(theme, ACCENT);
    // (The footer's buttons are where they were last drawn.)
    let _ = render_view(&mut view, &host_params, &theme, scale)?;
    for p in numbers("MITE_KIT_SNAP_CLICK").unwrap_or_default().chunks_exact(2) {
        view.event(&UiEvent::PointerDown { pos: (p[0], p[1]).into(), button: MouseButton::Left, mods }, &host_params);
        view.event(&UiEvent::PointerUp { pos: (p[0], p[1]).into(), button: MouseButton::Left, mods }, &host_params);
    }
    if let Some([x, y, lines]) = numbers("MITE_KIT_SNAP_WHEEL").as_deref() {
        view.event(&UiEvent::Wheel { pos: (*x, *y).into(), lines: *lines as f32, mods }, &host_params);
    }
    if let Some([x, y]) = numbers("MITE_KIT_SNAP_POINTER").as_deref() {
        view.event(&UiEvent::PointerMove { pos: (*x, *y).into(), mods }, &host_params);
    }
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
