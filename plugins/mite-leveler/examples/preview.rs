//! Opens the Mite Leveler editor in a standalone window, its track looping through the real engine
//! in real time (silently). `MITE_LEVELER_SNAP_FILE` as in the snapshot example.
//!
//!     MITE_UI_TRACE=1 cargo run --release -p mite_leveler --example preview

#[path = "common/doc.rs"]
mod doc;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mite_leveler::LevelerShared;
use mite_leveler::dsp::{LevelerEngine, Transport};
use mite_leveler::editor::{ACCENT, HEIGHT, LevelerView, WIDTH, memory_host};
use mite_ui::{ParamHost, ThemeKind, WindowOptions, run_standalone};

fn main() -> Result<(), String> {
    let host = Arc::new(Mutex::new(memory_host()));
    let (_doc, session) = doc::bound();
    let len = session.tracks()[0].regions.iter().map(|r| (r.song_s + r.len_s) * 48_000.0).fold(0.0, f64::max) as i64;
    let s = session.clone();
    let _audio = std::thread::Builder::new().name("fake-audio".into()).spawn(move || {
        let mut engine = LevelerEngine::new(48_000.0);
        let start = Instant::now();
        for block in 0..u64::MAX {
            let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
            engine.process(&mut [&mut l, &mut r], Transport { playing: true, pos: Some((block as i64 * 512) % len.max(1)) }, false, &s);
            let due = start + Duration::from_secs_f64((block + 1) as f64 * 512.0 / 48_000.0);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }
    });
    let options = WindowOptions { title: "Mite Leveler — preview".into(), logical_size: (WIDTH, HEIGHT), fallback_scale: None, theme: ThemeKind::Dark, accent: ACCENT, on_resize: None, host_resize: None };
    run_standalone(options, Box::new(LevelerView::new(Arc::new(LevelerShared { session }))), Box::new(SharedHost(host))).map_err(|e| format!("{e:?}"))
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
