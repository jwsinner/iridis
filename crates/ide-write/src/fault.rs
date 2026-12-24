//! Path-keyed fault injection for tests (feature `fault-inject`; never in a build).
//!
//! A fault applies to writes whose resolved target is exactly the given path, so tests in
//! one process can inject faults into their own files without affecting each other.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A fault to inject into writes of one path.
#[derive(Clone)]
pub enum Fault {
    /// The rename over the target fails as Windows does when another process holds the
    /// file without delete sharing (`PermissionDenied`, or `ERROR_SHARING_VIOLATION` on
    /// Windows).
    RenameRefused,
    /// Writing the temporary file fails with this kind after this many bytes (a full disk
    /// or quota on any platform).
    WriteFailsAfter(u64, io::ErrorKind),
    /// The in-place rewrite fails with this kind after this many bytes.
    InPlaceFailsAfter(u64, io::ErrorKind),
    /// Called after the temporary file is complete and synced, just before the rename
    /// (to hold a write there while another runs).
    BeforeRename(Arc<dyn Fn() + Send + Sync>),
}

static FAULTS: Mutex<Vec<(PathBuf, Fault)>> = Mutex::new(Vec::new());

fn faults() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Fault)>> {
    FAULTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Adds `fault` for writes of `path` until [`clear`].
pub fn inject(path: &Path, fault: Fault) {
    faults().push((path.to_path_buf(), fault));
}

/// Removes every fault for `path`.
pub fn clear(path: &Path) {
    faults().retain(|(p, _)| p != path);
}

fn find<T>(path: &Path, f: impl Fn(&Fault) -> Option<T>) -> Option<T> {
    faults()
        .iter()
        .filter(|(p, _)| p == path)
        .find_map(|(_, x)| f(x))
}

pub(crate) fn write_limit(path: &Path) -> Option<(u64, io::ErrorKind)> {
    find(path, |f| match f {
        Fault::WriteFailsAfter(n, k) => Some((*n, *k)),
        _ => None,
    })
}

pub(crate) fn in_place_limit(path: &Path) -> Option<(u64, io::ErrorKind)> {
    find(path, |f| match f {
        Fault::InPlaceFailsAfter(n, k) => Some((*n, *k)),
        _ => None,
    })
}

pub(crate) fn rename(path: &Path) -> Option<io::Error> {
    find(path, |f| match f {
        #[cfg(windows)]
        Fault::RenameRefused => Some(io::Error::from_raw_os_error(32)),
        #[cfg(not(windows))]
        Fault::RenameRefused => Some(io::Error::from(io::ErrorKind::PermissionDenied)),
        _ => None,
    })
}

pub(crate) fn before_rename(path: &Path) {
    // Run outside the lock: the hook may block while another write injects or clears.
    let hook = find(path, |f| match f {
        Fault::BeforeRename(h) => Some(h.clone()),
        _ => None,
    });
    if let Some(h) = hook {
        h();
    }
}
