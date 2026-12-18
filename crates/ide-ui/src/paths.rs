//! App-data locations, the remembered last folder, and which folder to open at startup.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Per-user directory for logs and state:
/// Windows `%LOCALAPPDATA%\Iridis`, macOS `~/Library/Application Support/Iridis`,
/// elsewhere `$XDG_STATE_HOME/iridis` or `~/.local/state/iridis`.
pub fn data_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        env("LOCALAPPDATA")
            .or_else(|| env("APPDATA"))
            .map(|p| p.join("Iridis"))
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support/Iridis"))
    } else {
        env("XDG_STATE_HOME")
            .map(|p| p.join("iridis"))
            .or_else(|| env("HOME").map(|h| h.join(".local/state/iridis")))
    }
}

fn state_file() -> Option<PathBuf> {
    data_dir().map(|d| d.join("last-folder.txt"))
}

/// The folder opened last time, if it still exists.
pub fn last_folder() -> Option<PathBuf> {
    let s = std::fs::read_to_string(state_file()?).ok()?;
    let p = PathBuf::from(s.trim_end_matches(['\r', '\n']));
    p.is_dir().then_some(p)
}

/// Remember `folder` for next time. Best effort.
pub fn remember_folder(folder: &Path) {
    let Some(file) = state_file() else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&file, folder.to_string_lossy().as_bytes()) {
        log::warn!("could not remember last folder: {e}");
    }
}

/// The `sample_project` folder next to the executable (the unzipped demo layout).
fn sample_next_to_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join("sample_project");
    p.is_dir().then_some(p)
}

/// Startup folder: CLI argument; else `sample_project` next to the exe; else the last
/// opened folder; else `None` (the workspace then shows an Open Folder dialog).
pub fn initial_folder(args: impl Iterator<Item = OsString>) -> Option<PathBuf> {
    for arg in args {
        if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            continue;
        }
        let p = PathBuf::from(arg);
        let p = if p.is_file() {
            p.parent().map(Path::to_path_buf).unwrap_or(p)
        } else {
            p
        };
        if p.is_dir() {
            return Some(canonical(&p));
        }
        log::warn!("ignoring argument {p:?}: not a folder");
    }
    sample_next_to_exe()
        .or_else(last_folder)
        .map(|p| canonical(&p))
}

/// Canonicalize without the `\\?\` prefix Windows adds (it confuses display and child tools).
pub fn canonical(p: &Path) -> PathBuf {
    let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    #[cfg(windows)]
    {
        let s = c.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC\\")
        {
            return PathBuf::from(rest);
        }
    }
    c
}
