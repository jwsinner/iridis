//! Expert's engine: one start at a time per cache folder, and its failures (ADR 1232).
//!
//! Every Expert start runs its `build_engine.exs` into
//! `filename:basedir(user_cache, "expert")/<version>/elixir-<v>-erts-<v>/` (compiling on
//! the first start, re-running `namespace` into `_build/prod_ns` on every start) and then
//! boots an engine node that loads from there. Two Experts doing that at once in one
//! folder race: one build reads files the other is rewriting ("could not read file stats
//! …/consolidated/Elixir.Enumerable.beam"), or its engine node fails to start, and that
//! project runs with no engine until Expert restarts.
//!
//! - [`EngineLock`]: an advisory lock in Expert's cache folder, held by one Iridis session
//!   from its Expert's spawn until the engine node has started (or failed, or
//!   [`HOLD_MAX`] passed). The operating system lets it go if Iridis dies.
//! - [`started`] and [`failure`] read Expert's progress and log messages for those two
//!   ends.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The lock file, in Expert's cache folder.
pub(crate) const LOCK_FILE: &str = "iridis-engine.lock";

/// How long a start may hold the lock: a first build on a slow machine takes a few
/// minutes; past this the next window goes ahead anyway.
pub(crate) const HOLD_MAX: Duration = Duration::from_secs(600);

/// How long a start waits for another one's lock before it goes ahead without it.
pub(crate) const WAIT_MAX: Duration = Duration::from_secs(600);

/// How often a waiting start tries the lock again.
pub(crate) const RETRY: Duration = Duration::from_millis(250);

/// Held while this session's Expert builds and starts its engine.
#[derive(Debug)]
pub(crate) struct EngineLock {
    _file: File,
}

impl EngineLock {
    /// Takes the lock in `dir` (created if missing). `Ok(None)` while another session holds
    /// it. Never waits.
    pub(crate) fn try_take(dir: &Path) -> std::io::Result<Option<EngineLock>> {
        std::fs::create_dir_all(dir)?;
        // std opens files close-on-exec: Expert and its children do not inherit the lock.
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(EngineLock { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}

/// Expert's cache folder as Erlang's `filename:basedir(user_cache, "expert")` names it in
/// Expert's environment (`lookup`: its variables). Linux and the other Unixes:
/// `$XDG_CACHE_HOME/expert`, else `~/.cache/expert`; macOS: `~/Library/Caches/expert`;
/// Windows: `%LOCALAPPDATA%\expert\Cache`.
pub(crate) fn cache_dir(lookup: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |k: &str| {
        lookup(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        Some(var("LOCALAPPDATA")?.join("expert").join("Cache"))
    } else if cfg!(target_os = "macos") {
        Some(var("HOME")?.join("Library/Caches/expert"))
    } else {
        Some(
            var("XDG_CACHE_HOME")
                .or_else(|| var("HOME").map(|h| h.join(".cache")))?
                .join("expert"),
        )
    }
}

/// A work-done progress that ends Expert's engine start: "[app] Starting engine node"
/// ending. Expert 0.2.6 ends it with "Engine node started" after a failed build too, so
/// this only says the start is over; [`failure`] says how it went.
pub(crate) fn started(title: &str) -> bool {
    title.contains("Starting engine node")
}

/// Expert's log lines (`window/logMessage`, its `.expert` log) that say the engine did
/// not build or start: the part to show.
pub(crate) fn failure(text: &str) -> Option<&str> {
    const MARKS: [&str; 4] = [
        "Engine build script exited",
        "Engine build failed for",
        "Build failed due to dependency errors",
        "Failed to start project node",
    ];
    let line = text.lines().find(|l| MARKS.iter().any(|m| l.contains(m)))?;
    Some(line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ide-lsp-engine-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn one_session_holds_the_engine_lock_at_a_time() {
        let dir = temp("one");
        let a = EngineLock::try_take(&dir).unwrap();
        assert!(a.is_some(), "the folder is created and locked");
        assert!(EngineLock::try_take(&dir).unwrap().is_none());
        drop(a);
        assert!(EngineLock::try_take(&dir).unwrap().is_some());
        // Another folder is another lock.
        let other = temp("other");
        let _b = EngineLock::try_take(&dir).unwrap().unwrap();
        assert!(EngineLock::try_take(&other).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn the_cache_folder_is_erlangs_user_cache() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        if cfg!(windows) {
            let got = cache_dir(&env(&[("LOCALAPPDATA", r"C:\Users\u\AppData\Local")]));
            assert_eq!(
                got,
                Some(PathBuf::from(r"C:\Users\u\AppData\Local\expert\Cache"))
            );
        } else if cfg!(target_os = "macos") {
            let got = cache_dir(&env(&[("HOME", "/Users/u"), ("XDG_CACHE_HOME", "/x")]));
            assert_eq!(got, Some(PathBuf::from("/Users/u/Library/Caches/expert")));
        } else {
            let got = cache_dir(&env(&[("HOME", "/home/u")]));
            assert_eq!(got, Some(PathBuf::from("/home/u/.cache/expert")));
            let got = cache_dir(&env(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "/x/c")]));
            assert_eq!(got, Some(PathBuf::from("/x/c/expert")));
            // A relative XDG_CACHE_HOME is ignored, as the XDG spec says.
            let got = cache_dir(&env(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "rel")]));
            assert_eq!(got, Some(PathBuf::from("/home/u/.cache/expert")));
        }
        assert_eq!(cache_dir(&env(&[])), None);
    }

    #[test]
    fn the_engine_start_ends_with_its_node_or_a_failure() {
        assert!(started("[my_app] Starting engine node"));
        assert!(!started("[my_app] Preparing engine"));
        assert!(!started("Building my_app"));
        let line = "12:26:30.240 instance_id=1A2A803B88E [error] Failed to start project \
                    node for my_app: {:shutdown, {:failed_to_start_child, …}}";
        assert_eq!(failure(line), Some(line));
        assert_eq!(
            failure("[my_app] Engine build script exited with status: 1\nmore"),
            Some("[my_app] Engine build script exited with status: 1")
        );
        assert_eq!(
            failure(
                "[my_app] Engine build failed for my_app::1.\nBuild script exited with status: 1"
            ),
            Some("[my_app] Engine build failed for my_app::1.")
        );
        assert!(failure("[my_app] Engine is ready").is_none());
        assert!(failure("Received request textDocument/definition before engine").is_none());
    }
}
