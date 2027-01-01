//! MiteFX UI kit.
//!
//! Everything is drawn as vector paths with Vello on wgpu, inside a baseview window. This crate
//! knows nothing about plugin formats: plugins hand it a [`View`] and a [`ParamHost`], and
//! `mite-plugin` connects the host to the plugin framework.
//!
//! All drawing happens in logical pixels; the window applies the DPI scale.

pub mod dialog;
pub mod effects;
pub mod host;
pub mod learn;
pub mod paint;
#[cfg(target_os = "linux")]
mod host_sync;
#[cfg(target_os = "linux")]
mod keymap;
mod present;
pub mod render;
pub mod session;
pub mod testing;
pub mod text;
pub mod tokens;
pub mod typing;
pub mod version;
pub mod view;
pub mod widgets;
pub mod window;

pub use effects::Effects;
pub use host::{write_if_changed, MemoryParamHost, ParamHost, RecordingHost, TouchHost};
pub use learn::MidiLinks;
pub use text::{Align, TextStyle, Typesetter};
pub use tokens::{Theme, ThemeKind};
pub use version::{set_version, version};
pub use view::{DrawCx, Key, Modifiers, MouseButton, UiEvent, View};
pub use window::{native_window, open_parented, pack_size, run_standalone, run_standalone_with_theme, HostResize, ResizeRequest, WindowOptions, MAX_ZOOM, MIN_ZOOM};

pub use vello;
pub use vello::kurbo;
pub use vello::peniko;
