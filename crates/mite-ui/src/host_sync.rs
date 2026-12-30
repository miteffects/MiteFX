//! Keeping GTK hosts' frame sync moving (Linux/X11).
//!
//! GNOME (Mutter) shows new content of an X11 window that uses extended frame sync
//! (`_NET_WM_SYNC_REQUEST_COUNTER`, set by GTK — e.g. Reaper's windows) when that window reports a
//! finished frame. An embedded plugin editor that animates while the host itself is idle never
//! makes the host report one: measured in Reaper, the FX window reported 0 frames/s while the
//! editor rendered 60, and the editor looked laggy only inside Reaper.
//!
//! After each presented frame we send the nearest frame-synced ancestor a 1×1 expose at its
//! corner. GTK repaints that pixel and reports a frame, so the compositor picks up our content
//! immediately. Hosts without frame sync, and standalone windows, are left alone.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, EventMask, ExposeEvent, EXPOSE_EVENT};
use x11rb::rust_connection::RustConnection;

pub(crate) struct HostSync {
    conn: RustConnection,
    target: u32,
}

impl HostSync {
    /// Finds the nearest ancestor of `window` that uses frame sync. `None` if there is none (or
    /// this is not an X11 window), in which case nothing needs nudging.
    pub fn find(window: &impl HasWindowHandle) -> Option<Self> {
        let raw = window.window_handle().ok()?.as_raw();
        if crate::window::tracing() {
            eprintln!("[mite-ui] host sync: own handle {raw:?}");
        }
        let id = match raw {
            RawWindowHandle::Xcb(h) => h.window.get(),
            RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok()?,
            _ => return None,
        };
        let trace = crate::window::tracing();
        let (conn, _) = match x11rb::connect(None) {
            Ok(c) => c,
            Err(e) => {
                if trace {
                    eprintln!("[mite-ui] host sync: connect failed: {e}");
                }
                return None;
            }
        };
        let counter = conn.intern_atom(false, b"_NET_WM_SYNC_REQUEST_COUNTER").ok()?.reply().ok()?.atom;
        let mut current = id;
        for _ in 0..16 {
            let tree = conn.query_tree(current).ok()?.reply().ok()?;
            if trace {
                eprintln!("[mite-ui] host sync: {current:#x} -> parent {:#x} (root {:#x})", tree.parent, tree.root);
            }
            if tree.parent == tree.root || tree.parent == 0 {
                return None;
            }
            current = tree.parent;
            let prop = conn.get_property(false, current, counter, AtomEnum::CARDINAL, 0, 2).ok()?.reply().ok()?;
            if prop.value_len > 0 {
                return Some(Self { conn, target: current });
            }
        }
        None
    }

    /// Asks the host window to repaint one corner pixel, which makes it report a frame.
    pub fn nudge(&self) -> bool {
        let event = ExposeEvent {
            response_type: EXPOSE_EVENT,
            sequence: 0,
            window: self.target,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            count: 0,
        };
        self.conn.send_event(false, self.target, EventMask::EXPOSURE, event).is_ok() && self.conn.flush().is_ok()
    }
}

/// Refresh rate of the fastest active display, from XRandR. `None` if unavailable.
pub(crate) fn display_refresh_hz() -> Option<f64> {
    use x11rb::protocol::randr::ConnectionExt as _;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen].root;
    let res = conn.randr_get_screen_resources_current(root).ok()?.reply().ok()?;
    let mut best: Option<f64> = None;
    for crtc in &res.crtcs {
        let info = conn.randr_get_crtc_info(*crtc, res.config_timestamp).ok()?.reply().ok()?;
        if info.mode == 0 {
            continue;
        }
        if let Some(mode) = res.modes.iter().find(|m| m.id == info.mode) {
            let total = f64::from(mode.htotal) * f64::from(mode.vtotal);
            if total > 0.0 {
                let hz = f64::from(mode.dot_clock) / total;
                best = Some(best.map_or(hz, |b: f64| b.max(hz)));
            }
        }
    }
    best.filter(|hz| (24.0..=500.0).contains(hz))
}

/// Asks the window manager to maximize standalone window `window` (EWMH `_NET_WM_STATE`): the
/// state is set on the window for a manager that reads it at map time, and requested from the
/// root for one that already mapped it. Best effort; a manager without EWMH leaves it be.
pub(crate) fn maximize(window: u64) {
    use x11rb::protocol::xproto::{ClientMessageEvent, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return;
    };
    let Ok(window) = u32::try_from(window) else {
        return;
    };
    let root = conn.setup().roots[screen].root;
    let atom = |name: &[u8]| {
        conn.intern_atom(false, name)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.atom)
    };
    let (Some(state), Some(vert), Some(horz)) = (
        atom(b"_NET_WM_STATE"),
        atom(b"_NET_WM_STATE_MAXIMIZED_VERT"),
        atom(b"_NET_WM_STATE_MAXIMIZED_HORZ"),
    ) else {
        return;
    };
    let _ = conn.change_property32(PropMode::REPLACE, window, state, AtomEnum::ATOM, &[vert, horz]);
    // _NET_WM_STATE_ADD = 1; source indication 1 = a normal application.
    let event = ClientMessageEvent::new(32, window, state, [1, vert, horz, 1, 0]);
    let _ = conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    );
    let _ = conn.flush();
}
