//! A snapshot of the environment resolution reads (`PATH`, `HOME`, version-manager
//! variables), so tests can supply their own instead of the process environment.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// Environment variables visible to resolution.
///
/// Invariant: lookups are case-insensitive on Windows (as the OS is) and exact elsewhere.
#[derive(Clone, Debug, Default)]
pub struct HostEnv {
    vars: Vec<(OsString, OsString)>,
}

impl HostEnv {
    /// The IDE process's environment.
    pub fn current() -> Self {
        Self {
            vars: std::env::vars_os().collect(),
        }
    }

    /// An environment with exactly these variables (tests, or a captured login-shell env).
    pub fn from_vars<I, K, V>(vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        Self {
            vars: vars
                .into_iter()
                .map(|(k, v)| (k.as_ref().to_owned(), v.as_ref().to_owned()))
                .collect(),
        }
    }

    /// Value of `name`, if set.
    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.vars
            .iter()
            .rev()
            .find(|(k, _)| name_eq(k, name))
            .map(|(_, v)| v.as_os_str())
    }

    /// Value of `name` if set and non-empty.
    pub fn non_empty(&self, name: &str) -> Option<&OsStr> {
        self.var(name).filter(|v| !v.is_empty())
    }

    /// Sets (or replaces) `name`.
    pub fn set(&mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) {
        let name = name.as_ref();
        self.vars
            .retain(|(k, _)| !name_eq(k, &name.to_string_lossy()));
        self.vars.push((name.to_owned(), value.as_ref().to_owned()));
    }

    /// All variables, in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.vars
            .iter()
            .map(|(k, v)| (k.as_os_str(), v.as_os_str()))
    }

    /// A command for `program` whose environment is exactly this one (resolution runs its
    /// helpers in the environment it resolved in).
    pub fn command(&self, program: impl AsRef<OsStr>) -> ide_proc::CommandSpec {
        let mut spec = ide_proc::CommandSpec::new(program).env_clear();
        for (k, v) in self.iter() {
            spec = spec.env(k, v);
        }
        spec
    }

    /// `PATH`.
    pub fn path(&self) -> Option<&OsStr> {
        self.var("PATH")
    }

    /// The user's home directory: `HOME`, else `USERPROFILE` on Windows.
    pub fn home(&self) -> Option<PathBuf> {
        let h = self.non_empty("HOME").or_else(|| {
            if cfg!(windows) {
                self.non_empty("USERPROFILE")
            } else {
                None
            }
        })?;
        Some(PathBuf::from(h))
    }

    /// `name` as an absolute path, if set to one.
    pub fn abs_path(&self, name: &str) -> Option<PathBuf> {
        let p = PathBuf::from(self.non_empty(name)?);
        p.is_absolute().then_some(p)
    }
}

fn name_eq(k: &OsStr, name: &str) -> bool {
    if cfg!(windows) {
        k.to_string_lossy().eq_ignore_ascii_case(name)
    } else {
        k == OsStr::new(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_and_set() {
        let mut e = HostEnv::from_vars([("PATH", "/a"), ("HOME", "/h"), ("EMPTY", "")]);
        assert_eq!(e.path(), Some(OsStr::new("/a")));
        assert_eq!(e.home(), Some(PathBuf::from("/h")));
        assert_eq!(e.non_empty("EMPTY"), None);
        e.set("PATH", "/b");
        assert_eq!(e.path(), Some(OsStr::new("/b")));
        if cfg!(unix) {
            assert_eq!(e.abs_path("PATH"), Some(PathBuf::from("/b")));
        }
        assert_eq!(HostEnv::from_vars([("X", "rel")]).abs_path("X"), None);
    }

    #[cfg(windows)]
    #[test]
    fn case_insensitive_on_windows() {
        let e = HostEnv::from_vars([("Path", r"C:\a")]);
        assert_eq!(e.path(), Some(OsStr::new(r"C:\a")));
    }
}
