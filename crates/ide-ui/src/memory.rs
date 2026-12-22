//! Handing freed memory back to the system after a folder's open settles (ADR 0625).
//!
//! glibc keeps a separate arena per allocating thread, and returns pages from the middle of
//! an arena only when asked. A folder's open allocates its tree, index and caches on
//! background threads and frees the previous folder's, so each Refresh Project or folder
//! switch left ~16 MiB of free but resident pages (F-03a's soak: 523 MiB/h of RSS; the live
//! heap stayed flat, and with one arena RSS plateaued). `malloc_trim(0)` gives every arena's
//! free pages back (`MADV_DONTNEED`); it runs once per open, [`AFTER_OPEN`] after the
//! folder's first index, on a background thread (about 3 ms).
//! The call is glibc-specific. macOS's and Windows' allocators release free pages by
//! their own policies (not measured by F-03a): a no-op there.

/// How long after a folder's first index to give pages back: by then the open's other work
/// (Git status, test discovery, the previous folder's teardown) has freed what it will.
/// Trimming as soon as the index was in measured the same on phoenix (ADR 0625); the delay
/// covers a larger project whose discovery takes longer.
pub const AFTER_OPEN: std::time::Duration = std::time::Duration::from_secs(15);

/// Returns the allocator's free pages to the system (blocking; call off the UI thread).
pub fn release_free() {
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
