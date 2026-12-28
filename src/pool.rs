//! Memory for pictures is used again instead of being given back to Windows after every picture:
//! fetching 8 MB anew costs more time than filling it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

const MIN: usize = 512 * 1024;
const SLOTS: usize = 48;
/// At most this much is kept ready.
const LIMIT: usize = 400 * 1024 * 1024;

struct Kept {
    /// Address, size, alignment (0 = empty) – the oldest first.
    list: [(usize, usize, usize); SLOTS],
    n: usize,
    bytes: usize,
}

pub struct Pool {
    lock: AtomicBool,
    kept: UnsafeCell<Kept>,
}

// SAFETY: `kept` is only touched while `lock` is held.
unsafe impl Sync for Pool {}

impl Pool {
    pub const fn new() -> Pool {
        Pool { lock: AtomicBool::new(false), kept: UnsafeCell::new(Kept { list: [(0, 0, 0); SLOTS], n: 0, bytes: 0 }) }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Kept) -> T) -> T {
        while self.lock.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            std::hint::spin_loop();
        }
        // SAFETY: the lock is held; `f` neither allocates nor panics
        let r = f(unsafe { &mut *self.kept.get() });
        self.lock.store(false, Ordering::Release);
        r
    }

    fn take(&self, l: Layout) -> *mut u8 {
        self.with(|k| {
            for i in (0..k.n).rev() {
                if k.list[i].1 == l.size() && k.list[i].2 == l.align() {
                    let p = k.list[i].0;
                    k.list.copy_within(i + 1..k.n, i);
                    k.n -= 1;
                    k.bytes -= l.size();
                    return p as *mut u8;
                }
            }
            std::ptr::null_mut()
        })
    }
}

// SAFETY: memory comes from the system and is only handed out again for exactly the same layout.
unsafe impl GlobalAlloc for Pool {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.size() >= MIN {
            let p = self.take(l);
            if !p.is_null() {
                return p;
            }
        }
        System.alloc(l)
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        System.alloc_zeroed(l)
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        System.realloc(p, l, new)
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.size() < MIN || l.size() > LIMIT / 4 {
            return System.dealloc(p, l);
        }
        loop {
            // make room by giving back the oldest
            let old = self.with(|k| {
                if k.n < SLOTS && k.bytes + l.size() <= LIMIT {
                    k.list[k.n] = (p as usize, l.size(), l.align());
                    k.n += 1;
                    k.bytes += l.size();
                    return None;
                }
                let o = k.list[0];
                k.list.copy_within(1..k.n, 0);
                k.n -= 1;
                k.bytes -= o.1;
                Some(o)
            });
            let Some((q, size, align)) = old else { return };
            System.dealloc(q as *mut u8, Layout::from_size_align_unchecked(size, align));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn picture_memory_is_used_again() {
        // an odd size nobody else asks for
        let n = 3_333_333;
        let a = vec![1u8; n];
        let p = a.as_ptr() as usize;
        drop(a);
        let b = vec![2u8; n];
        assert_eq!(b.as_ptr() as usize, p);
        assert!(b.iter().all(|v| *v == 2));
        let c = vec![0u8; n];
        assert!(c.iter().all(|v| *v == 0));
        // many sizes and threads at once
        let t: Vec<_> = (0..8usize)
            .map(|k| {
                std::thread::spawn(move || {
                    for i in 0..200usize {
                        let v = vec![(k + 1) as u8; 600_000 + (i % 7) * 50_000];
                        assert!(v.iter().step_by(4096).all(|x| *x == (k + 1) as u8));
                    }
                })
            })
            .collect();
        for x in t {
            x.join().unwrap();
        }
    }
}
