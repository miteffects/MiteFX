//! The Mite Organ editor (docs/design/organ-brief.md §2), in 1280×760 design units.
//!
//! Across the top the 91 wheels, each as bright and tall as it sounds, and under them at the same
//! scale the manual, so every key stands under the wheel of its own pitch (it can be played with
//! the pointer). Below, left, the nine drawbars, pulled down for more as on the organ; right, the
//! vibrato, the percussion, and the dials for click, leakage and swell.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use mite_core::ParamSpec;
use mite_dsp::organ::{wheel_hz, OrganSettings, DRAWBARS, FIRST_NOTE, FIRST_WHEEL_NOTE, LAST_NOTE, WHEELS};
use mite_dsp::speaker::SpeakerSettings;
use mite_dsp::pitch::note_of;
use mite_ui::kurbo::{Affine, Cap, Line, Point, Rect, RoundedRect, Stroke};
use mite_ui::paint::{glow_fill, glow_stroke, panel};
use mite_ui::peniko::{Color, Fill};
use mite_ui::session::{Session, SessionConfig};
use mite_ui::widgets::brand::{draw_mark, draw_title};
use mite_ui::widgets::gauge::Readout;
use mite_ui::widgets::{Footer, FooterDial, Help, Knob, KnobKind};
use mite_ui::{write_if_changed, Align, DrawCx, MouseButton, ParamHost, RecordingHost, TextStyle, UiEvent, View};

use crate::dsp::Output;
use crate::params::*;
use crate::presets::{preset_ids, FACTORY, PLUGIN};
use crate::OrganShared;

/// Mite Organ wears the Organ accent (tokens.json `color.accent.organ`, brass).
pub const ACCENT: &str = "organ";

const VIEW_W: f64 = 1280.0;
const VIEW_H: f64 = 760.0;
const HEADER: f64 = 56.0;
const HELP_TOP: f64 = HEADER + 620.0;
const FOOTER_TOP: f64 = HELP_TOP + 28.0;
/// Where the meter's column begins.
const MAIN_X1: f64 = 1180.0;

const WHEELS_AT: Rect = Rect::new(0.0, HEADER, MAIN_X1, HEADER + 178.0);
const MANUAL: Rect = Rect::new(0.0, WHEELS_AT.y1, MAIN_X1, WHEELS_AT.y1 + 82.0);
/// The wheels' and the manual's one scale: a semitone each.
const SCALE_X0: f64 = 24.0;
const SEMITONE: f64 = (MAIN_X1 - 2.0 * SCALE_X0) / WHEELS as f64;
/// The loudest level a wheel shows (dB over the median key's full 8′: the low keys' 2⅔′ comes
/// near it), and how far down the bar goes from there.
const WHEEL_TOP: f32 = 10.0;
const WHEEL_RANGE: f32 = 48.0;

const LOWER: f64 = MANUAL.y1 + 12.0;
const BAR_PANEL: Rect = Rect::new(12.0, LOWER, 660.0, HELP_TOP - 8.0);
const BAR_X0: f64 = BAR_PANEL.x0 + 21.0;
const BAR_STEP: f64 = 69.0;
const BAR_W: f64 = 54.0;
/// The housing's edge the shafts come out of, and what one number is worth.
const SLOT: f64 = BAR_PANEL.y0 + 26.0;
const NOTCH: f64 = 30.0;
const HANDLE_H: f64 = 40.0;

const GROUPS: [(&str, &str, Rect); 4] = [
    ("VIBRATO", "the scanner: V sweeps the pitch, C mixes that with the dry sound into a chorus", Rect::new(672.0, LOWER, 1168.0, LOWER + 70.0)),
    ("PERCUSSION", "a decaying harmonic on the first key of a phrase; it strikes again once every key is up", Rect::new(672.0, LOWER + 78.0, 1168.0, LOWER + 148.0)),
    ("ROTATING SPEAKER", "a turning horn and drum in a box, two microphones beside it", Rect::new(672.0, LOWER + 156.0, 1168.0, LOWER + 226.0)),
    ("TONE", "the tubes, the organ's wear, and the player's foot", Rect::new(672.0, LOWER + 234.0, 1168.0, HELP_TOP - 8.0)),
];
const DIAL_D: f64 = 52.0;
const PILL_H: f64 = 28.0;

const WELL_X: f64 = 1218.0;
const METER_TOP: f64 = HEADER + 20.0;
const METER_BOTTOM: f64 = HEADER + 578.0;
const METER_RANGE: f64 = 60.0;
const SILENT: f32 = -150.0;

/// What the drawbars are engraved with (the font has no primes or thirds), and what each is.
const FEET: [&str; DRAWBARS] = ["16'", "5 1/3'", "8'", "4'", "2 2/3'", "2'", "1 3/5'", "1 1/3'", "1'"];
const FEET_ARE: [&str; DRAWBARS] = [
    "an octave under the key",
    "a fifth over the key",
    "the key's own pitch",
    "an octave over the key",
    "an octave and a fifth over the key",
    "two octaves over the key",
    "two octaves and a third over the key",
    "two octaves and a fifth over the key",
    "three octaves over the key; silent while percussion is on, as its contacts trigger it",
];
const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Ivory, ebony and walnut: an object's own colours, the same in every theme.
const IVORY: Color = Color::from_rgba8(0xD8, 0xDA, 0xDD, 0xFF);
const EBONY: Color = Color::from_rgba8(0x1B, 0x1E, 0x24, 0xFF);
const WALNUT: Color = Color::from_rgba8(0x7C, 0x4A, 0x20, 0xFF);

fn is_black(note: usize) -> bool {
    matches!(note % 12, 1 | 3 | 6 | 8 | 10)
}

/// Where note `n`'s semitone begins.
fn note_x(n: usize) -> f64 {
    SCALE_X0 + (n as f64 - FIRST_WHEEL_NOTE as f64) * SEMITONE
}

fn note_name(n: usize) -> String {
    format!("{}{}", NOTES[n % 12], n as i32 / 12 - 1)
}

/// A key as drawn: the white ones reach to the middle of the black ones beside them.
fn key_rect(n: usize) -> Rect {
    let (first, last) = (usize::from(FIRST_NOTE), usize::from(LAST_NOTE));
    let half = SEMITONE / 2.0;
    if is_black(n) {
        return Rect::new(note_x(n), MANUAL.y0 + 4.0, note_x(n + 1), MANUAL.y0 + 50.0);
    }
    let left = if n > first && is_black(n - 1) { half } else { 0.0 };
    let right = if n < last && is_black(n + 1) { half } else { 0.0 };
    Rect::new(note_x(n) - left, MANUAL.y0 + 4.0, note_x(n + 1) + right, MANUAL.y1 - 4.0)
}

fn key_at(p: Point) -> Option<usize> {
    let notes = usize::from(FIRST_NOTE)..=usize::from(LAST_NOTE);
    notes.clone().filter(|n| is_black(*n)).chain(notes.filter(|n| !is_black(*n))).find(|&n| key_rect(n).contains(p))
}

/// A stand-in host holding every Mite Organ parameter at its default (tests, preview, tools).
pub fn memory_host() -> mite_ui::MemoryParamHost {
    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }
    let index = |id: &'static str, count: usize, default: usize| ParamSpec {
        id,
        name: id,
        unit: "",
        min: 0.0,
        max: (count - 1) as f32,
        default: default as f32,
        scale: mite_core::ParamScale::Linear,
        smoothing_ms: 0.0,
        decimals: 0,
        wheel_step: 1.0,
        wheel_step_fine: 1.0,
        display: mite_core::ParamDisplay::Number,
    };
    let mut host = mite_ui::MemoryParamHost::new();
    for line in manifest().lines() {
        let f: Vec<&str> = line.split(" | ").collect();
        let id = leak(f[0].to_owned());
        let spec = match f[1] {
            "bool" => index(id, 2, usize::from(f[2] == "true")),
            "choice" => index(id, f[2].split(", ").count(), f[3].parse().unwrap_or(0)),
            _ => ParamSpec { id, ..spec_for(id).expect("every manifest line has a spec") },
        };
        host = host.with(spec);
    }
    host
}

fn plain(host: &dyn ParamHost, id: &str) -> f32 {
    host.plain(id, host.normalized(id))
}

pub fn speaker(host: &dyn ParamHost) -> SpeakerSettings {
    speaker_settings(|id| plain(host, id))
}

/// The organ's settings as a host's parameters set them.
pub fn settings(host: &dyn ParamHost) -> OrganSettings {
    organ_settings(|id| plain(host, id))
}

pub fn output(host: &dyn ParamHost) -> Output {
    Output { swell: plain(host, SWELL.id) / 100.0, gain_db: plain(host, OUT_GAIN.id) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pill {
    /// Off, V1–V3, C1–C3.
    Vibrato(usize),
    Percussion,
    /// 0: 2nd, 1: 3rd.
    Harmonic(usize),
    Soft,
    Fast,
    /// Off, stop, slow, fast.
    Speaker(usize),
}

const PILLS: [(Pill, &str); 16] = [
    (Pill::Vibrato(0), "OFF"),
    (Pill::Vibrato(1), "V1"),
    (Pill::Vibrato(2), "V2"),
    (Pill::Vibrato(3), "V3"),
    (Pill::Vibrato(4), "C1"),
    (Pill::Vibrato(5), "C2"),
    (Pill::Vibrato(6), "C3"),
    (Pill::Percussion, "ON"),
    (Pill::Harmonic(0), "2ND"),
    (Pill::Harmonic(1), "3RD"),
    (Pill::Soft, "SOFT"),
    (Pill::Fast, "FAST"),
    (Pill::Speaker(0), "OFF"),
    (Pill::Speaker(1), "STOP"),
    (Pill::Speaker(2), "SLOW"),
    (Pill::Speaker(3), "FAST"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hot {
    Bar(usize),
    Pill(Pill),
    Key(usize),
}

enum Drag {
    /// A drawbar: which, where the pointer took it, how far out it was.
    Bar(usize, f64, f32),
    Keys(Finger),
}

/// The pointer on the manual. However it goes (the button, the window), the key comes up.
struct Finger(Arc<OrganShared>);

impl Finger {
    fn on(&self, note: Option<usize>) {
        self.0.pointer_key.store(note.unwrap_or(0) as u32, Ordering::Relaxed);
    }
}

impl Drop for Finger {
    fn drop(&mut self) {
        self.on(None);
    }
}

pub struct OrganView {
    shared: Arc<OrganShared>,
    session: Session,
    footer: Footer,
    knobs: Vec<Knob>,
    pointer: Option<Point>,
    hot: Option<Hot>,
    drag: Option<Drag>,
    /// What is drawn: each wheel (0…1 of its range), the keys down, the meter (dBFS).
    wheels: [f32; WHEELS],
    keys: u64,
    pedal: f32,
    level: f32,
    readout: Readout,
    seen: usize,
    last_tick: Instant,
}

impl OrganView {
    pub fn new(shared: Arc<OrganShared>) -> Self {
        let tone = GROUPS[3].2;
        let dials = [(DRIVE, "DRIVE"), (CLICK, "CLICK"), (LEAKAGE, "LEAKAGE"), (SWELL, "SWELL")];
        let knobs = dials
            .into_iter()
            .enumerate()
            .map(|(i, (spec, label))| Knob::new(spec, label, KnobKind::Unipolar, Point::new(tone.x0 + tone.width() * (i as f64 + 0.5) / 4.0, tone.center().y - 4.0), DIAL_D))
            .collect();
        Self {
            session: Session::new(SessionConfig { plugin: PLUGIN, factory: FACTORY, sound_ids: preset_ids(), snapshot_ids: preset_ids() }, shared.snapshots.clone(), shared.preset.clone()),
            footer: Footer::new(FOOTER_TOP, (VIEW_W, VIEW_H), Vec::new(), vec![FooterDial { spec: OUT_GAIN, kind: KnobKind::Bipolar, name: "OUTPUT", words: "Output gain" }]),
            knobs,
            pointer: None,
            hot: None,
            drag: None,
            wheels: [0.0; WHEELS],
            keys: 0,
            pedal: 1.0,
            level: SILENT,
            readout: Readout::new(SILENT, -90.0),
            seen: 0,
            last_tick: Instant::now(),
            shared,
        }
    }

    pub fn with_preset_dir(mut self, dir: std::path::PathBuf) -> Self {
        self.session = self.session.with_preset_dir(dir);
        self
    }

    /// The handle of drawbar `i`, `v` notches out.
    pub fn handle(i: usize, v: f32) -> Rect {
        let x = BAR_X0 + i as f64 * BAR_STEP;
        let y = SLOT + f64::from(v) * NOTCH;
        Rect::new(x, y, x + BAR_W, y + HANDLE_H)
    }

    /// Where drawbar `i` can be taken: its whole length.
    fn bar_hit(host: &dyn ParamHost, i: usize) -> Rect {
        let h = Self::handle(i, plain(host, BARS[i].id));
        Rect::new(h.x0, SLOT, h.x1, h.y1)
    }

    pub fn key(note: usize) -> Rect {
        key_rect(note)
    }

    pub fn pill(pill: Pill) -> Rect {
        let at = |group: usize, i: usize, w: f64, gap: f64| {
            let g = GROUPS[group].2;
            let x = g.x0 + 14.0 + i as f64 * (w + gap);
            Rect::new(x, g.y0 + 32.0, x + w, g.y0 + 32.0 + PILL_H)
        };
        match pill {
            Pill::Vibrato(i) => at(0, i, 60.0, 8.0),
            Pill::Percussion => at(1, 0, 87.0, 8.0),
            Pill::Harmonic(i) => at(1, 1 + i, 87.0, 8.0),
            Pill::Soft => at(1, 3, 87.0, 8.0),
            Pill::Fast => at(1, 4, 87.0, 8.0),
            Pill::Speaker(i) => at(2, i, 111.0, 8.0),
        }
    }

    fn is_on(host: &dyn ParamHost, pill: Pill) -> bool {
        match pill {
            Pill::Vibrato(i) => plain(host, VIBRATO.id).round() as usize == i,
            Pill::Percussion => plain(host, PERCUSSION.id) >= 0.5,
            Pill::Harmonic(i) => plain(host, HARMONIC.id).round() as usize == i,
            Pill::Soft => plain(host, SOFT.id) >= 0.5,
            Pill::Fast => plain(host, FAST.id) >= 0.5,
            Pill::Speaker(i) => plain(host, SPEAKER.id).round() as usize == i,
        }
    }

    fn press(host: &dyn ParamHost, pill: Pill) {
        let (id, v) = match pill {
            Pill::Vibrato(i) => (VIBRATO.id, i as f32),
            Pill::Harmonic(i) => (HARMONIC.id, i as f32),
            Pill::Speaker(i) => (SPEAKER.id, i as f32),
            Pill::Percussion => (PERCUSSION.id, f32::from(u8::from(!Self::is_on(host, pill)))),
            Pill::Soft => (SOFT.id, f32::from(u8::from(!Self::is_on(host, pill)))),
            Pill::Fast => (FAST.id, f32::from(u8::from(!Self::is_on(host, pill)))),
        };
        write_if_changed(host, id, host.normalize(id, v));
    }

    fn play(&mut self, note: usize) {
        self.drag = None;
        let finger = Finger(self.shared.clone());
        finger.on(Some(note));
        self.drag = Some(Drag::Keys(finger));
    }

    // ---- drawing ----------------------------------------------------------------------------

    fn draw_header(&mut self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &Rect::new(0.0, 0.0, VIEW_W, HEADER));
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((0.0, HEADER - 0.5), (VIEW_W, HEADER - 0.5)));
        draw_mark(cx, 16.0, 15.0, 26.0);
        draw_title(cx, 52.0, 18.0, "Organ");
        self.session.draw(cx);
    }

    fn draw_wheels(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.well, None, &WHEELS_AT);
        let (top, floor) = (WHEELS_AT.y0 + 26.0, WHEELS_AT.y1 - 6.0);
        for (w, &v) in self.wheels.iter().enumerate() {
            let n = FIRST_WHEEL_NOTE + w;
            let x = note_x(n);
            if n % 12 == 0 {
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.grid_major, None, &Line::new((x, top - 4.0), (x, WHEELS_AT.y1)));
                cx.text.draw(cx.scene, &note_name(n), x + 3.0, WHEELS_AT.y0 + 8.0, TextStyle::LABEL.sized(9.0), theme.text_lo, Align::Left);
            }
            let r = |h: f64| RoundedRect::new(x + 2.0, floor - h, x + SEMITONE - 2.0, floor, 2.0);
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.meter_off, None, &r(3.0));
            if v > 0.0 {
                let bar = r(3.0 + f64::from(v) * (floor - top - 3.0));
                let ink = theme.accent.multiply_alpha(0.35 + 0.65 * v);
                if v > 0.6 {
                    glow_fill(cx, &bar, ink, 5.0);
                }
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, ink, None, &bar);
            }
        }
    }

    fn draw_manual(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.window, None, &MANUAL);
        for black in [false, true] {
            for n in (usize::from(FIRST_NOTE)..=usize::from(LAST_NOTE)).filter(|n| is_black(*n) == black) {
                let r = key_rect(n);
                let r = if black { RoundedRect::new(r.x0 + 0.5, r.y0, r.x1 - 0.5, r.y1, 2.0) } else { RoundedRect::new(r.x0 + 0.6, r.y0, r.x1 - 0.6, r.y1, 3.0) };
                let down = self.keys >> (n - usize::from(FIRST_NOTE)) & 1 == 1;
                let ink = if down {
                    theme.accent
                } else if black {
                    EBONY
                } else {
                    IVORY
                };
                cx.scene.fill(Fill::NonZero, Affine::IDENTITY, ink, None, &r);
                if self.hot == Some(Hot::Key(n)) && !down {
                    cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.accent.multiply_alpha(0.35), None, &r);
                }
                if black {
                    cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.window, None, &r);
                }
            }
        }
    }

    fn draw_bars(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        panel(cx.scene, RoundedRect::from_rect(BAR_PANEL, 10.0), theme.well, theme.well_border);
        cx.text.draw(cx.scene, "DRAWBARS", BAR_PANEL.x0 + 12.0, BAR_PANEL.y0 + 8.0, TextStyle::LABEL.sized(9.0), theme.text_mid, Align::Left);
        // A line across at every number, so a registration reads as a shape.
        for k in 0..=8 {
            let y = SLOT + f64::from(k) * NOTCH + HANDLE_H;
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.grid_minor, None, &Line::new((BAR_PANEL.x0 + 10.0, y), (BAR_PANEL.x1 - 10.0, y)));
        }
        let muted = Self::is_on(cx.host, Pill::Percussion);
        for i in 0..DRAWBARS {
            let v = plain(cx.host, BARS[i].id).clamp(0.0, 8.0);
            let h = Self::handle(i, v);
            let hot = self.hot == Some(Hot::Bar(i)) || matches!(self.drag, Some(Drag::Bar(b, ..)) if b == i);
            let alpha = if muted && i == DRAWBARS - 1 { 0.35 } else { 1.0 };
            let (ink, text) = match i {
                0 | 1 => (WALNUT, IVORY),
                2 | 3 | 5 | 8 => (IVORY, EBONY),
                _ => (EBONY, IVORY),
            };
            // The shaft, engraved: the number at the housing's edge is how far it is out.
            let shaft = Rect::new(h.x0 + 13.0, SLOT, h.x1 - 13.0, h.y0 + 4.0);
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.control, None, &shaft);
            cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.control_border, None, &shaft);
            for k in 1..=8u8 {
                let y = SLOT + (f64::from(v) - f64::from(k)) * NOTCH;
                if y >= SLOT - 0.01 {
                    let now = v - f32::from(k) < 1.0;
                    cx.text.draw(cx.scene, &k.to_string(), h.center().x, y + 8.0, TextStyle { tabular: true, ..TextStyle::BODY.sized(if now { 14.0 } else { 11.0 }).weighted(700.0) }, if now { theme.text_hi } else { theme.text_lo }.multiply_alpha(alpha), Align::Center);
                }
            }
            let r = RoundedRect::from_rect(h, 7.0);
            // A muted one is dimmed over the panel, not over its own shaft.
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, theme.well, None, &r);
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, ink.multiply_alpha(alpha), None, &r);
            if hot {
                glow_stroke(cx, &r, 1.8, theme.accent, theme.accent, 5.0);
            } else {
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.control_border, None, &r);
            }
            cx.text.draw(cx.scene, FEET[i], h.center().x, h.center().y - 7.5, TextStyle::BODY.sized(13.0).weighted(700.0), text.multiply_alpha(alpha), Align::Center);
        }
    }

    fn draw_groups(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        for (name, _, rect) in GROUPS {
            panel(cx.scene, RoundedRect::from_rect(rect, 10.0), theme.well, theme.well_border);
            cx.text.draw(cx.scene, name, rect.x0 + 12.0, rect.y0 + 9.0, TextStyle::LABEL.sized(9.0), theme.text_mid, Align::Left);
        }
        let percussion = Self::is_on(cx.host, Pill::Percussion);
        for (pill, text) in PILLS {
            let on = Self::is_on(cx.host, pill);
            let live = percussion || matches!(pill, Pill::Vibrato(_) | Pill::Percussion | Pill::Speaker(_));
            let hot = self.hot == Some(Hot::Pill(pill));
            let r = RoundedRect::from_rect(Self::pill(pill), PILL_H / 2.0);
            let ink = theme.accent;
            cx.scene.fill(Fill::NonZero, Affine::IDENTITY, if on { ink.multiply_alpha(if live { 0.2 } else { 0.08 }) } else { theme.display }, None, &r);
            if on && live {
                glow_stroke(cx, &r, 1.3, ink, ink, 3.0);
            } else {
                cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, if hot { theme.text_hi } else if on { ink.multiply_alpha(0.5) } else { theme.well_border }, None, &r);
            }
            let c = r.rect().center();
            let color = if hot || (on && live) { theme.text_hi } else if live { theme.text_mid } else { theme.text_lo };
            cx.text.draw(cx.scene, text, c.x, c.y - 6.0, TextStyle::LABEL.sized(10.0), color, Align::Center);
        }
    }

    fn draw_meter(&self, cx: &mut DrawCx<'_>) {
        let theme = cx.theme;
        cx.scene.stroke(&Stroke::new(1.0), Affine::IDENTITY, theme.line, None, &Line::new((MAIN_X1 + 0.5, HEADER), (MAIN_X1 + 0.5, HELP_TOP)));
        panel(cx.scene, RoundedRect::new(WELL_X, METER_TOP, WELL_X + 24.0, METER_BOTTOM, 3.0), theme.meter_well, theme.well_border);
        let (top, bottom, x) = (METER_TOP + 4.0, METER_BOTTOM - 4.0, WELL_X + 12.0);
        let stroke = Stroke::new(18.0).with_caps(Cap::Butt).with_dashes(0.0, [2.0, 2.0]);
        cx.scene.stroke(&stroke, Affine::IDENTITY, theme.meter_off, None, &Line::new((x, top), (x, bottom)));
        let share = (f64::from(self.level) + METER_RANGE).clamp(0.0, METER_RANGE) / METER_RANGE;
        let y = bottom - (share * (bottom - top) / 4.0).round() * 4.0;
        if bottom - y >= 2.0 {
            cx.scene.stroke(&stroke, Affine::IDENTITY, theme.curve, None, &Line::new((x, bottom), (x, y)));
        }
        cx.text.draw(cx.scene, "OUT", x, METER_BOTTOM + 4.0, TextStyle::LABEL.sized(9.0), theme.text_lo, Align::Center);
        self.readout.draw(cx, x, METER_BOTTOM + 18.0, 10.0, theme.text_hi);
    }

    // ---- help -------------------------------------------------------------------------------

    fn bar_help(host: &dyn ParamHost, i: usize) -> Help {
        Help::default()
            .text(format!("Drawbar {} · ", FEET[i]))
            .slot(BARS[i].format(plain(host, BARS[i].id)), "8.0")
            .text(format!(" — {}. Pull it down for more, 3 dB a number; Shift stops between them; double-click puts it back.", FEET_ARE[i]))
    }

    fn help_text(&self, host: &dyn ParamHost) -> Help {
        if let Some(Drag::Bar(i, ..)) = self.drag {
            return Self::bar_help(host, i);
        }
        match self.hot {
            Some(Hot::Bar(i)) => return Self::bar_help(host, i),
            Some(Hot::Key(n)) => return Help::default().text(format!("{} (MIDI {n}) — click to play it, drag to slide over the keys", note_name(n))),
            Some(Hot::Pill(p)) => {
                return Help::default().text(match p {
                    Pill::Vibrato(0) => "Off — the wheels go past the scanner".to_owned(),
                    Pill::Vibrato(i @ 1..=3) => format!("Vibrato {i} — the pitch sways 6.9 times a second{}", ["", ", a little", ", more", ", the most"][i]),
                    Pill::Vibrato(i) => format!("Chorus {} — vibrato {} mixed with the dry sound: it shimmers", i - 3, i - 3),
                    Pill::Percussion => "Percussion — a decaying harmonic when a key goes down with no other held. It silences the 1' drawbar.".to_owned(),
                    Pill::Harmonic(0) => "2nd harmonic — an octave over the key".to_owned(),
                    Pill::Harmonic(_) => "3rd harmonic — an octave and a fifth over the key".to_owned(),
                    Pill::Soft => "Soft — half the percussion; without it, it is louder and the drawbars step back 6 dB".to_owned(),
                    Pill::Fast => "Fast — gone in half a second; without it, in two".to_owned(),
                    Pill::Speaker(0) => "Off — the amplifier straight, without the speaker".to_owned(),
                    Pill::Speaker(1) => "Stop — the horn and the drum come to rest, wherever they are".to_owned(),
                    Pill::Speaker(2) => "Slow — the horn turns 50 times a minute, the drum 40. The modulation wheel switches to fast".to_owned(),
                    Pill::Speaker(_) => "Fast — 400 times a minute; the drum takes some seconds to follow. The modulation wheel switches to slow".to_owned(),
                })
            }
            None => {}
        }
        if let Some(h) = self.footer.help(host) {
            return h;
        }
        let over = |r: Rect| self.pointer.is_some_and(|p| r.contains(p));
        if let Some(k) = self.knobs.iter().find(|k| over(k.bounds())) {
            let v = plain(host, &k.id);
            let words = match k.spec.id {
                "drive" => " — how hard the organ pushes the tubes: clean at 0, a growl on chords at the top. Swell comes before it".to_owned(),
                "click" => " — how hard the nine contacts under a key close: nothing at 0, then the knock at the front of every note".to_owned(),
                "leakage" => " — how much each pickup hears of the wheels beside it: the haze of an old organ".to_owned(),
                _ if self.pedal < 0.995 => format!(" — the volume pedal; your controller (CC 11) holds it at {:.0} % of this", self.pedal * 100.0),
                _ => " — the volume pedal; a controller's expression pedal (CC 11) scales it".to_owned(),
            };
            return Help::default().text(format!("{} ", k.spec.name)).slot(k.spec.format(v), k.spec.format(k.spec.max)).text(words);
        }
        if let Some((name, words, _)) = GROUPS.iter().find(|g| over(g.2)) {
            return Help::default().text(format!("{name} — {words}"));
        }
        if let Some(h) = self.session.help() {
            return h;
        }
        if let Some(p) = self.pointer.filter(|p| WHEELS_AT.contains(*p) && p.x >= SCALE_X0) {
            let w = ((p.x - SCALE_X0) / SEMITONE) as usize;
            if w < WHEELS {
                let hz = wheel_hz(w);
                let (_, cents) = note_of(hz, 440.0);
                return Help::default().text(format!("Wheel {} of 91 · {} · {hz:.1} Hz, {cents:+.1} cents from equal temperament: its gears decide", w + 1, note_name(FIRST_WHEEL_NOTE + w)));
            }
        }
        Help::default().text("Play it from a track or on the keys here. Every key connects nine wheels, one per drawbar; pull a drawbar down to hear more of its wheel.")
    }

    // ---- events -----------------------------------------------------------------------------

    fn busy(&self) -> bool {
        self.drag.is_some() || self.knobs.iter().any(Knob::is_dragging) || self.footer.busy()
    }

    fn hot_at(host: &dyn ParamHost, p: Point) -> Option<Hot> {
        if let Some(n) = key_at(p) {
            return Some(Hot::Key(n));
        }
        if let Some((pill, _)) = PILLS.iter().find(|(pill, _)| Self::pill(*pill).contains(p)) {
            return Some(Hot::Pill(*pill));
        }
        (0..DRAWBARS).find(|&i| Self::bar_hit(host, i).contains(p)).map(Hot::Bar)
    }

    fn end_drag(&mut self, host: &dyn ParamHost) -> bool {
        match self.drag.take() {
            Some(Drag::Bar(i, ..)) => host.end_gesture(BARS[i].id),
            Some(Drag::Keys(_)) => {}
            None => return false,
        }
        true
    }

    fn handle_event(&mut self, event: &UiEvent, host: &dyn ParamHost) -> bool {
        if let UiEvent::KeyDown { key, mods } = *event {
            return self.session.key(key, mods, host).unwrap_or(false);
        }
        if self.drag.is_none() {
            if let Some(answer) = self.session.event(event, host) {
                return answer;
            }
            if self.footer.event(event, host) {
                return true;
            }
            for k in &mut self.knobs {
                if k.event(event, host) {
                    return true;
                }
            }
        }
        match *event {
            UiEvent::PointerMove { pos, mods } => {
                self.pointer = Some(pos);
                self.hot = Self::hot_at(host, pos);
                match self.drag {
                    Some(Drag::Bar(i, from, out)) => {
                        let v = out + ((pos.y - from) / NOTCH) as f32;
                        let v = if mods.fine() { v } else { v.round() }.clamp(0.0, 8.0);
                        host.set_normalized(BARS[i].id, host.normalize(BARS[i].id, v));
                        self.hot = Some(Hot::Bar(i));
                    }
                    Some(Drag::Keys(ref finger)) => finger.on(key_at(pos)),
                    None => {}
                }
                true
            }
            UiEvent::PointerLeft => {
                self.pointer = None;
                self.hot = None;
                // A key never hangs because the pointer went.
                if matches!(self.drag, Some(Drag::Keys(_))) {
                    self.end_drag(host);
                }
                true
            }
            UiEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                self.end_drag(host);
                match Self::hot_at(host, pos) {
                    Some(Hot::Bar(i)) => {
                        host.begin_gesture(BARS[i].id);
                        self.drag = Some(Drag::Bar(i, pos.y, plain(host, BARS[i].id)));
                    }
                    Some(Hot::Pill(p)) => Self::press(host, p),
                    Some(Hot::Key(n)) => self.play(n),
                    None => return false,
                }
                true
            }
            UiEvent::PointerUp { button: MouseButton::Left, .. } => self.end_drag(host),
            UiEvent::DoubleClick { pos, .. } => match Self::hot_at(host, pos) {
                Some(Hot::Bar(i)) => {
                    self.end_drag(host);
                    write_if_changed(host, BARS[i].id, host.default_normalized(BARS[i].id));
                    true
                }
                // Two quick clicks are two notes, or two presses.
                Some(Hot::Key(n)) => {
                    self.play(n);
                    true
                }
                Some(Hot::Pill(p)) => {
                    Self::press(host, p);
                    true
                }
                None => false,
            },
            UiEvent::Wheel { pos, lines, mods } => match Self::hot_at(host, pos) {
                Some(Hot::Bar(i)) => {
                    let spec = &BARS[i];
                    write_if_changed(host, spec.id, host.normalize(spec.id, spec.wheel(plain(host, spec.id), lines, mods.fine())));
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }
}

impl View for OrganView {
    fn logical_size(&self) -> (f64, f64) {
        (VIEW_W, VIEW_H)
    }

    fn draw(&mut self, cx: &mut DrawCx<'_>) {
        self.draw_header(cx);
        cx.scene.fill(Fill::NonZero, Affine::IDENTITY, cx.theme.display, None, &Rect::new(0.0, HEADER, VIEW_W, HELP_TOP));
        self.draw_wheels(cx);
        self.draw_manual(cx);
        self.draw_bars(cx);
        self.draw_groups(cx);
        for k in &self.knobs {
            k.draw(cx);
        }
        self.draw_meter(cx);
        self.help_text(cx.host).draw(cx, Rect::new(0.0, HELP_TOP, VIEW_W, FOOTER_TOP));
        self.footer.draw_frame(cx);
        self.footer.draw_controls(cx);
        self.session.draw_menu(cx);
    }

    fn event(&mut self, event: &UiEvent, host: &dyn ParamHost) -> bool {
        self.session.begin(host);
        let recording = RecordingHost::new(host);
        let changed = self.handle_event(event, &recording);
        let busy = self.busy();
        self.session.end(host, recording.wrote(), busy);
        self.session.take_replaced();
        changed
    }

    fn tick(&mut self, host: &dyn ParamHost) -> bool {
        let busy = self.busy();
        self.session.follow(host, busy);
        let dt = self.last_tick.elapsed().as_secs_f32().min(0.1);
        self.last_tick = Instant::now();
        let mut moved = busy;
        for (shown, wheel) in self.wheels.iter_mut().zip(&self.shared.wheels) {
            let v = wheel.load();
            let to = if v > 1e-4 { (1.0 + (20.0 * v.log10() - WHEEL_TOP) / WHEEL_RANGE).clamp(0.0, 1.0) } else { 0.0 };
            // Up at once, down in a tenth of a second.
            let next = if to > *shown { to } else { (*shown - 8.0 * dt).max(to) };
            moved |= next != *shown;
            *shown = next;
        }
        let keys = self.shared.keys.load(Ordering::Relaxed);
        let pedal = self.shared.pedal.load();
        moved |= keys != self.keys || pedal != self.pedal;
        (self.keys, self.pedal) = (keys, pedal);
        let (mut peak, mut any) = (SILENT, false);
        self.shared.level.read_since(&mut self.seen, |r| (peak, any) = (peak.max(r[0]), true));
        let fallen = (self.level - 20.0 * dt).max(SILENT);
        let level = if any { peak.max(fallen) } else { fallen };
        // Under the meter's floor nothing moves on screen.
        moved |= level != self.level && self.level.max(level) > -(METER_RANGE as f32) - 1.0;
        self.level = level;
        let was = self.readout.value();
        self.readout.follow(self.level, dt, Readout::level);
        moved || self.readout.value() != was
    }
}
