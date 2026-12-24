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

/// A start that shows no progress for this long lets the lock go (ADR 1260): no
/// `$/progress` from its Expert and, where the CPU time is known, its processes nearly idle.
/// A cold build is silent in between but busy.
pub(crate) const QUIET_MAX: Duration = Duration::from_secs(120);

/// How often a held lock's CPU time is sampled.
pub(crate) const CHECK_EVERY: Duration = Duration::from_secs(10);

/// The share of one core above which a start counts as working between two samples.
pub(crate) const BUSY_SHARE: f64 = 0.05;

/// After an engine start with no failure line, how long a failure line may still follow
/// before a failed engine counts as running again (ADR 1261): Expert logs "Failed to start
/// project node" just after the start's progress ends.
pub(crate) const SETTLE: Duration = Duration::from_secs(5);

/// The engine lock's times, shortened by the fake-server tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EngineTimes {
    /// [`HOLD_MAX`].
    pub hold_max: Duration,
    /// [`WAIT_MAX`].
    pub wait_max: Duration,
    /// [`RETRY`].
    pub retry: Duration,
    /// [`QUIET_MAX`].
    pub quiet_max: Duration,
    /// [`CHECK_EVERY`].
    pub check_every: Duration,
    /// [`SETTLE`].
    pub settle: Duration,
}

impl Default for EngineTimes {
    fn default() -> Self {
        Self {
            hold_max: HOLD_MAX,
            wait_max: WAIT_MAX,
            retry: RETRY,
            quiet_max: QUIET_MAX,
            check_every: CHECK_EVERY,
            settle: SETTLE,
        }
    }
}

/// Whether CPU time `from` → `to` over `over` is work rather than an idle Expert. A total
/// that fell is a tree whose worker ended between the samples (its time left the sum, and
/// its parent may not have reaped it, or is outside the tree): work, not idle (ADR 1281).
pub(crate) fn busy(from: Duration, to: Duration, over: Duration) -> bool {
    to < from || (to - from).as_secs_f64() >= over.as_secs_f64() * BUSY_SHARE
}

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
/// Expert's environment (`lookup`: its variables), with `cwd` its working folder (the
/// project root). Linux and the other Unixes: `$XDG_CACHE_HOME/expert`, else
/// `$HOME/.cache/expert`; macOS: `$HOME/Library/Caches/expert`; Windows:
/// `%LOCALAPPDATA%\expert\Cache` (`%APPDATA%` without it; `%HOME%\Local` without either).
/// Erlang takes a variable as it is, so a relative one is relative to Expert's working
/// folder, and so is the lock (ADR 1263); an empty one counts as unset.
pub(crate) fn cache_dir(lookup: &dyn Fn(&str) -> Option<OsString>, cwd: &Path) -> Option<PathBuf> {
    let var = |k: &str| {
        lookup(k)
            .filter(|v| !v.is_empty())
            .map(|v| cwd.join(PathBuf::from(v)))
    };
    if cfg!(windows) {
        let base = match var("APPDATA") {
            Some(roaming) => var("LOCALAPPDATA").unwrap_or(roaming),
            None => var("HOME")?.join("Local"),
        };
        Some(base.join("expert").join("Cache"))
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

    /// ADR 1281: a worker that ends between two samples takes its CPU time out of the sum of
    /// the live processes; a falling total is a tree that changed while it worked, not an
    /// idle Expert.
    #[test]
    fn a_falling_cpu_total_is_busy() {
        let s = Duration::from_secs;
        assert!(busy(s(10), s(9), s(10)), "a worker ended between samples");
        assert!(busy(s(10), s(11), s(10)));
        assert!(!busy(s(10), s(10), s(10)));
        assert!(!busy(s(10), Duration::from_millis(10_400), s(10)));
    }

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
            let cwd = Path::new(r"C:\p\app");
            const LOCAL: (&str, &str) = ("LOCALAPPDATA", r"C:\Users\u\AppData\Local");
            const ROAMING: (&str, &str) = ("APPDATA", r"C:\Users\u\AppData\Roaming");
            let got = cache_dir(&env(&[LOCAL, ROAMING]), cwd);
            assert_eq!(
                got,
                Some(PathBuf::from(r"C:\Users\u\AppData\Local\expert\Cache"))
            );
            // As Erlang: APPDATA without LOCALAPPDATA, HOME\Local without either.
            let got = cache_dir(&env(&[ROAMING]), cwd);
            assert_eq!(
                got,
                Some(PathBuf::from(r"C:\Users\u\AppData\Roaming\expert\Cache"))
            );
            let got = cache_dir(&env(&[("HOME", r"C:\Users\u")]), cwd);
            assert_eq!(got, Some(PathBuf::from(r"C:\Users\u\Local\expert\Cache")));
        } else if cfg!(target_os = "macos") {
            let cwd = Path::new("/p/app");
            let got = cache_dir(&env(&[("HOME", "/Users/u"), ("XDG_CACHE_HOME", "/x")]), cwd);
            assert_eq!(got, Some(PathBuf::from("/Users/u/Library/Caches/expert")));
        } else {
            let cwd = Path::new("/p/app");
            let got = cache_dir(&env(&[("HOME", "/home/u")]), cwd);
            assert_eq!(got, Some(PathBuf::from("/home/u/.cache/expert")));
            let got = cache_dir(
                &env(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "/x/c")]),
                cwd,
            );
            assert_eq!(got, Some(PathBuf::from("/x/c/expert")));
            // Hardening Y (ADR 1263): a relative XDG_CACHE_HOME is taken as it is, as
            // Erlang's `basedir` does (main ignored it and locked ~/.cache/expert, a folder
            // this Expert does not use): relative to Expert's working folder.
            let got = cache_dir(&env(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "rel")]), cwd);
            assert_eq!(got, Some(PathBuf::from("/p/app/rel/expert")));
            // An empty one is unset.
            let got = cache_dir(&env(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "")]), cwd);
            assert_eq!(got, Some(PathBuf::from("/home/u/.cache/expert")));
        }
        assert_eq!(cache_dir(&env(&[]), Path::new("/p")), None);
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
