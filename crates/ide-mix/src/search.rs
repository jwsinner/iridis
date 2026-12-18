//! Executable search on a `PATH`-style list, including Windows `PATHEXT` (Elixir on Windows
//! ships `elixir.bat`, `mix.bat`, `iex.bat`; OTP ships `erl.exe`).
//!
//! Security rule: relative and empty `PATH` entries are skipped, and the current directory is
//! never searched, so a project cannot plant an `elixir` that the IDE would run.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Default Windows `PATHEXT` when the variable is unset.
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// Extensions (with the dot, lowercase) tried for a bare name, in order. On Unix: none.
pub fn executable_extensions(pathext: Option<&OsStr>) -> Vec<String> {
    if cfg!(windows) {
        windows_extensions(pathext)
    } else {
        Vec::new()
    }
}

/// Windows extension list from `PATHEXT`, lowercased, keeping only entries that start with a
/// dot. Public for tests of Windows behaviour on any OS.
pub fn windows_extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let raw = pathext
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_PATHEXT.to_owned());
    let mut out: Vec<String> = Vec::new();
    for e in raw.split(';') {
        let e = e.trim().to_ascii_lowercase();
        if e.len() > 1 && e.starts_with('.') && !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

/// Searches the directories of `path_var` (`PATH` syntax for this OS) for `name`, trying each
/// extension in `exts` (see [`executable_extensions`]) when `name` has none.
pub fn find_in_path(name: &str, path_var: &OsStr, exts: &[String]) -> Option<PathBuf> {
    find_in_dirs(name, std::env::split_paths(path_var), exts, is_executable)
}

/// Core of [`find_in_path`] with an injectable executable check (tests use it to exercise the
/// Windows rules on any OS).
pub fn find_in_dirs<I>(
    name: &str,
    dirs: I,
    exts: &[String],
    is_exec: impl Fn(&Path) -> bool,
) -> Option<PathBuf>
where
    I: IntoIterator<Item = PathBuf>,
{
    if name.is_empty() || name.contains(['/', '\\']) {
        return None;
    }
    let has_ext = Path::new(name).extension().is_some();
    for dir in dirs {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        if exts.is_empty() || has_ext {
            let p = dir.join(name);
            if is_exec(&p) {
                return Some(p);
            }
        }
        if !has_ext {
            for e in exts {
                let p = dir.join([name, e.as_str()].concat());
                if is_exec(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// True for a regular file (after following symlinks) that this user may execute. On Windows,
/// any regular file (the extension decides executability).
pub fn is_executable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The real path of `p` (symlinks resolved), or `p` itself if that fails. On Windows the
/// verbatim prefix `std::fs::canonicalize` adds (`\\?\C:\...`) is removed, because
/// `cmd.exe` and batch files such as `elixir.bat` (`%~dp0`) do not handle it.
pub fn real_path(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => strip_verbatim(c),
        Err(_) => p.to_owned(),
    }
}

/// Removes a Windows verbatim prefix: `\\?\C:\x` → `C:\x`, `\\?\UNC\h\s` → `\\h\s`.
/// Other paths are returned unchanged.
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let Some(s) = p.to_str() else { return p };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    p
}

/// Platform file name of a tool in a bin directory: `elixir`, or on Windows the first of
/// `elixir.bat`/`elixir.cmd`/`elixir.exe` that exists (OTP's `erl.exe`, Elixir's `.bat`).
pub fn tool_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    let exts = if cfg!(windows) {
        vec![".exe".to_owned(), ".bat".to_owned(), ".cmd".to_owned()]
    } else {
        Vec::new()
    };
    find_in_dirs(name, [dir.to_owned()], &exts, is_executable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn verbatim_prefix() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\Elixir\bin\elixir.bat")),
            PathBuf::from(r"C:\Elixir\bin\elixir.bat")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\srv\share\x")),
            PathBuf::from(r"\\srv\share\x")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from("/usr/bin")),
            PathBuf::from("/usr/bin")
        );
    }

    #[test]
    fn pathext_parsing() {
        assert_eq!(
            windows_extensions(None),
            vec![".com", ".exe", ".bat", ".cmd"]
        );
        assert_eq!(
            windows_extensions(Some(OsStr::new(".EXE; .Bat;;bad;.exe;.PS1"))),
            vec![".exe", ".bat", ".ps1"]
        );
    }

    /// Windows rules, checked on any OS: `elixir` finds `elixir.bat`; order follows PATH
    /// first, then PATHEXT; relative entries are ignored.
    #[test]
    fn windows_style_search() {
        let t = TempDir::new("search-win");
        let a = t.mkdir("a");
        let b = t.mkdir("b");
        t.write("a/mix.cmd", "");
        t.write("b/elixir.bat", "");
        t.write("b/elixir.exe", "");
        t.write("b/mix.bat", "");
        let exts = windows_extensions(Some(OsStr::new(".COM;.EXE;.BAT;.CMD")));
        let exists = |p: &Path| p.is_file();
        let dirs = || vec![PathBuf::from("rel"), PathBuf::new(), a.clone(), b.clone()];
        assert_eq!(
            find_in_dirs("elixir", dirs(), &exts, exists),
            Some(b.join("elixir.exe"))
        );
        assert_eq!(
            find_in_dirs("mix", dirs(), &exts, exists),
            Some(a.join("mix.cmd"))
        );
        assert_eq!(
            find_in_dirs("elixir.bat", dirs(), &exts, exists),
            Some(b.join("elixir.bat"))
        );
        assert_eq!(find_in_dirs("iex", dirs(), &exts, exists), None);
        assert_eq!(find_in_dirs("../x", dirs(), &exts, exists), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_search_needs_exec_bit() {
        let t = TempDir::new("search-unix");
        let a = t.mkdir("a");
        let b = t.mkdir("b");
        t.write("a/elixir", "#!/bin/sh\n");
        t.write_exec("b/elixir", "#!/bin/sh\n");
        let path = std::env::join_paths(["relative".into(), a, b.clone()]).unwrap();
        assert_eq!(find_in_path("elixir", &path, &[]), Some(b.join("elixir")));
        assert_eq!(find_in_path("elixir", OsStr::new(""), &[]), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_search_real_path() {
        let t = TempDir::new("search-winreal");
        let a = t.mkdir("bin");
        t.write("bin/elixir.bat", "@echo off\r\n");
        let path = std::env::join_paths([a.clone()]).unwrap();
        let exts = executable_extensions(None);
        assert_eq!(
            find_in_path("elixir", &path, &exts),
            Some(a.join("elixir.bat"))
        );
        assert_eq!(tool_in_dir(&a, "elixir"), Some(a.join("elixir.bat")));
    }
}
