//! A nih-plug `Editor` that hosts a `mite_ui::View` in a Vello/wgpu window.

use std::any::Any;
use std::collections::HashMap;
use std::num::{NonZeroIsize, NonZeroU32};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use mite_core::AtomicF32;
use mite_ui::{open_parented, pack_size, HostResize, ParamHost, ResizeRequest, ThemeKind, View, WindowOptions, MAX_ZOOM, MIN_ZOOM};
use nih_plug::prelude::{Editor, GuiContext, ParamPtr, Params, ParentWindowHandle};
use nih_plug::{nih_error, nih_log};
use raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    XcbWindowHandle,
};

type ViewFactory = dyn Fn() -> Box<dyn View> + Send + Sync;

/// A parameter host that any thread may use, and that keeps working after the editor window has
/// closed: what another instance writes through (see [`create_editor_with`]).
pub type SharedParamHost = Arc<dyn ParamHost + Send + Sync>;
type HostSink = dyn Fn(SharedParamHost) + Send + Sync;

/// Creates the editor for a plugin. `accent` is the plugin's key in tokens.json `color.accent`.
/// `make_view` runs each time the host opens the window.
pub fn create_editor<V, F>(
    params: Arc<dyn Params>,
    title: &'static str,
    accent: &'static str,
    make_view: F,
) -> Option<Box<dyn Editor>>
where
    V: View,
    F: Fn() -> V + Send + Sync + 'static,
{
    build_editor(params, title, accent, make_view, None)
}

/// [`create_editor`], also handing `on_host` a [`SharedParamHost`] over the host's GUI context
/// each time the window opens. The host stays valid while the plugin instance lives, window open
/// or not, so other instances can write this one's parameters (as gestures, like the editor).
/// nih-plug hands out the GUI context only with a window, so until this instance's editor has
/// opened once nothing can be written to it.
pub fn create_editor_with<V, F, H>(params: Arc<dyn Params>, title: &'static str, accent: &'static str, make_view: F, on_host: H) -> Option<Box<dyn Editor>>
where
    V: View,
    F: Fn() -> V + Send + Sync + 'static,
    H: Fn(SharedParamHost) + Send + Sync + 'static,
{
    build_editor(params, title, accent, make_view, Some(Arc::new(on_host)))
}

fn build_editor<V, F>(params: Arc<dyn Params>, title: &'static str, accent: &'static str, make_view: F, on_host: Option<Arc<HostSink>>) -> Option<Box<dyn Editor>>
where
    V: View,
    F: Fn() -> V + Send + Sync + 'static,
{
    mite_ui::set_version(crate::version::version_label());
    crate::state::note_ranges(title, params.as_ref());
    let probe = make_view();
    let design = probe.logical_size();
    let (w, h) = (design.0 * probe.zoom(), design.1 * probe.zoom());
    Some(Box::new(MiteEditor {
        windows: crate::rest::windows(&params),
        params,
        title,
        accent,
        logical_size: Arc::new(Mutex::new((w.round() as u32, h.round() as u32))),
        design,
        host_resize: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        make_view: Arc::new(move || Box::new(make_view()) as Box<dyn View>),
        scale: AtomicF32::new(0.0),
        on_host,
    }))
}

struct MiteEditor {
    params: Arc<dyn Params>,
    title: &'static str,
    accent: &'static str,
    /// Current editor size in logical px. The resize grip changes it; it outlives editor windows,
    /// so reopening keeps the size.
    logical_size: Arc<Mutex<(u32, u32)>>,
    /// The view's design size: the editor keeps its aspect ratio.
    design: (f64, f64),
    /// Sizes the host resized us to, for the window to apply.
    host_resize: HostResize,
    make_view: Arc<ViewFactory>,
    /// Host-provided DPI scale, 0 until the host sets one.
    scale: AtomicF32,
    on_host: Option<Arc<HostSink>>,
    windows: Arc<std::sync::atomic::AtomicUsize>,
}

impl Editor for MiteEditor {
    fn spawn(&self, parent: ParentWindowHandle, context: Arc<dyn GuiContext>) -> Box<dyn Any + Send> {
        let host = NihParamHost::new(self.params.clone(), context.clone());
        if let Some(sink) = &self.on_host {
            sink(Arc::new(RemoteParamHost::new(self.params.clone(), context.clone())));
        }
        let scale = self.scale.load();
        let (w, h) = self.size();
        let shared = self.logical_size.clone();
        let on_resize: ResizeRequest = Arc::new(move |w, h| {
            // nih-plug reports `Editor::size()` to the host, so it must hold the new size before
            // asking; on refusal it goes back.
            let old = std::mem::replace(&mut *shared.lock().unwrap_or_else(|e| e.into_inner()), (w, h));
            let accepted = context.request_resize();
            if !accepted {
                *shared.lock().unwrap_or_else(|e| e.into_inner()) = old;
            }
            accepted
        });
        let options = WindowOptions {
            title: self.title.to_owned(),
            logical_size: (f64::from(w), f64::from(h)),
            fallback_scale: (scale > 0.0).then_some(f64::from(scale)),
            // Theme comes from the global settings once they exist (interaction.md, Settings).
            theme: ThemeKind::Dark,
            accent: self.accent,
            on_resize: Some(on_resize),
            host_resize: Some(self.host_resize.clone()),
        };
        match open_parented(&HostParent(parent), options, (self.make_view)(), Box::new(host)) {
            Ok(window) => Box::new(EditorHandle { _window: window, _open: crate::rest::OpenWindow::new(self.windows.clone()) }),
            Err(e) => {
                nih_error!("MiteFX: could not open the editor window: {e:?}");
                Box::new(())
            }
        }
    }

    fn size(&self) -> (u32, u32) {
        *self.logical_size.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn can_resize(&self) -> bool {
        true
    }

    fn aspect_ratio(&self) -> Option<(u32, u32)> {
        Some((self.design.0.round() as u32, self.design.1.round() as u32))
    }

    fn constrain_size(&self, width: u32, height: u32) -> (u32, u32) {
        // Follow whichever dimension the host changed more, keeping the aspect ratio and the
        // 50–400 % range.
        let (cw, ch) = self.size();
        let (dw, dh) = self.design;
        let by_width = (f64::from(width) - f64::from(cw)).abs() / dw >= (f64::from(height) - f64::from(ch)).abs() / dh;
        let zoom = if by_width { f64::from(width) / dw } else { f64::from(height) / dh };
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        ((dw * zoom).round() as u32, (dh * zoom).round() as u32)
    }

    fn set_size(&self, width: u32, height: u32) -> bool {
        *self.logical_size.lock().unwrap_or_else(|e| e.into_inner()) = (width, height);
        self.host_resize.store(pack_size(width, height), std::sync::atomic::Ordering::Release);
        true
    }

    fn set_scale_factor(&self, factor: f32) -> bool {
        nih_log!("MiteFX: host scale factor {factor}");
        self.scale.store(factor);
        true
    }

    // The view polls parameter values on its UI timer, so nothing to do here.
    fn param_value_changed(&self, _id: &str, _normalized_value: f32) {}
    fn param_modulation_changed(&self, _id: &str, _modulation_offset: f32) {}
    fn param_values_changed(&self) {}
}

/// Keeps the window open; dropping it closes the window. baseview windows are `!Send` because
/// they must be closed from the thread that opened them. nih-plug creates and drops editor
/// handles on the host's GUI thread, which is that thread.
struct EditorHandle {
    _window: baseview::Window,
    /// (An instance with a window open never sleeps.)
    _open: crate::rest::OpenWindow,
}
// SAFETY: see above — the handle is created and dropped on the host GUI thread.
unsafe impl Send for EditorHandle {}

/// nih-plug's parent handle speaks raw-window-handle 0.5; baseview and wgpu speak 0.6.
struct HostParent(ParentWindowHandle);

impl HasWindowHandle for HostParent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = match self.0 {
            ParentWindowHandle::X11Window(id) => {
                RawWindowHandle::Xcb(XcbWindowHandle::new(NonZeroU32::new(id).ok_or(HandleError::Unavailable)?))
            }
            ParentWindowHandle::AppKitNsView(view) => {
                RawWindowHandle::AppKit(AppKitWindowHandle::new(NonNull::new(view).ok_or(HandleError::Unavailable)?))
            }
            ParentWindowHandle::Win32Hwnd(hwnd) => RawWindowHandle::Win32(Win32WindowHandle::new(
                NonZeroIsize::new(hwnd as isize).ok_or(HandleError::Unavailable)?,
            )),
        };
        // SAFETY: the host keeps the parent window alive for as long as the editor exists.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

/// `ParamHost` over nih-plug's parameter pointers and GUI context.
///
/// Values the editor sets are shown immediately. nih-plug applies a GUI change only when the
/// event is handed to the host — at the end of the next audio block, or on a host flush when
/// audio is stopped — so reading the parameter back right after setting it returns the old
/// value. Drawing that made every drag follow the host's processing cadence instead of the mouse
/// (stepped, laggy, only inside a host). `pending` holds what the editor set until the host's
/// value catches up.
struct NihParamHost {
    /// Keeps the parameter objects that the `ParamPtr`s point into alive.
    _params: Arc<dyn Params>,
    ptrs: HashMap<String, ParamPtr>,
    context: Arc<dyn GuiContext>,
    midi: Arc<crate::midi::Learn>,
    pending: std::cell::RefCell<HashMap<String, (f32, std::time::Instant)>>,
}

/// How long a set value overrides the host's value if the host never confirms it (e.g. the
/// host rejected it or automation took over).
const PENDING_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

impl NihParamHost {
    fn new(params: Arc<dyn Params>, context: Arc<dyn GuiContext>) -> Self {
        let ptrs = params.param_map().into_iter().map(|(id, ptr, _group)| (id, ptr)).collect();
        Self { midi: crate::midi::learn(&params), _params: params, ptrs, context, pending: std::cell::RefCell::new(HashMap::new()) }
    }

    fn ptr(&self, id: &str) -> Option<ParamPtr> {
        let ptr = self.ptrs.get(id).copied();
        if ptr.is_none() {
            nih_error!("MiteFX: UI asked for unknown parameter {id:?}");
        }
        ptr
    }
}

// SAFETY (all `unsafe` blocks below): every `ParamPtr` comes from `param_map()` of `_params`,
// which this struct keeps alive, and nih-plug's `GuiContext` methods are designed to be called
// from the editor with such pointers.
impl ParamHost for NihParamHost {
    fn normalized(&self, id: &str) -> f32 {
        let host = self.ptr(id).map_or(0.0, |p| unsafe { p.unmodulated_normalized_value() });
        let mut pending = self.pending.borrow_mut();
        match pending.get(id) {
            Some(&(value, at)) => {
                if (value - host).abs() < 1e-6 || at.elapsed() > PENDING_TIMEOUT {
                    pending.remove(id);
                    host
                } else {
                    value
                }
            }
            None => host,
        }
    }

    fn plain(&self, id: &str, normalized: f32) -> f32 {
        self.ptr(id).map_or(0.0, |p| unsafe { p.preview_plain(normalized) })
    }

    fn normalize(&self, id: &str, plain: f32) -> f32 {
        self.ptr(id).map_or(0.0, |p| unsafe { p.preview_normalized(plain) })
    }

    fn default_normalized(&self, id: &str) -> f32 {
        self.ptr(id).map_or(0.0, |p| unsafe { p.default_normalized_value() })
    }

    fn begin_gesture(&self, id: &str) {
        if let Some(p) = self.ptr(id) {
            unsafe { self.context.raw_begin_set_parameter(p) }
        }
    }

    fn set_normalized(&self, id: &str, normalized: f32) {
        if let Some(p) = self.ptr(id) {
            // Snap through the parameter's own mapping (steps, ranges) so the shown value is
            // exactly what the host will end up with.
            let normalized = unsafe { p.preview_normalized(p.preview_plain(normalized)) };
            self.pending.borrow_mut().insert(id.to_owned(), (normalized, std::time::Instant::now()));
            unsafe { self.context.raw_set_parameter_normalized(p, normalized) }
        }
    }

    fn end_gesture(&self, id: &str) {
        if let Some(p) = self.ptr(id) {
            unsafe { self.context.raw_end_set_parameter(p) }
        }
    }

    fn midi(&self) -> Option<&dyn mite_ui::MidiLinks> {
        // (Nothing to learn in a plugin without parameters.)
        (!self.ptrs.is_empty()).then_some(self.midi.as_ref() as &dyn mite_ui::MidiLinks)
    }
}

/// [`SharedParamHost`] over nih-plug's parameter pointers and GUI context. Unlike
/// [`NihParamHost`] it shows the host's values as they are (no pending overrides): its writers
/// are other instances, which do not draw these parameters.
struct RemoteParamHost {
    _params: Arc<dyn Params>,
    ptrs: HashMap<String, ParamPtr>,
    context: Arc<dyn GuiContext>,
}

// SAFETY: the `ParamPtr`s point into `_params`, which this struct keeps alive; nih-plug's
// parameters read and write their values atomically, and `GuiContext` is `Send + Sync` and is
// already used from the editor's own render thread, not only the host's GUI thread.
unsafe impl Send for RemoteParamHost {}
unsafe impl Sync for RemoteParamHost {}

impl RemoteParamHost {
    fn new(params: Arc<dyn Params>, context: Arc<dyn GuiContext>) -> Self {
        let ptrs = params.param_map().into_iter().map(|(id, ptr, _group)| (id, ptr)).collect();
        Self { _params: params, ptrs, context }
    }
}

// SAFETY (all `unsafe` blocks below): as for `NihParamHost`.
impl ParamHost for RemoteParamHost {
    fn normalized(&self, id: &str) -> f32 {
        self.ptrs.get(id).map_or(0.0, |p| unsafe { p.unmodulated_normalized_value() })
    }

    fn plain(&self, id: &str, normalized: f32) -> f32 {
        self.ptrs.get(id).map_or(0.0, |p| unsafe { p.preview_plain(normalized) })
    }

    fn normalize(&self, id: &str, plain: f32) -> f32 {
        self.ptrs.get(id).map_or(0.0, |p| unsafe { p.preview_normalized(plain) })
    }

    fn default_normalized(&self, id: &str) -> f32 {
        self.ptrs.get(id).map_or(0.0, |p| unsafe { p.default_normalized_value() })
    }

    fn begin_gesture(&self, id: &str) {
        if let Some(p) = self.ptrs.get(id) {
            unsafe { self.context.raw_begin_set_parameter(*p) }
        }
    }

    fn set_normalized(&self, id: &str, normalized: f32) {
        if let Some(p) = self.ptrs.get(id) {
            unsafe { self.context.raw_set_parameter_normalized(*p, normalized) }
        }
    }

    fn end_gesture(&self, id: &str) {
        if let Some(p) = self.ptrs.get(id) {
            unsafe { self.context.raw_end_set_parameter(*p) }
        }
    }
}
