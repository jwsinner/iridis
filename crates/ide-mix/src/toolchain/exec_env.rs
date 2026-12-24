//! The environment asdf gives a tool's shims (IEX-01, ADR 1121).
//!
//! asdf runs a plugin's `bin/exec-env` before every shim call, with `ASDF_INSTALL_TYPE`,
//! `ASDF_INSTALL_VERSION` and `ASDF_INSTALL_PATH` set. asdf-elixir's script gives each
//! Elixir version its own Mix home: `MIX_HOME` defaults to `<install>/.mix` and
//! `MIX_ARCHIVES` to `$MIX_HOME/archives`, each only when unset. So `mix local.hex` from a
//! terminal puts Hex under the install, and Iridis, which runs the resolved `mix` directly,
//! found no Hex ("Shall I install Hex?", then a failed job).
//!
//! When the resolved `elixir` lives in asdf's installs directory and the plugin has the
//! script, a trusted resolution sources it in `bash` (as asdf does) with exactly the
//! environment the toolchain's children get, and keeps what it changed. Untrusted projects
//! run nothing (G9): the script is plugin code.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ide_proc::Supervisor;

use crate::decl::ToolName;
use crate::env::HostEnv;
use crate::manager::Manager;
use crate::run;
use crate::trust::TrustedProject;

/// Variables the shell sets for itself, and asdf's own: never taken from the script.
const SHELL_OWN: &[&str] = &[
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "PATH",
    "ASDF_INSTALL_TYPE",
    "ASDF_INSTALL_VERSION",
    "ASDF_INSTALL_PATH",
];

/// Separates anything the script printed from the environment dump.
const MARK: &str = "\u{1}IRIDIS-EXEC-ENV\u{1}";

/// An asdf install `elixir` belongs to: `(<install dir>, <version>, <plugin's exec-env>)`.
pub(super) fn asdf_install(env: &HostEnv, elixir: &Path) -> Option<(PathBuf, String, PathBuf)> {
    let data = Manager::Asdf.data_dir(env)?;
    let installs = crate::search::real_path(&data.join("installs").join(ToolName::Elixir.as_str()));
    let install = elixir.parent()?.parent()?;
    if crate::search::real_path(install.parent()?) != installs {
        return None;
    }
    let version = install.file_name()?.to_str()?.to_owned();
    let script = data
        .join("plugins")
        .join(ToolName::Elixir.as_str())
        .join("bin")
        .join("exec-env");
    script
        .is_file()
        .then(|| (install.to_owned(), version, script))
}

/// What the plugin's `exec-env` sets, given the children's environment `base` (the host's,
/// with `overrides` applied). `Err` explains a failure.
pub(super) fn capture(
    sup: &Supervisor,
    grant: Option<&TrustedProject>,
    host: &HostEnv,
    overrides: &[(OsString, OsString)],
    install: &(PathBuf, String, PathBuf),
    timeout: std::time::Duration,
) -> Result<Vec<(OsString, OsString)>, String> {
    let (dir, version, script) = install;
    let bash = host
        .path()
        .and_then(|p| crate::toolchain::find_on_path("bash", p))
        .or_else(|| {
            ["/bin/bash", "/usr/bin/bash", "/usr/local/bin/bash"]
                .into_iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
        })
        .ok_or("bash was not found")?;
    let mut spec = host.command(&bash);
    for (k, v) in overrides {
        spec = spec.env(k, v);
    }
    // Bash's own listing (no `env -0`, which older macOS lacks): NUL-separated, so values
    // with newlines survive.
    let body = format!(
        ". \"$1\" </dev/null >&2; printf '%s\\0' '{MARK}'; \
         for n in $(compgen -e); do printf '%s=%s\\0' \"$n\" \"${{!n}}\"; done"
    );
    let spec = spec
        .args(["--noprofile", "--norc", "-c", &body, "exec-env"])
        .arg(script)
        .env("ASDF_INSTALL_TYPE", "version")
        .env("ASDF_INSTALL_VERSION", version)
        .env("ASDF_INSTALL_PATH", dir)
        .cwd(dir);
    let out = run::capture(sup, grant, spec, timeout).map_err(|e| e.to_string())?;
    if !out.success() {
        return Err(format!(
            "exit {:?}\n{}",
            out.exit,
            run::tail(&out.stderr, 10)
        ));
    }
    let dump = out
        .stdout
        .split_once(&format!("{MARK}\0"))
        .map(|(_, d)| d)
        .ok_or("the script's environment was not printed")?;
    let before = |name: &str| {
        overrides
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .or_else(|| host.var(name).map(OsString::from))
    };
    Ok(parse(dump)
        .into_iter()
        .filter(|(k, v)| {
            !SHELL_OWN.contains(&k.as_str())
                && !k.starts_with("BASH")
                && !v.contains('\u{FFFD}')
                && before(k).as_deref() != Some(std::ffi::OsStr::new(v))
        })
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect())
}

/// The NUL-separated `NAME=value` listing as pairs.
fn parse(dump: &str) -> Vec<(String, String)> {
    dump.split('\0')
        .filter_map(|e| e.split_once('='))
        .filter(|(k, _)| !k.is_empty() && !k.contains('\n'))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_nul_separated_values_with_newlines_and_equals() {
        let d = "A=1\0B=x=y\0C=line1\nline2\0=bad\0\0";
        assert_eq!(
            parse(d),
            [
                ("A".into(), "1".into()),
                ("B".into(), "x=y".into()),
                ("C".into(), "line1\nline2".into())
            ]
        );
    }
}
