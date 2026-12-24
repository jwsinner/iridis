//! Handing freed memory back to the system after a folder open or a test run (ADR 0625).
//!
//! glibc keeps a separate arena per allocating thread, and returns pages from the middle of
//! an arena only when asked. A folder's open allocates its tree, index and caches on
//! background threads and frees the previous folder's, so each Refresh Project or folder
//! switch left ~16 MiB of free but resident pages (F-03a's soak: 523 MiB/h of RSS; the live
//! heap stayed flat, and with one arena RSS plateaued). `malloc_trim(0)` gives every arena's
//! free pages back (`MADV_DONTNEED`). It runs on a background thread (3–6 ms) once
//! [`DELAY`] has passed with no new trigger (at most [`MAX_WAIT`] after the first): after a
//! folder's first index, after each test run, and after tabs close or files reload from
//! disk. Batch P's soak (ADR 1172) found ~130 MiB of free pages kept between test runs after
//! 30 files were opened and closed, a branch switch and bulk reloads.
//! The call is glibc-specific. macOS's and Windows' allocators release free pages by
//! their own policies (not measured by F-03a): a no-op there.
//!
//! [`limit_arenas`] caps glibc's arenas at [`ARENA_MAX`] before any thread starts (ADR
//! 1061). By default glibc allows 8 per core (128 on a 16-thread machine), and ~75
//! threads, Mesa's and the executor's included, came to use 103 of them. A thread keeps the arena it first
//! allocated from, so each one held its own free and part-used pages: anonymous memory grew
//! 37–97 MiB/h over a 2-hour soak while the live heap stayed flat, and `malloc_trim` only
//! returns whole free pages.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui_kit::App;

/// How long after the work that freed memory to give pages back: by then the rest of it
/// (for an open: Git status, test discovery, the previous folder's teardown) has freed what
/// it will. Trimming as soon as the index was in measured the same on phoenix (ADR 0625);
/// the delay covers a larger project, and folds a burst of triggers into one call.
pub const DELAY: Duration = Duration::from_secs(15);

/// The longest a release waits after its first trigger, however many follow: tabs closed
/// one after another every few seconds must not put it off for ever.
pub const MAX_WAIT: Duration = Duration::from_secs(60);

/// The scheduled release's first and last triggers (`None`: none scheduled).
static SCHEDULED: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);

/// When a release whose triggers came at `first` and `last` is due.
fn due(first: Instant, last: Instant) -> Instant {
    (last + DELAY).min(first + MAX_WAIT)
}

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

/// Gives the free pages back once [`DELAY`] has passed with no other call (at most
/// [`MAX_WAIT`] after the first), on a background thread; calls while one is scheduled are
/// folded into it. Nothing to do off glibc.
pub fn release_soon(cx: &App) {
    if !cfg!(all(target_os = "linux", target_env = "gnu")) {
        return;
    }
    let now = Instant::now();
    {
        let mut s = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, last)) = s.as_mut() {
            *last = now;
            return;
        }
        *s = Some((now, now));
    }
    let ex = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            loop {
                let wait = {
                    let mut s = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
                    let Some((first, last)) = *s else { return };
                    let wait = due(first, last).saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        *s = None;
                    }
                    wait
                };
                if wait.is_zero() {
                    break;
                }
                ex.timer(wait).await;
            }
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

    use std::time::{Duration, Instant};

    use super::{DELAY, MAX_WAIT, due, user_set_arenas};

    #[test]
    fn a_release_waits_for_quiet_but_not_for_ever() {
        let t0 = Instant::now();
        // One trigger: due DELAY later.
        assert_eq!(due(t0, t0), t0 + DELAY);
        // Another 10 s on: due DELAY after that one (tabs closed one by one fold in).
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(due(t0, t1), t1 + DELAY);
        // Triggers every few seconds put it off no further than MAX_WAIT.
        let t2 = t0 + Duration::from_secs(58);
        assert_eq!(due(t0, t2), t0 + MAX_WAIT);
    }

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
