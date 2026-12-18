//! The environment a GUI launch lacks (ADR 0370).
//!
//! Apps started from Finder, the Dock or Spotlight get launchd's environment: `PATH` is
//! `/usr/bin:/bin:/usr/sbin:/sbin` and no locale variable is set, because the user's shell
//! files never ran. Homebrew's `elixir`, Nix profiles and MacPorts are then invisible, and
//! the BEAM processes Iridis starts would run under the C locale.
//!
//! [`fixups`] computes what to add, from files only (no process, no shell): `PATH`
//! entries the login shell would have and the inherited `PATH` lacks, appended after the
//! inherited ones so they never outrank what the user's own `PATH` chose, and a UTF-8
//! `LC_CTYPE` when no locale variable is set. The IDE applies the result to its own process
//! environment once at startup, so every process it starts inherits it, and toolchain
//! resolution ([`crate::toolchain::resolve`]) sees it through [`crate::HostEnv::current`].
//!
//! Layers of toolchain discovery, cheapest first (ticket C-14 extends this list):
//! 1. the inherited `PATH`, plus these fix-ups (files only, microseconds);
//! 2. version managers named by declarations: mise and asdf are found in their usual
//!    install locations even when they are not on `PATH` (`manager::Manager::find_executable`);
//! 3. the login shell's `PATH` (`$SHELL -l -i -c`), trusted projects only, when Elixir or
//!    `erl` is still missing (ADR 0051 D6).
//! 4. toolchains in the official installer's directory (`~/.elixir-install`, where Iridis's
//!    own installer puts them too), used when the layers above give no usable toolchain
//!    (`ide_toolchain::resolve`, files only; ADR 0385).
//!
//! Cost: one read of `/etc/paths`, one listing of `/etc/paths.d`, and one `stat` per
//! candidate directory (about 15), once per launch.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::env::HostEnv;

/// Locale given to the IDE's child processes when the launch set none (the same value
/// ide-lsp gives Expert on macOS, ADR 0240).
pub const MACOS_LC_CTYPE: &str = "en_US.UTF-8";

/// What a GUI launch should add to the process environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fixups {
    /// The new `PATH` (inherited entries first, then [`added`](Self::added)), if anything
    /// was added.
    pub path: Option<OsString>,
    /// Directories appended to `PATH`, in order.
    pub added: Vec<PathBuf>,
    /// `LC_CTYPE` to set, if no locale variable was set.
    pub lc_ctype: Option<&'static str>,
}

impl Fixups {
    /// The variables to set, in order.
    pub fn vars(&self) -> Vec<(&'static str, OsString)> {
        let mut v = Vec::new();
        if let Some(p) = &self.path {
            v.push(("PATH", p.clone()));
        }
        if let Some(l) = self.lc_ctype {
            v.push(("LC_CTYPE", OsString::from(l)));
        }
        v
    }

    /// True if nothing needs to change.
    pub fn is_empty(&self) -> bool {
        self.path.is_none() && self.lc_ctype.is_none()
    }
}

/// File-system access for [`fixups`], so tests can supply a fake machine.
pub trait Fs {
    /// True if `p` is a directory.
    fn is_dir(&self, p: &Path) -> bool;
    /// The text of `p`, if readable.
    fn read(&self, p: &Path) -> Option<String>;
    /// The entries of directory `p`.
    fn list(&self, p: &Path) -> Vec<PathBuf>;
}

/// The real file system.
pub struct RealFs;

impl Fs for RealFs {
    fn is_dir(&self, p: &Path) -> bool {
        p.is_dir()
    }

    fn read(&self, p: &Path) -> Option<String> {
        std::fs::read_to_string(p).ok()
    }

    fn list(&self, p: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }
}

/// The fix-ups for this process on this OS: computed on macOS, empty elsewhere (Linux
/// desktop sessions inherit the login environment; Windows apps get the registry `PATH`).
pub fn for_current_process() -> Fixups {
    if cfg!(target_os = "macos") {
        macos(&HostEnv::current(), &RealFs)
    } else {
        Fixups::default()
    }
}

/// The macOS fix-ups for `env` (see the module docs).
///
/// `PATH` candidates, in order, each added only if it is an existing directory and not
/// already on `PATH`:
/// 1. `/etc/paths`, then the files of `/etc/paths.d` in name order: what `path_helper`
///    gives every login shell (installers such as MacTeX or Wireshark register here);
/// 2. Homebrew: `/opt/homebrew/{bin,sbin}` (Apple Silicon), `/usr/local/{bin,sbin}` (Intel);
/// 3. MacPorts: `/opt/local/{bin,sbin}`;
/// 4. Nix: `~/.nix-profile/bin`, `/etc/profiles/per-user/$USER/bin`,
///    `/run/current-system/sw/bin`, `/nix/var/nix/profiles/default/bin`;
/// 5. `~/.local/bin` (mise's installer and pipx put their binaries there).
///
/// Version-manager shim directories are deliberately not added: declarations select the
/// manager, which resolution runs (or reads) itself (ADR 0051 D2, D5).
pub fn macos(env: &HostEnv, fs: &dyn Fs) -> Fixups {
    let inherited: Vec<PathBuf> = env
        .path()
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut push_lines = |text: &str| {
        for line in text.lines().map(str::trim) {
            if line.starts_with('/') {
                candidates.push(PathBuf::from(line));
            }
        }
    };
    if let Some(t) = fs.read(Path::new("/etc/paths")) {
        push_lines(&t);
    }
    let mut extra = fs.list(Path::new("/etc/paths.d"));
    extra.sort();
    for f in extra {
        if let Some(t) = fs.read(&f) {
            push_lines(&t);
        }
    }
    for d in [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
        "/opt/local/bin",
        "/opt/local/sbin",
    ] {
        candidates.push(PathBuf::from(d));
    }
    let home = env.home().filter(|h| h.is_absolute());
    if let Some(h) = &home {
        candidates.push(h.join(".nix-profile/bin"));
    }
    if let Some(u) = env.non_empty("USER").and_then(OsStr::to_str)
        && !u.contains('/')
    {
        candidates.push(Path::new("/etc/profiles/per-user").join(u).join("bin"));
    }
    candidates.push(PathBuf::from("/run/current-system/sw/bin"));
    candidates.push(PathBuf::from("/nix/var/nix/profiles/default/bin"));
    if let Some(h) = &home {
        candidates.push(h.join(".local/bin"));
    }

    let mut added: Vec<PathBuf> = Vec::new();
    for c in candidates {
        if inherited.contains(&c) || added.contains(&c) || !fs.is_dir(&c) {
            continue;
        }
        added.push(c);
    }
    let path = if added.is_empty() {
        None
    } else {
        std::env::join_paths(inherited.iter().chain(&added)).ok()
    };
    let locale_set = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|k| env.non_empty(k).is_some());
    Fixups {
        path,
        added,
        lc_ctype: (!locale_set).then_some(MACOS_LC_CTYPE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A fake machine: directories, and files with their text.
    #[derive(Default)]
    struct Fake {
        dirs: Vec<PathBuf>,
        files: BTreeMap<PathBuf, String>,
    }

    impl Fs for Fake {
        fn is_dir(&self, p: &Path) -> bool {
            self.dirs.iter().any(|d| d == p)
        }
        fn read(&self, p: &Path) -> Option<String> {
            self.files.get(p).cloned()
        }
        fn list(&self, p: &Path) -> Vec<PathBuf> {
            self.files
                .keys()
                .filter(|f| f.parent() == Some(p))
                .cloned()
                .collect()
        }
    }

    fn fake(dirs: &[&str], files: &[(&str, &str)]) -> Fake {
        Fake {
            dirs: dirs.iter().map(PathBuf::from).collect(),
            files: files
                .iter()
                .map(|(k, v)| (PathBuf::from(k), (*v).to_owned()))
                .collect(),
        }
    }

    const LAUNCHD_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

    #[test]
    fn finder_launch_gets_homebrew_paths_d_and_a_locale() {
        let env = HostEnv::from_vars([
            ("PATH", LAUNCHD_PATH),
            ("HOME", "/Users/ann"),
            ("USER", "ann"),
        ]);
        let fs = fake(
            &[
                "/usr/local/bin",
                "/opt/homebrew/bin",
                "/opt/homebrew/sbin",
                "/Library/TeX/texbin",
                "/Users/ann/.local/bin",
                "/etc/profiles/per-user/ann/bin",
            ],
            &[
                (
                    "/etc/paths",
                    "/usr/local/bin\n/usr/bin\n/bin\n/usr/sbin\n/sbin\n",
                ),
                ("/etc/paths.d/TeX", "/Library/TeX/texbin\n"),
                ("/etc/paths.d/missing", "/does/not/exist\n# comment\n"),
            ],
        );
        let f = macos(&env, &fs);
        let added: Vec<_> = f.added.iter().map(|p| p.to_str().unwrap()).collect();
        assert_eq!(
            added,
            [
                "/usr/local/bin",
                "/Library/TeX/texbin",
                "/opt/homebrew/bin",
                "/opt/homebrew/sbin",
                "/etc/profiles/per-user/ann/bin",
                "/Users/ann/.local/bin",
            ]
        );
        // Inherited entries stay first: the user's own PATH order always wins.
        let path = f.path.as_ref().unwrap().to_str().unwrap();
        assert!(path.starts_with(LAUNCHD_PATH), "{path}");
        assert!(path.ends_with("/Users/ann/.local/bin"), "{path}");
        assert_eq!(f.lc_ctype, Some(MACOS_LC_CTYPE));
        assert_eq!(f.vars().len(), 2);
    }

    #[test]
    fn terminal_launch_changes_nothing() {
        let env = HostEnv::from_vars([
            ("PATH", "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"),
            ("HOME", "/Users/ann"),
            ("LANG", "de_DE.UTF-8"),
        ]);
        let fs = fake(
            &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"],
            &[("/etc/paths", "/usr/local/bin\n/usr/bin\n/bin\n")],
        );
        let f = macos(&env, &fs);
        assert!(f.is_empty(), "{f:?}");
        assert!(f.vars().is_empty());
    }

    #[test]
    fn any_locale_variable_is_respected() {
        for k in ["LC_ALL", "LC_CTYPE", "LANG"] {
            let env = HostEnv::from_vars([("PATH", "/usr/bin"), (k, "C")]);
            assert_eq!(macos(&env, &Fake::default()).lc_ctype, None, "{k}");
        }
        // Set but empty counts as unset.
        let env = HostEnv::from_vars([("PATH", "/usr/bin"), ("LANG", "")]);
        assert_eq!(macos(&env, &Fake::default()).lc_ctype, Some(MACOS_LC_CTYPE));
    }

    #[test]
    fn no_path_and_odd_inputs() {
        // No PATH at all: the candidates become the PATH.
        let env = HostEnv::from_vars([("USER", "../x"), ("HOME", "relative")]);
        let fs = fake(&["/usr/local/bin", "/etc/profiles/per-user/../x/bin"], &[]);
        let f = macos(&env, &fs);
        assert_eq!(f.added, [PathBuf::from("/usr/local/bin")]);
        assert_eq!(f.path.as_deref(), Some(OsStr::new("/usr/local/bin")));
    }

    #[test]
    fn other_systems_change_nothing() {
        if !cfg!(target_os = "macos") {
            assert!(for_current_process().is_empty());
        }
    }
}
