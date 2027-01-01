//! REAPER's main thread without a window open: its timer, which runs some thirty times a second.
//! (A VST3 plugin on Linux is otherwise called there only while its editor is open.)

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, MutexGuard};

pub(crate) type Register = unsafe extern "C" fn(*const c_char, *mut c_void) -> c_int;
type Job = Box<dyn FnOnce() + Send>;

struct Loop {
    /// The instances that need it, a number each. The timer runs while there is one: it must be
    /// gone before this library is.
    users: Vec<usize>,
    register: Option<Register>,
    jobs: VecDeque<Job>,
}

static LOOP: Mutex<Loop> = Mutex::new(Loop { users: Vec::new(), register: None, jobs: VecDeque::new() });

fn the_loop() -> MutexGuard<'static, Loop> {
    LOOP.lock().unwrap_or_else(|e| e.into_inner())
}

extern "C" fn tick() {
    // (Those there now: a job may ask for another.)
    let n = the_loop().jobs.len();
    for _ in 0..n {
        let job = the_loop().jobs.pop_front();
        if let Some(job) = job {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        }
    }
}

/// On the main thread. Whether the timer runs.
pub(crate) fn join(user: usize, register: Option<Register>) -> bool {
    let mut l = the_loop();
    if l.register.is_none() {
        let Some(f) = register else { return false };
        // SAFETY: REAPER's own function, on the main thread; taken back in `leave`.
        if unsafe { f(c"timer".as_ptr(), tick as *mut c_void) } == 0 {
            return false;
        }
        l.register = Some(f);
    }
    if !l.users.contains(&user) {
        l.users.push(user);
    }
    true
}

/// The instance goes. On the main thread.
pub fn leave(user: usize) {
    let mut l = the_loop();
    l.users.retain(|u| *u != user);
    if l.users.is_empty() {
        if let Some(f) = l.register.take() {
            // SAFETY: as in `join`.
            unsafe { f(c"-timer".as_ptr(), tick as *mut c_void) };
        }
        let jobs = std::mem::take(&mut l.jobs);
        drop(l);
        drop(jobs);
    }
}

/// Runs `job` on the main thread soon; gives it back where the timer does not run.
pub fn post(job: Job) -> Result<(), Job> {
    let mut l = the_loop();
    if l.register.is_none() {
        return Err(job);
    }
    l.jobs.push_back(job);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};

    static THERE: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" fn host(name: *const c_char, _: *mut c_void) -> c_int {
        // SAFETY: a literal of the callers above.
        let name = unsafe { std::ffi::CStr::from_ptr(name) };
        THERE.fetch_add(if name == c"timer" { 1 } else { -1 }, Ordering::SeqCst);
        1
    }

    #[test]
    fn the_timer_runs_while_somebody_needs_it() {
        assert!(!join(1, None) && post(Box::new(|| {})).is_err());
        assert!(join(1, Some(host)) && join(2, Some(host)) && join(2, Some(host)));
        assert_eq!(THERE.load(Ordering::SeqCst), 1);
        static RAN: AtomicI32 = AtomicI32::new(0);
        // One that fails does not take the next with it, and one may ask for another.
        assert!(post(Box::new(|| panic!("a job that fails"))).is_ok());
        assert!(post(Box::new(|| { RAN.fetch_add(1, Ordering::SeqCst); let _ = post(Box::new(|| { RAN.fetch_add(10, Ordering::SeqCst); })); })).is_ok());
        tick();
        assert_eq!(RAN.load(Ordering::SeqCst), 1);
        tick();
        assert_eq!(RAN.load(Ordering::SeqCst), 11);
        leave(1);
        assert_eq!(THERE.load(Ordering::SeqCst), 1);
        leave(2);
        assert_eq!(THERE.load(Ordering::SeqCst), 0, "gone before the library is");
        assert!(post(Box::new(|| {})).is_err());
    }
}
