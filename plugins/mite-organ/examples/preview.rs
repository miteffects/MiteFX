//! Opens the Mite Organ editor in a standalone window with the real engine playing a tune in
//! real time (the engine follows the editor's parameters), for interactive testing
//! and frame-time measurement.
//!
//!     MITE_UI_TRACE=1 cargo run --release -p mite_organ --example preview

#[path = "common/tune.rs"]
mod tune;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mite_organ::dsp::OrganEngine;
use mite_organ::editor::{memory_host, output, settings, speaker, OrganView, ACCENT};
use mite_organ::OrganShared;
use mite_ui::{run_standalone, ParamHost, ThemeKind, WindowOptions};

fn main() -> Result<(), String> {
    let host = Arc::new(Mutex::new(memory_host()));
    let shared = Arc::new(OrganShared::new());
    let audio = shared.clone();
    let params = host.clone();
    let _audio = std::thread::Builder::new().name("fake-audio".into()).spawn(move || {
        let notes = tune::tune();
        let mut engine = OrganEngine::new(48_000.0);
        let start = Instant::now();
        let (mut blocks, mut next) = (0u64, 0usize);
        loop {
            let (s, cabinet, out) = {
                let h = params.lock().expect("host");
                (settings(&*h), speaker(&*h), output(&*h))
            };
            // The tune, round and round (8 s).
            let now = blocks as f64 * 512.0 / 48_000.0 % 8.0;
            if now < 512.0 / 48_000.0 {
                next = 0;
            }
            while let Some(&(_, part, n, on)) = notes.get(next).filter(|e| e.0 <= now) {
                if on { engine.note_on(part, n, 0.8) } else { engine.note_off(part, n) }
                next += 1;
            }
            let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
            engine.follow_pointer(&audio);
            engine.process(&mut [&mut l, &mut r], 0..512, &s, &cabinet, &out, &audio);
            engine.publish(&audio);
            blocks += 1;
            let due = start + Duration::from_secs_f64(blocks as f64 * 512.0 / 48_000.0);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }
    });
    let view = OrganView::new(shared);
    let options = WindowOptions {
        title: "Mite Organ — preview".into(),
        logical_size: (1280.0, 760.0),
        fallback_scale: None,
        theme: ThemeKind::Dark,
        accent: ACCENT,
        on_resize: None,
        host_resize: None,
    };
    run_standalone(options, Box::new(view), Box::new(SharedHost(host))).map_err(|e| format!("{e:?}"))
}

/// The stand-in host, shared with the fake audio thread.
struct SharedHost(Arc<Mutex<mite_ui::MemoryParamHost>>);

impl SharedHost {
    fn host(&self) -> std::sync::MutexGuard<'_, mite_ui::MemoryParamHost> {
        self.0.lock().expect("host")
    }
}

impl ParamHost for SharedHost {
    fn normalized(&self, id: &str) -> f32 {
        self.host().normalized(id)
    }
    fn plain(&self, id: &str, normalized: f32) -> f32 {
        self.host().plain(id, normalized)
    }
    fn normalize(&self, id: &str, plain: f32) -> f32 {
        self.host().normalize(id, plain)
    }
    fn default_normalized(&self, id: &str) -> f32 {
        self.host().default_normalized(id)
    }
    fn begin_gesture(&self, id: &str) {
        self.host().begin_gesture(id);
    }
    fn set_normalized(&self, id: &str, value: f32) {
        self.host().set_normalized(id, value);
    }
    fn end_gesture(&self, id: &str) {
        self.host().end_gesture(id);
    }
}
