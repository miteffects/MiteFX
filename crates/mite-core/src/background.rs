//! Threads nobody waits for: a download, a file dialog, a worker that ends by itself once what it
//! works for is gone.
//!
//! A host may unload a plugin at any moment (every scan does, right after creating it), and on
//! Windows unloading really takes the code away: a thread still running in it brings the host
//! down. (Mite Tape did, on a scan, 2026-12-19 to 28; Linux and macOS keep a Rust library in memory
//! and never showed it.) So such a thread starts here, and the library stays loaded from then on.
//! A thread that is joined when its owner goes does not need this.

/// Runs `f` on a thread of its own named `name`, without waiting for it. Whether it started.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    keep_loaded();
    std::thread::Builder::new().name(name.to_owned()).spawn(f).is_ok()
}

#[cfg(windows)]
fn keep_loaded() {
    use std::ffi::c_void;
    use std::sync::Once;

    const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 1;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 4;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
    }

    static PINNED: Once = Once::new();
    PINNED.call_once(|| {
        let mut module = std::ptr::null_mut();
        // SAFETY: with FROM_ADDRESS the second argument is any address inside the module meant,
        // here this function's; `module` outlives the call.
        unsafe {
            GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, keep_loaded as fn() as *const c_void, &mut module);
        }
    });
}

#[cfg(not(windows))]
fn keep_loaded() {}

#[cfg(test)]
mod tests {
    #[test]
    fn it_runs_under_its_name() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(super::spawn("mite-test", move || {
            let _ = tx.send(std::thread::current().name().map(str::to_owned));
        }));
        assert_eq!(rx.recv().unwrap().as_deref(), Some("mite-test"));
    }
}
