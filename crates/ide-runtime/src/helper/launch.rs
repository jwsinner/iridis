//! Shipping and loading the helper (spec §8.8.1; ADRs 0105, 0106).
//!
//! The helper's beams are compiled once with the oldest OTP in the window (27) and
//! committed (`helper/ebin`, checked by `cargo xtask helper --check`); this crate embeds
//! them, and [`HelperDist::install`] writes them to a cache directory the first time
//! (content-addressed, so concurrent IDEs and upgrades never see a half-written set).
//! [`injection_env`] appends `-pa "<ebin>" -s iridis_helper start` to the `ERL_AFLAGS`
//! the VM would inherit: erlexec reads it on every OS with the same quoting rules, so cache
//! paths with spaces work; the helper loads all its modules at boot (before Mix prunes code
//! paths) and restores the original `ERL_AFLAGS` so VMs the user's code starts are not
//! instrumented. Nothing is added to the user's project, deps or `_build`.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ide_proc::CommandSpec;

use super::protocol::ENV_PREFIX;

/// Helper version (also in its HELLO agent string).
pub const HELPER_VSN: &str = "0.2.0";

/// Variable holding the original `ERL_AFLAGS` for the helper to restore: `1<value>` or `0`.
pub const RESTORE_VAR: &str = "IRIDIS_RUNTIME_ERL_AFLAGS";

/// The committed beams (compiled by OTP 27's `erlc +deterministic`): the helper, the
/// debug engine (`iridis_dbg*`, loaded at boot, started only on a DEBUG request; ADR 0525)
/// and the macro viewer's scratch module (enabled only in a scratch VM; ADR 0500), and
/// readable output's Logger handler (O-01; ADR 0797).
pub const BEAMS: [(&str, &[u8]); 22] = [
    (
        "iridis_dbg.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg.beam"),
    ),
    (
        "iridis_dbg_beam.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_beam.beam"),
    ),
    (
        "iridis_dbg_channel_beam.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_channel_beam.beam"),
    ),
    (
        "iridis_dbg_crash.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_crash.beam"),
    ),
    (
        "iridis_dbg_trace.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_trace.beam"),
    ),
    (
        "iridis_dbg_watch.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_watch.beam"),
    ),
    (
        "iridis_dbg_capture.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_capture.beam"),
    ),
    (
        "iridis_dbg_channel.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_channel.beam"),
    ),
    (
        "iridis_dbg_compile.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_compile.beam"),
    ),
    (
        "iridis_dbg_eval.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_eval.beam"),
    ),
    (
        "iridis_dbg_guard.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_guard.beam"),
    ),
    (
        "iridis_dbg_lines.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_lines.beam"),
    ),
    (
        "iridis_dbg_step.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_step.beam"),
    ),
    (
        "iridis_dbg_table.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_table.beam"),
    ),
    (
        "iridis_dbg_vars.beam",
        include_bytes!("../../../../helper/ebin/iridis_dbg_vars.beam"),
    ),
    (
        "iridis_helper.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper.beam"),
    ),
    (
        "iridis_helper_ops.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper_ops.beam"),
    ),
    (
        "iridis_helper_term.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper_term.beam"),
    ),
    (
        "iridis_helper_scratch.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper_scratch.beam"),
    ),
    (
        "iridis_helper_live.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper_live.beam"),
    ),
    (
        "iridis_helper_log.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper_log.beam"),
    ),
    (
        "iridis_helper_clause.beam",
        include_bytes!("../../../../helper/ebin/iridis_helper_clause.beam"),
    ),
];

/// FNV-1a over the embedded beams (names and contents): the install directory's key.
pub fn beams_hash() -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (name, bytes) in BEAMS {
        for &c in name.as_bytes().iter().chain(bytes.iter()) {
            h ^= c as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// The default cache root: `$XDG_CACHE_HOME/iridis` (or `~/.cache/iridis`),
/// `~/Library/Caches/Iridis`, `%LOCALAPPDATA%\Iridis\cache` (the same root as the ExUnit
/// formatter's cache).
pub fn default_cache_dir() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        var("LOCALAPPDATA").map(|p| p.join("Iridis").join("cache"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|p| p.join("Library").join("Caches").join("Iridis"))
    } else {
        var("XDG_CACHE_HOME")
            .or_else(|| var("HOME").map(|h| h.join(".cache")))
            .map(|p| p.join("iridis"))
    }
}

/// Where the helper's beams are on disk.
///
/// Invariant: `ebin` contains every beam of [`BEAMS`] (for [`HelperDist::install`]); a
/// directory given to [`HelperDist::from_ebin`] is trusted as is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperDist {
    ebin: PathBuf,
}

impl HelperDist {
    /// Writes the embedded beams under `cache_root` unless already there, and returns
    /// their location: `<cache_root>/runtime-helper-<vsn>-<hash>/ebin`. Written to a
    /// private temporary directory first, stamped, then renamed into place.
    pub fn install(cache_root: &Path) -> io::Result<HelperDist> {
        let mut name = String::with_capacity(48);
        let _ = write!(name, "runtime-helper-{HELPER_VSN}-{:016x}", beams_hash());
        let dir = cache_root.join(&name);
        let ebin = dir.join("ebin");
        if is_complete(&dir) {
            return Ok(HelperDist { ebin });
        }
        fs::create_dir_all(cache_root)?;
        // A directory without a stamp or with missing beams was damaged (cache cleaners,
        // partial restores): installs only ever appear complete, by rename. Move it aside
        // atomically, then delete it.
        if dir.exists() {
            let mut stale = String::with_capacity(64);
            let _ = write!(stale, ".{name}.stale-{}", std::process::id());
            let stale = cache_root.join(stale);
            if fs::rename(&dir, &stale).is_ok() {
                let _ = fs::remove_dir_all(&stale);
            }
        }
        let mut tmp_name = String::with_capacity(64);
        let _ = write!(
            tmp_name,
            ".{name}.tmp-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64)
        );
        let tmp = cache_root.join(tmp_name);
        let result = (|| {
            fs::create_dir_all(tmp.join("ebin"))?;
            for (file, bytes) in BEAMS {
                fs::write(tmp.join("ebin").join(file), bytes)?;
            }
            fs::write(tmp.join("stamp"), HELPER_VSN)?;
            fs::rename(&tmp, &dir)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&tmp);
            // Another process may have installed the same content first.
            if !is_complete(&dir) {
                result?;
            }
        }
        Ok(HelperDist { ebin })
    }

    /// Uses beams already in `ebin` (e.g. the repository's `helper/ebin` in development).
    pub fn from_ebin(ebin: impl Into<PathBuf>) -> HelperDist {
        HelperDist { ebin: ebin.into() }
    }

    /// The directory passed with `-pa`.
    pub fn ebin(&self) -> &Path {
        &self.ebin
    }

    /// Every beam of [`BEAMS`] is in [`ebin`](Self::ebin) (a few stat calls). A VM started
    /// with `-s iridis_helper start` and no helper module fails to boot, so callers check
    /// this right before injecting.
    pub fn is_complete(&self) -> bool {
        BEAMS.iter().all(|(file, _)| self.ebin.join(file).is_file())
    }
}

/// Whether `dir` holds a finished install: the stamp and every beam at its embedded size.
fn is_complete(dir: &Path) -> bool {
    dir.join("stamp").is_file()
        && BEAMS.iter().all(|(file, bytes)| {
            fs::metadata(dir.join("ebin").join(file)).is_ok_and(|m| m.len() == bytes.len() as u64)
        })
}

/// Why the helper cannot be injected.
#[derive(Debug, PartialEq, Eq)]
pub enum InjectError {
    /// The beam path or the existing `ERL_AFLAGS` is not valid Unicode.
    NotUnicode,
    /// The beam path contains both `"` and `'`, which `ERL_AFLAGS` cannot quote.
    Unquotable(PathBuf),
}

impl std::fmt::Display for InjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InjectError::NotUnicode => f.write_str("helper path or ERL_AFLAGS is not Unicode"),
            InjectError::Unquotable(p) => write!(f, "cannot quote {} in ERL_AFLAGS", p.display()),
        }
    }
}

impl std::error::Error for InjectError {}

/// The `ERL_AFLAGS` value and restore variable that load and start the helper, given the
/// `ERL_AFLAGS` the VM would otherwise get (`existing`). The channel variables
/// (`IRIDIS_RUNTIME_PORT`/`_TOKEN`) come from the listener.
pub fn injection_env(
    dist: &HelperDist,
    existing: Option<&OsStr>,
) -> Result<[(OsString, OsString); 2], InjectError> {
    let path = dist.ebin.to_str().ok_or(InjectError::NotUnicode)?;
    // erlexec: inside "..." everything but `"` is literal (backslashes too, so Windows
    // paths need no escaping); inside '...' everything but `'` is.
    let q = if !path.contains('"') {
        '"'
    } else if !path.contains('\'') {
        '\''
    } else {
        return Err(InjectError::Unquotable(dist.ebin.clone()));
    };
    let mut ours = String::with_capacity(path.len() + 40);
    ours.push_str("-pa ");
    ours.push(q);
    ours.push_str(path);
    ours.push(q);
    ours.push_str(" -s iridis_helper start");
    let (value, restore) = match existing {
        Some(v) if !v.is_empty() => {
            let v = v.to_str().ok_or(InjectError::NotUnicode)?;
            let mut value = String::with_capacity(v.len() + 1 + ours.len());
            value.push_str(v);
            value.push(' ');
            value.push_str(&ours);
            let mut restore = String::with_capacity(v.len() + 1);
            restore.push('1');
            restore.push_str(v);
            (value, restore)
        }
        _ => (ours, "0".to_owned()),
    };
    Ok([
        ("ERL_AFLAGS".into(), value.into()),
        (RESTORE_VAR.into(), restore.into()),
    ])
}

/// `ERL_AFLAGS` as the child of `spec` would see it: the spec's own setting, else the IDE's
/// environment (unless the spec clears it).
pub fn effective_erl_aflags(spec: &CommandSpec) -> Option<OsString> {
    match spec.get_env("ERL_AFLAGS") {
        Some(v) => v.map(OsStr::to_owned),
        None => std::env::var_os("ERL_AFLAGS"),
    }
}

/// Adds the helper to `spec` (any `elixir`, `mix`, `iex` or `erl` command): the injection
/// variables, appended to the `ERL_AFLAGS` it would inherit, plus the channel variables
/// `channel_env` (from [`RuntimeListener::env_vars`](super::RuntimeListener::env_vars)).
pub fn instrument(
    spec: CommandSpec,
    dist: &HelperDist,
    channel_env: &[(String, String)],
) -> Result<CommandSpec, InjectError> {
    let existing = effective_erl_aflags(&spec);
    let mut spec = spec;
    for (k, v) in injection_env(dist, existing.as_deref())? {
        spec = spec.env(k, v);
    }
    for (k, v) in channel_env {
        debug_assert!(k.starts_with(ENV_PREFIX));
        spec = spec.env(k, v);
    }
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injection_appends_and_quotes() {
        let d = HelperDist::from_ebin("/c/My Cache/ebin");
        let env = injection_env(&d, None).unwrap();
        assert_eq!(
            env[0].1,
            OsString::from("-pa \"/c/My Cache/ebin\" -s iridis_helper start")
        );
        assert_eq!(env[1].1, OsString::from("0"));
        let d = HelperDist::from_ebin("/x/it\"s");
        let env = injection_env(&d, Some(OsStr::new("+S 2"))).unwrap();
        assert_eq!(
            env[0].1,
            OsString::from("+S 2 -pa '/x/it\"s' -s iridis_helper start")
        );
        assert_eq!(env[1].1, OsString::from("1+S 2"));
        assert!(injection_env(&HelperDist::from_ebin("/a'\"b"), None).is_err());
    }

    #[test]
    fn instrument_appends_to_the_specs_own_value() {
        let d = HelperDist::from_ebin("/h/ebin");
        let spec = CommandSpec::new("mix").env("ERL_AFLAGS", "-kernel x y");
        let spec = instrument(spec, &d, &[("IRIDIS_RUNTIME_PORT".into(), "1".into())]).unwrap();
        assert_eq!(
            spec.get_env("ERL_AFLAGS"),
            Some(Some(OsStr::new(
                "-kernel x y -pa \"/h/ebin\" -s iridis_helper start"
            )))
        );
        assert_eq!(
            spec.get_env(RESTORE_VAR),
            Some(Some(OsStr::new("1-kernel x y")))
        );
        assert_eq!(
            spec.get_env("IRIDIS_RUNTIME_PORT"),
            Some(Some(OsStr::new("1")))
        );
    }

    #[test]
    fn install_is_idempotent_and_complete() {
        let root = std::env::temp_dir().join({
            let mut s = String::from("iridis-helper-install-");
            let _ = write!(s, "{}", std::process::id());
            s
        });
        let _ = fs::remove_dir_all(&root);
        let a = HelperDist::install(&root).unwrap();
        let b = HelperDist::install(&root).unwrap();
        assert_eq!(a, b);
        for (file, bytes) in BEAMS {
            assert_eq!(fs::read(a.ebin().join(file)).unwrap(), bytes);
        }
        // A damaged install (beam missing; then stamp missing) is replaced, not trusted.
        fs::remove_file(a.ebin().join(BEAMS[1].0)).unwrap();
        assert_eq!(HelperDist::install(&root).unwrap(), a);
        fs::remove_file(a.ebin().parent().unwrap().join("stamp")).unwrap();
        assert_eq!(HelperDist::install(&root).unwrap(), a);
        for (file, bytes) in BEAMS {
            assert_eq!(fs::read(a.ebin().join(file)).unwrap(), bytes);
        }
        let _ = fs::remove_dir_all(&root);
    }
}
