//! The user's shell for terminal tabs (ADR 0411) and the environment every terminal
//! process gets.
//!
//! - **Unix:** `$SHELL` if it names an executable file, else the password database's
//!   login shell, else `/bin/sh`. macOS starts it as a login shell (`-l`), as Terminal.app
//!   does; Linux starts an interactive shell, as GNOME Terminal and Konsole do. `-l` is
//!   passed only to shells known to accept it.
//! - **Windows:** PowerShell 7 (`pwsh.exe`) when it is on `PATH`, else Windows PowerShell,
//!   else `%ComSpec%` (`cmd.exe`).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use ide_proc::CommandSpec;

/// A shell to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    /// The executable.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<OsString>,
    /// A short name for the tab (`zsh`, `pwsh`).
    pub name: String,
}

/// Shells that accept `-l` (login).
const LOGIN_FLAG: &[&str] = &[
    "sh", "bash", "zsh", "fish", "ksh", "mksh", "dash", "tcsh", "csh", "nu", "xonsh", "oksh",
    "yash",
];

/// The user's shell on this machine (see the module docs).
pub fn user_shell() -> Shell {
    #[cfg(windows)]
    {
        windows_shell(&|n| find_on_path(n, std::env::var_os("PATH").as_deref()))
    }
    #[cfg(not(windows))]
    {
        let env = std::env::var_os("SHELL").map(PathBuf::from);
        unix_shell(
            env.as_deref(),
            passwd_shell().as_deref(),
            cfg!(target_os = "macos"),
            &|p| is_executable(p),
        )
    }
}

/// The Unix choice: `env_shell` (`$SHELL`), then `passwd` (the account's shell), then
/// `/bin/sh`; `login` adds `-l` for known shells.
pub fn unix_shell(
    env_shell: Option<&Path>,
    passwd: Option<&Path>,
    login: bool,
    executable: &dyn Fn(&Path) -> bool,
) -> Shell {
    let program = [env_shell, passwd]
        .into_iter()
        .flatten()
        .find(|p| p.is_absolute() && executable(p))
        .map(Path::to_owned)
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    let name = program
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sh".to_owned());
    let mut args = Vec::new();
    if login && LOGIN_FLAG.contains(&name.as_str()) {
        args.push(OsString::from("-l"));
    }
    Shell {
        program,
        args,
        name,
    }
}

/// The Windows choice, `find` looking a program up on `PATH`.
pub fn windows_shell(find: &dyn Fn(&str) -> Option<PathBuf>) -> Shell {
    if let Some(p) = find("pwsh.exe") {
        return Shell {
            program: p,
            args: vec![OsString::from("-NoLogo")],
            name: "pwsh".to_owned(),
        };
    }
    if let Some(p) = find("powershell.exe") {
        return Shell {
            program: p,
            args: vec![OsString::from("-NoLogo")],
            name: "powershell".to_owned(),
        };
    }
    let cmd = std::env::var_os("ComSpec")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
    Shell {
        program: cmd,
        args: Vec::new(),
        name: "cmd".to_owned(),
    }
}

/// Sets what every process in an Iridis terminal gets: `TERM=xterm-256color`,
/// `COLORTERM=truecolor`, `TERM_PROGRAM=Iridis` and its version; removes variables that
/// belong to another terminal (`TERM_SESSION_ID`, `ITERM_SESSION_ID`, `VTE_VERSION`,
/// `WT_SESSION`, `ALACRITTY_*`, `KITTY_WINDOW_ID`), and what the IDE inherited but a
/// terminal's first shell must not see (ZED-36, ADR 1123): `SHLVL` (the shell in a tab is
/// a top-level shell, as in a terminal emulator started from the desktop) and Iridis's own
/// `IRIDIS_*` settings. A variable `spec` sets itself is kept.
pub fn terminal_env(spec: CommandSpec, version: &str) -> CommandSpec {
    let inherited: Vec<OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    terminal_env_from(spec, version, &inherited)
}

/// [`terminal_env`] with the IDE's inherited variable names given.
pub fn terminal_env_from(spec: CommandSpec, version: &str, inherited: &[OsString]) -> CommandSpec {
    let mut spec = spec;
    for name in inherited {
        let Some(n) = name.to_str() else { continue };
        let ide_own = n == "SHLVL" || n.starts_with("IRIDIS_");
        if ide_own && spec.get_env(n).is_none() {
            spec = spec.env_remove(name);
        }
    }
    terminal_vars(spec, version)
}

fn terminal_vars(spec: CommandSpec, version: &str) -> CommandSpec {
    let mut spec = spec
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", "Iridis")
        .env("TERM_PROGRAM_VERSION", version);
    for v in [
        "TERM_SESSION_ID",
        "ITERM_SESSION_ID",
        "VTE_VERSION",
        "WT_SESSION",
        "WT_PROFILE_ID",
        "ALACRITTY_SOCKET",
        "ALACRITTY_LOG",
        "ALACRITTY_WINDOW_ID",
        "KITTY_WINDOW_ID",
        "KONSOLE_VERSION",
        "GNOME_TERMINAL_SCREEN",
    ] {
        if std::env::var_os(v).is_some() {
            spec = spec.env_remove(v);
        }
    }
    spec
}

/// The command starting `shell` in `cwd` with the terminal environment.
pub fn shell_command(shell: &Shell, cwd: &Path, version: &str) -> CommandSpec {
    let spec = CommandSpec::new(&shell.program)
        .args(shell.args.iter())
        .cwd(cwd);
    terminal_env(spec, version)
}

/// `name` in the directories of `path` (a `PATH` value), if it is a file there.
pub fn find_on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let path = path?;
    std::env::split_paths(path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
#[allow(dead_code)]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

/// The account's login shell from the password database.
#[cfg(unix)]
fn passwd_shell() -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt as _;
    let mut buf = vec![0 as libc::c_char; 16 << 10];
    // SAFETY: an all-zero `passwd` is a valid value for getpwuid_r to fill.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: the buffers outlive the call; getpwuid_r writes only within them.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pw,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        )
    };
    if rc != 0 || out.is_null() || pw.pw_shell.is_null() {
        return None;
    }
    // SAFETY: pw_shell points into `buf`, NUL-terminated by getpwuid_r.
    let s = unsafe { CStr::from_ptr(pw.pw_shell) };
    let p = PathBuf::from(OsStr::from_bytes(s.to_bytes()));
    (!p.as_os_str().is_empty()).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_shell_prefers_env_then_passwd() {
        let yes = |_: &Path| true;
        let no_zsh = |p: &Path| p != Path::new("/bin/zsh");
        let s = unix_shell(
            Some(Path::new("/bin/zsh")),
            Some(Path::new("/bin/bash")),
            true,
            &yes,
        );
        assert_eq!(s.program, PathBuf::from("/bin/zsh"));
        assert_eq!(s.args, [OsString::from("-l")]);
        assert_eq!(s.name, "zsh");
        let s = unix_shell(
            Some(Path::new("/bin/zsh")),
            Some(Path::new("/bin/bash")),
            false,
            &no_zsh,
        );
        assert_eq!(s.program, PathBuf::from("/bin/bash"));
        assert!(s.args.is_empty(), "Linux: interactive, not login");
        // Relative or missing: /bin/sh.
        let s = unix_shell(Some(Path::new("zsh")), None, true, &yes);
        assert_eq!(s.program, PathBuf::from("/bin/sh"));
        // Unknown shells get no -l.
        let s = unix_shell(Some(Path::new("/usr/bin/elvish")), None, true, &yes);
        assert!(s.args.is_empty());
    }

    #[test]
    fn windows_prefers_pwsh() {
        let s = windows_shell(&|n| (n == "powershell.exe").then(|| PathBuf::from(n)));
        assert_eq!(s.name, "powershell");
        let s = windows_shell(&|_| None);
        assert_eq!(s.name, "cmd");
    }

    #[cfg(unix)]
    #[test]
    fn this_machine_has_a_shell() {
        let s = user_shell();
        assert!(s.program.is_absolute());
        assert!(passwd_shell().is_some());
        let spec = shell_command(&s, Path::new("/"), "0.0.1");
        assert_eq!(
            spec.get_env("TERM"),
            Some(Some(OsStr::new("xterm-256color")))
        );
    }
}
