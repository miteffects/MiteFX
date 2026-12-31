//! Long buffers straight from the system: they take no memory until they are written, page by
//! page, and all of it goes back when they go.
//!
//! An ordinary allocation promises neither. The allocator clears a reused block by writing it, and
//! what a worker thread frees stays with that thread: a hundred instances with a worker each kept
//! megabytes apiece that nobody used (2026-12-31). For big buffers: each is a mapping of its own.

use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use memmap2::{MmapMut, MmapRaw};

use crate::AtomicF32;

mod plain {
    /// # Safety
    /// All zero bytes are a value of the type, it needs no drop, and a page is aligned enough.
    pub unsafe trait Plain {}
    // SAFETY: a number, and an `AtomicU32` in memory.
    unsafe impl Plain for f32 {}
    // SAFETY: as above.
    unsafe impl Plain for f64 {}
    // SAFETY: as above.
    unsafe impl Plain for crate::AtomicF32 {}
}

/// `len` values, zero at first. Making one is a system call: not for the audio thread.
pub struct Pages<T: plain::Plain> {
    map: Option<MmapRaw>,
    len: usize,
    of: PhantomData<T>,
}

impl<T: plain::Plain> Pages<T> {
    pub fn zeros(len: usize) -> Self {
        let layout = std::alloc::Layout::array::<T>(len).expect("a buffer larger than the address space");
        let map = (layout.size() > 0).then(|| {
            let map = MmapMut::map_anon(layout.size()).unwrap_or_else(|_| std::alloc::handle_alloc_error(layout));
            // Linux would hand out 2 MB at the first touch, as neighbouring buffers add up to that.
            #[cfg(target_os = "linux")]
            let _ = map.advise(memmap2::Advice::NoHugePage);
            map.into()
        });
        Self { map, len, of: PhantomData }
    }

    fn start(&self) -> *mut T {
        self.map.as_ref().map_or(std::ptr::NonNull::dangling().as_ptr(), |m| m.as_mut_ptr().cast())
    }
}

impl<T: plain::Plain> Deref for Pages<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        // SAFETY: the map holds `len` values (`Plain`: zeros are values) and lives as long as
        // `self`; it is written only through `&mut self`, or atomically.
        unsafe { std::slice::from_raw_parts(self.start(), self.len) }
    }
}

impl<T: plain::Plain> DerefMut for Pages<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: as above, and `&mut self` is the only way in.
        unsafe { std::slice::from_raw_parts_mut(self.start(), self.len) }
    }
}

impl From<&[f32]> for Pages<f32> {
    fn from(x: &[f32]) -> Self {
        let mut out = Self::zeros(x.len());
        out.copy_from_slice(x);
        out
    }
}

impl Clone for Pages<f32> {
    fn clone(&self) -> Self {
        (&**self).into()
    }
}

const _: () = assert!(size_of::<AtomicF32>() == size_of::<f32>());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_zeros_and_keep_what_is_written() {
        for n in [0, 1, 1023, 200_000] {
            let mut a = Pages::<f32>::zeros(n);
            assert!(a.len() == n && a.iter().all(|v| *v == 0.0));
            a.iter_mut().enumerate().for_each(|(i, v)| *v = i as f32);
            let b = a.clone();
            drop(a);
            assert!(b.iter().enumerate().all(|(i, v)| *v == i as f32));
        }
        let ring = std::sync::Arc::new(Pages::<AtomicF32>::zeros(5000));
        let other = ring.clone();
        std::thread::spawn(move || other[4999].store(0.5)).join().unwrap();
        assert_eq!((ring[4999].load(), ring[0].load()), (0.5, 0.0));
    }
}
