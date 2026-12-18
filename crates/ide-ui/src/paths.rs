//! App-data locations, the remembered session, and what to open at startup.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Environment variable overriding the app-data directory (state, logs and caches) with one
/// directory: isolated profiles, and fresh "first-ever launch" state for `perf-e2e` cold runs.
pub const ENV_DATA_DIR: &str = "IRIDIS_DATA_DIR";

fn env_path(k: &str) -> Option<PathBuf> {
    std::env::var_os(k)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Per-user directory for logs and state: `IRIDIS_DATA_DIR` if set, else
/// Windows `%LOCALAPPDATA%\Iridis`, macOS `~/Library/Application Support/Iridis`,
/// elsewhere `$XDG_STATE_HOME/iridis` or `~/.local/state/iridis`.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(d) = env_path(ENV_DATA_DIR) {
        return Some(d);
    }
    if cfg!(windows) {
        env_path("LOCALAPPDATA")
            .or_else(|| env_path("APPDATA"))
            .map(|p| p.join("Iridis"))
    } else if cfg!(target_os = "macos") {
        env_path("HOME").map(|h| h.join("Library/Application Support/Iridis"))
    } else {
        env_path("XDG_STATE_HOME")
            .map(|p| p.join("iridis"))
            .or_else(|| env_path("HOME").map(|h| h.join(".local/state/iridis")))
    }
}

/// Per-user cache directory (compiled ExUnit formatter): `<IRIDIS_DATA_DIR>/cache` if the
/// override is set, else the platform cache directory (`ide_exunit::default_cache_dir`).
pub fn cache_dir() -> Option<PathBuf> {
    match env_path(ENV_DATA_DIR) {
        Some(d) => Some(d.join("cache")),
        None => ide_exunit::default_cache_dir(),
    }
}

const SESSION_FILE: &str = "session.txt";
const SESSION_HEADER: &str = "iridis-session 1";
/// Written by demo builds before sessions existed; read as a fallback.
const LEGACY_LAST_FOLDER: &str = "last-folder.txt";

/// The workspace state remembered between launches (ticket B-06 replaces it with the real
/// session store): the folder, its open tabs in order, and the active tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// Project folder.
    pub folder: Option<PathBuf>,
    /// Open files, in tab order.
    pub tabs: Vec<PathBuf>,
    /// The active file (one of `tabs`).
    pub active: Option<PathBuf>,
}

impl Session {
    /// Parses the session file format: a header line, then `folder <path>`, `tab <path>` and
    /// `active <path>` lines. Unknown lines are ignored; a wrong header gives an empty session.
    pub fn parse(text: &str) -> Session {
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some(SESSION_HEADER) {
            return Session::default();
        }
        let mut s = Session::default();
        for line in lines {
            let line = line.trim_end_matches(['\r', '\n']);
            let Some((key, value)) = line.split_once(' ') else {
                continue;
            };
            let p = PathBuf::from(value);
            match key {
                "folder" => s.folder = Some(p),
                "tab" => s.tabs.push(p),
                "active" => s.active = Some(p),
                _ => {}
            }
        }
        if s.active.as_ref().is_some_and(|a| !s.tabs.contains(a)) {
            s.active = None;
        }
        s
    }

    /// The session file's text.
    pub fn to_text(&self) -> String {
        let mut out = String::from(SESSION_HEADER);
        out.push('\n');
        let mut line = |key: &str, p: &Path| {
            out.push_str(key);
            out.push(' ');
            out.push_str(&p.to_string_lossy());
            out.push('\n');
        };
        if let Some(f) = &self.folder {
            line("folder", f);
        }
        for t in &self.tabs {
            line("tab", t);
        }
        if let Some(a) = &self.active {
            line("active", a);
        }
        out
    }

    /// Reads the saved session (one small file; called once at startup). Falls back to the
    /// pre-session `last-folder.txt`. Missing or unreadable files give an empty session.
    pub fn load() -> Session {
        let Some(dir) = data_dir() else {
            return Session::default();
        };
        if let Ok(text) = std::fs::read_to_string(dir.join(SESSION_FILE)) {
            return Session::parse(&text);
        }
        let folder = std::fs::read_to_string(dir.join(LEGACY_LAST_FOLDER))
            .ok()
            .map(|s| PathBuf::from(s.trim_end_matches(['\r', '\n'])));
        Session {
            folder,
            ..Session::default()
        }
    }

    /// Writes the session (atomically: temporary file, then rename). Blocking file I/O: call
    /// it off the UI thread. Best effort; failures are logged.
    pub fn save(&self) {
        let Some(dir) = data_dir() else { return };
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join("session.txt.tmp");
        let r = std::fs::write(&tmp, self.to_text())
            .and_then(|()| std::fs::rename(&tmp, dir.join(SESSION_FILE)));
        if let Err(e) = r {
            log::warn!("could not save the session: {e}");
        }
    }
}

/// What to open at startup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Startup {
    /// Project folder, if any (else the workspace asks for one).
    pub folder: Option<PathBuf>,
    /// Files to open, from the command line; the last one becomes active. When empty, the
    /// session's tabs are restored if the session is for `folder`.
    pub files: Vec<PathBuf>,
    /// The session read at startup.
    pub session: Session,
}

impl Startup {
    /// Tabs to restore when `root` is opened at startup, and the active one: the command
    /// line's files (the last is active), else the session's tabs if the session is for
    /// `root` (tabs outside it are dropped).
    pub fn restore_plan(&self, root: &Path) -> (Vec<PathBuf>, Option<PathBuf>) {
        if !self.files.is_empty() {
            return (self.files.clone(), self.files.last().cloned());
        }
        if self.session.folder.as_deref() != Some(root) {
            return (Vec::new(), None);
        }
        let tabs: Vec<PathBuf> = self
            .session
            .tabs
            .iter()
            .filter(|t| t.starts_with(root))
            .cloned()
            .collect();
        let active = self
            .session
            .active
            .clone()
            .filter(|a| tabs.contains(a))
            .or_else(|| tabs.last().cloned());
        (tabs, active)
    }
}

/// The `sample_project` folder next to the executable (the unzipped demo layout).
fn sample_next_to_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join("sample_project");
    p.is_dir().then_some(p)
}

/// Startup state from the command line `iridis [FOLDER] [FILE…]` and the saved `session`.
///
/// Folder: the first folder argument; else the parent of the first file argument; else
/// `sample_project` next to the exe; else the session's folder; else `None` (the workspace
/// then shows an Open Folder dialog). Arguments starting with `-` are skipped (flags).
pub fn startup(args: impl Iterator<Item = OsString>, session: Session) -> Startup {
    let mut folder = None;
    let mut files = Vec::new();
    for arg in args {
        if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            continue;
        }
        let p = PathBuf::from(arg);
        if p.is_file() {
            files.push(canonical(&p));
        } else if p.is_dir() {
            if folder.is_none() {
                folder = Some(canonical(&p));
            }
        } else {
            log::warn!("ignoring argument {p:?}: not a file or folder");
        }
    }
    let folder = folder
        .or_else(|| {
            files
                .first()
                .and_then(|f| f.parent())
                .map(Path::to_path_buf)
        })
        .or_else(sample_next_to_exe)
        .or_else(|| session.folder.clone().filter(|f| f.is_dir()))
        .map(|p| canonical(&p));
    Startup {
        folder,
        files,
        session,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_round_trips() {
        let s = Session {
            folder: Some(PathBuf::from("/p/q r")),
            tabs: vec![PathBuf::from("/p/q r/a.ex"), PathBuf::from("/p/q r/b.ex")],
            active: Some(PathBuf::from("/p/q r/b.ex")),
        };
        assert_eq!(Session::parse(&s.to_text()), s);
    }

    #[test]
    fn bad_session_files_are_empty_or_repaired() {
        assert_eq!(Session::parse("garbage\nfolder /x\n"), Session::default());
        let s = Session::parse("iridis-session 1\nfolder /x\ntab /x/a\nactive /x/zzz\nnope\n");
        assert_eq!(s.folder.as_deref(), Some(Path::new("/x")));
        assert_eq!(s.tabs, vec![PathBuf::from("/x/a")]);
        assert_eq!(s.active, None, "active must be one of the tabs");
    }

    #[test]
    fn startup_takes_folder_and_files_from_arguments() {
        let dir = std::env::temp_dir().join(format!("iridis-paths-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let file = dir.join("lib/a.ex");
        std::fs::write(&file, "defmodule A do\nend\n").unwrap();
        let args = [
            OsString::from("--flag"),
            dir.clone().into_os_string(),
            file.clone().into_os_string(),
        ];
        let s = startup(args.into_iter(), Session::default());
        assert_eq!(s.folder, Some(canonical(&dir)));
        assert_eq!(s.files, vec![canonical(&file)]);
        // A file alone opens its folder.
        let s = startup(
            [file.clone().into_os_string()].into_iter(),
            Session::default(),
        );
        assert_eq!(s.folder, Some(canonical(&dir.join("lib"))));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
