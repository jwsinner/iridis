//! Version managers (mise, asdf): where they keep installs and shims, finding their
//! executables, recognising shims, and mapping a declared version to an install directory
//! without running anything.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::decl::ToolName;
use crate::env::HostEnv;
use crate::search;
use crate::version::cmp_loose;

/// A supported version manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Manager {
    /// mise (`jdx/mise`).
    Mise,
    /// asdf (0.16+ Go rewrite, and the older shell version).
    Asdf,
}

impl Manager {
    /// `mise` or `asdf`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mise => "mise",
            Self::Asdf => "asdf",
        }
    }

    /// The manager's data directory: mise `$MISE_DATA_DIR`, `$XDG_DATA_HOME/mise`,
    /// `%LOCALAPPDATA%\mise` (Windows) or `~/.local/share/mise`; asdf `$ASDF_DATA_DIR` or
    /// `~/.asdf`.
    pub fn data_dir(self, env: &HostEnv) -> Option<PathBuf> {
        match self {
            Self::Mise => {
                if let Some(d) = env.abs_path("MISE_DATA_DIR") {
                    return Some(d);
                }
                if let Some(d) = env.abs_path("XDG_DATA_HOME") {
                    return Some(d.join("mise"));
                }
                if cfg!(windows)
                    && let Some(d) = env.abs_path("LOCALAPPDATA")
                {
                    return Some(d.join("mise"));
                }
                Some(env.home()?.join(".local").join("share").join("mise"))
            }
            Self::Asdf => env
                .abs_path("ASDF_DATA_DIR")
                .or_else(|| Some(env.home()?.join(".asdf"))),
        }
    }

    /// `<data dir>/shims`.
    pub fn shims_dir(self, env: &HostEnv) -> Option<PathBuf> {
        Some(self.data_dir(env)?.join("shims"))
    }

    /// `<data dir>/installs/<tool>`.
    pub fn installs_dir(self, env: &HostEnv, tool: ToolName) -> Option<PathBuf> {
        Some(self.data_dir(env)?.join("installs").join(tool.as_str()))
    }

    /// Finds the manager's executable: on `PATH`, then in the usual install locations (a
    /// GUI-launched IDE on macOS often lacks Homebrew's and `~/.local/bin` in `PATH`).
    pub fn find_executable(self, env: &HostEnv) -> Option<PathBuf> {
        let name = self.as_str();
        let exts = search::executable_extensions(env.var("PATHEXT"));
        if let Some(p) = env
            .path()
            .and_then(|path| search::find_in_path(name, path, &exts))
        {
            return Some(p);
        }
        let home = env.home();
        let mut dirs: Vec<PathBuf> = Vec::new();
        match self {
            Self::Mise => {
                if let Some(h) = &home {
                    dirs.push(h.join(".local").join("bin"));
                    dirs.push(h.join(".local").join("share").join("mise").join("bin"));
                    dirs.push(h.join(".cargo").join("bin"));
                }
            }
            Self::Asdf => {
                if let Some(d) = self.data_dir(env) {
                    dirs.push(d.join("bin"));
                }
                if let Some(h) = &home {
                    dirs.push(h.join(".local").join("bin"));
                    dirs.push(h.join("go").join("bin"));
                }
            }
        }
        if cfg!(windows) {
            if let Some(h) = &home {
                dirs.push(h.join("scoop").join("shims"));
            }
            if let Some(d) = env.abs_path("LOCALAPPDATA") {
                dirs.push(d.join("Microsoft").join("WinGet").join("Links"));
            }
        } else {
            dirs.push(PathBuf::from("/opt/homebrew/bin"));
            dirs.push(PathBuf::from("/usr/local/bin"));
            dirs.push(PathBuf::from("/usr/bin"));
        }
        search::find_in_dirs(name, dirs, &exts, search::is_executable)
    }
}

impl fmt::Display for Manager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A version-manager or package-manager shim found where a real binary was expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shim {
    /// A shim of this version manager; the real binary depends on the project directory.
    Manager(Manager),
    /// A Scoop shim (Windows) whose `.shim` file names the real program.
    Scoop(PathBuf),
}

/// Recognises shims. `found` is the path as found on `PATH`, `real` its canonical path.
///
/// - mise: the file lives in mise's shims directory, or is (a link to) the `mise` binary.
/// - asdf: the file lives in asdf's shims directory, or is a script in a `shims` directory
///   whose first bytes mention `asdf exec`.
/// - Scoop: a `<name>.shim` file sits next to the executable.
pub fn detect_shim(found: &Path, real: &Path, env: &HostEnv) -> Option<Shim> {
    let parent = found.parent()?;
    for m in [Manager::Mise, Manager::Asdf] {
        if let Some(s) = m.shims_dir(env)
            && same_dir(parent, &s)
        {
            return Some(Shim::Manager(m));
        }
    }
    let stem = real.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem.eq_ignore_ascii_case("mise") {
        return Some(Shim::Manager(Manager::Mise));
    }
    let in_shims = parent
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("shims"));
    if in_shims {
        let shim_file = found.with_extension("shim");
        if let Ok(text) = std::fs::read_to_string(&shim_file)
            && let Some(target) = scoop_target(&text)
        {
            return Some(Shim::Scoop(target));
        }
        if let Some(head) = read_head(found, 1024) {
            if head.contains("asdf exec") || head.contains("asdf_exec") {
                return Some(Shim::Manager(Manager::Asdf));
            }
            if head.contains("mise x") || head.contains("mise exec") {
                return Some(Shim::Manager(Manager::Mise));
            }
        }
    }
    None
}

fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn read_head(p: &Path, n: usize) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(p).ok()?;
    let mut buf = vec![0u8; n];
    let k = f.read(&mut buf).ok()?;
    buf.truncate(k);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The `path = "..."` line of a Scoop `.shim` file.
pub fn scoop_target(text: &str) -> Option<PathBuf> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "path").then(|| PathBuf::from(v.trim().trim_matches('"')))
    })
}

/// Maps a declared version to an install directory of `manager` without running it.
///
/// - `path:/dir` → that directory. `system` → `None` (use `PATH`).
/// - `ref:<r>` → `installs/<tool>/ref-<r>`.
/// - exact directory names first; then, for mise, fuzzy matches (`1.19` → newest
///   `1.19.*`; `latest` → newest stable). asdf requires exact versions except `latest`.
pub fn find_install(
    manager: Manager,
    env: &HostEnv,
    tool: ToolName,
    spec: &str,
) -> Option<PathBuf> {
    let spec = spec.trim();
    if spec == "system" || spec.is_empty() {
        return None;
    }
    if let Some(p) = spec.strip_prefix("path:") {
        let p = PathBuf::from(p);
        return p.is_dir().then_some(p);
    }
    let dir = manager.installs_dir(env, tool)?;
    if let Some(r) = spec.strip_prefix("ref:") {
        let p = dir.join(["ref-", r].concat());
        return p.is_dir().then_some(p);
    }
    let spec = spec.strip_prefix("prefix:").unwrap_or(spec);
    let exact = dir.join(spec);
    if spec != "latest" && is_real_install(&exact) {
        return Some(exact);
    }
    let (prefix, fuzzy) = match spec {
        "latest" => ("", true),
        s => match s.strip_prefix("latest:") {
            Some(p) => (p, true),
            None => (s, manager == Manager::Mise),
        },
    };
    if !fuzzy {
        return None;
    }
    let mut best: Option<String> = None;
    for e in std::fs::read_dir(&dir).ok()?.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let matches = prefix.is_empty()
            || name == prefix
            || name
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('-'));
        // mise keeps convenience links (`1.19 -> ./1.19.7-otp-28`, `latest`); only real
        // version names compete, and pre-releases only when asked for explicitly.
        if !matches || name == "latest" || !name.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        if prefix.is_empty() && name.contains("-rc") {
            continue;
        }
        if !is_real_install(&e.path()) {
            continue;
        }
        if best.as_deref().is_none_or(|b| cmp_loose(&name, b).is_gt()) {
            best = Some(name);
        }
    }
    best.map(|b| dir.join(b))
}

/// An install directory has a `bin` subdirectory (mise's alias links resolve to one too).
fn is_real_install(p: &Path) -> bool {
    p.join("bin").is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn env_for(t: &TempDir) -> HostEnv {
        HostEnv::from_vars([
            ("HOME", t.path().join("home").into_os_string()),
            ("MISE_DATA_DIR", t.path().join("mise").into_os_string()),
            ("ASDF_DATA_DIR", t.path().join("asdf").into_os_string()),
        ])
    }

    #[test]
    fn data_dirs() {
        let e = HostEnv::from_vars([("HOME", "/h")]);
        if cfg!(unix) {
            assert_eq!(
                Manager::Mise.data_dir(&e),
                Some(PathBuf::from("/h/.local/share/mise"))
            );
            assert_eq!(
                Manager::Asdf.shims_dir(&e),
                Some(PathBuf::from("/h/.asdf/shims"))
            );
        }
    }

    #[test]
    fn install_lookup() {
        let t = TempDir::new("installs");
        let e = env_for(&t);
        for v in [
            "1.19.6-otp-28",
            "1.19.7-otp-28",
            "1.19.10-otp-27",
            "1.20.5-otp-29",
            "1.21.0-rc.0-otp-29",
        ] {
            t.mkdir(&format!("mise/installs/elixir/{v}/bin"));
        }
        t.mkdir("mise/installs/erlang/28.5.0.10/bin");
        t.mkdir("asdf/installs/elixir/1.19.7-otp-28/bin");
        let m = |s: &str| find_install(Manager::Mise, &e, ToolName::Elixir, s);
        let inst = t.path().join("mise/installs/elixir");
        assert_eq!(m("1.19.7-otp-28"), Some(inst.join("1.19.7-otp-28")));
        assert_eq!(m("1.19"), Some(inst.join("1.19.10-otp-27")));
        assert_eq!(m("1.19.7"), Some(inst.join("1.19.7-otp-28")));
        assert_eq!(m("latest"), Some(inst.join("1.20.5-otp-29")));
        assert_eq!(m("1.21"), Some(inst.join("1.21.0-rc.0-otp-29")));
        assert_eq!(m("1.18"), None);
        assert_eq!(m("system"), None);
        assert_eq!(
            find_install(Manager::Mise, &e, ToolName::Erlang, "28"),
            Some(t.path().join("mise/installs/erlang/28.5.0.10"))
        );
        let a = |s: &str| find_install(Manager::Asdf, &e, ToolName::Elixir, s);
        assert_eq!(
            a("1.19.7-otp-28"),
            Some(t.path().join("asdf/installs/elixir/1.19.7-otp-28"))
        );
        assert_eq!(a("1.19"), None, "asdf needs exact versions");
        let custom = t.mkdir("custom-elixir");
        assert_eq!(a(&format!("path:{}", custom.display())), Some(custom));
    }

    #[cfg(unix)]
    #[test]
    fn shims() {
        let t = TempDir::new("shims");
        let e = env_for(&t);
        let asdf_shim = t.write_exec(
            "asdf/shims/elixir",
            "#!/usr/bin/env bash\nexec asdf exec \"elixir\" \"$@\"\n",
        );
        assert_eq!(
            detect_shim(&asdf_shim, &asdf_shim, &e),
            Some(Shim::Manager(Manager::Asdf))
        );
        let other = t.write_exec(
            "elsewhere/shims/elixir",
            "#!/usr/bin/env bash\n# asdf-plugin: elixir\nexec asdf exec elixir \"$@\"\n",
        );
        assert_eq!(
            detect_shim(&other, &other, &e),
            Some(Shim::Manager(Manager::Asdf))
        );
        let mise_bin = t.write_exec("bin/mise", "");
        let link = t.path().join("mise/shims/elixir");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&mise_bin, &link).unwrap();
        let real = std::fs::canonicalize(&link).unwrap();
        assert_eq!(
            detect_shim(&link, &real, &e),
            Some(Shim::Manager(Manager::Mise))
        );
        let plain = t.write_exec("usr/bin/elixir", "#!/bin/sh\n");
        assert_eq!(detect_shim(&plain, &plain, &e), None);
    }

    #[test]
    fn scoop_shim_files() {
        assert_eq!(
            scoop_target(
                "path = \"C:\\Users\\u\\scoop\\apps\\elixir\\current\\bin\\elixir.bat\"\nargs = -x\n"
            ),
            Some(PathBuf::from(
                r"C:\Users\u\scoop\apps\elixir\current\bin\elixir.bat"
            ))
        );
        let t = TempDir::new("scoop");
        let e = env_for(&t);
        let exe = t.write("scoop/shims/elixir.exe", "");
        t.write("scoop/shims/elixir.shim", "path = \"C:\\x\\elixir.bat\"\n");
        assert_eq!(
            detect_shim(&exe, &exe, &e),
            Some(Shim::Scoop(PathBuf::from(r"C:\x\elixir.bat")))
        );
    }
}
