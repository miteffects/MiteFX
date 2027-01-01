//! Items moved after ALIGN: the cut goes with them, by itself; what is new passes; what cannot be
//! followed is said.

mod common;

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::ThreadId;
use std::time::Duration;

use common::{FS, MICS, Rig, takes};
use mite_kit::dsp::{Transport, latency};
use mite_kit::editor::{AlignView, memory_host};
use mite_kit::follow::Piece;
use mite_kit::kit::{Items, Job, OnMain};
use mite_ui::{Modifiers, MouseButton, UiEvent, View};

const TOM: usize = 3;
/// Its lane on the Drums page.
const TOM_LANE: usize = 2;

/// A track whose items can be moved about: file `k` is its take.
struct Track {
    main: ThreadId,
    file: Vec<f32>,
    items: Mutex<Vec<Piece>>,
    edits: AtomicI32,
}

impl Track {
    /// What it plays of song samples `from..from + n`.
    fn sound(&self, from: i64, n: usize) -> Vec<f32> {
        let mut out = vec![0.0; n];
        let fs = f64::from(FS);
        for p in self.items.lock().unwrap().iter() {
            let at = (p.at * fs).round() as i64;
            for i in 0..(p.len * fs).round() as i64 {
                if let Some(o) = usize::try_from(at + i - from).ok().and_then(|k| out.get_mut(k)) {
                    *o += self.file.get((p.from * fs + i as f64 * p.rate).round() as usize).copied().unwrap_or(0.0);
                }
            }
        }
        out
    }
}

impl Items for Track {
    fn on_main(&self) -> bool {
        std::thread::current().id() == self.main
    }
    fn layout(&self) -> Option<Vec<Piece>> {
        assert!(self.on_main());
        Some(self.items.lock().unwrap().clone())
    }
    fn edits(&self) -> Option<i32> {
        Some(self.edits.load(Ordering::Relaxed))
    }
    fn span(&self, _: u32) -> Option<(f64, f64)> {
        let i = self.items.lock().unwrap();
        Some((i.first()?.at, i.iter().map(|p| p.at + p.len).fold(0.0, f64::max)))
    }
    fn read(&self, from: i64, _: u32, n: usize, _: Duration) -> Option<Vec<f32>> {
        Some(self.sound(from, n.min(100_000)))
    }
    fn close(&self) {}
}

struct Song {
    rig: Rig,
    tracks: Vec<Arc<Track>>,
}

impl Song {
    /// The made-up kit, 24 s of it from 2 s into the song, one item a track, aligned.
    fn new() -> Self {
        let rig = Rig::new(&MICS.iter().map(|m| m.0).collect::<Vec<_>>());
        let (tx, rx) = mpsc::channel::<Job>();
        let main = std::thread::spawn(move || rx.iter().for_each(|job| job()));
        let on_main: OnMain = Arc::new(move |job| drop(tx.send(job)));
        let tracks: Vec<Arc<Track>> = takes(24.0).into_iter().enumerate().map(|(k, file)| Arc::new(Track { main: main.thread().id(), file, items: Mutex::new(vec![Piece { id: 100 + k as u64, file: k as u64, at: 2.0, len: 24.0, from: 0.0, rate: 1.0 }]), edits: AtomicI32::new(0) })).collect();
        for (m, t) in rig.members.iter().zip(&tracks) {
            m.set_host(Some(t.clone()), Some(on_main.clone()));
        }
        rig.kit.align(&rig.members[0]);
        rig.wait();
        Self { rig, tracks }
    }

    /// An edit of tracks `which`; nobody tells the plugin.
    fn edit(&self, which: &[usize], change: impl Fn(&mut Vec<Piece>)) {
        for k in which {
            change(&mut self.tracks[*k].items.lock().unwrap());
        }
        self.tracks.iter().for_each(|t| { t.edits.fetch_add(1, Ordering::Relaxed); });
        std::thread::sleep(Duration::from_millis(600));
    }

    /// The tom's track over the first `seconds` of the song, cut and whole.
    fn play(&mut self, seconds: f64) -> [Vec<f32>; 2] {
        let x = self.tracks[TOM].sound(0, (seconds * f64::from(FS)) as usize);
        let late = latency(FS);
        let [whole, cut] = [false, true].map(|on| {
            self.rig.members[TOM].set(|m| m.cut.on = on);
            let mut out = x.clone();
            out.resize(x.len() + late, 0.0);
            let e = &mut self.rig.engines[TOM];
            e.reset();
            e.process(&mut [&mut vec![0.0; 4800]], Transport { playing: false, pos: None }, false, false);
            e.reset();
            for (k, b) in out.chunks_mut(500).enumerate() {
                e.process(&mut [b], Transport { playing: true, pos: Some(500 * k as i64) }, false, false);
            }
            out.split_off(late)
        });
        [cut, whole]
    }

    /// Every hit at `hits` (s into the song) sounds whole, and the bleed before it is gone.
    fn check(&mut self, seconds: f64, hits: &[f64], rate: f64) {
        let shift = f64::from(self.rig.members[TOM].mic().shift_ms) * 1e-3;
        let [cut, whole] = self.play(seconds);
        let level = |x: &[f32], a: f64, b: f64| x[((a + shift) * f64::from(FS)) as usize..((b + shift) * f64::from(FS)) as usize].iter().map(|v| v * v).sum::<f32>().sqrt();
        for h in hits {
            let (a, b) = (level(&cut, h + 0.001, h + 0.06 / rate), level(&whole, h + 0.001, h + 0.06 / rate));
            assert!(b > 0.1 && (a / b - 1.0).abs() < 0.01, "the hit at {h}: {a} of {b}");
            let (a, b) = (level(&cut, h - 0.7 / rate, h - 0.02), level(&whole, h - 0.7 / rate, h - 0.02));
            assert!(a < 0.01 * b, "bleed before {h}: {a} of {b}");
        }
    }
}

const ALL: [usize; 7] = [0, 1, 2, 3, 4, 5, 6];

/// The tom is struck 1.35 s into the take and every 2 s on.
fn split(at: f64, later: f64) -> impl Fn(&mut Vec<Piece>) {
    move |v| {
        let p = v[0];
        let left = at - p.at;
        v[0].len = left;
        v.push(Piece { id: p.id + 1000, at: at + later, len: p.len - left, from: p.from + left, ..p });
    }
}

#[test]
fn the_cut_goes_where_the_items_go() {
    let mut s = Song::new();
    s.check(12.0, &[5.35, 7.35, 9.35], 1.0);
    // Split at 12 s, the rest 1.37 s later: hits at 11.35, then 13.35 + 1.37.
    s.edit(&ALL, split(12.0, 1.37));
    assert_eq!(s.rig.kit.asks(&s.rig.members[0]), None);
    s.check(24.0, &[9.35, 11.35, 16.72, 18.72], 1.0);
    // Everything back: as it was.
    s.edit(&ALL, |v| { v.truncate(1); v[0].len = 24.0; });
    s.check(20.0, &[9.35, 11.35, 13.35, 15.35], 1.0);
}

#[test]
fn a_split_on_the_hit_and_in_its_ring_loses_nothing() {
    let mut s = Song::new();
    // Quantized: split right on the hit at 9.35, 80 ms earlier.
    s.edit(&ALL, |v| { split(9.35, 0.0)(v); v[1].at -= 0.08; v[0].len -= 0.08; });
    s.check(14.0, &[7.35, 9.27, 11.27], 1.0);
    // Split 40 ms into the hit at 7.35, the ring carried off to 40 s.
    let mut s = Song::new();
    s.edit(&ALL, |v| split(7.39, 32.61)(v));
    let shift = f64::from(s.rig.members[TOM].mic().shift_ms) * 1e-3;
    let [cut, whole] = s.play(42.0);
    let at = ((40.0 + shift) * f64::from(FS)) as usize;
    assert!(whole[at..at + 960].iter().any(|v| v.abs() > 0.05));
    assert!(cut[at..at + 960].iter().zip(&whole[at..at + 960]).all(|(a, b)| (a - b).abs() < 1e-5), "the ring sounds on");
}

#[test]
fn a_copy_and_another_rate_are_followed() {
    let mut s = Song::new();
    s.edit(&ALL, |v| {
        let p = v[0];
        v.push(Piece { id: p.id + 1, at: 30.0, len: 4.0, from: 4.0, ..p });
        v.push(Piece { id: p.id + 2, at: 40.0, len: 4.0, from: 4.0, rate: 1.25, ..p });
    });
    s.check(34.0, &[9.35, 31.35, 33.35], 1.0);
    s.check(44.0, &[40.0 + 1.35 / 1.25, 40.0 + 3.35 / 1.25], 1.25);
    assert_eq!(s.rig.kit.asks(&s.rig.members[0]), None);
}

#[test]
fn what_is_new_passes_and_is_said() {
    let mut s = Song::new();
    s.edit(&[TOM], |v| v.push(Piece { id: 9, file: 99, at: 30.0, len: 4.0, from: 3.0, rate: 1.0 }));
    let [cut, whole] = s.play(35.0);
    let (a, b) = (30 * FS as usize + 2000, 34 * FS as usize - 2000);
    assert!(cut[a..b].iter().zip(&whole[a..b]).all(|(a, b)| (a - b).abs() < 1e-6));
    assert!(s.rig.kit.asks(&s.rig.members[0]).is_some_and(|a| a.contains("new or changed")));
    s.check(20.0, &[9.35, 11.35], 1.0);
    // ALIGN knows it.
    s.rig.kit.align(&s.rig.members[0]);
    s.rig.wait();
    assert_eq!(s.rig.kit.asks(&s.rig.members[0]), None);
}

#[test]
fn a_mic_moved_alone_is_said() {
    let s = Song::new();
    s.edit(&[2], |v| v[0].at += 0.002);
    assert!(s.rig.kit.asks(&s.rig.members[0]).is_some_and(|a| a.starts_with("SNARE TOP moved")));
    let was = s.rig.members[2].mic();
    assert!((was.shift_ms - 2.8).abs() < 0.08, "nothing is aligned by itself");
    s.edit(&[2], |v| v[0].at -= 0.002);
    assert_eq!(s.rig.kit.asks(&s.rig.members[0]), None);
    // The reference alone: it is the one.
    s.edit(&[4], |v| v[0].at += 0.002);
    assert!(s.rig.kit.asks(&s.rig.members[0]).is_some_and(|a| a.starts_with("OH C moved")));
    s.rig.kit.align(&s.rig.members[0]);
    s.rig.wait();
    assert_eq!(s.rig.kit.asks(&s.rig.members[0]), None);
}

#[test]
fn a_hit_left_out_by_hand_stays_so_moved_aligned_and_saved() {
    let s = Song::new();
    let tom = &s.rig.members[TOM];
    let mut v = AlignView::new(s.rig.members[0].clone());
    let (host, mods) = (memory_host(), Modifiers::default());
    let mut click = |v: &mut AlignView, pos: mite_ui::kurbo::Point| {
        v.event(&UiEvent::PointerDown { pos, button: MouseButton::Left, mods }, &host);
        v.event(&UiEvent::PointerUp { pos, button: MouseButton::Left, mods }, &host);
    };
    click(&mut v, (258.0, 24.0).into());
    s.edit(&ALL, split(12.0, 1.37));
    v.tick(&memory_host());
    click(&mut v, (258.0, 24.0).into());
    // The mark is where the hit is now, and a click there turns it over.
    let k = v.drums.hit_times(TOM_LANE).iter().position(|t| (t - 16.72).abs() < 0.012).expect("the moved hit");
    let p = v.drums.mark_point(TOM_LANE, k);
    click(&mut v, p);
    let left_out = |at: f64| tom.mic().cut.hits.iter().any(|h| h.hand == Some(false) && (h.at - at).abs() < 0.012);
    assert!(left_out(15.35), "{:?}", tom.mic().cut.hits);
    // Saved and loaded with the items where they are now.
    let other = Rig::new(&["RACK 1"]);
    other.members[0].load(&tom.save());
    assert_eq!(other.members[0].mic(), tom.mic());
    // The next ALIGN finds it there.
    s.rig.kit.align(&s.rig.members[0]);
    s.rig.wait();
    assert!(left_out(16.72), "{:?}", tom.mic().cut.hits);
}
