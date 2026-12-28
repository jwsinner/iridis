//! App-data locations, the remembered session, and what to open at startup.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ide_fs::session::{Session as FsSession, SessionStore};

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

const LEGACY_SESSION_FILE: &str = "session.txt";
const LEGACY_SESSION_HEADER: &str = "iridis-session 1";
/// Written by demo builds before sessions existed; read as a fallback.
const LEGACY_LAST_FOLDER: &str = "last-folder.txt";

/// The session store: `<data dir>/sessions` (B-06; `ide_fs::session`, ADR 0323).
pub fn session_store() -> Option<SessionStore> {
    data_dir().map(|d| SessionStore::new(d.join("sessions")))
}

/// The workspace state remembered between launches: the folder, its open tabs in order,
/// the active tab, each tab's view (cursor, selection, scroll) and the window layout.
/// Stored per folder by `ide_fs::session::SessionStore`; the last one opens at startup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// Project folder.
    pub folder: Option<PathBuf>,
    /// Open files, in tab order.
    pub tabs: Vec<PathBuf>,
    /// The active file (one of `tabs`).
    pub active: Option<PathBuf>,
    /// The editor's view string per tab (`editor::view_string`), by path: the active
    /// document's own, else the file's first.
    pub views: HashMap<PathBuf, String>,
    /// Every saved document with its view, in session order: group after group, a file
    /// shown in two groups twice (B-08; ADR 0775). `tabs` is these without repeats.
    pub entries: Vec<(PathBuf, String)>,
    /// The workspace's layout lines (`Workspace::layout_string`).
    pub layout: String,
    /// A command line's `file:line[:column]` (ZED-32): the cursor goes there once the file
    /// is open (zero-based line, UTF-8 byte column).
    pub goto: Option<(PathBuf, u32, u32)>,
}

impl Session {
    /// The session as the store saved it.
    pub fn from_saved(s: FsSession) -> Session {
        let active = s.active_doc().map(|d| (d.path.clone(), d.view.clone()));
        let mut views = HashMap::new();
        let mut tabs: Vec<PathBuf> = Vec::with_capacity(s.documents.len());
        let mut entries = Vec::with_capacity(s.documents.len());
        for d in s.documents {
            if !d.view.is_empty() {
                views
                    .entry(d.path.clone())
                    .or_insert_with(|| d.view.clone());
            }
            if !tabs.contains(&d.path) {
                tabs.push(d.path.clone());
            }
            entries.push((d.path, d.view));
        }
        if let Some((p, v)) = &active
            && !v.is_empty()
        {
            views.insert(p.clone(), v.clone());
        }
        Session {
            folder: Some(s.root),
            tabs,
            active: active.map(|(p, _)| p),
            views,
            entries,
            layout: s.layout,
            goto: None,
        }
    }

    /// Parses the pre-B-06 `session.txt`: a header line, then `folder <path>`, `tab <path>`
    /// and `active <path>` lines. Unknown lines are ignored; a wrong header gives an empty
    /// session.
    pub fn parse_legacy(text: &str) -> Session {
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some(LEGACY_SESSION_HEADER) {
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

    /// Reads the last session (two small files; called once at startup, ≈ 20 µs). Falls
    /// back to the pre-store `session.txt`, then `last-folder.txt`. Missing or unreadable
    /// files give an empty session.
    pub fn load() -> Session {
        let Some(dir) = data_dir() else {
            return Session::default();
        };
        match session_store().map(|s| s.load_last()) {
            Some(Ok(Some(s))) => return Session::from_saved(s),
            Some(Err(e)) => log::warn!("could not read the last session: {e}"),
            _ => {}
        }
        if let Ok(text) = std::fs::read_to_string(dir.join(LEGACY_SESSION_FILE)) {
            return Session::parse_legacy(&text);
        }
        let folder = std::fs::read_to_string(dir.join(LEGACY_LAST_FOLDER))
            .ok()
            .map(|s| PathBuf::from(s.trim_end_matches(['\r', '\n'])));
        Session {
            folder,
            ..Session::default()
        }
    }

    /// The saved session of `root` (blocking file I/O: off the UI thread).
    pub fn load_for(root: &Path) -> Option<Session> {
        match session_store()?.load(root) {
            Ok(s) => s.map(Session::from_saved),
            Err(e) => {
                log::warn!("could not read the session of {}: {e}", root.display());
                None
            }
        }
    }
}

/// Writes `session` (atomically). Blocking file I/O: call it off the UI thread. Best
/// effort; failures are logged.
pub fn save_session(session: &FsSession) {
    let Some(store) = session_store() else { return };
    if let Err(e) = store.save(session) {
        log::warn!("could not save the session: {e}");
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

/// The `sample_project` folder next to the executable (the unzipped demo layout), or next
/// to the app bundle on macOS (`…/Iridis.app/Contents/MacOS/iridis`; ADR 0374).
fn sample_next_to_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    sample_candidates(&exe).into_iter().find(|p| p.is_dir())
}

/// Where a demo's `sample_project` may sit for the executable at `exe`.
fn sample_candidates(exe: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(dir) = exe.parent() else {
        return out;
    };
    out.push(dir.join("sample_project"));
    let contents = dir
        .parent()
        .filter(|_| dir.file_name() == Some("MacOS".as_ref()));
    let bundle = contents.filter(|c| c.file_name() == Some("Contents".as_ref()));
    if let Some(app) = bundle.and_then(Path::parent)
        && app.extension().is_some_and(|e| e == "app")
        && let Some(beside) = app.parent()
    {
        out.push(beside.join("sample_project"));
    }
    out
}

/// Startup state from the command line `iridis [FOLDER] [FILE…]` and the saved `session`.
///
/// Folder: the first folder argument; else the parent of the first file argument; else
/// the session's folder; else `sample_project` next to the exe (a first start from an
/// unzipped download); else `None` (the workspace then shows an Open Folder dialog).
/// Arguments starting with `-` are skipped (flags).
pub fn startup(args: impl Iterator<Item = OsString>, session: Session) -> Startup {
    startup_with(args, session, sample_next_to_exe)
}

/// [`startup`] with the sample-project lookup passed in, for tests.
fn startup_with(
    args: impl Iterator<Item = OsString>,
    session: Session,
    sample: impl FnOnce() -> Option<PathBuf>,
) -> Startup {
    let mut folder = None;
    let mut files = Vec::new();
    let mut goto = None;
    let mut session = session;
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
        } else if let Some((f, line, col)) = split_position(&p).filter(|(f, ..)| f.is_file()) {
            // `lib/x.ex:12:3`, as compilers and stack traces print it (ZED-32).
            let f = canonical(&f);
            files.push(f.clone());
            goto = Some((f, line, col));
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
        // The last folder wins over the bundled sample: once someone has opened their own
        // project, starting the unzipped app again must not take them back to the sample.
        .or_else(|| session.folder.clone().filter(|f| f.is_dir()))
        .or_else(sample)
        .map(|p| canonical(&p));
    if let Some(g) = goto {
        // The position travels with the startup session, which applies to the startup
        // folder only: another folder's session would not have been used anyway.
        if session.folder != folder {
            session = Session {
                folder: folder.clone(),
                ..Session::default()
            };
        }
        session.goto = Some(g);
    }
    Startup {
        folder,
        files,
        session,
    }
}

/// `path:line` or `path:line:column` (1-based, as printed by compilers) as the path, a
/// zero-based line and a zero-based column; `None` without a numeric suffix. A Windows
/// drive's colon (`C:\x.ex:5`) is part of the path.
pub fn split_position(arg: &Path) -> Option<(PathBuf, u32, u32)> {
    let s = arg.to_str()?;
    let num = |t: &str| -> Option<u32> {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse().ok())
            .flatten()
    };
    let (head, last) = s.rsplit_once(':')?;
    let last = num(last)?;
    let (path, line, col) = match head.rsplit_once(':').and_then(|(h, l)| Some((h, num(l)?))) {
        Some((h, line)) if !h.is_empty() => (h, line, Some(last)),
        _ => (head, last, None),
    };
    if path.is_empty() {
        return None;
    }
    Some((
        PathBuf::from(path),
        line.saturating_sub(1),
        col.map_or(0, |c| c.saturating_sub(1)),
    ))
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

    /// ZED-32: names with spaces, brackets, `#` and a `:line[:col]` suffix from the command
    /// line. On main `x.ex:12` was ignored ("not a file or folder") and nothing opened.
    #[cfg(unix)] // `a:b.ex` is no name on Windows
    #[test]
    fn command_line_names_and_positions_open() {
        // Its own folder: `startup_takes_folder_and_files_from_arguments` runs in parallel and
        // removes `iridis-paths-<pid>` when it ends.
        let d = std::env::temp_dir().join(format!("iridis-paths-names-{}", std::process::id()));
        let lib = d.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let names = ["test (1).ex", "[id].ex", "notes#2.ex", "a:b.ex", "café.ex"];
        for n in names {
            std::fs::write(lib.join(n), "x\ny\n").unwrap();
        }
        let os = |p: PathBuf| std::ffi::OsString::from(p);
        for n in names {
            let st = startup([os(lib.join(n))].into_iter(), Session::default());
            assert_eq!(st.files, [canonical(&lib.join(n))], "{n}");
            assert_eq!(st.session.goto, None, "{n}");
        }
        let arg = |s: &str| std::ffi::OsString::from(format!("{}{s}", lib.display()));
        let st = startup([arg("/test (1).ex:12:3")].into_iter(), Session::default());
        let f = canonical(&lib.join("test (1).ex"));
        assert_eq!(st.files, std::slice::from_ref(&f));
        assert_eq!(st.folder, Some(canonical(&lib)));
        assert_eq!(st.session.folder, Some(canonical(&lib)));
        assert_eq!(st.session.goto, Some((f, 11, 2)));
        // A real name with a colon wins over a position.
        let st = startup([arg("/a:b.ex")].into_iter(), Session::default());
        assert_eq!(st.session.goto, None);
        let st = startup([arg("/a:b.ex:2")].into_iter(), Session::default());
        assert_eq!(
            st.session.goto,
            Some((canonical(&lib.join("a:b.ex")), 1, 0))
        );
        assert_eq!(
            split_position(Path::new(r"C:\p\x.ex:5")),
            Some((PathBuf::from(r"C:\p\x.ex"), 4, 0))
        );
        assert_eq!(split_position(Path::new("x.ex")), None);
        assert_eq!(split_position(Path::new("x.ex:")), None);
        assert_eq!(split_position(Path::new(":5")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn session_round_trips_through_the_store() {
        let mut fs = FsSession::new("/p/q r");
        for (p, v) in [("/p/q r/a.ex", "c 3:4"), ("/p/q r/b.ex", "")] {
            fs.documents.push(ide_fs::session::SessionDoc {
                path: PathBuf::from(p),
                view: v.to_owned(),
                stamp: None,
            });
        }
        fs.active = Some(1);
        fs.layout = "nav files".to_owned();
        let s = Session::from_saved(fs);
        assert_eq!(s.folder.as_deref(), Some(Path::new("/p/q r")));
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.active.as_deref(), Some(Path::new("/p/q r/b.ex")));
        assert_eq!(s.views.len(), 1);
        assert_eq!(s.views[Path::new("/p/q r/a.ex")], "c 3:4");
        assert_eq!(s.layout, "nav files");
    }

    #[test]
    fn legacy_session_files_still_open() {
        assert_eq!(
            Session::parse_legacy("garbage\nfolder /x\n"),
            Session::default()
        );
        let s =
            Session::parse_legacy("iridis-session 1\nfolder /x\ntab /x/a\nactive /x/zzz\nnope\n");
        assert_eq!(s.folder.as_deref(), Some(Path::new("/x")));
        assert_eq!(s.tabs, vec![PathBuf::from("/x/a")]);
        assert_eq!(s.active, None, "active must be one of the tabs");
    }

    #[test]
    fn sample_project_beside_the_exe_or_the_app_bundle() {
        assert_eq!(
            sample_candidates(Path::new("/d/Iridis/iridis.exe")),
            [PathBuf::from("/d/Iridis/sample_project")]
        );
        assert_eq!(
            sample_candidates(Path::new("/d/Iridis/Iridis.app/Contents/MacOS/iridis")),
            [
                PathBuf::from("/d/Iridis/Iridis.app/Contents/MacOS/sample_project"),
                PathBuf::from("/d/Iridis/sample_project"),
            ]
        );
        // Not a bundle: no second candidate.
        assert_eq!(
            sample_candidates(Path::new("/d/x/Contents/MacOS/iridis")).len(),
            1
        );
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

    #[test]
    fn the_sample_project_opens_only_when_there_is_no_last_folder() {
        let dir = std::env::temp_dir().join(format!("iridis-sample-{}", std::process::id()));
        let (sample, mine) = (dir.join("sample_project"), dir.join("my_app"));
        std::fs::create_dir_all(&sample).unwrap();
        std::fs::create_dir_all(&mine).unwrap();
        let session = |folder: Option<&Path>| Session {
            folder: folder.map(Path::to_path_buf),
            ..Session::default()
        };
        let none = std::iter::empty::<OsString>;
        // First start: no session, so the sample beside the exe opens.
        let s = startup_with(none(), session(None), || Some(sample.clone()));
        assert_eq!(s.folder, Some(canonical(&sample)));
        // Later starts: the folder used last, though the sample is still beside the exe.
        let s = startup_with(none(), session(Some(&mine)), || Some(sample.clone()));
        assert_eq!(s.folder, Some(canonical(&mine)));
        // The last folder is gone: back to the sample.
        let s = startup_with(none(), session(Some(&dir.join("gone"))), || {
            Some(sample.clone())
        });
        assert_eq!(s.folder, Some(canonical(&sample)));
        // An argument still beats both.
        let s = startup_with(
            [mine.clone().into_os_string()].into_iter(),
            session(Some(&sample)),
            || Some(sample.clone()),
        );
        assert_eq!(s.folder, Some(canonical(&mine)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
