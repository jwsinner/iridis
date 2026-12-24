//! "Add to my shell profile": an opt-in edit that puts the chosen toolchain on the user's
//! own `PATH`, shown exactly before it is made (ADR 0386).
//!
//! The IDE never needs this for its own processes ([`crate::resolve`] hands them the
//! toolchain's `PATH`); it is for the user's terminals. The edit is one marked block (or a
//! file Iridis owns), so it can be shown, replaced and removed exactly:
//!
//! | Shell | File | Edit |
//! |---|---|---|
//! | bash | `~/.bashrc` (Linux), `~/.bash_profile` (macOS: Terminal starts login shells) | marked block, `export PATH=…` |
//! | zsh | `$ZDOTDIR/.zshrc` or `~/.zshrc` | marked block, `export PATH=…` |
//! | fish | `$XDG_CONFIG_HOME/fish/conf.d/iridis-elixir.fish` | whole file (Iridis's own) |
//! | Windows | the user `Path` in `HKCU\Environment` | two directories prepended; other entries kept as typed (`REG_EXPAND_SZ`) |
//!
//! Before an rc file is changed, its previous content is saved as `<file>.iridis-backup`;
//! the new content is written to a temporary file next to the target and renamed over it
//! (a symlinked rc file is edited at its target). The lines use `$HOME` when the install is
//! under the home directory, as `install.sh` prints them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ide_mix::HostEnv;

/// Opening marker of the block.
pub const BEGIN: &str = "# >>> Iridis: Elixir and Erlang/OTP >>>";
/// Closing marker of the block.
pub const END: &str = "# <<< Iridis: Elixir and Erlang/OTP <<<";

/// A shell whose profile can be edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    /// bash.
    Bash,
    /// zsh.
    Zsh,
    /// fish.
    Fish,
    /// Windows: the user `Path` environment variable.
    WindowsUserPath,
}

impl Shell {
    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::WindowsUserPath => "Windows user PATH",
        }
    }
}

/// The user's shells: `$SHELL` first, then any other shell whose rc file exists. Windows:
/// the user `Path` only.
pub fn shells(env: &HostEnv) -> Vec<Shell> {
    if cfg!(windows) {
        return vec![Shell::WindowsUserPath];
    }
    let mut out = Vec::new();
    let login = env.non_empty("SHELL").and_then(|s| {
        Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    });
    match login.as_deref() {
        Some("zsh") => out.push(Shell::Zsh),
        Some("bash") => out.push(Shell::Bash),
        Some("fish") => out.push(Shell::Fish),
        _ => {}
    }
    for s in [Shell::Zsh, Shell::Bash, Shell::Fish] {
        if !out.contains(&s) && target(s, env).is_some_and(|p| p.exists()) {
            out.push(s);
        }
    }
    if out.is_empty() {
        out.push(if cfg!(target_os = "macos") {
            Shell::Zsh
        } else {
            Shell::Bash
        });
    }
    out
}

/// The file edited for `shell` (`None` on Windows and without a home directory).
pub fn target(shell: Shell, env: &HostEnv) -> Option<PathBuf> {
    let home = env.home()?;
    Some(match shell {
        Shell::Bash if cfg!(target_os = "macos") => home.join(".bash_profile"),
        Shell::Bash => home.join(".bashrc"),
        Shell::Zsh => env.abs_path("ZDOTDIR").unwrap_or(home).join(".zshrc"),
        Shell::Fish => env
            .abs_path("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("fish")
            .join("conf.d")
            .join("iridis-elixir.fish"),
        Shell::WindowsUserPath => return None,
    })
}

/// A proposed edit: what will change, exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// The shell.
    pub shell: Shell,
    /// The file (`None` for the Windows registry).
    pub file: Option<PathBuf>,
    /// The exact text added (the block, the fish file, or the directories for Windows).
    pub lines: String,
    /// The directories put first on `PATH`, Elixir first.
    pub dirs: Vec<PathBuf>,
}

/// `path` written with `$HOME` when under `home` (forward slashes).
fn shell_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home
        && let Ok(rest) = path.strip_prefix(h)
    {
        return format!("$HOME/{}", rest.to_string_lossy().replace('\\', "/"));
    }
    path.to_string_lossy().into_owned()
}

/// Plans the edit for `shell` putting `elixir_bin` and `otp_bin` first on `PATH`.
pub fn plan(shell: Shell, env: &HostEnv, elixir_bin: &Path, otp_bin: &Path) -> Edit {
    let home = env.home();
    let dirs = vec![elixir_bin.to_owned(), otp_bin.to_owned()];
    let e = shell_path(elixir_bin, home.as_deref());
    let o = shell_path(otp_bin, home.as_deref());
    let lines = match shell {
        Shell::Bash | Shell::Zsh => format!("{BEGIN}\nexport PATH=\"{e}:{o}:$PATH\"\n{END}\n"),
        Shell::Fish => format!(
            "# Added by Iridis: Elixir and Erlang/OTP. Delete this file to undo.\n\
             set -gx PATH \"{e}\" \"{o}\" $PATH\n"
        ),
        Shell::WindowsUserPath => format!(
            "Prepend to your user Path (HKCU\\Environment):\n{}\n{}",
            elixir_bin.display(),
            otp_bin.display()
        ),
    };
    Edit {
        shell,
        file: target(shell, env),
        lines,
        dirs,
    }
}

/// `text` with the Iridis block replaced by `block` (or removed when `None`), or appended
/// when there was none.
pub fn splice(text: &str, block: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len() + 256);
    let mut inside = false;
    let mut replaced = false;
    for line in text.split_inclusive('\n') {
        let t = line.trim_end();
        if t == BEGIN {
            inside = true;
            if block.is_none() && out.ends_with("\n\n") {
                // The blank separator line [`splice`] added before the block.
                out.pop();
            }
            if let Some(b) = block
                && !replaced
            {
                out.push_str(b);
                replaced = true;
            }
            continue;
        }
        if inside {
            if t == END {
                inside = false;
            }
            continue;
        }
        out.push_str(line);
    }
    if let Some(b) = block
        && !replaced
    {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(b);
    }
    out
}

/// What [`apply`] changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The file written (its real path).
    pub file: Option<PathBuf>,
    /// The backup of its previous content, if it existed.
    pub backup: Option<PathBuf>,
}

/// Makes `edit` (the user confirmed it).
pub fn apply(edit: &Edit) -> io::Result<Applied> {
    match edit.shell {
        Shell::Fish => {
            let f = edit.file.as_ref().ok_or_else(no_home)?;
            write_file(f, &edit.lines)
        }
        Shell::Bash | Shell::Zsh => {
            let f = edit.file.as_ref().ok_or_else(no_home)?;
            let real = fs::canonicalize(f).unwrap_or_else(|_| f.clone());
            let old = match fs::read_to_string(&real) {
                Ok(t) => Some(t),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            let new = splice(old.as_deref().unwrap_or(""), Some(&edit.lines));
            write_file(&real, &new)
        }
        Shell::WindowsUserPath => win::prepend_user_path(&edit.dirs).map(|()| Applied {
            file: None,
            backup: None,
        }),
    }
}

/// Removes Iridis's block (or file) for `shell`.
pub fn remove(shell: Shell, env: &HostEnv, dirs: &[PathBuf]) -> io::Result<Applied> {
    match shell {
        Shell::Fish => {
            let f = target(shell, env).ok_or_else(no_home)?;
            match fs::remove_file(&f) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            Ok(Applied {
                file: Some(f),
                backup: None,
            })
        }
        Shell::Bash | Shell::Zsh => {
            let f = target(shell, env).ok_or_else(no_home)?;
            let real = fs::canonicalize(&f).unwrap_or(f);
            let old = fs::read_to_string(&real)?;
            write_file(&real, &splice(&old, None))
        }
        Shell::WindowsUserPath => win::remove_from_user_path(dirs).map(|()| Applied {
            file: None,
            backup: None,
        }),
    }
}

/// True if `shell`'s profile has Iridis's block (or file).
pub fn is_applied(shell: Shell, env: &HostEnv) -> bool {
    match shell {
        Shell::Fish => target(shell, env).is_some_and(|f| f.is_file()),
        Shell::Bash | Shell::Zsh => target(shell, env)
            .and_then(|f| fs::read_to_string(f).ok())
            .is_some_and(|t| t.lines().any(|l| l.trim_end() == BEGIN)),
        Shell::WindowsUserPath => false,
    }
}

fn no_home() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no home directory")
}

/// Backs up `path` (if it exists), then writes `text` atomically, keeping its permissions.
fn write_file(path: &Path, text: &str) -> io::Result<Applied> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p)?;
    }
    let mut backup = None;
    if path.is_file() {
        let b = path.with_file_name(format!(
            "{}.iridis-backup",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        fs::copy(path, &b)?;
        backup = Some(b);
    }
    // Through the one safe writer (ADR 1070): a dotfile manager's symlink (stow,
    // home-manager) stays a link and its target gets the block.
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-profile");
    ide_write::write(path, text.as_bytes(), &OPTS)?;
    Ok(Applied {
        file: Some(path.to_owned()),
        backup,
    })
}

#[cfg(windows)]
mod win {
    //! The user `Path` in `HKCU\Environment`, read without expanding (`%USERPROFILE%`
    //! entries stay as typed), written back as `REG_EXPAND_SZ`, then announced with
    //! `WM_SETTINGCHANGE` so new terminals and Explorer see it.
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, RRF_NOEXPAND,
        RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW,
        RegSetValueExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read(key: HKEY) -> io::Result<String> {
        let name = wide("Path");
        let mut len: u32 = 0;
        // SAFETY: valid key and NUL-terminated name; a null buffer asks for the size.
        let r = unsafe {
            RegGetValueW(
                key,
                std::ptr::null(),
                name.as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut len,
            )
        };
        if r == ERROR_FILE_NOT_FOUND {
            return Ok(String::new());
        }
        if r != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: the buffer holds `len` bytes.
        let r = unsafe {
            RegGetValueW(
                key,
                std::ptr::null(),
                name.as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if r != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(std::ffi::OsString::from_wide(&buf[..end])
            .to_string_lossy()
            .into_owned())
    }

    fn write(key: HKEY, value: &str) -> io::Result<()> {
        let name = wide("Path");
        let data: Vec<u16> = std::ffi::OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: valid key, name and data buffer of the given byte length.
        let r = unsafe {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_EXPAND_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if r != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        let env = wide("Environment");
        // SAFETY: broadcasting a settings change with a string parameter and a timeout.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                env.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                2000,
                std::ptr::null_mut(),
            );
        }
        Ok(())
    }

    fn with_key<T>(f: impl FnOnce(HKEY) -> io::Result<T>) -> io::Result<T> {
        let sub = wide("Environment");
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: opening a subkey of HKCU into `key`.
        let r = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                sub.as_ptr(),
                0,
                KEY_READ | KEY_WRITE,
                &mut key,
            )
        };
        if r != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        let out = f(key);
        // SAFETY: `key` was opened above.
        unsafe { RegCloseKey(key) };
        out
    }

    fn same(a: &str, b: &std::path::Path) -> bool {
        a.trim_end_matches('\\')
            .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches('\\'))
    }

    pub(super) fn prepend_user_path(dirs: &[PathBuf]) -> io::Result<()> {
        with_key(|k| {
            let old = read(k)?;
            let kept: Vec<&str> = old
                .split(';')
                .filter(|e| !e.is_empty() && !dirs.iter().any(|d| same(e, d)))
                .collect();
            let mut parts: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            parts.extend(kept.iter().map(|s| (*s).to_owned()));
            write(k, &parts.join(";"))
        })
    }

    pub(super) fn remove_from_user_path(dirs: &[PathBuf]) -> io::Result<()> {
        with_key(|k| {
            let old = read(k)?;
            let kept: Vec<&str> = old
                .split(';')
                .filter(|e| !e.is_empty() && !dirs.iter().any(|d| same(e, d)))
                .collect();
            write(k, &kept.join(";"))
        })
    }
}

#[cfg(not(windows))]
mod win {
    use std::io;
    use std::path::PathBuf;

    pub(super) fn prepend_user_path(_: &[PathBuf]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }

    pub(super) fn remove_from_user_path(_: &[PathBuf]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    /// VSC-02/03, JB-15 (ADR 1070): this writer goes through ide-write. A write that cannot
    /// finish (RLIMIT_FSIZE in a child, standing in for a full disk) leaves the file; a
    /// symbolic link is written through and kept; a read-only file is refused.
    #[cfg(unix)]
    #[test]
    fn safe_write_full_disk_keeps_the_file() {
        ide_write::fault::in_child(
            "profile::tests::safe_write_full_disk_keeps_the_file",
            || {
                let d =
                    std::env::temp_dir().join(format!("hh-safe-prof-full-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&d);
                std::fs::create_dir_all(&d).unwrap();
                let p = d.join("big.ex");
                let original = vec![b'o'; 88_000];
                std::fs::write(&p, &original).unwrap();
                ide_write::fault::limit_file_size(32_768);
                let text = "n".repeat(90_000);
                let r = write_file(&p, &text);
                let now = std::fs::read(&p).unwrap();
                let _ = std::fs::remove_dir_all(&d);
                assert!(r.is_err(), "the write cannot fit");
                assert!(now == original, "the file is now {} bytes", now.len());
            },
        );
    }

    #[cfg(unix)]
    #[test]
    fn safe_write_symlink_and_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = std::env::temp_dir().join(format!("hh-safe-prof-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real/a.ex");
        std::fs::write(&real, "old\n").unwrap();
        let link = d.join("a.ex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let text = "new\n".to_owned();
        let r = write_file(&link, &text);
        assert!(r.is_ok());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new\n");
        let ro = d.join("ro.ex");
        std::fs::write(&ro, "ro\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let text = "changed\n".to_owned();
        let r = write_file(&ro, &text);
        let now = std::fs::read_to_string(&ro).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(r.is_err(), "a read-only file is refused");
        assert_eq!(now, "ro\n");
    }

    use super::*;

    fn env(home: &Path, shell: &str) -> HostEnv {
        HostEnv::from_vars([("HOME", home.as_os_str()), ("SHELL", shell.as_ref())])
    }

    #[test]
    fn lines_are_exact_and_home_relative() {
        let e = env(Path::new("/home/u"), "/bin/zsh");
        let ed = plan(
            Shell::Zsh,
            &e,
            Path::new("/home/u/.elixir-install/installs/elixir/1.20.5-otp-29/bin"),
            Path::new("/home/u/.elixir-install/installs/otp/29.2/bin"),
        );
        assert_eq!(
            ed.lines,
            "# >>> Iridis: Elixir and Erlang/OTP >>>\n\
             export PATH=\"$HOME/.elixir-install/installs/elixir/1.20.5-otp-29/bin:$HOME/.elixir-install/installs/otp/29.2/bin:$PATH\"\n\
             # <<< Iridis: Elixir and Erlang/OTP <<<\n"
        );
        assert_eq!(ed.file, Some(PathBuf::from("/home/u/.zshrc")));
        let f = plan(
            Shell::Fish,
            &e,
            Path::new("/opt/e/bin"),
            Path::new("/opt/o/bin"),
        );
        assert!(
            f.lines
                .contains("set -gx PATH \"/opt/e/bin\" \"/opt/o/bin\" $PATH")
        );
        assert_eq!(
            f.file,
            Some(PathBuf::from(
                "/home/u/.config/fish/conf.d/iridis-elixir.fish"
            ))
        );
        assert_eq!(shells(&e)[0], Shell::Zsh);
    }

    #[test]
    fn splice_appends_replaces_and_removes() {
        let b1 = format!("{BEGIN}\nexport PATH=\"a:$PATH\"\n{END}\n");
        let b2 = format!("{BEGIN}\nexport PATH=\"b:$PATH\"\n{END}\n");
        let orig = "alias ll='ls -l'\nexport EDITOR=vi";
        let once = splice(orig, Some(&b1));
        assert_eq!(once, format!("{orig}\n\n{b1}"));
        let twice = splice(&once, Some(&b2));
        assert_eq!(twice, format!("{orig}\n\n{b2}"));
        assert!(!twice.contains("a:$PATH"));
        let removed = splice(&twice, None);
        assert_eq!(removed, format!("{orig}\n"));
        assert_eq!(splice("", Some(&b1)), b1);
    }

    #[test]
    fn apply_backs_up_follows_symlinks_and_removes() {
        let d = std::env::temp_dir().join(format!("ide-toolchain-prof-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let home = d.join("home");
        let dots = d.join("dotfiles");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&dots).unwrap();
        fs::write(dots.join("bashrc"), "export A=1\n").unwrap();
        std::os::unix::fs::symlink(dots.join("bashrc"), home.join(".bashrc")).unwrap();
        let e = env(&home, "/bin/bash");
        if cfg!(target_os = "macos") {
            return; // bash uses .bash_profile there; the logic is the same
        }
        let ed = plan(Shell::Bash, &e, &home.join("x/bin"), &home.join("y/bin"));
        assert!(!is_applied(Shell::Bash, &e));
        let a = apply(&ed).unwrap();
        assert_eq!(a.file.as_deref(), Some(dots.join("bashrc").as_path()));
        assert!(home.join(".bashrc").is_symlink(), "symlink kept");
        assert_eq!(
            fs::read_to_string(a.backup.unwrap()).unwrap(),
            "export A=1\n"
        );
        let text = fs::read_to_string(home.join(".bashrc")).unwrap();
        assert!(text.starts_with("export A=1\n") && text.contains("$HOME/x/bin:$HOME/y/bin"));
        assert!(is_applied(Shell::Bash, &e));
        apply(&ed).unwrap(); // idempotent
        assert_eq!(fs::read_to_string(home.join(".bashrc")).unwrap(), text);
        remove(Shell::Bash, &e, &[]).unwrap();
        assert_eq!(
            fs::read_to_string(home.join(".bashrc")).unwrap(),
            "export A=1\n"
        );
        assert!(!is_applied(Shell::Bash, &e));
        // fish: Iridis's own file.
        let f = plan(Shell::Fish, &e, &home.join("x/bin"), &home.join("y/bin"));
        apply(&f).unwrap();
        assert!(is_applied(Shell::Fish, &e));
        remove(Shell::Fish, &e, &[]).unwrap();
        assert!(!is_applied(Shell::Fish, &e));
        let _ = fs::remove_dir_all(&d);
    }
}
