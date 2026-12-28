//! The Multiband editor driven through events: splitting by double-clicking the rail, dragging a
//! band's square (threshold across, ratio up, one undo step), the quadrants (picking one turns the
//! band on, the lit one again off), the band's power, solo and mute, and the footer toggles.

use std::sync::Arc;

use mite_multiband::editor::{memory_host, MbView};
use mite_multiband::params::{band_id, cross_id, key_id, AUTO_GAIN, B_BYPASS, B_DELTA, B_EXTERNAL, B_ON, B_QUAD, B_RATIO, B_THRESH, BYPASS, DELTA, K_ON, LISTEN, SC_SOURCE, X_ON};
use mite_multiband::MbShared;
use mite_ui::kurbo::Point;
use mite_ui::{DrawCx, Key, MemoryParamHost, Modifiers, MouseButton, ParamHost, Theme, ThemeKind, UiEvent, View};

const MODS: Modifiers = Modifiers { shift: false, alt: false, ctrl: false, meta: false };

fn plain(host: &MemoryParamHost, id: &str) -> f32 {
    host.plain(id, host.normalized(id))
}

fn setup() -> (MbView, MemoryParamHost) {
    let dir = std::env::temp_dir().join(format!("mitefx-mb-editor-{}", std::process::id()));
    let mut view = MbView::new(Arc::new(MbShared::new())).with_preset_dir(dir);
    let host = memory_host();
    draw(&mut view, &host);
    (view, host)
}

fn draw(view: &mut MbView, host: &MemoryParamHost) {
    view.settle(host);
    let theme = Theme::load(ThemeKind::Dark, mite_multiband::editor::ACCENT);
    let mut text = mite_ui::Typesetter::new();
    view.draw(&mut DrawCx { scene: &mut mite_ui::vello::Scene::new(), theme: &theme, text: &mut text, host, size: view.logical_size(), fx: &mut Default::default() });
}

fn drag(view: &mut MbView, host: &MemoryParamHost, from: Point, to: Point) {
    view.event(&UiEvent::PointerMove { pos: from, mods: MODS }, host);
    view.event(&UiEvent::PointerDown { pos: from, button: MouseButton::Left, mods: MODS }, host);
    for k in 1..=8 {
        view.event(&UiEvent::PointerMove { pos: from.lerp(to, f64::from(k) / 8.0), mods: MODS }, host);
    }
    view.event(&UiEvent::PointerUp { pos: to, button: MouseButton::Left, mods: MODS }, host);
    draw(view, host);
}

fn click(view: &mut MbView, host: &MemoryParamHost, at: Point) {
    view.event(&UiEvent::PointerMove { pos: at, mods: MODS }, host);
    view.event(&UiEvent::PointerDown { pos: at, button: MouseButton::Left, mods: MODS }, host);
    view.event(&UiEvent::PointerUp { pos: at, button: MouseButton::Left, mods: MODS }, host);
    draw(view, host);
}

#[test]
fn double_clicking_the_rail_splits_into_bands() {
    let (mut view, host) = setup();
    let at = Point::new(view.rail_x(1000.0), view.rail_y());
    view.event(&UiEvent::PointerMove { pos: at, mods: MODS }, &host);
    view.event(&UiEvent::DoubleClick { pos: at, mods: MODS }, &host);
    draw(&mut view, &host);
    assert!((0..5).any(|k| plain(&host, &cross_id(k, X_ON.id)) == 1.0), "a crossover appears");
}

#[test]
fn the_square_sets_threshold_and_ratio_as_one_step() {
    let (mut view, host) = setup();
    let sq = view.band_square(&host, 0).expect("one band");
    let c = sq.center();
    drag(&mut view, &host, c, c + (40.0, -60.0));
    let (t, r) = (plain(&host, &band_id(0, B_THRESH.id)), plain(&host, &band_id(0, B_RATIO.id)));
    assert!((t - (-20.0 + 6.0)).abs() < 0.2, "threshold {t}");
    assert!((r - 4.0).abs() < 0.1, "ratio {r}");
    view.event(&UiEvent::KeyDown { key: Key::Character('z'), mods: Modifiers { ctrl: true, ..MODS } }, &host);
    assert_eq!(plain(&host, &band_id(0, B_THRESH.id)), -20.0);
    assert!((plain(&host, &band_id(0, B_RATIO.id)) - 2.0).abs() < 1e-4, "one undo takes it all back");
}

#[test]
fn quadrants_power_and_footer_toggles() {
    let (mut view, host) = setup();
    let up = view.quad_button(&host, 0, 2).expect("drawn");
    click(&mut view, &host, up.center());
    assert_eq!(plain(&host, &band_id(0, B_QUAD.id)), 2.0);
    click(&mut view, &host, up.center());
    assert_eq!(plain(&host, &band_id(0, B_ON.id)), 0.0, "the lit quadrant again: off");
    let power = view.band_power(&host, 0).expect("drawn");
    click(&mut view, &host, power.center());
    assert_eq!(plain(&host, &band_id(0, B_BYPASS.id)), 1.0);
    for id in [AUTO_GAIN.id, DELTA.id, BYPASS.id] {
        let at = view.footer_toggle(id).expect("drawn").center();
        let was = plain(&host, id);
        assert_eq!(was, if id == AUTO_GAIN.id { 1.0 } else { 0.0 }, "{id} at first");
        click(&mut view, &host, at);
        assert_eq!(plain(&host, id), 1.0 - was, "{id} switched");
        click(&mut view, &host, at);
        assert_eq!(plain(&host, id), was, "{id} back");
    }
}

#[test]
fn the_sidechain_source_eq_panel_and_a_bands_key_and_delta() {
    let (mut view, host) = setup();
    let at = view.source_button().center();
    click(&mut view, &host, at);
    let rows = view.source_rows();
    assert_eq!(rows.len(), 2);
    click(&mut view, &host, rows[1].center());
    assert_eq!(plain(&host, SC_SOURCE.id), 1.0);
    let key = view.band_ext(&host, 0).expect("drawn");
    click(&mut view, &host, key.center());
    assert_eq!(plain(&host, &band_id(0, B_EXTERNAL.id)), 1.0);
    let delta = view.band_delta(&host, 0).expect("drawn");
    click(&mut view, &host, delta.center());
    assert_eq!(plain(&host, &band_id(0, B_DELTA.id)), 1.0);
    let listen = view.footer_toggle(LISTEN.id).expect("drawn").center();
    click(&mut view, &host, listen);
    assert_eq!(plain(&host, LISTEN.id), 1.0);
    // The EQ panel: a click in the well makes a band; Esc closes.
    let at = view.eq_button().center();
    click(&mut view, &host, at);
    let area = view.eq_area().expect("open");
    click(&mut view, &host, area.center());
    assert_eq!(plain(&host, &key_id(0, K_ON.id)), 1.0);
    view.event(&UiEvent::KeyDown { key: Key::Escape, mods: MODS }, &host);
    assert!(view.eq_area().is_none());
}

#[test]
fn the_threshold_line_on_a_bands_history_is_a_handle() {
    let (mut view, host) = setup();
    let h = view.band_history(&host, 0).expect("a wide card has a history");
    let y = view.history_y(h, -20.0);
    let from = Point::new(h.center().x, y);
    let to = Point::new(h.center().x, view.history_y(h, -32.0));
    drag(&mut view, &host, from, to);
    assert!((plain(&host, &band_id(0, B_THRESH.id)) + 32.0).abs() < 0.2, "{}", plain(&host, &band_id(0, B_THRESH.id)));
}

#[test]
fn a_bands_figure_is_the_reduction_the_engine_makes() {
    use mite_multiband::dsp::MbEngine;
    use mite_multiband::editor::settings;
    let shared = Arc::new(MbShared::new());
    let mut view = MbView::new(shared.clone());
    let host = memory_host();
    host.set_plain(&band_id(0, B_ON.id), 1.0);
    host.set_plain(&band_id(0, B_THRESH.id), -40.0);
    host.set_plain(&band_id(0, B_RATIO.id), 2.0);
    host.set_plain(&band_id(0, "range"), 24.0);
    // The reduction alone, nothing given back.
    host.set_plain(AUTO_GAIN.id, 0.0);
    draw(&mut view, &host);
    let s = settings(&host);
    let mut engine = MbEngine::new(48_000.0, &s);
    let input: Vec<f32> = (0..96_000).map(|i| 0.1 * (std::f32::consts::TAU * 1000.0 * i as f32 / 48_000.0).sin()).collect();
    let (mut l, mut r) = (input.clone(), input.clone());
    for (a, b) in l.chunks_mut(480).zip(r.chunks_mut(480)) {
        engine.process_keyed(&mut [a, b], None, &s, &shared.history, None, None);
    }
    view.tick(&host);
    let rms = |x: &[f32]| 10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10();
    let measured = rms(&l[91_200..]) - rms(&input[91_200..]);
    let shown = view.band_gain_shown(0);
    assert!(measured < -4.0, "it compresses: {measured}");
    assert!((shown - measured).abs() < 0.2, "shown {shown}, measured {measured}");
    assert_eq!(view.gr_scale(), 12.0);
}

#[test]
fn the_phase_list_switches_the_split() {
    let (mut view, host) = setup();
    assert_eq!(plain(&host, "phase"), 0.0);
    let button = view.phase_button().center();
    click(&mut view, &host, button);
    let rows = view.phase_rows();
    assert_eq!(rows.len(), 2);
    click(&mut view, &host, rows[1].center());
    assert_eq!(plain(&host, "phase"), 1.0);
    assert!(view.phase_rows().is_empty());
}

#[test]
fn only_a_hand_on_a_control_that_matters_asks_for_the_auto_gain() {
    let shared = Arc::new(MbShared::new());
    let mut view = MbView::new(shared.clone()).with_preset_dir(std::env::temp_dir().join(format!("mitefx-mb-auto-{}", std::process::id())));
    let host = memory_host();
    draw(&mut view, &host);
    // The host moves the threshold (automation): nothing is asked.
    host.set_plain(&band_id(0, B_THRESH.id), -33.0);
    draw(&mut view, &host);
    assert_eq!(shared.auto.touches(), 0);
    let c = view.band_square(&host, 0).expect("one band").center();
    drag(&mut view, &host, c, c + (40.0, -60.0));
    assert!(shared.auto.touches() > 0);
    use mite_multiband::params::auto_gain_matters;
    for id in ["mix", "out_gain", "bypass", "delta", "listen", "phase", "b2_solo", "b2_mute", "b2_delta", "b2_gain"] {
        assert!(!auto_gain_matters(id), "{id}");
    }
    for id in ["b1_thresh", "b3_bypass", "x2_freq", "auto_gain", "link", "k1_gain", "sc_source"] {
        assert!(auto_gain_matters(id), "{id}");
    }
}
