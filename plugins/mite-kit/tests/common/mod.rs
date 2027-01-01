//! A made-up kit: struck drums, heard by close mics and, later, by the overheads.
#![allow(dead_code)]

use std::sync::{Arc, mpsc};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use mite_kit::dsp::{AlignEngine, Transport};
use mite_kit::kit::{Items, Job, Kit, Member, OnMain, Stage};

pub const FS: f32 = 48_000.0;
/// (name, shift the overheads call for in ms, flipped)
pub const MICS: [(&str, f32, bool); 7] = [("KICK IN", 3.4, false), ("KICK SUB", 2.2, true), ("SNARE TOP", 2.8, false), ("RACK 1", 2.2, true), ("OH C", 0.0, false), ("OH L", 0.0, false), ("Room", 0.0, false)];

fn drum(hz: f64, every: f64, at: f64, seconds: f64) -> Vec<f32> {
    let mut noise = 12345u32;
    (0..(seconds * f64::from(FS)) as usize).map(|i| {
        let t = i as f64 / f64::from(FS) - at;
        let t = if t < 0.0 { return 0.0 } else { t % every };
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let click = (f64::from(noise >> 8) / 8_388_608.0 - 1.0) * (-t * 400.0).exp();
        let tone = |f: f64| (std::f64::consts::TAU * f * t).sin();
        (0.5 * ((-t * 18.0).exp() * tone(hz) + 0.7 * (-t * 30.0).exp() * tone(hz * 2.7) + 0.5 * click)) as f32
    }).collect()
}

fn add(to: &mut [f32], x: &[f32], late_ms: f32, gain: f32) {
    let d = (late_ms * 1e-3 * FS).round() as usize;
    to.iter_mut().skip(d).zip(x).for_each(|(o, v)| *o += v * gain);
}

/// The mics' tracks, in [`MICS`]'s order.
pub fn takes(seconds: f64) -> Vec<Vec<f32>> {
    let d = [drum(55.0, 1.0, 0.1, seconds), drum(190.0, 1.0, 0.6, seconds), drum(110.0, 2.0, 1.35, seconds)];
    let from_oh = [3.4, 2.8, 2.2];
    MICS.iter().map(|(name, shift, inverted)| {
        let mut out = vec![0.0; d[0].len()];
        let own = match *name { "KICK IN" | "KICK SUB" => 0, "SNARE TOP" => 1, "RACK 1" => 2, _ => 3 };
        if own == 3 {
            let late = if *name == "Room" { 12.0 } else { 0.0 };
            (0..3).for_each(|k| add(&mut out, &d[k], from_oh[k] + late, 0.4));
        } else {
            add(&mut out, &d[own], from_oh[own] - shift, if *inverted { -1.0 } else { 1.0 });
            (0..3).filter(|k| *k != own).for_each(|k| add(&mut out, &d[k], 1.9, 0.08));
        }
        out
    }).collect()
}

/// A track of a project whose main thread is `main`: its sound from `at` on.
pub struct Track {
    pub main: ThreadId,
    pub at: i64,
    pub audio: Vec<f32>,
}

impl Items for Track {
    fn on_main(&self) -> bool {
        std::thread::current().id() == self.main
    }
    fn span(&self, rate: u32) -> Option<(f64, f64)> {
        assert!(self.on_main());
        (!self.audio.is_empty()).then(|| (self.at as f64 / f64::from(rate), (self.at + self.audio.len() as i64) as f64 / f64::from(rate)))
    }
    fn read(&self, from: i64, _: u32, n: usize, _: Duration) -> Option<Vec<f32>> {
        assert!(self.on_main());
        Some((0..n.min(50_000) as i64).map(|i| usize::try_from(from + i - self.at).ok().and_then(|k| self.audio.get(k)).copied().unwrap_or(0.0)).collect())
    }
    fn close(&self) {}
}

pub struct Rig {
    pub kit: &'static Kit,
    pub members: Vec<Arc<Member>>,
    pub engines: Vec<AlignEngine>,
}

impl Rig {
    pub fn new(names: &[&str]) -> Self {
        Self::at(names, FS)
    }

    pub fn at(names: &[&str], rate: f32) -> Self {
        let kit: &'static Kit = Box::leak(Box::default());
        let members: Vec<Arc<Member>> = names.iter().map(|n| {
            let m = Arc::new(Member::new(kit));
            kit.members.register(&m);
            m.set_name(n);
            m
        }).collect();
        let engines = members.iter().map(|m| AlignEngine::new(rate, m.clone())).collect();
        Self { kit, members, engines }
    }

    /// Mics on tracks of a project whose song has `takes` from sample `at` on (mic `k` trimmed by
    /// 4000 `k`), and its main thread (one that never comes round unless it `answers`).
    pub fn in_project(names: &[&str], takes: Vec<Vec<f32>>, rate: f32, at: i64, answers: bool) -> Self {
        let rig = Self::at(names, rate);
        let (tx, rx) = mpsc::channel::<Job>();
        let main = std::thread::spawn(move || rx.iter().for_each(|job| if answers { job() }));
        let on_main: OnMain = Arc::new(move |job| tx.send(job).expect("the main thread"));
        for (k, (m, audio)) in rig.members.iter().zip(takes).enumerate() {
            let cut = 4000 * k;
            m.set_host(Some(Arc::new(Track { main: main.thread().id(), at: at + cut as i64, audio: audio[cut..].to_vec() })), Some(on_main.clone()));
        }
        rig
    }

    /// ALIGN pressed in a project of made-up drums that start 2 s into the song.
    pub fn read(seconds: f64) -> Self {
        let names: Vec<&str> = MICS.iter().map(|m| m.0).collect();
        let rig = Self::in_project(&names, takes(seconds), FS, 96_000, true);
        rig.kit.align(&rig.members[0]);
        rig.wait();
        rig
    }

    /// Plays `takes` from song position `from`, in blocks that differ from track to track.
    pub fn play(&mut self, takes: &[Vec<f32>], from: i64) -> Vec<Vec<f32>> {
        self.engines.iter_mut().zip(takes).enumerate().map(|(k, (e, x))| {
            let mut out = x.clone();
            let mut at = 0;
            for (b, block) in out.chunks_mut(480 + 32 * k).enumerate() {
                // The worker hands the memory out as the song goes: let it keep up.
                if b % 100 == 99 {
                    std::thread::sleep(Duration::from_millis(35));
                }
                let n = block.len();
                e.process(&mut [block], Transport { playing: true, pos: Some(from + at) }, false, false);
                at += n as i64;
            }
            out
        }).collect()
    }

    pub fn stop(&mut self) {
        for e in &mut self.engines {
            e.process(&mut [&mut [0.0f32; 64]], Transport { playing: false, pos: Some(0) }, false, false);
        }
    }

    pub fn wait(&self) {
        let t = Instant::now();
        while self.kit.running() || self.kit.progress().stage != Stage::Idle {
            assert!(t.elapsed() < Duration::from_secs(30), "the run does not end: {:?}", self.kit.progress());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// ALIGN pressed, the song played and stopped.
    pub fn aligned(seconds: f64) -> Self {
        let names: Vec<&str> = MICS.iter().map(|m| m.0).collect();
        let mut rig = Self::new(&names);
        rig.kit.align(&rig.members[0]);
        // (The recorders are handed out by the worker.)
        std::thread::sleep(Duration::from_millis(100));
        rig.play(&takes(seconds), 96_000);
        rig.stop();
        rig.wait();
        rig
    }
}
