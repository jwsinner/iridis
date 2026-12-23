//! Handing freed memory back to the system after a folder open or a test run (ADR 0625).
//!
//! glibc keeps a separate arena per allocating thread, and returns pages from the middle of
//! an arena only when asked. A folder's open allocates its tree, index and caches on
//! background threads and frees the previous folder's, so each Refresh Project or folder
//! switch left ~16 MiB of free but resident pages (F-03a's soak: 523 MiB/h of RSS; the live
//! heap stayed flat, and with one arena RSS plateaued). `malloc_trim(0)` gives every arena's
//! free pages back (`MADV_DONTNEED`). It runs [`DELAY`] after a folder's first index and
//! after each test run, on a background thread (3–6 ms), at most once per delay.
//! The call is glibc-specific. macOS's and Windows' allocators release free pages by
//! their own policies (not measured by F-03a): a no-op there.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::App;

/// How long after the work that freed memory to give pages back: by then the rest of it
/// (for an open: Git status, test discovery, the previous folder's teardown) has freed what
/// it will. Trimming as soon as the index was in measured the same on phoenix (ADR 0625);
/// the delay covers a larger project, and folds a burst of triggers into one call.
pub const DELAY: Duration = Duration::from_secs(15);

/// A release is scheduled.
static SCHEDULED: AtomicBool = AtomicBool::new(false);

/// Gives the free pages back [`DELAY`] from now, on a background thread; a call while one
/// is scheduled is folded into it. Nothing to do off glibc.
pub fn release_soon(cx: &App) {
    if !cfg!(all(target_os = "linux", target_env = "gnu")) || SCHEDULED.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let ex = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            ex.timer(DELAY).await;
            SCHEDULED.store(false, Ordering::Release);
            release_free();
        })
        .detach();
}

/// Returns the allocator's free pages to the system (blocking; call off the UI thread).
fn release_free() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let t = std::time::Instant::now();
        // SAFETY: malloc_trim takes a size and only works on the allocator's free lists.
        let released = unsafe { libc::malloc_trim(0) };
        log::info!(
            "memory: freed pages returned to the system ({} in {:.1} ms)",
            if released == 1 { "some" } else { "none" },
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}
