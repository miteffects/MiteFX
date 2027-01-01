//! The Verb editor driven through events, against a stand-in host: no band by default; the decay
//! EQ's Base grip and bands (the curve passes through where they are dropped; one undo step
//! each), their shapes from the band panel; the tone EQ's bands; the layer switch; the
//! ducking threshold; the dial groups; Freeze in the footer.

use std::sync::Arc;

use mite_dsp::reverb::decay_at;
use mite_ui::kurbo::Point;
use mite_ui::{DrawCx, Key, MemoryParamHost, Modifiers, MouseButton, ParamHost, Theme, ThemeKind, UiEvent, View};
use mite_verb::editor::{memory_host, settings, Layer, Node, VerbView};
use mite_verb::params::{ids, DECAY, FREEZE};
use mite_verb::VerbShared;

const MODS: Modifiers = Modifiers { shift: false, alt: false, ctrl: false, meta: false };

fn plain(host: &MemoryParamHost, id: &str) -> f32 {
    host.plain(id, host.normalized(id))
}

fn setup() -> (VerbView, MemoryParamHost) {
    let shared = Arc::new(VerbShared::new());
    let dir = std::env::temp_dir().join(format!("mitefx-verb-editor-{}", std::process::id()));
    let mut view = VerbView::new(shared).with_preset_dir(dir);
    let host = memory_host();
    view.tick(&host);
    draw(&mut view, &host);
    (view, host)
}

/// [`setup`] with the decay EQ picked.
fn setup_decay() -> (VerbView, MemoryParamHost) {
    let (mut view, host) = setup();
    let pill = view.layer_pill(Layer::Decay).center();
    click(&mut view, &host, pill, MouseButton::Left);
    assert_eq!(view.layer(), Layer::Decay);
    (view, host)
}

fn draw(view: &mut VerbView, host: &MemoryParamHost) {
    let theme = Theme::load(ThemeKind::Dark, mite_verb::editor::ACCENT);
    let mut text = mite_ui::Typesetter::new();
    view.draw(&mut DrawCx { scene: &mut mite_ui::vello::Scene::new(), theme: &theme, text: &mut text, host, size: view.logical_size(), fx: &mut Default::default() });
}

fn drag(view: &mut VerbView, host: &MemoryParamHost, from: Point, to: Point) {
    view.event(&UiEvent::PointerMove { pos: from, mods: MODS }, host);
    view.event(&UiEvent::PointerDown { pos: from, button: MouseButton::Left, mods: MODS }, host);
    for k in 1..=8 {
        view.event(&UiEvent::PointerMove { pos: from.lerp(to, f64::from(k) / 8.0), mods: MODS }, host);
    }
    view.event(&UiEvent::PointerUp { pos: to, button: MouseButton::Left, mods: MODS }, host);
    draw(view, host);
}

fn undo(view: &mut VerbView, host: &MemoryParamHost) {
    view.event(&UiEvent::KeyDown { key: Key::Character('z'), mods: Modifiers { ctrl: true, ..MODS } }, host);
}

fn click(view: &mut VerbView, host: &MemoryParamHost, at: Point, button: MouseButton) {
    view.event(&UiEvent::PointerMove { pos: at, mods: MODS }, host);
    view.event(&UiEvent::PointerDown { pos: at, button, mods: MODS }, host);
    view.event(&UiEvent::PointerUp { pos: at, button, mods: MODS }, host);
    draw(view, host);
}

fn double_click(view: &mut VerbView, host: &MemoryParamHost, at: Point) {
    view.event(&UiEvent::PointerMove { pos: at, mods: MODS }, host);
    view.event(&UiEvent::DoubleClick { pos: at, mods: MODS }, host);
    draw(view, host);
}

/// Picks the band at `at` and row `row` of its panel's shape menu.
fn pick_shape(view: &mut VerbView, host: &MemoryParamHost, at: Point, row: usize) {
    click(view, host, at, MouseButton::Left);
    let (shape, ..) = view.band_panel().expect("the band's panel");
    click(view, host, shape.center(), MouseButton::Left);
    let rows = view.menu_rows();
    assert!(rows.len() > row, "menu rows {}", rows.len());
    click(view, host, rows[row].center(), MouseButton::Left);
    assert!(view.menu_rows().is_empty());
}

#[test]
fn no_band_is_on_by_default() {
    let host = memory_host();
    for id in ids().iter().filter(|id| id.ends_with("_on")) {
        assert_eq!(plain(&host, id), 0.0, "{id}");
    }
    // So the decay is the same everywhere.
    let s = settings(&host);
    for f in [50.0, 1000.0, 12_000.0] {
        assert!((decay_at(&s, f, 48_000.0) / 2.0 - 1.0).abs() < 0.01, "{f} Hz");
    }
}

#[test]
fn decay_is_a_dial_and_the_curve_has_no_grip_until_a_band_is_made() {
    let (mut view, host) = setup();
    // The flat curve is no grip: a press on it makes a band, as anywhere on the plot, and the
    // dial stays.
    let at = Point::new(600.0, view.decay_y(2.0));
    let to = Point::new(600.0, view.decay_y(5.0));
    drag(&mut view, &host, at, to);
    assert!((plain(&host, DECAY.id) - DECAY.default).abs() < 1e-4);
    // Made and dragged in one go: one undo step.
    assert_eq!(plain(&host, "e1_on"), 1.0);
    undo(&mut view, &host);
    assert_eq!(plain(&host, "e1_on"), 0.0);
    // The DECAY dial sets it.
    let dial = view.dial(DECAY.id).expect("decay dial");
    drag(&mut view, &host, dial, Point::new(dial.x, dial.y - 60.0));
    assert!(plain(&host, DECAY.id) > DECAY.default * 1.5, "{}", plain(&host, DECAY.id));
    undo(&mut view, &host);
    assert!((plain(&host, DECAY.id) - DECAY.default).abs() < 1e-4);
}

#[test]
fn a_click_makes_a_decay_bell_through_the_pointer_a_double_click_resets_it_a_right_click_deletes_it() {
    let (mut view, host) = setup_decay();
    let at = Point::new(400.0, view.decay_y(0.8));
    click(&mut view, &host, at, MouseButton::Left);
    assert_eq!(plain(&host, "d1_on"), 1.0);
    assert_eq!(plain(&host, "d1_type"), 0.0);
    assert!(plain(&host, "d1_mult") < 0.6, "{}", plain(&host, "d1_mult"));
    let p = view.node(&host, Node::Decay(0));
    assert!((p.x - at.x).abs() < 2.0 && (p.y - at.y).abs() < 3.0, "{p:?} against {at:?}");
    // Dragged up: the decay there rises past the base.
    let to = Point::new(p.x + 40.0, view.decay_y(4.0));
    drag(&mut view, &host, p, to);
    assert!(plain(&host, "d1_mult") > 1.5, "{}", plain(&host, "d1_mult"));
    // The wheel narrows it.
    let p = view.node(&host, Node::Decay(0));
    let q = plain(&host, "d1_q");
    view.event(&UiEvent::PointerMove { pos: p, mods: MODS }, &host);
    view.event(&UiEvent::Wheel { pos: p, lines: 3.0, mods: MODS }, &host);
    assert!(plain(&host, "d1_q") > q);
    double_click(&mut view, &host, p);
    assert_eq!(plain(&host, "d1_on"), 1.0);
    assert!((plain(&host, "d1_mult") - 1.0).abs() < 1e-3);
    let p = view.node(&host, Node::Decay(0));
    click(&mut view, &host, p, MouseButton::Right);
    assert_eq!(plain(&host, "d1_on"), 0.0);
    assert_eq!(view.selected(), None);
    assert!(view.band_panel().is_none());
}

#[test]
fn a_decay_band_takes_any_shape_from_its_menu() {
    let (mut view, host) = setup_decay();
    let at = Point::new(900.0, view.decay_y(0.7));
    click(&mut view, &host, at, MouseButton::Left);
    let p = view.node(&host, Node::Decay(0));
    // High Shelf: above it the whole top end rings shorter.
    pick_shape(&mut view, &host, p, 2);
    assert_eq!(plain(&host, "d1_type"), 2.0);
    let s = settings(&host);
    assert!(decay_at(&s, 15_000.0, 48_000.0) < decay_at(&s, 200.0, 48_000.0) * 0.6);
    // Low Cut: under its corner the tail is gone within a few passes; the wheel steps its slope;
    // a drag moves only its corner.
    let p = view.node(&host, Node::Decay(0));
    pick_shape(&mut view, &host, p, 4);
    assert_eq!(plain(&host, "d1_type"), 4.0);
    let s = settings(&host);
    let corner = f64::from(s.bands[0].freq);
    assert!(decay_at(&s, corner / 4.0, 48_000.0) < decay_at(&s, corner * 4.0, 48_000.0) * 0.2);
    let p = view.node(&host, Node::Decay(0));
    let slope = plain(&host, "d1_slope");
    view.event(&UiEvent::PointerMove { pos: p, mods: MODS }, &host);
    view.event(&UiEvent::Wheel { pos: p, lines: 1.0, mods: MODS }, &host);
    assert_eq!(plain(&host, "d1_slope"), slope + 1.0);
    let mult = plain(&host, "d1_mult");
    drag(&mut view, &host, p, Point::new(p.x - 60.0, p.y - 80.0));
    assert!(f64::from(plain(&host, "d1_freq")) < corner * 0.8);
    assert_eq!(plain(&host, "d1_mult"), mult);
    // The panel's bin.
    let (_, slope, _, bin) = view.band_panel().expect("panel");
    assert!(slope.is_some(), "a cut has a slope button");
    click(&mut view, &host, bin.center(), MouseButton::Left);
    assert_eq!(plain(&host, "d1_on"), 0.0);
}

/// As Mite EQ's: a click picks the band; its dials set it; Escape or close puts the panel away and
/// the band stays; the wheel anywhere on the plot and Alt-drag set its Q; undo takes the panel too.
#[test]
fn the_picked_band_has_a_panel() {
    let (mut view, host) = setup();
    let at = Point::new(500.0, view.tone_y(6.0));
    click(&mut view, &host, at, MouseButton::Left);
    assert_eq!(view.selected(), Some(Node::Tone(0)));
    for id in ["e1_freq", "e1_gain", "e1_q"] {
        let before = plain(&host, id);
        let dial = view.band_dial(id).expect(id);
        drag(&mut view, &host, dial, Point::new(dial.x, dial.y - 30.0));
        assert!(plain(&host, id) > before, "{id}");
    }
    assert_eq!(plain(&host, "e2_on"), 0.0, "the panel is not the plot");
    let q = plain(&host, "e1_q");
    view.event(&UiEvent::Wheel { pos: Point::new(900.0, 200.0), lines: 2.0, mods: MODS }, &host);
    assert!(plain(&host, "e1_q") > q);
    let (q, gain) = (plain(&host, "e1_q"), plain(&host, "e1_gain"));
    let p = view.node(&host, Node::Tone(0));
    let alt = Modifiers { alt: true, ..MODS };
    view.event(&UiEvent::PointerDown { pos: p, button: MouseButton::Left, mods: alt }, &host);
    view.event(&UiEvent::PointerMove { pos: Point::new(p.x, p.y + 120.0), mods: alt }, &host);
    view.event(&UiEvent::PointerUp { pos: p, button: MouseButton::Left, mods: alt }, &host);
    assert!((plain(&host, "e1_q") / q - 0.5).abs() < 0.02, "{} from {q}", plain(&host, "e1_q"));
    assert_eq!(plain(&host, "e1_gain"), gain);
    view.event(&UiEvent::KeyDown { key: Key::Escape, mods: MODS }, &host);
    draw(&mut view, &host);
    assert!(view.band_panel().is_none());
    assert_eq!(plain(&host, "e1_on"), 1.0);
    click(&mut view, &host, p, MouseButton::Left);
    let (_, _, close, _) = view.band_panel().expect("panel");
    click(&mut view, &host, close.center(), MouseButton::Left);
    assert!(view.band_panel().is_none());
    click(&mut view, &host, p, MouseButton::Left);
    host.set_plain("e1_on", 0.0);
    view.tick(&host);
    draw(&mut view, &host);
    assert_eq!(view.selected(), None);
    assert!(view.band_panel().is_none());
}

/// Wherever a band sits, its panel leaves its node free to grab.
#[test]
fn the_panel_never_covers_its_band() {
    for layer in [Layer::Tone, Layer::Decay] {
        for i in 0..24 {
            for y in [90.0, 250.0, 345.0, 390.0, 425.0] {
                let (mut view, host) = if layer == Layer::Tone { setup() } else { setup_decay() };
                let at = Point::new(20.0 + 48.0 * f64::from(i), y);
                click(&mut view, &host, at, MouseButton::Left);
                let Some(node) = view.selected() else { continue };
                let (shape, _, close, _) = view.band_panel().expect("panel");
                let panel = shape.union(close).inflate(14.0, 12.0);
                let p = view.node(&host, node);
                assert!(!panel.contains(p), "{node:?} at {p:?} under {panel:?}");
            }
        }
    }
}

#[test]
fn eight_decay_bands_at_most() {
    let (mut view, host) = setup_decay();
    for k in 0..9 {
        let at = Point::new(80.0 + 120.0 * f64::from(k), view.decay_y(1.0));
        click(&mut view, &host, at, MouseButton::Left);
    }
    for b in 1..=8 {
        assert_eq!(plain(&host, &format!("d{b}_on")), 1.0, "band {b}");
    }
    assert_eq!(plain(&host, "e1_on"), 0.0);
}

#[test]
fn the_tone_layer_makes_eq_bands_of_every_shape() {
    let (mut view, host) = setup();
    // The tone EQ comes first: picked when the editor opens, left in the switch.
    assert_eq!(view.layer(), Layer::Tone);
    assert!(view.layer_pill(Layer::Tone).x0 < view.layer_pill(Layer::Decay).x0);
    // A click: a bell at the pointer's gain.
    let at = Point::new(600.0, view.tone_y(-6.0));
    click(&mut view, &host, at, MouseButton::Left);
    assert_eq!(plain(&host, "e1_on"), 1.0);
    assert_eq!(plain(&host, "e1_type"), 0.0);
    assert!((plain(&host, "e1_gain") + 6.0).abs() < 0.3, "{}", plain(&host, "e1_gain"));
    assert_eq!(plain(&host, "d1_on"), 0.0, "the decay EQ is left alone");
    // Dragged: frequency and gain.
    let p = view.node(&host, Node::Tone(0));
    let to = Point::new(p.x + 100.0, view.tone_y(3.0));
    drag(&mut view, &host, p, to);
    assert!((plain(&host, "e1_gain") - 3.0).abs() < 0.3);
    // A low cut from the far left; the wheel steps its slope.
    let at = Point::new(12.0, view.tone_y(0.0) + 40.0);
    click(&mut view, &host, at, MouseButton::Left);
    assert_eq!(plain(&host, "e2_type"), 3.0);
    assert_eq!(plain(&host, "e2_gain"), 0.0);
    let p = view.node(&host, Node::Tone(1));
    let slope = plain(&host, "e2_slope");
    view.event(&UiEvent::PointerMove { pos: p, mods: MODS }, &host);
    view.event(&UiEvent::Wheel { pos: p, lines: 1.0, mods: MODS }, &host);
    assert_eq!(plain(&host, "e2_slope"), slope + 1.0);
    // Its panel offers every EQ shape: Notch.
    pick_shape(&mut view, &host, p, 5);
    assert_eq!(plain(&host, "e2_type"), 5.0);
    // Grabbing a decay band goes back to the decay layer.
    host.set_plain("d1_on", 1.0);
    draw(&mut view, &host);
    let band = view.node(&host, Node::Decay(0));
    drag(&mut view, &host, band, band);
    assert_eq!(view.layer(), Layer::Decay);
}

#[test]
fn the_dials_sit_in_their_groups() {
    let (view, _host) = setup();
    let groups = view.dial_groups();
    let names: Vec<&str> = groups.iter().map(|g| g.0).collect();
    assert_eq!(names, ["SPACE", "DUCK", "EARLY", "MOD"]);
    let member = [("SPACE", &["size", "decay", "diffusion", "width", "predelay"][..]), ("MOD", &["mod_depth", "mod_rate"]), ("EARLY", &["early", "early_size", "early_send"]), ("DUCK", &["duck", "duck_thresh", "duck_release"])];
    for (name, members) in member {
        let rect = groups.iter().find(|g| g.0 == name).expect("group").1;
        for id in members {
            let c = view.dial(id).expect("dial");
            assert!(rect.contains(c), "{id} outside {name}");
        }
    }
    for (i, a) in groups.iter().enumerate() {
        for b in &groups[i + 1..] {
            assert!(a.1.intersect(b.1).area() == 0.0, "{} overlaps {}", a.0, b.0);
        }
    }
}


#[test]
fn freeze_toggles_from_the_footer() {
    let (mut view, host) = setup();
    let r = view.footer_toggle(FREEZE.id).expect("freeze toggle");
    for want in [1.0, 0.0] {
        view.event(&UiEvent::PointerMove { pos: r.center(), mods: MODS }, &host);
        view.event(&UiEvent::PointerDown { pos: r.center(), button: MouseButton::Left, mods: MODS }, &host);
        view.event(&UiEvent::PointerUp { pos: r.center(), button: MouseButton::Left, mods: MODS }, &host);
        draw(&mut view, &host);
        assert_eq!(plain(&host, FREEZE.id), want);
    }
}

#[test]
fn the_shimmer_type_brings_its_panel_and_takes_it_away() {
    let (mut view, host) = setup();
    host.set_plain("reverb_type", 5.0);
    view.tick(&host);
    let groups = view.dial_groups();
    let names: Vec<&str> = groups.iter().map(|g| g.0).collect();
    assert_eq!(names, ["SPACE", "DUCK", "EARLY", "SHIMMER", "MOD"]);
    let rect = groups.iter().find(|g| g.0 == "SHIMMER").expect("panel").1;
    for id in ["shimmer", "shimmer_pitch", "shimmer_pitch2", "shimmer_blend", "shimmer_detune", "shimmer_low", "shimmer_high"] {
        assert!(rect.contains(view.dial(id).expect("dial")), "{id} outside SHIMMER");
    }
    for (i, a) in groups.iter().enumerate() {
        for b in &groups[i + 1..] {
            assert!(a.1.intersect(b.1).area() == 0.0, "{} overlaps {}", a.0, b.0);
        }
    }
    host.set_plain("reverb_type", 2.0);
    view.tick(&host);
    assert!(view.dial("shimmer").is_none());
}

#[test]
fn picking_shimmer_brings_its_amount_back() {
    let (mut view, host) = setup();
    host.set_plain("shimmer", 0.0);
    let button = Point::new(96.0, 735.0);
    view.event(&UiEvent::PointerMove { pos: button, mods: MODS }, &host);
    view.event(&UiEvent::PointerDown { pos: button, button: MouseButton::Left, mods: MODS }, &host);
    view.event(&UiEvent::PointerUp { pos: button, button: MouseButton::Left, mods: MODS }, &host);
    let rows = view.menu_rows();
    assert_eq!(rows.len(), 6, "the type menu");
    let pick = rows[5].center();
    view.event(&UiEvent::PointerMove { pos: pick, mods: MODS }, &host);
    view.event(&UiEvent::PointerDown { pos: pick, button: MouseButton::Left, mods: MODS }, &host);
    view.event(&UiEvent::PointerUp { pos: pick, button: MouseButton::Left, mods: MODS }, &host);
    assert_eq!(plain(&host, "reverb_type"), 5.0);
    assert_eq!(plain(&host, "shimmer"), 50.0);
}

/// As in Mite EQ: the shape follows the place, a drag goes on with the new band in hand, and a
/// double-click is not a click and its undoing.
#[test]
fn a_click_makes_the_shape_its_place_suggests_in_both_eqs() {
    use mite_dsp::eq::BandType;
    use mite_dsp::reverb::DecayShape;
    let x = |hz: f64| 1144.0 * (hz / 20.0).ln() / 1000f64.ln();
    let places = [
        (24.0, BandType::LowCut, DecayShape::LowCut),
        (50.0, BandType::LowShelf, DecayShape::LowShelf),
        (1000.0, BandType::Bell, DecayShape::Bell),
        (11_000.0, BandType::HighShelf, DecayShape::HighShelf),
        (17_000.0, BandType::HighCut, DecayShape::HighCut),
    ];
    for (hz, tone, decay) in places {
        let (mut view, host) = setup();
        let at = Point::new(x(hz), view.tone_y(9.0));
        click(&mut view, &host, at, MouseButton::Left);
        view.event(&UiEvent::DoubleClick { pos: at, mods: MODS }, &host);
        assert_eq!(plain(&host, "e1_on"), 1.0, "{hz} Hz");
        assert_eq!(plain(&host, "e1_type") as usize, tone as usize, "{hz} Hz");
        assert_eq!(plain(&host, "e2_on"), 0.0, "{hz} Hz");

        let (mut view, host) = setup_decay();
        let at = Point::new(x(hz), view.decay_y(0.8));
        click(&mut view, &host, at, MouseButton::Left);
        assert_eq!(plain(&host, "d1_on"), 1.0, "{hz} Hz");
        assert_eq!(plain(&host, "d1_type") as usize, decay.index(), "{hz} Hz");
        assert_eq!(plain(&host, "e1_on"), 0.0, "{hz} Hz");
    }
}

/// Only looking changes nothing.
#[test]
fn hovering_writes_nothing() {
    let (mut view, host) = setup_decay();
    let before: Vec<f32> = ids().iter().map(|id| host.normalized(id)).collect();
    for k in 0..40 {
        view.event(&UiEvent::PointerMove { pos: Point::new(30.0 * f64::from(k), 60.0 + 9.0 * f64::from(k)), mods: MODS }, &host);
        draw(&mut view, &host);
    }
    let after: Vec<f32> = ids().iter().map(|id| host.normalized(id)).collect();
    assert_eq!(before, after);
}
