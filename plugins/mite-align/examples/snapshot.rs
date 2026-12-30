//! Renders the Mite Align editor to a PNG without a host or window: a made-up kit, aligned.
//!
//!     cargo run -p mite_align --example snapshot -- out.png [scale] [dark|light|hc|cb]
//!
//! `MITE_ALIGN_SNAP_FRESH=1` shows it before ALIGN; `MITE_ALIGN_SNAP_POINTER=<x>,<y>` puts the
//! pointer there, `MITE_ALIGN_SNAP_CLICK=<x>,<y>` clicks there; `MITE_ALIGN_SNAP_FILES=
//! <name>=<mono f32>,…` aligns these takes instead (`MITE_ALIGN_SNAP_RATE`, else 48 kHz).

#[path = "../tests/common/mod.rs"]
mod common;

use common::{Rig, MICS};
use mite_align::editor::{ACCENT, AlignView};
use mite_ui::render::render_view;
use mite_ui::{Modifiers, MouseButton, Theme, ThemeKind, UiEvent, View};

fn numbers(name: &str) -> Option<Vec<f64>> {
    std::env::var(name).ok().map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
}

fn rig() -> Rig {
    if let Ok(files) = std::env::var("MITE_ALIGN_SNAP_FILES") {
        let (names, takes): (Vec<String>, Vec<Vec<f32>>) = files.split(',').map(|f| {
            let (name, path) = f.split_once('=').expect("name=file");
            (name.to_owned(), std::fs::read(path).expect("audio").chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().expect("4"))).collect())
        }).unzip();
        let rate = numbers("MITE_ALIGN_SNAP_RATE").map_or(common::FS, |r| r[0] as f32);
        let mut rig = Rig::at(&names.iter().map(String::as_str).collect::<Vec<_>>(), rate);
        rig.kit.align(&rig.members[0]);
        std::thread::sleep(std::time::Duration::from_millis(100));
        rig.play(&takes, 0);
        rig.stop();
        rig.wait();
        return rig;
    }
    if std::env::var("MITE_ALIGN_SNAP_FRESH").is_ok() {
        return Rig::new(&MICS.iter().map(|m| m.0).collect::<Vec<_>>());
    }
    Rig::aligned(14.0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "mite-align.png".into());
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
    let host_params = mite_align::editor::memory_host();
    let mut view = AlignView::new(rig.members[0].clone());
    view.tick(&host_params);
    let mods = Modifiers::default();
    let theme = Theme::load(theme, ACCENT);
    // (The footer's buttons are where they were last drawn.)
    let _ = render_view(&mut view, &host_params, &theme, scale)?;
    if let Some([x, y]) = numbers("MITE_ALIGN_SNAP_CLICK").as_deref() {
        view.event(&UiEvent::PointerDown { pos: (*x, *y).into(), button: MouseButton::Left, mods }, &host_params);
        view.event(&UiEvent::PointerUp { pos: (*x, *y).into(), button: MouseButton::Left, mods }, &host_params);
    }
    if let Some([x, y]) = numbers("MITE_ALIGN_SNAP_POINTER").as_deref() {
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
