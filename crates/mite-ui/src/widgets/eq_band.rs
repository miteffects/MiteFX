//! A band on an EQ's plot and its panel's furniture (Mite EQ, Mite Verb's two EQs): moved out of
//! Mite EQ's editor unchanged (2027-01-01), so that they look and answer alike.

use vello::kurbo::{Affine, BezPath, Cap, Circle, Join, Point, Rect, RoundedRect, Stroke};
use vello::peniko::{Color, Fill};
use vello::Scene;

use crate::paint::{glass_panel, glow_stroke, icon_button, raised};
use crate::{Align, DrawCx, TextStyle};

/// A band's node at `p`: a ring; lit with its `number` (from 1) while selected.
pub fn draw_node(cx: &mut DrawCx<'_>, p: Point, number: usize, color: Color, selected: bool, hovered: bool) {
    let theme = cx.theme;
    let r = if selected { 9.0 } else if hovered { 8.0 } else { 7.0 };
    if selected {
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, color.multiply_alpha(0.2), None, &Circle::new(p, r + 5.0));
        glow_stroke(cx, &Circle::new(p, r - 1.0), 2.0, theme.needle, color, 6.0);
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &Circle::new(p, r - 2.0));
        cx.text.draw(cx.scene, &number.to_string(), p.x, p.y - 6.5, TextStyle::LABEL.sized(9.0).weighted(800.0), Color::from_rgba8(14, 17, 22, 255), Align::Center);
    } else {
        if hovered {
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, color.multiply_alpha(0.13), None, &Circle::new(p, r + 6.0));
        }
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, color.multiply_alpha(if hovered { 0.33 } else { 0.2 }), None, &Circle::new(p, r - 1.0));
        glow_stroke(cx, &Circle::new(p, r - 1.0), 2.0, color, color, 3.0);
    }
}

/// The band panel's glass and shadow.
pub fn draw_panel_frame(cx: &mut DrawCx<'_>, rect: Rect) {
    if cx.theme.shadows {
        cx.scene.draw_blurred_rounded_rect(Affine::translate((0.0, 14.0)), rect, Color::from_rgba8(0, 0, 0, 140), 14.0, 20.0);
    }
    glass_panel(cx, RoundedRect::from_rect(rect, 14.0), cx.theme.blur_panel);
}

/// The band panel's title beside a dot in the band's colour; `origin` is the panel's corner.
pub fn draw_panel_title(cx: &mut DrawCx<'_>, origin: Point, title: &str, color: Color) {
    let dot = Point::new(origin.x + 22.0, origin.y + 24.0);
    glow_stroke(cx, &Circle::new(dot, 4.0), 2.0, color, color, 4.0);
    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &Circle::new(dot, 5.0));
    cx.text.draw(cx.scene, title, origin.x + 34.0, origin.y + 16.0, TextStyle::TITLE.sized(13.0), cx.theme.text_hi, Align::Left);
}

/// A dropdown button in the band panel, its border lit while `lit` (open or hovered); `icon`
/// draws a 22 × 12 icon at the point given.
pub fn draw_panel_dropdown(cx: &mut DrawCx<'_>, r: Rect, text: &str, color: Color, lit: bool, icon: impl FnOnce(&mut Scene, Point, Color)) {
    let border = if lit { color } else { cx.theme.panel_control_border };
    raised(cx.scene, RoundedRect::from_rect(r, 6.0), cx.theme.panel_control, border, cx.theme.shadows);
    icon(cx.scene, Point::new(r.x0 + 10.0, r.y0 + 10.0), color);
    cx.text.draw(cx.scene, text, r.x0 + 40.0, r.y0 + 9.0, TextStyle::BODY.weighted(600.0), cx.theme.text_hi, Align::Left);
    let mut chevron = BezPath::new();
    let (cxr, cy) = (r.x1 - 14.0, r.center().y);
    chevron.move_to((cxr - 4.0, cy - 2.0));
    chevron.line_to((cxr, cy + 2.0));
    chevron.line_to((cxr + 4.0, cy - 2.0));
    let round = Stroke::new(1.5).with_caps(Cap::Round).with_join(Join::Round);
    cx.scene.stroke(&round, Affine::IDENTITY, cx.theme.text_mid, None, &chevron);
}

/// The buttons at the right end of a band panel `width` wide at `origin`: close, and under it the
/// bin that removes the band. Their places, in that order.
pub fn draw_panel_buttons(cx: &mut DrawCx<'_>, origin: Point, width: f64, pointer: Option<Point>, color: Color) -> (Rect, Rect) {
    let theme = cx.theme;
    let close = Rect::new(origin.x + width - 44.0, origin.y + 12.0, origin.x + width - 14.0, origin.y + 42.0);
    let remove = Rect::new(close.x0, origin.y + 58.0, close.x1, origin.y + 88.0);
    let hot = |r: Rect| pointer.is_some_and(|p| r.contains(p));
    let ink = icon_button(cx.scene, theme, remove, theme.panel_control, hot(remove), false, color);
    draw_bin(cx.scene, remove.center(), ink);
    let ink = icon_button(cx.scene, theme, close, theme.panel_control, hot(close), false, color);
    let mut cross = BezPath::new();
    let k = close.center();
    cross.move_to((k.x - 3.0, k.y - 3.0));
    cross.line_to((k.x + 3.0, k.y + 3.0));
    cross.move_to((k.x + 3.0, k.y - 3.0));
    cross.line_to((k.x - 3.0, k.y + 3.0));
    cx.scene.stroke(&Stroke::new(1.5).with_caps(Cap::Round), Affine::IDENTITY, ink, None, &cross);
    (close, remove)
}

/// A bin centred on `c`: removes the band.
fn draw_bin(scene: &mut Scene, c: Point, color: Color) {
    let round = Stroke::new(1.4).with_caps(Cap::Round).with_join(Join::Round);
    let mut bin = BezPath::new();
    // Lid and handle.
    bin.move_to((c.x - 6.5, c.y - 4.0));
    bin.line_to((c.x + 6.5, c.y - 4.0));
    bin.move_to((c.x - 2.0, c.y - 4.0));
    bin.line_to((c.x - 2.0, c.y - 6.0));
    bin.line_to((c.x + 2.0, c.y - 6.0));
    bin.line_to((c.x + 2.0, c.y - 4.0));
    // Body, narrowing to the bottom, with two ribs.
    bin.move_to((c.x - 5.0, c.y - 2.0));
    bin.line_to((c.x - 4.0, c.y + 6.5));
    bin.line_to((c.x + 4.0, c.y + 6.5));
    bin.line_to((c.x + 5.0, c.y - 2.0));
    bin.move_to((c.x - 1.5, c.y));
    bin.line_to((c.x - 1.3, c.y + 4.0));
    bin.move_to((c.x + 1.5, c.y));
    bin.line_to((c.x + 1.3, c.y + 4.0));
    scene.stroke(&round, Affine::IDENTITY, color, None, &bin);
}
