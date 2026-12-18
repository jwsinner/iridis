//! Counting global allocator and allocation assertions, for test builds (tickets.md §3.4:
//! steady-state hot operations allocate nothing, asserted by tests).
//!
//! Enable the `counting-alloc` feature from a **dev-dependency** and install the allocator in
//! the test binary:
//!
//! ```toml
//! [dev-dependencies]
//! ide-perf = { path = "../ide-perf", features = ["counting-alloc"] }
//! ```
//!
//! ```
//! // tests/allocs.rs (an integration test is its own binary, so this affects only it)
//! #[global_allocator]
//! static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();
//!
//! # fn main() {
//! let mut buf = Vec::with_capacity(64);
//! // Steady state: the buffer is warm, so pushing within capacity allocates nothing.
//! ide_perf::assert_allocs!(0, || buf.extend_from_slice(b"hello"));
//! // An upper bound instead of an exact count:
//! let v = ide_perf::assert_allocs!(<= 1, || vec![1u8; 16]);
//! # drop(v);
//! # }
//! ```
//!
//! Counting is **per thread** and only while a [`measure`] (or assertion) runs on that
//! thread, so tests running in parallel don't see each other's allocations. Allocations made
//! by other threads the closure spawns or wakes are not counted. A `realloc` counts as an
//! allocation, because it is one in cost terms. If the counting allocator is not installed,
//! [`measure`] panics instead of reporting a misleading zero.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;

/// Allocation counts for one measured closure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocStats {
    /// `alloc` and `alloc_zeroed` calls.
    pub allocs: u64,
    /// `realloc` calls.
    pub reallocs: u64,
    /// `dealloc` calls.
    pub deallocs: u64,
    /// Bytes requested by `alloc`, `alloc_zeroed` and `realloc` (new sizes).
    pub bytes: u64,
}

impl AllocStats {
    /// Heap operations that obtain memory: `allocs + reallocs`. This is what the assertions
    /// compare.
    pub const fn total(&self) -> u64 {
        self.allocs + self.reallocs
    }
}

struct Counters {
    active: Cell<bool>,
    allocs: Cell<u64>,
    reallocs: Cell<u64>,
    deallocs: Cell<u64>,
    bytes: Cell<u64>,
}

thread_local! {
    // `const` initialisation with no destructor: accessing it never allocates, so it is safe
    // to touch from inside the allocator.
    static COUNTERS: Counters = const {
        Counters {
            active: Cell::new(false),
            allocs: Cell::new(0),
            reallocs: Cell::new(0),
            deallocs: Cell::new(0),
            bytes: Cell::new(0),
        }
    };
}

#[inline]
fn on_thread(f: impl FnOnce(&Counters)) {
    let _ = COUNTERS.try_with(|c| {
        if c.active.get() {
            f(c);
        }
    });
}

/// A global allocator that forwards to `A` (the system allocator by default) and counts
/// calls made on threads that are inside [`measure`].
///
/// Install it with `#[global_allocator]` in a test binary only. Outside a measurement it
/// costs one thread-local read per call.
#[derive(Debug, Default)]
pub struct CountingAlloc<A = System> {
    inner: A,
}

impl CountingAlloc<System> {
    /// Counting wrapper around [`System`].
    pub const fn system() -> Self {
        CountingAlloc { inner: System }
    }
}

impl<A> CountingAlloc<A> {
    /// Counting wrapper around `inner`.
    pub const fn new(inner: A) -> Self {
        CountingAlloc { inner }
    }
}

// SAFETY: every method forwards to `inner` with the caller's arguments unchanged; the
// counting touches only const-initialised thread-local `Cell`s and never allocates.
unsafe impl<A: GlobalAlloc> GlobalAlloc for CountingAlloc<A> {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        on_thread(|c| {
            c.allocs.set(c.allocs.get() + 1);
            c.bytes.set(c.bytes.get() + layout.size() as u64);
        });
        // SAFETY: forwarded unchanged (see the impl comment).
        unsafe { self.inner.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        on_thread(|c| {
            c.allocs.set(c.allocs.get() + 1);
            c.bytes.set(c.bytes.get() + layout.size() as u64);
        });
        // SAFETY: forwarded unchanged.
        unsafe { self.inner.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        on_thread(|c| c.deallocs.set(c.deallocs.get() + 1));
        // SAFETY: forwarded unchanged.
        unsafe { self.inner.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        on_thread(|c| {
            c.reallocs.set(c.reallocs.get() + 1);
            c.bytes.set(c.bytes.get() + new_size as u64);
        });
        // SAFETY: forwarded unchanged.
        unsafe { self.inner.realloc(ptr, layout, new_size) }
    }
}

/// Restores the enclosing measurement's state even if the closure panics.
struct Scope {
    saved: (bool, u64, u64, u64, u64),
    /// Whether the enclosing measurement also counts what this one saw.
    propagate: bool,
}

impl Scope {
    fn enter(propagate: bool) -> Scope {
        COUNTERS.with(|c| {
            let saved = (
                c.active.get(),
                c.allocs.get(),
                c.reallocs.get(),
                c.deallocs.get(),
                c.bytes.get(),
            );
            c.allocs.set(0);
            c.reallocs.set(0);
            c.deallocs.set(0);
            c.bytes.set(0);
            c.active.set(true);
            Scope { saved, propagate }
        })
    }

    fn stats() -> AllocStats {
        COUNTERS.with(|c| AllocStats {
            allocs: c.allocs.get(),
            reallocs: c.reallocs.get(),
            deallocs: c.deallocs.get(),
            bytes: c.bytes.get(),
        })
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let inner = if self.propagate {
            Scope::stats()
        } else {
            AllocStats::default()
        };
        let (active, allocs, reallocs, deallocs, bytes) = self.saved;
        // An enclosing measurement also sees what the inner one counted.
        let _ = COUNTERS.try_with(|c| {
            c.active.set(active);
            c.allocs.set(allocs + inner.allocs);
            c.reallocs.set(reallocs + inner.reallocs);
            c.deallocs.set(deallocs + inner.deallocs);
            c.bytes.set(bytes + inner.bytes);
        });
    }
}

#[track_caller]
fn check_installed() {
    let probe = {
        let _scope = Scope::enter(false);
        drop(black_box(Box::new(0u8)));
        Scope::stats()
    };
    assert!(
        probe.allocs == 1,
        "ide_perf::alloc: the counting allocator is not installed in this binary; add\n  \
         #[global_allocator]\n  static ALLOC: ide_perf::alloc::CountingAlloc = \
         ide_perf::alloc::CountingAlloc::system();"
    );
}

/// Runs `f` and returns its result with the allocations it made on this thread.
///
/// Panics if [`CountingAlloc`] is not the global allocator.
#[track_caller]
pub fn measure<R>(f: impl FnOnce() -> R) -> (R, AllocStats) {
    check_installed();
    let scope = Scope::enter(true);
    let r = f();
    let stats = Scope::stats();
    drop(scope);
    (r, stats)
}

/// Asserts that `f` performs exactly `expected` allocations ([`AllocStats::total`]); returns
/// its result. Prefer the [`assert_allocs!`](crate::assert_allocs) macro.
///
/// An exact count also fails when allocations go *down*, so the expectation is tightened in
/// the same change that improves it (the ratchet, applied to allocation counts).
#[track_caller]
pub fn assert_allocs_eq<R>(expected: u64, f: impl FnOnce() -> R) -> R {
    let (r, stats) = measure(f);
    assert!(
        stats.total() == expected,
        "expected {expected} allocation(s), measured {} ({stats:?}){}",
        stats.total(),
        if stats.total() < expected {
            "; fewer is good: lower the expectation"
        } else {
            ""
        }
    );
    r
}

/// Asserts that `f` performs at most `max` allocations; returns its result.
#[track_caller]
pub fn assert_allocs_at_most<R>(max: u64, f: impl FnOnce() -> R) -> R {
    let (r, stats) = measure(f);
    assert!(
        stats.total() <= max,
        "expected at most {max} allocation(s), measured {} ({stats:?})",
        stats.total()
    );
    r
}

/// Asserts the number of allocations a closure makes on the current thread, and evaluates to
/// the closure's result.
///
/// - `assert_allocs!(0, || work())`: exactly zero (the steady-state rule).
/// - `assert_allocs!(<= 3, || work())`: at most three.
///
/// Requires the `counting-alloc` feature and [`alloc::CountingAlloc`](crate::alloc::CountingAlloc)
/// installed as the global allocator; see the [`alloc`](crate::alloc) module.
#[macro_export]
macro_rules! assert_allocs {
    (<= $max:expr, $f:expr $(,)?) => {
        $crate::alloc::assert_allocs_at_most($max, $f)
    };
    ($n:expr, $f:expr $(,)?) => {
        $crate::alloc::assert_allocs_eq($n, $f)
    };
}
