//! The suite's plugins as blocks (docs/design/rig-brief.md §3, slice 3): a Comp, Delay, Reverb,
//! Mod, Double or Tuner block *is* that plugin. It holds the plugin's whole parameter set (saved
//! with the board by the plugin's frozen ids), runs the plugin's own engine with its own telemetry,
//! and opens the plugin's own editor (presets, snapshots, undo and every control) bound to the
//! block. Its simple view shows a few of those same parameters.
//!
//! The plugins' settings functions build ids as they go (they allocate), so the settings are
//! computed off the audio thread whenever a value changes, and the unit copies the newest with a
//! try-lock that never waits.

use std::any::Any;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use mite_ui::View;

use crate::blocks::{BlockParam, Kind, Unit};
use crate::board::Live;
use crate::parts::{Delay as DelayLine, MAX_LATENCY, SUB};
use mite_dsp::LinearSmoother;

/// The rig's own Dry and Wet levels for the time-based blocks (Delay, Reverb, Mod), instead of the
/// plugin's Mix balance (Miteboard; the plugins themselves keep Mix alone). With [`DRY_WET`] on,
/// the plugin plays fully wet and the block adds the dry itself, in time with the plugin's latency.
pub const DRY_WET: &str = "rig_drywet";
pub const DRY: &str = "rig_dry";
pub const WET: &str = "rig_wet";
/// The levels' range: the bottom is off.
pub const LEVEL_OFF_DB: f32 = -60.0;
pub const LEVEL_MAX_DB: f32 = 6.0;
/// How fast the levels (and a switch between Mix and Dry/Wet) move.
const LEVEL_RAMP_MS: f32 = 20.0;

/// A level's gain: 0 at the bottom of the range.
pub fn level_gain(db: f32) -> f32 {
    if db <= LEVEL_OFF_DB + 1e-3 { 0.0 } else { mite_dsp::db_to_gain(db) }
}

fn level_spec(id: &'static str, name: &'static str, default: f32) -> mite_core::ParamSpec {
    mite_core::ParamSpec { id, name, unit: "dB", min: LEVEL_OFF_DB, max: LEVEL_MAX_DB, default, scale: mite_core::ParamScale::Linear, smoothing_ms: LEVEL_RAMP_MS, decimals: 1, wheel_step: 0.5, wheel_step_fine: 0.1, display: mite_core::ParamDisplay::Number }
}

/// The block's Dry/Wet state, as gains (`on` false: the plugin's Mix decides).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Levels {
    on: bool,
    dry: f32,
    wet: f32,
}

fn levels_of(live: &Live) -> Levels {
    let on = live.kind.param_index(DRY_WET).is_some_and(|i| live.value(i) >= 0.5);
    Levels { on, dry: level_gain(value_of(live, DRY)), wet: level_gain(value_of(live, WET)) }
}

/// The host's tempo (bpm), for synced delays and modulations. One per process: the last Rig to
/// play sets it.
static TEMPO_BITS: AtomicU32 = AtomicU32::new(0x42F0_0000); // 120.0

pub fn set_tempo(bpm: f32) {
    if bpm.is_finite() && bpm > 0.0 {
        TEMPO_BITS.store(bpm.to_bits(), Ordering::Relaxed);
    }
}

pub fn tempo() -> f32 {
    f32::from_bits(TEMPO_BITS.load(Ordering::Relaxed))
}

pub use mite_embed::{CompPlugin, DelayPlugin, DoublePlugin, Embedded, ModPlugin, Scratch, TunerPlugin, VerbPlugin};

/// A block's plugin, type-erased: what the board, the graph and the editor need.
pub trait Embed: Send + Sync {
    /// Computes the settings from the block's values. UI or loader thread (allocates).
    fn recompute(&self, live: &Live);
    fn unit(&self, fs: f32) -> Box<dyn Unit>;
    fn view(&self) -> Box<dyn View>;
    fn accent(&self) -> &'static str;
    fn summary(&self, live: &Live) -> Option<String>;
    fn as_any(&self) -> &dyn Any;
}

struct State<P: Embedded> {
    shared: Arc<P::Shared>,
    settings: Mutex<(P::Settings, Levels)>,
    version: AtomicU64,
    scratch: Mutex<Scratch>,
    me: std::sync::Weak<State<P>>,
}

fn value_of(live: &Live, id: &str) -> f32 {
    live.kind.param_index(id).map_or(0.0, |i| live.value(i))
}

impl<P: Embedded> Embed for State<P> {
    fn recompute(&self, live: &Live) {
        let levels = levels_of(live);
        // Dry/Wet: the plugin plays its wet alone; the unit adds the dry.
        let p = |id: &str| if levels.on && id == "mix" { 100.0 } else { value_of(live, id) };
        let s = P::settings(&p, tempo());
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = (s, levels);
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    fn unit(&self, fs: f32) -> Box<dyn Unit> {
        let state = self.me.upgrade().expect("the state is alive while it builds");
        P::set_rate(&state.shared, fs);
        let (s, levels) = *state.settings.lock().unwrap_or_else(|e| e.into_inner());
        let (d, w) = gains(levels);
        let smoother = |v: f32| {
            let mut sm = LinearSmoother::new(v);
            sm.set_ramp(fs, LEVEL_RAMP_MS);
            sm
        };
        Box::new(EmbedUnit::<P> {
            engine: P::engine(fs, &s),
            local: s,
            levels,
            seen: state.version.load(Ordering::Acquire),
            state,
            dry: [DelayLine::new(MAX_LATENCY), DelayLine::new(MAX_LATENCY)],
            input: [vec![0.0; SUB], vec![0.0; SUB]],
            dry_gain: smoother(d),
            wet_gain: smoother(w),
        })
    }

    fn view(&self) -> Box<dyn View> {
        P::view(self.shared.clone())
    }

    fn accent(&self) -> &'static str {
        P::accent()
    }

    fn summary(&self, live: &Live) -> Option<String> {
        let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        P::summary(&self.shared, &|id: &str| value_of(live, id), &mut scratch)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The unit's (dry, wet) gains for `levels`: with Mix the plugin's output passes as it is.
fn gains(levels: Levels) -> (f32, f32) {
    if levels.on { (levels.dry, levels.wet) } else { (0.0, 1.0) }
}

struct EmbedUnit<P: Embedded> {
    state: Arc<State<P>>,
    engine: P::Engine,
    local: P::Settings,
    levels: Levels,
    seen: u64,
    /// The dry signal, as late as the plugin's output (Dry/Wet).
    dry: [DelayLine; 2],
    /// The block's input, kept while the plugin processes in place.
    input: [Vec<f32>; 2],
    dry_gain: LinearSmoother,
    wet_gain: LinearSmoother,
}

impl<P: Embedded> Unit for EmbedUnit<P> {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], _live: &Live) {
        let v = self.state.version.load(Ordering::Acquire);
        if v != self.seen {
            // Never waits: if the editor is writing right now, the next block takes it.
            if let Ok(s) = self.state.settings.try_lock() {
                (self.local, self.levels) = *s;
                self.seen = v;
            }
        }
        // The graph hands units at most SUB frames at a time.
        let n = l.len().min(r.len()).min(SUB);
        self.input[0][..n].copy_from_slice(&l[..n]);
        self.input[1][..n].copy_from_slice(&r[..n]);
        P::process(&mut self.engine, l, r, &self.local, &self.state.shared, tempo());
        let (d, w) = gains(self.levels);
        self.dry_gain.set_target(d);
        self.wet_gain.set_target(w);
        let lat = P::latency(&self.engine).min(MAX_LATENCY);
        let [dl, dr] = &mut self.dry;
        dl.delay = lat;
        dr.delay = lat;
        // The dry line runs even with Mix, so a switch to Dry/Wet starts from the live input.
        for i in 0..n {
            let (xl, xr) = (dl.tick(self.input[0][i]), dr.tick(self.input[1][i]));
            let (a, b) = (self.dry_gain.next_value(), self.wet_gain.next_value());
            l[i] = a * xl + b * l[i];
            r[i] = a * xr + b * r[i];
        }
    }

    fn latency(&self) -> usize {
        P::latency(&self.engine)
    }

    fn reset(&mut self, _live: &Live) {
        P::reset(&mut self.engine, &self.local);
        self.dry.iter_mut().for_each(DelayLine::reset);
        let (d, w) = gains(self.levels);
        self.dry_gain.reset(d);
        self.wet_gain.reset(w);
    }
}

/// The plugin id of a slice-2 pedal's parameter (boards saved before the pedals were the
/// plugins). Ids without a counterpart (the delay's tone, the doubler's width and level) go.
pub fn renamed(kind: Kind, id: &str) -> Option<&'static str> {
    let map: &[(&str, &'static str)] = match kind {
        Kind::Comp => &[("threshold", "s1_thresh"), ("ratio", "s1_ratio"), ("attack", "s1_attack"), ("release", "s1_release")],
        Kind::Delay => &[("time", "t1_time"), ("feedback", "t1_feedback"), ("pingpong", "t1_pingpong"), ("tone", "-"), ],
        Kind::Reverb => &[("type", "reverb_type")],
        Kind::Double => &[("amount", "variation"), ("delay", "timing"), ("width", "-"), ("level", "-")],
        _ => &[],
    };
    map.iter().find(|(old, _)| *old == id).map(|(_, new)| *new)
}

/// A plugin's parameters as block parameters (from its manifest and its specs), with the simple
/// view's first. Made once per kind; leaked (they live as long as the process).
fn params_of<P: Embedded>() -> Vec<BlockParam> {
    let host = P::host();
    let mut out = Vec::new();
    for line in P::manifest().lines() {
        let f: Vec<&str> = line.split(" | ").collect();
        let Some(spec) = host.spec(f[0]) else { continue };
        let spec = mite_core::ParamSpec { name: Box::leak(friendly(spec.name, f[0]).into_boxed_str()), ..spec };
        let p = match f.get(1) {
            Some(&"bool") => BlockParam { spec, toggle: true, choices: &[] },
            Some(&"choice") => {
                let names: Vec<&'static str> = f[2].split(", ").map(|n| &*Box::leak(n.to_owned().into_boxed_str())).collect();
                BlockParam { spec, toggle: false, choices: Box::leak(names.into_boxed_slice()) }
            }
            _ => BlockParam { spec, toggle: false, choices: &[] },
        };
        out.push(p);
    }
    for (id, v) in P::pedal_defaults() {
        if let Some(p) = out.iter_mut().find(|p| p.spec.id == *id) {
            p.spec.default = *v;
        }
    }
    if P::dry_wet() {
        // Appended: the plugin's own ids keep their places.
        let switch = mite_core::ParamSpec { unit: "", min: 0.0, max: 1.0, default: 0.0, decimals: 0, wheel_step: 1.0, wheel_step_fine: 1.0, ..level_spec(DRY_WET, "Dry/Wet", 0.0) };
        out.push(BlockParam { spec: switch, toggle: true, choices: &[] });
        out.push(BlockParam { spec: level_spec(DRY, "Dry", 0.0), toggle: false, choices: &[] });
        out.push(BlockParam { spec: level_spec(WET, "Wet", -6.0), toggle: false, choices: &[] });
    }
    out
}

/// A spec's name, or its id made readable when the stand-in host named it by id.
fn friendly(name: &str, id: &str) -> String {
    if name != id {
        return name.to_owned();
    }
    let mut s: String = id.replace('_', " ");
    if let Some(c) = s.get(0..1) {
        s.replace_range(0..1, &c.to_uppercase());
    }
    s
}

macro_rules! kinds {
    ($($kind:ident => $p:ty),* $(,)?) => {
        /// The block parameters of an embedded kind.
        pub fn params(kind: Kind) -> Option<&'static [BlockParam]> {
            match kind {
                $(Kind::$kind => {
                    static P: OnceLock<Vec<BlockParam>> = OnceLock::new();
                    Some(P.get_or_init(params_of::<$p>).as_slice())
                })*
                _ => None,
            }
        }

        /// A new block's plugin state (none for blocks that are not a plugin).
        pub fn state(kind: Kind) -> Option<Arc<dyn Embed>> {
            match kind {
                $(Kind::$kind => Some(Arc::new_cyclic(|me| State::<$p> { shared: Arc::new(<$p>::shared()), settings: Mutex::new((<$p>::settings(&|id: &str| params(kind).and_then(|ps| ps.iter().find(|p| p.spec.id == id)).map_or(0.0, |p| p.spec.default), tempo()), Levels::default())), version: AtomicU64::new(0), scratch: Mutex::new(Scratch::default()), me: me.clone() }) as Arc<dyn Embed>),)*
                _ => None,
            }
        }

        /// The simple view's parameters of an embedded kind.
        pub fn simple(kind: Kind) -> Option<&'static [&'static str]> {
            match kind {
                $(Kind::$kind => Some(<$p>::simple()),)*
                _ => None,
            }
        }
    };
}

kinds! {
    Comp => CompPlugin,
    Delay => DelayPlugin,
    Reverb => VerbPlugin,
    Mod => ModPlugin,
    Double => DoublePlugin,
    Tuner => TunerPlugin,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;
    use crate::parts::SUB;

    const EMBEDDED: [Kind; 6] = [Kind::Comp, Kind::Delay, Kind::Reverb, Kind::Mod, Kind::Double, Kind::Tuner];

    #[test]
    fn every_plugin_block_has_the_plugins_parameters_and_its_simple_view() {
        for kind in EMBEDDED {
            let params = kind.params();
            assert!(params.len() >= 3, "{}", kind.id());
            for id in simple(kind).unwrap() {
                assert!(kind.param_index(id).is_some(), "{}: {id}", kind.id());
            }
            assert!(Live::new(1, kind).embed.is_some());
        }
        assert_eq!(Kind::Delay.params()[Kind::Delay.param_index("t1_sync").unwrap()].spec.default, 0.0);
    }

    #[test]
    fn a_slice_2_board_keeps_its_pedal_settings() {
        let board = Board::new();
        board.load_json(Some(r#"{"items":[{"block":{"id":3,"kind":"comp","values":{"threshold":-30.0,"ratio":8.0}}},{"block":{"id":4,"kind":"delay","values":{"time":250.0,"tone":3000.0}}}]}"#));
        let comp = board.block(3).unwrap();
        assert_eq!(comp.live.value(Kind::Comp.param_index("s1_thresh").unwrap()), -30.0);
        assert_eq!(comp.live.value(Kind::Comp.param_index("s1_ratio").unwrap()), 8.0);
        let delay = board.block(4).unwrap();
        assert_eq!(delay.live.value(Kind::Delay.param_index("t1_time").unwrap()), 250.0);
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// A value set on the block (as the plugin's editor sets it) reaches the running engine once
    /// it settles.
    #[test]
    fn an_edit_reaches_the_plugins_engine() {
        let live = Live::new(1, Kind::Delay);
        let mut u = crate::blocks::build(&live, 48_000.0);
        u.reset(&live);
        let run = |u: &mut Box<dyn Unit>| {
            let mut out = Vec::new();
            for k in 0..400 {
                let x: Vec<f32> = (0..SUB).map(|i| if k == 0 && i == 0 { 1.0 } else { 0.0 }).collect();
                let (mut l, mut r) = (x.clone(), x);
                u.process(&mut l, &mut r, &live);
                out.extend_from_slice(&l);
            }
            out
        };
        let wet = rms(&run(&mut u)[SUB..]);
        assert!(wet > 1e-4, "the echo plays: {wet}");
        live.set(Kind::Delay.param_index("mix").unwrap(), 0.0);
        assert!(live.settle());
        u.reset(&live);
        let dry = rms(&run(&mut u)[SUB * 4..]);
        assert!(dry < wet * 0.01, "mix 0: {dry} vs {wet}");
    }

    /// The block's output for a noise burst and its tail, with `set` applied to its values.
    fn render(kind: Kind, set: &[(&str, f32)]) -> (Vec<f32>, usize) {
        let live = Live::new(1, kind);
        for (id, v) in set {
            live.set(kind.param_index(id).unwrap(), *v);
        }
        live.settle();
        let mut u = crate::blocks::build(&live, 48_000.0);
        u.reset(&live);
        let mut seed = 0x1357_9bdfu32;
        let mut out = Vec::new();
        for k in 0..120 {
            let x: Vec<f32> = (0..SUB)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    if k < 20 { 0.3 * (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) } else { 0.0 }
                })
                .collect();
            let (mut l, mut r) = (x.clone(), x);
            u.process(&mut l, &mut r, &live);
            out.extend_from_slice(&l);
        }
        (out, u.latency())
    }

    fn diff(a: &[f32], b: &[f32]) -> f32 {
        rms(&a.iter().zip(b).map(|(x, y)| x - y).collect::<Vec<_>>())
    }

    #[test]
    fn the_time_based_blocks_offer_dry_and_wet_levels() {
        for kind in [Kind::Delay, Kind::Reverb, Kind::Mod] {
            for id in [DRY_WET, DRY, WET] {
                assert!(kind.param_index(id).is_some(), "{}: {id}", kind.id());
            }
        }
        for kind in [Kind::Comp, Kind::Double, Kind::Tuner] {
            assert!(kind.param_index(DRY_WET).is_none(), "{}", kind.id());
        }
    }

    /// Dry/Wet at the levels a Mix balance gives sounds the same as that Mix; each level alone is
    /// the dry or the wet alone.
    #[test]
    fn dry_and_wet_levels_split_the_mix() {
        let db = |g: f32| 20.0 * g.log10();
        for kind in [Kind::Delay, Kind::Reverb, Kind::Mod] {
            let name = kind.id();
            let (balance, _) = render(kind, &[("mix", 30.0)]);
            let (levels, _) = render(kind, &[("mix", 80.0), (DRY_WET, 1.0), (DRY, db(0.7)), (WET, db(0.3))]);
            assert!(diff(&balance, &levels) < 1e-3 * rms(&balance), "{name}: Dry/Wet at the mix's levels is the mix");

            let (wet_only, _) = render(kind, &[("mix", 100.0)]);
            let (wet_level, _) = render(kind, &[(DRY_WET, 1.0), (DRY, LEVEL_OFF_DB), (WET, 0.0)]);
            assert!(diff(&wet_only, &wet_level) < 1e-3 * rms(&wet_only), "{name}: Wet alone is Mix 100 %");

            let (dry_only, _) = render(kind, &[("mix", 0.0)]);
            let (dry_level, _) = render(kind, &[(DRY_WET, 1.0), (DRY, 0.0), (WET, LEVEL_OFF_DB)]);
            assert!(diff(&dry_only, &dry_level) < 1e-3 * rms(&dry_only), "{name}: Dry alone is Mix 0 %");

            let (loud, _) = render(kind, &[(DRY_WET, 1.0), (DRY, LEVEL_OFF_DB), (WET, 6.0)]);
            let ratio = rms(&loud) / rms(&wet_only);
            assert!((ratio - 2.0).abs() < 0.01, "{name}: Wet +6 dB is twice the wet ({ratio})");
        }
    }

    #[test]
    fn the_tuner_names_the_note_it_hears() {
        let live = Live::new(1, Kind::Tuner);
        let mut u = crate::blocks::build(&live, 48_000.0);
        u.reset(&live);
        let mut t = 0usize;
        for _ in 0..80 {
            let x: Vec<f32> = (0..SUB).map(|i| (2.0 * std::f32::consts::PI * 110.0 * (t + i) as f32 / 48_000.0).sin() * 0.5).collect();
            t += SUB;
            let (mut l, mut r) = (x.clone(), x);
            u.process(&mut l, &mut r, &live);
        }
        let line = live.embed.as_ref().unwrap().summary(&live).unwrap();
        assert!(line.starts_with('A'), "{line}");
    }
}
