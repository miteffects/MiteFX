//! Text: Manrope (embedded, OFL) shaped by parley and drawn as Vello glyph runs.

use std::collections::HashMap;
use std::sync::Arc;

use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFeatures, FontWeight, LayoutContext,
    PositionedLayoutItem, StyleProperty,
};
use vello::kurbo::Affine;
use vello::peniko::{Blob, Color, Fill, FontData};
use vello::{Glyph, Scene};

const MANROPE: &[u8] = include_bytes!("../fonts/Manrope-Variable.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A text style from the design's type scale (`tokens.json` → `type`).
#[derive(Debug, Clone, Copy)]
pub struct TextStyle {
    pub size: f32,
    pub weight: f32,
    /// Letter spacing in em.
    pub tracking: f32,
    /// Tabular figures, for every readout.
    pub tabular: bool,
}

impl TextStyle {
    pub const TITLE: Self = Self { size: 15.0, weight: 700.0, tracking: 0.0, tabular: false };
    pub const BODY: Self = Self { size: 12.0, weight: 500.0, tracking: 0.0, tabular: false };
    pub const LABEL: Self = Self { size: 10.0, weight: 700.0, tracking: 0.08, tabular: false };
    pub const READOUT: Self = Self { size: 11.5, weight: 600.0, tracking: 0.0, tabular: true };
    pub const READOUT_DIAL: Self = Self { size: 12.0, weight: 700.0, tracking: 0.0, tabular: true };
    pub const UNIT_DIAL: Self = Self { size: 9.0, weight: 600.0, tracking: 0.0, tabular: false };

    pub const fn sized(self, size: f32) -> Self {
        Self { size, ..self }
    }

    pub const fn weighted(self, weight: f32) -> Self {
        Self { weight, ..self }
    }
}

/// One shaped glyph run, ready to draw.
struct ShapedRun {
    font: FontData,
    font_size: f32,
    coords: Vec<i16>,
    glyphs: Vec<Glyph>,
}

struct Shaped {
    width: f32,
    runs: Vec<ShapedRun>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ShapeKey {
    text: String,
    size: u32,
    weight: u32,
    tracking: u32,
    tabular: bool,
}

/// Shapes and draws text. One per window. Shaped text is cached: UI labels and readouts repeat
/// every frame, and shaping them each time was ~10 % of the editor's CPU.
pub struct Typesetter {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    cache: HashMap<ShapeKey, Shaped>,
    /// What was drawn since it was last taken, for the editor gates (`None`: not recorded).
    pub(crate) record: Option<Record>,
}

/// One text as drawn: where its ink can be (capitals and digits, baseline to cap height).
#[derive(Debug, Clone)]
pub struct DrawnText {
    pub text: String,
    pub ink: vello::kurbo::Rect,
    pub size: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Record {
    pub texts: Vec<DrawnText>,
    /// The dials' faces (centre, radius).
    pub dials: Vec<(vello::kurbo::Point, f64)>,
    /// The help strip's line.
    pub help: Option<String>,
}

/// Distinct strings kept before the cache is cleared (readouts churn while dragging).
const CACHE_LIMIT: usize = 1024;

impl Default for Typesetter {
    fn default() -> Self {
        Self::new()
    }
}

impl Typesetter {
    pub fn new() -> Self {
        let mut fonts = FontContext::new();
        fonts.collection.register_fonts(Blob::new(Arc::new(MANROPE)), None);
        Self { fonts, layouts: LayoutContext::new(), cache: HashMap::new(), record: None }
    }

    /// Draws `text` with its baseline-box top-left (or top-centre / top-right) at `(x, y)` in
    /// logical pixels. Returns the advance width.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        scene: &mut Scene,
        text: &str,
        x: f64,
        y: f64,
        style: TextStyle,
        color: Color,
        align: Align,
    ) -> f32 {
        let shaped = self.shaped(text, style);
        let dx = match align {
            Align::Left => 0.0,
            Align::Center => -f64::from(shaped.width) / 2.0,
            Align::Right => -f64::from(shaped.width),
        };
        let width = shaped.width;
        let origin = Affine::translate((x + dx, y));
        for run in &shaped.runs {
            scene
                .draw_glyphs(&run.font)
                .font_size(run.font_size)
                .normalized_coords(&run.coords)
                .transform(origin)
                .brush(color)
                .hint(false)
                .draw(Fill::NonZero, run.glyphs.iter().copied());
        }
        if let Some(r) = &mut self.record {
            let size = f64::from(style.size);
            let ink = vello::kurbo::Rect::new(x + dx, y + 0.35 * size, x + dx + f64::from(width), y + 1.07 * size);
            r.texts.push(DrawnText { text: text.to_owned(), ink, size: style.size });
        }
        width
    }

    /// The advance width `text` would take in `style`, without drawing it.
    pub fn measure(&mut self, text: &str, style: TextStyle) -> f32 {
        self.shaped(text, style).width
    }

    /// `text` shaped in `style`, from the cache.
    fn shaped(&mut self, text: &str, style: TextStyle) -> &Shaped {
        let key = ShapeKey {
            text: text.to_owned(),
            size: style.size.to_bits(),
            weight: style.weight.to_bits(),
            tracking: style.tracking.to_bits(),
            tabular: style.tabular,
        };
        if !self.cache.contains_key(&key) {
            if self.cache.len() >= CACHE_LIMIT {
                self.cache.clear();
            }
            let shaped = self.shape(text, style);
            self.cache.insert(key.clone(), shaped);
        }
        &self.cache[&key]
    }

    fn shape(&mut self, text: &str, style: TextStyle) -> Shaped {
        let mut builder = self.layouts.ranged_builder(&mut self.fonts, text, 1.0, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source("Manrope".into())));
        builder.push_default(StyleProperty::FontSize(style.size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(style.weight)));
        if style.tracking != 0.0 {
            builder.push_default(StyleProperty::LetterSpacing(style.tracking * style.size));
        }
        if style.tabular {
            builder.push_default(StyleProperty::FontFeatures(FontFeatures::from("\"tnum\" 1")));
        }
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        layout.align(Alignment::Start, AlignmentOptions::default());
        let mut runs = Vec::new();
        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else { continue };
                let run = glyph_run.run();
                runs.push(ShapedRun {
                    font: run.font().clone(),
                    font_size: run.font_size(),
                    coords: run.normalized_coords().iter().map(|c| c.to_bits()).collect(),
                    glyphs: glyph_run.positioned_glyphs().map(|g| Glyph { id: g.id, x: g.x, y: g.y }).collect(),
                });
            }
        }
        Shaped { width: layout.width(), runs }
    }
}
