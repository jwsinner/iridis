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
//!
//! [`limit_arenas`] caps glibc's arenas at [`ARENA_MAX`] before any thread starts (ADR
//! 1061). By default glibc allows 8 per core (128 on a 16-thread machine), and ~75
//! threads, Mesa's and the executor's included, came to use 103 of them. A thread keeps the arena it first
//! allocated from, so each one held its own free and part-used pages: anonymous memory grew
//! 37–97 MiB/h over a 2-hour soak while the live heap stayed flat, and `malloc_trim` only
//! returns whole free pages.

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

/// glibc arenas Iridis allocates from: the main arena and one more, shared by every
/// thread (ADR 1061). Per-thread caches (tcache) serve most small blocks without the
/// arena's lock; 2 and 4 measured the same on `edit.input`, idle memory and a cold index of
/// phoenix-with-deps, and only 2 kept a 40-minute soak's anonymous memory flat.
pub const ARENA_MAX: i32 = 2;

/// Caps glibc's malloc arenas at [`ARENA_MAX`]; `true` if it did. Call first in `main`,
/// before any thread exists: a thread binds to an arena at its first allocation. A limit
/// the user set in the environment (`MALLOC_ARENA_MAX`, or `glibc.malloc.arena_max` in
/// `GLIBC_TUNABLES`) wins. Nothing to do off glibc.
pub fn limit_arenas() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        if user_set_arenas(
            std::env::var_os("MALLOC_ARENA_MAX").is_some(),
            std::env::var("GLIBC_TUNABLES").ok().as_deref(),
        ) {
            return false;
        }
        // SAFETY: mallopt only sets one of malloc's parameters; no thread but this one
        // exists yet.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, ARENA_MAX) == 1 }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// Whether the environment already sets glibc's arena limit.
#[cfg_attr(not(all(target_os = "linux", target_env = "gnu")), allow(dead_code))]
fn user_set_arenas(malloc_arena_max: bool, tunables: Option<&str>) -> bool {
    malloc_arena_max
        || tunables.is_some_and(|t| {
            t.split(':')
                .any(|kv| kv.trim().starts_with("glibc.malloc.arena_max="))
        })
}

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

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::user_set_arenas;

    #[test]
    fn a_limit_in_the_environment_wins() {
        assert!(!user_set_arenas(false, None));
        assert!(user_set_arenas(true, None));
        assert!(user_set_arenas(false, Some("glibc.malloc.arena_max=8")));
        assert!(user_set_arenas(
            false,
            Some("glibc.mem.decorate_maps=1:glibc.malloc.arena_max=2")
        ));
        assert!(!user_set_arenas(false, Some("glibc.mem.decorate_maps=1")));
        assert!(!user_set_arenas(false, Some("glibc.malloc.arena_test=2")));
    }
}
