//! A stale `index.lock` (JB-18, ADR 1124).
//!
//! git takes `<git dir>/index.lock` for every change to the index and removes it when it
//! finishes, also on SIGTERM or Ctrl+C. A git killed with SIGKILL (the OOM killer, a crashed
//! terminal, a power cut) leaves it behind, and every later stage, commit or checkout fails
//! with "Unable to create '…/index.lock': File exists" until someone deletes it.
//!
//! Iridis says what the lock is and offers to remove it only when that is safe: no process
//! named `git` (or `git-*`, git's own helpers) runs anywhere on the machine, and the lock is
//! older than [`MIN_AGE`]. Anything else, or a process table that cannot be read, keeps the
//! lock: a running git would lose its change if its lock were taken away.
//!
//! The scan sees only this machine's processes, and only outside a sandbox. Where a git it
//! cannot see may use the repository (a network or FUSE drive, WSL, a dev container's VM,
//! Iridis in a Flatpak or a container: `ide_fs::unseen`), the lock is never removed by
//! Iridis; the message says why and names the file to delete once the user knows no git is
//! running there (ADR 1185).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::repo::{ErrorKind, GitError};

/// A lock younger than this is never called stale: a git that just started may not yet be
/// visible to a process-table scan, and a git that is about to finish would remove it.
pub const MIN_AGE: Duration = Duration::from_secs(5);

/// An `index.lock` that exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexLock {
    /// The lock file.
    pub path: PathBuf,
    /// Time since it was last written.
    pub age: Duration,
    /// Whether any `git` process runs on this machine (`None`: the process table could not
    /// be read).
    pub git_running: Option<bool>,
    /// Why a git this process cannot see may hold the lock (ADR 1185): then it is never
    /// removable here.
    pub unseen: Option<String>,
    /// Size and modification time when it was looked at (a removal re-checks them).
    stamp: (u64, Option<SystemTime>),
}

impl IndexLock {
    /// Whether removing it is safe: no git runs, none could run unseen, and it is older
    /// than [`MIN_AGE`].
    pub fn removable(&self) -> bool {
        self.unseen.is_none() && self.git_running == Some(false) && self.age >= MIN_AGE
    }

    /// The error a failed write reports while this lock exists, with git's own `message`.
    pub fn error(&self, message: &str) -> GitError {
        let mut unseen = String::new();
        let advice = if let Some(why) = &self.unseen {
            unseen.push_str("Iridis cannot tell whether a git is using it: ");
            unseen.push_str(why);
            unseen.push_str(
                ". It will not remove the lock. If you are sure no git is running there, \
                 delete the file yourself, then try again.",
            );
            unseen.as_str()
        } else if self.removable() {
            "No git process is running, so a git that was stopped before it finished left it \
             behind. Use Git: Remove Stale Index Lock, then try again."
        } else if self.git_running == Some(true) {
            "A git process is running (in a terminal or another program). Wait for it to \
             finish, then try again."
        } else {
            "It may belong to a git that is still running. Try again in a moment."
        };
        let mut m = String::from("The repository is locked: ");
        m.push_str(&self.path.to_string_lossy());
        m.push_str(" exists.\n");
        m.push_str(advice);
        m.push('\n');
        m.push_str(message.trim());
        GitError::with_kind(ErrorKind::IndexLocked, m)
    }
}

/// True for git and its helper programs (`git-remote-https`, `git-upload-pack`, ...).
fn is_git(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let n = n.strip_suffix(".exe").unwrap_or(&n);
    n == "git" || n.starts_with("git-")
}

/// Whether a git process runs, from the given process names.
fn any_git(names: &[String]) -> bool {
    names.iter().any(|n| is_git(n))
}

fn stamp(path: &Path) -> Option<((u64, Option<SystemTime>), Duration)> {
    let m = std::fs::symlink_metadata(path).ok()?;
    let modified = m.modified().ok();
    let age = modified
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .unwrap_or_default();
    Some(((m.len(), modified), age))
}

/// The lock of the repository whose (per-worktree) git directory is `git_dir`, if it
/// exists. Reads the process table: call it off the UI thread.
pub fn index_lock(git_dir: &Path) -> Option<IndexLock> {
    index_lock_with(git_dir, || ide_proc::process_names().ok(), unseen)
}

/// Why a git outside this process table may use `git_dir` (ADR 1185).
fn unseen(git_dir: &Path) -> Option<String> {
    ide_fs::unseen::unseen_processes(git_dir)
}

pub(crate) fn index_lock_with(
    git_dir: &Path,
    names: impl FnOnce() -> Option<Vec<String>>,
    unseen: impl FnOnce(&Path) -> Option<String>,
) -> Option<IndexLock> {
    let path = git_dir.join("index.lock");
    let (stamp, age) = stamp(&path)?;
    let unseen = unseen(git_dir);
    let git_running = names().map(|n| any_git(&n));
    Some(IndexLock {
        path,
        age,
        git_running,
        unseen,
        stamp,
    })
}

/// Removes the repository's stale `index.lock` if it is [removable](IndexLock::removable),
/// looking twice (the second look right before the removal must find the same file and
/// still no git). Returns the removed path. Nothing to remove (another program removed it) is not an error.
pub fn remove_stale_index_lock(git_dir: &Path) -> Result<Option<PathBuf>, GitError> {
    remove_with(git_dir, || ide_proc::process_names().ok(), unseen)
}

pub(crate) fn remove_with(
    git_dir: &Path,
    names: impl Fn() -> Option<Vec<String>>,
    unseen: impl Fn(&Path) -> Option<String>,
) -> Result<Option<PathBuf>, GitError> {
    let Some(first) = index_lock_with(git_dir, &names, &unseen) else {
        return Ok(None);
    };
    if !first.removable() {
        return Err(first.error("The lock was kept."));
    }
    // Look once more right before removing: a git that started meanwhile shows up, and a
    // lock another git re-created has another stamp.
    match index_lock_with(git_dir, &names, &unseen) {
        None => Ok(None),
        Some(again) if again.removable() && again.stamp == first.stamp => {
            match std::fs::remove_file(&again.path) {
                Ok(()) => Ok(Some(again.path)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => {
                    let mut m = String::from("Could not remove ");
                    m.push_str(&again.path.to_string_lossy());
                    m.push_str(": ");
                    m.push_str(&e.to_string());
                    Err(GitError::new(m))
                }
            }
        }
        Some(again) => Err(again.error("The lock changed while it was checked; it was kept.")),
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod tests {
    use super::*;

    #[test]
    fn git_and_its_helpers_count() {
        for n in [
            "git",
            "git.exe",
            "GIT.EXE",
            "git-remote-https",
            "git-upload-pack",
        ] {
            assert!(is_git(n), "{n}");
        }
        for n in ["gitk", "digit", "mix", "lazygit", "gitlab-runner"] {
            assert!(!is_git(n), "{n}");
        }
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod removal_tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(tag: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("ide-git-lock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }

    fn lock(d: &Path, age: Duration) -> PathBuf {
        let p = d.join("index.lock");
        let f = std::fs::File::create(&p).unwrap();
        f.set_modified(SystemTime::now() - age).unwrap();
        p
    }

    fn none() -> Option<Vec<String>> {
        Some(vec!["init".into(), "beam.smp".into(), "gitk".into()])
    }

    fn git() -> Option<Vec<String>> {
        Some(vec!["init".into(), "git".into()])
    }

    /// Every process that could use the repository is on the scanned table.
    fn seen(_: &Path) -> Option<String> {
        None
    }

    /// JB-18: removed only when old and no git runs; kept otherwise, with the reason.
    #[test]
    fn a_lock_is_removed_only_when_stale() {
        let d = dir("stale");
        assert_eq!(
            remove_with(&d.0, none, seen).unwrap(),
            None,
            "no lock: nothing to do"
        );

        let p = lock(&d.0, Duration::from_secs(1));
        let l = index_lock_with(&d.0, none, seen).unwrap();
        assert!(!l.removable(), "young");
        assert_eq!(
            remove_with(&d.0, none, seen).unwrap_err().kind(),
            ErrorKind::IndexLocked
        );
        assert!(p.exists());

        let p = lock(&d.0, Duration::from_secs(120));
        let e = remove_with(&d.0, git, seen).unwrap_err();
        assert!(e.message().contains("A git process is running"), "{e}");
        assert!(p.exists());
        let e = remove_with(&d.0, || None, seen).unwrap_err();
        assert!(e.message().contains("may belong to a git"), "{e}");
        assert!(p.exists());

        let l = index_lock_with(&d.0, none, seen).unwrap();
        assert!(l.removable());
        assert!(
            l.error("fatal: x")
                .message()
                .contains("Git: Remove Stale Index Lock")
        );
        assert_eq!(remove_with(&d.0, none, seen).unwrap(), Some(p.clone()));
        assert!(!p.exists());
    }

    /// A git that starts between the two looks keeps its lock.
    #[test]
    fn a_git_seen_on_the_second_look_keeps_the_lock() {
        let d = dir("second");
        let p = lock(&d.0, Duration::from_secs(120));
        let calls = std::cell::Cell::new(0);
        let names = || {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { none() } else { git() }
        };
        assert!(remove_with(&d.0, names, seen).is_err());
        assert!(p.exists());
    }

    /// Hardening Q (finding 6): a lock on a drive another machine can use, or seen from a
    /// sandbox, is never removed, however old and however empty the process table: a git
    /// Iridis cannot see would lose its change, and the index could be corrupted. The message
    /// says why and names the file.
    #[test]
    fn a_lock_a_git_could_hold_unseen_is_kept() {
        let d = dir("unseen");
        let p = lock(&d.0, Duration::from_secs(3600));
        let nfs = |_: &Path| Some("the repository is on a shared drive (NFS)".to_owned());
        let l = index_lock_with(&d.0, none, nfs).unwrap();
        assert!(!l.removable());
        let e = remove_with(&d.0, none, nfs).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::IndexLocked);
        assert!(e.message().contains("(NFS)"), "{e}");
        assert!(e.message().contains("delete the file yourself"), "{e}");
        assert!(e.message().contains(&*p.to_string_lossy()), "{e}");
        assert!(p.exists());
        // This machine's own check, as the app makes it: in a container (the run container
        // has /.dockerenv) the lock is kept too.
        if std::path::Path::new("/.dockerenv").exists() {
            assert!(unseen(&d.0).is_some_and(|w| w.contains("container")));
            assert!(remove_stale_index_lock(&d.0).is_err());
            assert!(p.exists());
        }
    }
}
