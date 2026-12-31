//! A processor's own thread for heavy work, asleep until it is called.
//!
//! The workers (kernel designers, auto gain) used to look for work every 2 or 3 ms, some hundred
//! instances of them in a full project: tens of thousands of wake-ups a second for nothing, which
//! kept the processor from resting (2026-12-31). Now whoever leaves work rings the [`Bell`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

/// Wakes one [`Worker`]. Clones ring the same one.
#[derive(Clone, Default)]
pub struct Bell(Arc<Inner>);

#[derive(Default)]
struct Inner {
    rung: AtomicBool,
    /// The worker, once it runs.
    who: OnceLock<Thread>,
}

impl Bell {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call it after leaving the work. Lock- and allocation-free, and a system call only when the
    /// worker sleeps, so the audio thread may (it does when a setting asks for a design, not at
    /// every block).
    #[inline]
    pub fn ring(&self) {
        // Both sides swap the same flag, so one of them sees the other: either the worker finds it
        // rung and looks again, or this finds the worker's name, which it left before its swap.
        // Rung already: whoever did it wakes the worker, and it has yet to look.
        if !self.0.rung.swap(true, Ordering::AcqRel) {
            if let Some(t) = self.0.who.get() {
                t.unpark();
            }
        }
    }

    /// The worker: sleeps until rung (since the last time it slept). What was left before the
    /// ring is there to see after it.
    fn wait(&self) {
        while !self.0.rung.swap(false, Ordering::AcqRel) {
            std::thread::park();
        }
    }

    /// The same, but no longer than `most`; whether it was rung.
    fn wait_for(&self, most: Duration) -> bool {
        let start = Instant::now();
        while !self.0.rung.swap(false, Ordering::AcqRel) {
            let Some(left) = most.checked_sub(start.elapsed()).filter(|t| !t.is_zero()) else { return false };
            std::thread::park_timeout(left);
        }
        true
    }
}

/// Why a worker's turn comes ([`Worker::start_tidy`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Called,
    /// Nobody called for a while: time to let go of what only a busy worker needs.
    Quiet,
}

/// A thread that does a turn of work each time its [`Bell`] rings. It is joined when this goes.
pub struct Worker {
    bell: Bell,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts it: `begin` runs on the new thread and returns the turn, which does all the work
    /// there is. The first turn comes at once. One worker to a bell.
    pub fn start<T: FnMut()>(name: &str, bell: &Bell, begin: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::spawn(name, bell, None, move || {
            let mut turn = begin();
            move |_| turn()
        })
    }

    /// The same, with one more turn ([`Turn::Quiet`]) when nobody has called for `quiet` after
    /// the last; then it sleeps until it is called.
    pub fn start_tidy<T: FnMut(Turn)>(name: &str, bell: &Bell, quiet: Duration, begin: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::spawn(name, bell, Some(quiet), begin)
    }

    fn spawn<T: FnMut(Turn)>(name: &str, bell: &Bell, quiet: Option<Duration>, begin: impl FnOnce() -> T + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (bell, stop) = (bell.clone(), stop.clone());
            std::thread::Builder::new().name(name.into()).spawn(move || {
                let one = bell.0.who.set(std::thread::current()).is_ok();
                debug_assert!(one, "one worker to a bell");
                let mut turn = begin();
                while !stop.load(Ordering::Acquire) {
                    turn(Turn::Called);
                    if quiet.is_some_and(|q| !bell.wait_for(q)) {
                        turn(Turn::Quiet);
                        bell.wait();
                    } else if quiet.is_none() {
                        bell.wait();
                    }
                }
            })
        };
        Self { bell: bell.clone(), stop, thread: thread.ok() }
    }

    /// Whether the thread started (a system out of threads refuses).
    pub fn runs(&self) -> bool {
        self.thread.is_some()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.bell.ring();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{request_line, Handover};
    use std::sync::atomic::AtomicU64;

    /// Waits for `done`, a long time at most: a call that was missed would never come.
    fn soon(what: &str, done: impl Fn() -> bool) {
        let t = Instant::now();
        while !done() {
            assert!(t.elapsed() < Duration::from_secs(20), "{what}");
            std::hint::spin_loop();
        }
    }

    #[test]
    fn no_call_is_missed_however_the_two_meet() {
        // Rung at every point of the worker's turn, its way to sleep and its start.
        for round in 0..200u64 {
            let bell = Bell::new();
            let (left, seen) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
            let _worker = Worker::start("test", &bell, {
                let (left, seen) = (left.clone(), seen.clone());
                move || move || seen.store(left.load(Ordering::Relaxed), Ordering::Relaxed)
            });
            for v in 1..=500u64 {
                left.store(v, Ordering::Relaxed);
                bell.ring();
                (0..(v * 7 + round) % 90).for_each(|_| std::hint::spin_loop());
                if v % 3 == 0 {
                    soon("a call missed", || seen.load(Ordering::Relaxed) == v);
                }
            }
            soon("the last call missed", || seen.load(Ordering::Relaxed) == 500);
        }
    }

    #[test]
    fn it_sleeps_until_it_is_called_and_goes_at_once() {
        let bell = Bell::new();
        let turns = Arc::new(AtomicU64::new(0));
        let worker = Worker::start("test", &bell, {
            let turns = turns.clone();
            move || move || { turns.fetch_add(1, Ordering::Relaxed); }
        });
        soon("the first turn", || turns.load(Ordering::Relaxed) == 1);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(turns.load(Ordering::Relaxed), 1);
        bell.ring();
        soon("called", || turns.load(Ordering::Relaxed) == 2);
        let t = Instant::now();
        drop(worker);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn it_tidies_up_once_when_nobody_calls() {
        let bell = Bell::new();
        let turns = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
        let _worker = Worker::start_tidy("test", &bell, Duration::from_millis(60), {
            let turns = turns.clone();
            move || move |why| { turns[usize::from(why == Turn::Quiet)].fetch_add(1, Ordering::Relaxed); }
        });
        let quiet = |n| soon("tidying up", || turns[1].load(Ordering::Relaxed) == n);
        quiet(1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!([0, 1].map(|i: usize| turns[i].load(Ordering::Relaxed)), [1, 1], "once, then it sleeps");
        bell.ring();
        quiet(2);
        assert_eq!(turns[0].load(Ordering::Relaxed), 2);
    }

    #[test]
    fn many_come_and_go_without_one_hanging() {
        for _ in 0..500 {
            drop(Worker::start("test", &Bell::new(), || || {}));
        }
    }

    #[test]
    fn requests_and_kernels_given_back_call_it() {
        let bell = Bell::new();
        let h = Arc::new(Handover::<Arc<u32>>::calling(&bell));
        let (mut requests, mut reader) = request_line(0u32, &bell);
        let _worker = Worker::start("test", &bell, {
            let h = h.clone();
            move || move || {
                reader.serve(|v| h.send(Box::new(Arc::new(*v))));
                h.collect();
            }
        });
        for v in 1..=2000u32 {
            requests.write(v);
            let mut got = None;
            let t = Instant::now();
            while got.is_none() && t.elapsed() < Duration::from_secs(20) {
                got = h.take();
            }
            let got = got.expect("a request missed");
            assert_eq!(**got, v);
            let weak = Arc::downgrade(&got);
            assert!(h.retire(got).is_ok());
            soon("a value given back was not freed", || weak.strong_count() == 0);
        }
    }
}
