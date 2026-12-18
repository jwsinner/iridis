//! Find the Elixir toolchain on `PATH` and read its version.
//!
//! Blocking: run it off the UI thread. It spawns one short process (`elixir --version`), killed
//! after a timeout. On Windows `elixir` is a batch file (`elixir.bat`), which `Command` does not
//! resolve through `PATHEXT`, so the search is done here; the child gets `CREATE_NO_WINDOW` so a
//! GUI-subsystem parent doesn't flash a console window.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Outcome of [`probe_elixir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElixirProbe {
    /// `elixir` was found and reported a version.
    Found {
        /// Path of the `elixir` executable or script.
        path: PathBuf,
        /// Elixir version, e.g. `1.17.2`.
        version: String,
        /// Erlang/OTP release, e.g. `27`, if reported.
        otp: Option<String>,
    },
    /// `elixir` was found but `--version` failed or timed out.
    Broken {
        /// Path of the `elixir` executable or script.
        path: PathBuf,
        /// What went wrong.
        reason: String,
    },
    /// No `elixir` on `PATH`.
    NotFound,
}

/// Executable names to try for `name` on this platform.
fn candidates(name: &str) -> Vec<String> {
    if cfg!(windows) {
        ["bat", "cmd", "exe"]
            .iter()
            .map(|ext| [name, ".", ext].concat())
            .collect()
    } else {
        vec![name.to_owned()]
    }
}

/// Search `path_var` (a `PATH`-style list) for `name`.
pub fn find_on_path(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    let names = candidates(name);
    std::env::split_paths(path_var)
        .find_map(|dir| names.iter().map(|n| dir.join(n)).find(|p| is_executable(p)))
}

fn is_executable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Parse `elixir --version` output into `(elixir_version, otp_release)`.
pub fn parse_version(output: &str) -> Option<(String, Option<String>)> {
    let elixir = output.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("Elixir ")?;
        Some(rest.split_whitespace().next()?.to_owned())
    })?;
    let otp = output.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("Erlang/OTP ")?;
        Some(rest.split_whitespace().next()?.to_owned())
    });
    Some((elixir, otp))
}

/// Find `elixir` on `PATH` and run `elixir --version` with `timeout`.
pub fn probe_elixir(timeout: Duration) -> ElixirProbe {
    let Some(path_var) = std::env::var_os("PATH") else {
        return ElixirProbe::NotFound;
    };
    let Some(path) = find_on_path("elixir", &path_var) else {
        return ElixirProbe::NotFound;
    };
    match run_version(&path, timeout) {
        Ok(out) => match parse_version(&out) {
            Some((version, otp)) => ElixirProbe::Found { path, version, otp },
            None => ElixirProbe::Broken {
                path,
                reason: "unrecognized `elixir --version` output".into(),
            },
        },
        Err(reason) => ElixirProbe::Broken { path, reason },
    }
}

fn run_version(path: &Path, timeout: Duration) -> Result<String, String> {
    let mut cmd = Command::new(path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Read stdout on a helper thread so a chatty child can't block on a full pipe.
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                return if status.success() || !out.is_empty() {
                    Ok(out)
                } else {
                    Err(["exited with ", &status.to_string()].concat())
                };
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_output() {
        let out = "Erlang/OTP 27 [erts-15.0] [source] [64-bit] [smp:16:16]\n\nElixir 1.17.2 (compiled with Erlang/OTP 27)\n";
        assert_eq!(
            parse_version(out),
            Some(("1.17.2".into(), Some("27".into())))
        );
        assert_eq!(parse_version("garbage"), None);
    }

    #[test]
    fn missing_on_empty_path() {
        assert_eq!(find_on_path("elixir", OsStr::new("")), None);
    }

    #[cfg(unix)]
    #[test]
    fn probes_a_fake_elixir() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(["ide-mix-test-", &std::process::id().to_string()].concat());
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("elixir");
        std::fs::write(&script, "#!/bin/sh\necho 'Erlang/OTP 26 [erts-14]'\necho\necho 'Elixir 1.16.0 (compiled with Erlang/OTP 26)'\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let found = find_on_path("elixir", dir.as_os_str()).unwrap();
        let out = run_version(&found, Duration::from_secs(5)).unwrap();
        assert_eq!(parse_version(&out).unwrap().0, "1.16.0");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
