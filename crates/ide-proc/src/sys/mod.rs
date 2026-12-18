//! Platform layer. Each platform module provides the same crate-private surface:
//! `Leader`, `Tree`, `PtyMaster`, `PtyRead`, `PtyWrite`, `spawn_pipes`, `spawn_pty`.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
compile_error!("ide-proc supports Linux, macOS and Windows only");

/// A live process found in an owned tree.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    pub(crate) pid: u32,
    /// Unix: process group ID. Windows: unused (0).
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) group: u32,
    /// Short executable name (`comm` on Linux, `pbi_name`/`pbi_comm` on macOS, image file
    /// name on Windows).
    pub(crate) name: String,
    /// True for processes that are never owned (spec §1.3): never signalled, never leaks.
    pub(crate) never_owned: bool,
    /// Windows only (always false on Unix): the system console host (`conhost.exe`) that
    /// Windows starts inside the job for a console child that has no console to share. It
    /// is an OS helper, not the user's process: it exits by itself once its last client
    /// has, so it never counts as a leak or keeps a tree alive, and it is killed only with
    /// the whole job (ADR 0011, Revisions).
    pub(crate) console_host: bool,
}

impl Member {
    /// True for processes the tree owns: everything except never-owned processes (`epmd`)
    /// and console hosts.
    pub(crate) fn owned(&self) -> bool {
        !self.never_owned && !self.console_host
    }
}

/// Names of processes that detach by design and are shared across sessions (spec §1.3).
const NEVER_OWNED: &[&str] = &["epmd", "epmd.exe"];

/// True if a process with this executable name is never owned (spec §1.3).
pub(crate) fn is_never_owned(name: &str) -> bool {
    NEVER_OWNED.iter().any(|n| n.eq_ignore_ascii_case(name))
}
