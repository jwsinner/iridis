//! Generating into a staging folder beside the target, then one rename (ADR 0486).
//!
//! ```text
//! <location>/.iridis-new-<folder>-<id>/      the staging root (ours)
//!            └── w/                          the generator's working directory
//!                └── <folder>/               what the generator writes
//! ```
//!
//! - The target appears only when everything succeeded, in one `rename` on the same file
//!   system; until then a cancelled or failed run removes the staging root, and nothing of
//!   it is left in `<location>`.
//! - The generator's working directory is two levels below `<location>`: `mix new` asks
//!   `Mix.Project.in_project("../..")` from the new folder whether it is inside an
//!   umbrella, which *evaluates* `../../mix.exs`. From `w/<folder>` that is our staging
//!   root, which has none, so no `mix.exs` of the user's (perhaps untrusted) folders runs.
//! - A staging root left by a crash is removed the next time a project is created in the
//!   same location once it is an hour old.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

/// Prefix of staging folders.
pub const PREFIX: &str = ".iridis-new-";

/// Age after which a staging folder is assumed left behind by a crash.
pub const STALE_AFTER: Duration = Duration::from_secs(3600);

/// Why the project cannot be created at the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetError {
    /// No location given.
    NoLocation,
    /// The location does not exist.
    LocationMissing(PathBuf),
    /// The location is not a folder.
    LocationNotDir(PathBuf),
    /// The target exists and is not an empty folder.
    Exists(PathBuf),
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLocation => f.write_str("Choose a location"),
            Self::LocationMissing(p) => write!(f, "{} does not exist", p.display()),
            Self::LocationNotDir(p) => write!(f, "{} is not a folder", p.display()),
            Self::Exists(p) => write!(f, "{} already exists and is not empty", p.display()),
        }
    }
}

/// Checks that `location` is a folder and `location/folder` does not exist or is an empty
/// folder. A few file-system calls: cheap enough for every keystroke, but it is still
/// I/O, so the wizard runs it off the UI thread.
pub fn check_target(location: &Path, folder: &str) -> Result<PathBuf, TargetError> {
    if location.as_os_str().is_empty() {
        return Err(TargetError::NoLocation);
    }
    match std::fs::metadata(location) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(TargetError::LocationNotDir(location.to_owned())),
        Err(_) => return Err(TargetError::LocationMissing(location.to_owned())),
    }
    let target = location.join(folder);
    match std::fs::symlink_metadata(&target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(target),
        Ok(m) if m.is_dir() && is_empty_dir(&target) => Ok(target),
        _ => Err(TargetError::Exists(target)),
    }
}

fn is_empty_dir(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut rd| rd.next().is_none())
}

/// A staging folder; removed on drop unless committed.
#[derive(Debug)]
pub struct Staging {
    root: PathBuf,
    work: PathBuf,
    folder: String,
    target: PathBuf,
    committed: bool,
}

impl Staging {
    /// Checks the target, removes stale staging folders in `location`, and creates a new
    /// one.
    pub fn create(location: &Path, folder: &str) -> Result<Self, StageError> {
        let target = check_target(location, folder).map_err(StageError::Target)?;
        sweep_stale(location, STALE_AFTER);
        static N: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let id = format!(
            "{:x}{:x}{:x}",
            std::process::id(),
            nanos,
            N.fetch_add(1, Ordering::Relaxed)
        );
        let root = location.join(format!("{PREFIX}{folder}-{id}"));
        std::fs::create_dir(&root).map_err(StageError::Io)?;
        let s = Self {
            work: root.join("w"),
            root,
            folder: folder.to_owned(),
            target,
            committed: false,
        };
        std::fs::create_dir(&s.work).map_err(StageError::Io)?;
        Ok(s)
    }

    /// The staging root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The generator's working directory.
    pub fn work_dir(&self) -> &Path {
        &self.work
    }

    /// The generated project, while staged.
    pub fn project_dir(&self) -> PathBuf {
        self.work.join(&self.folder)
    }

    /// Where it goes.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// Moves the generated project to the target (an empty target folder is replaced) and
    /// removes the staging root. On error the staging root stays until drop.
    pub fn commit(mut self) -> Result<PathBuf, StageError> {
        let from = self.project_dir();
        if !from.is_dir() {
            return Err(StageError::NothingGenerated(self.folder.clone()));
        }
        match check_target(self.target.parent().unwrap_or(Path::new("")), &self.folder) {
            Ok(_) => {}
            Err(e) => return Err(StageError::Target(e)),
        }
        if self.target.is_dir() {
            // Empty (checked just now): rename onto a directory fails on Windows.
            std::fs::remove_dir(&self.target).map_err(StageError::Io)?;
        }
        std::fs::rename(&from, &self.target).map_err(StageError::Io)?;
        self.committed = true;
        remove_all(&self.root);
        Ok(self.target.clone())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.committed {
            remove_all(&self.root);
        }
    }
}

/// Removes `p` and everything in it. On Windows a just-stopped process can hold a file
/// for a moment: retried for up to a second.
fn remove_all(p: &Path) {
    for i in 0..10 {
        match std::fs::remove_dir_all(p) {
            Ok(()) => return,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            // Left for the next sweep (`sweep_stale`) if it never goes.
            Err(_) if i < 9 => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return,
        }
    }
}

/// Removes staging folders in `location` older than `age`.
pub fn sweep_stale(location: &Path, age: Duration) {
    let Ok(rd) = std::fs::read_dir(location) else {
        return;
    };
    let now = SystemTime::now();
    for e in rd.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().starts_with(PREFIX) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|d| d >= age);
        if old && e.file_type().is_ok_and(|t| t.is_dir()) {
            remove_all(&e.path());
        }
    }
}

/// Staging failed.
#[derive(Debug)]
pub enum StageError {
    /// The target.
    Target(TargetError),
    /// The generator wrote no `<folder>`.
    NothingGenerated(String),
    /// File system.
    Io(io::Error),
}

impl std::fmt::Display for StageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Target(e) => e.fmt(f),
            Self::NothingGenerated(n) => write!(f, "the generator did not create {n}"),
            Self::Io(e) => e.fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("iridis-np-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn entries(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn target_checks() {
        let d = tmp("target");
        assert_eq!(check_target(&d, "a"), Ok(d.join("a")));
        std::fs::create_dir(d.join("a")).unwrap();
        assert_eq!(check_target(&d, "a"), Ok(d.join("a")));
        std::fs::write(d.join("a/x"), b"").unwrap();
        assert_eq!(check_target(&d, "a"), Err(TargetError::Exists(d.join("a"))));
        std::fs::write(d.join("f"), b"").unwrap();
        assert_eq!(check_target(&d, "f"), Err(TargetError::Exists(d.join("f"))));
        assert_eq!(
            check_target(&d.join("f"), "a"),
            Err(TargetError::LocationNotDir(d.join("f")))
        );
        assert_eq!(
            check_target(&d.join("nope"), "a"),
            Err(TargetError::LocationMissing(d.join("nope")))
        );
        assert_eq!(
            check_target(Path::new(""), "a"),
            Err(TargetError::NoLocation)
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn dropped_staging_leaves_nothing_and_commit_moves() {
        let d = tmp("stage");
        {
            let s = Staging::create(&d, "app").unwrap();
            std::fs::create_dir_all(s.project_dir().join("lib")).unwrap();
            std::fs::write(s.project_dir().join("mix.exs"), b"x").unwrap();
            assert_eq!(entries(&d).len(), 1);
        }
        assert!(entries(&d).is_empty(), "{:?}", entries(&d));
        // Commit onto an empty target folder.
        std::fs::create_dir(d.join("app")).unwrap();
        let s = Staging::create(&d, "app").unwrap();
        std::fs::create_dir_all(s.project_dir()).unwrap();
        std::fs::write(s.project_dir().join("mix.exs"), b"x").unwrap();
        assert_eq!(s.commit().unwrap(), d.join("app"));
        assert_eq!(entries(&d), ["app"]);
        assert_eq!(std::fs::read(d.join("app/mix.exs")).unwrap(), b"x");
        // Nothing generated: an error, and the staging folder goes with the value.
        let d2 = tmp("stage-empty");
        let s = Staging::create(&d2, "app").unwrap();
        assert!(matches!(s.commit(), Err(StageError::NothingGenerated(_))));
        assert!(entries(&d2).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&d2).unwrap();
    }

    #[test]
    fn stale_staging_folders_are_swept() {
        let d = tmp("sweep");
        std::fs::create_dir(d.join(format!("{PREFIX}old-1"))).unwrap();
        std::fs::create_dir(d.join("keep")).unwrap();
        sweep_stale(&d, Duration::from_secs(3600));
        assert_eq!(entries(&d).len(), 2, "young ones stay");
        sweep_stale(&d, Duration::ZERO);
        assert_eq!(entries(&d), ["keep"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
