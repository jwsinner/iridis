//! The Elixir formatter: embedded sources, per-toolchain compilation into a cache, and the
//! environment that loads it into a test VM (ADR 0092).
//!
//! The sources in `formatter/lib` are compiled into this crate. On first use with a
//! toolchain, [`FormatterCache::ensure`] compiles them with that toolchain's own `elixirc`
//! into `<cache>/elixir-<major>.<minor>-otp-<major>-<hash>/ebin` (the hash covers the
//! sources, so an IDE update recompiles). Later runs reuse the directory. Nothing is ever
//! written into the user's project.
//!
//! [`injection_env`] builds the variables that put the formatter into `mix test`:
//! `ERL_AFLAGS` gets `-pa "<ebin>" -s Elixir.Iridis.ExUnit.Boot start` appended (the boot
//! hook preloads the modules before Mix prunes code paths, and restores `ERL_AFLAGS` so
//! VMs the tests start do not load it), plus the channel's port and token.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::{ToolKind, Toolchain};
use ide_proc::{CommandSpec, ExitInfo, StdioMode, Supervisor};

/// Module the IDE passes to `mix test --formatter`.
pub const FORMATTER_MODULE: &str = "Iridis.ExUnitFormatter";

/// Source files, as `(file name, contents)`.
pub const SOURCES: &[(&str, &str)] = &[
    (
        "boot.ex",
        include_str!("../../../formatter/lib/iridis/ex_unit/boot.ex"),
    ),
    (
        "channel.ex",
        include_str!("../../../formatter/lib/iridis/ex_unit/channel.ex"),
    ),
    (
        "event.ex",
        include_str!("../../../formatter/lib/iridis/ex_unit/event.ex"),
    ),
    (
        "debug.ex",
        include_str!("../../../formatter/lib/iridis/ex_unit/debug.ex"),
    ),
    (
        "ex_unit_formatter.ex",
        include_str!("../../../formatter/lib/iridis/ex_unit_formatter.ex"),
    ),
];

/// Beams the compile must produce (checked before a cache entry is used).
const BEAMS: &[&str] = &[
    "Elixir.Iridis.ExUnit.Boot.beam",
    "Elixir.Iridis.ExUnit.Channel.beam",
    "Elixir.Iridis.ExUnit.Event.beam",
    "Elixir.Iridis.ExUnit.Debug.beam",
    "Elixir.Iridis.ExUnitFormatter.beam",
];

/// Marker written last: a directory without it is an interrupted compile.
const STAMP: &str = "iridis-formatter.ok";

/// FNV-1a over the sources: the cache key's content part.
pub fn source_hash() -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (name, text) in SOURCES {
        for b in name.bytes().chain([0u8]).chain(text.bytes()) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The platform's per-user cache directory for Iridis (`$XDG_CACHE_HOME/iridis`,
/// `~/Library/Caches/Iridis`, `%LOCALAPPDATA%\Iridis\cache`), or `None` if the environment
/// names none.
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

/// Compiled formatters, one directory per (Elixir minor, OTP major, source hash).
#[derive(Clone, Debug)]
pub struct FormatterCache {
    root: PathBuf,
}

/// Why the formatter could not be prepared.
#[derive(Debug)]
pub enum PrepareError {
    /// The toolchain's Elixir or OTP version is unknown (run a trusted resolve first).
    UnknownVersion,
    /// No `elixirc` next to the resolved `elixir`.
    NoCompiler(PathBuf),
    /// `elixirc` failed; its output.
    CompileFailed {
        /// Exit status.
        exit: Option<ExitInfo>,
        /// Combined output (bounded).
        output: String,
    },
    /// The compile did not finish in time.
    Timeout,
    /// The toolchain may not run (resolved for an untrusted project, or its trust was
    /// revoked): nothing was spawned (ADR 0131).
    Untrusted,
    /// File system or spawn error.
    Io(io::Error),
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownVersion => f.write_str("Elixir/OTP version unknown"),
            Self::NoCompiler(p) => write!(f, "no elixirc at {}", p.display()),
            Self::CompileFailed { exit, output } => {
                write!(
                    f,
                    "compiling the ExUnit formatter failed ({exit:?}): {output}"
                )
            }
            Self::Timeout => f.write_str("compiling the ExUnit formatter timed out"),
            Self::Untrusted => f.write_str(
                "the folder is not trusted: its toolchain does not run (nothing was started)",
            ),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PrepareError {}

impl From<io::Error> for PrepareError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A ready formatter for one toolchain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    /// Directory with the `.beam` files (goes on the code path).
    pub ebin: PathBuf,
    /// True if this call compiled it (first use with this toolchain).
    pub compiled: bool,
    /// Time spent (compile, or just the cache check).
    pub elapsed: Duration,
}

impl FormatterCache {
    /// A cache under `root` (created on first compile).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The cache root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory name for a toolchain: `elixir-1.20-otp-29-<hash>`.
    pub fn key(toolchain: &Toolchain) -> Option<String> {
        let ex = toolchain.versions.elixir.as_ref()?;
        let otp = toolchain.versions.otp.as_ref()?;
        Some(format!(
            "elixir-{}.{}-otp-{}-{:016x}",
            ex.major,
            ex.minor,
            otp.major,
            source_hash()
        ))
    }

    /// Returns the compiled formatter for `toolchain`, compiling it with the toolchain's
    /// `elixirc` if this cache has none yet. Safe to call concurrently (also from two IDE
    /// processes): each compile writes a private directory and renames it into place.
    /// Blocks for the compile (about a second); call it from a background thread, ideally
    /// when the toolchain is resolved, so the first test run does not wait. Refused with
    /// [`PrepareError::Untrusted`] for a toolchain that may not run (resolved for an
    /// untrusted project, or revoked); a trusted project's compile is spawned through its
    /// token.
    pub fn ensure(
        &self,
        sup: &Supervisor,
        toolchain: &Toolchain,
    ) -> Result<Prepared, PrepareError> {
        let t0 = Instant::now();
        // A toolchain that may not run (untrusted, revoked) gets nothing, cached or not:
        // the formatter is only ever loaded into that toolchain's runs (ADR 0131).
        if !toolchain.trust.may_run() {
            return Err(PrepareError::Untrusted);
        }
        let key = Self::key(toolchain).ok_or(PrepareError::UnknownVersion)?;
        let dir = self.root.join(&key);
        let ebin = dir.join("ebin");
        if is_complete(&ebin) {
            return Ok(Prepared {
                ebin,
                compiled: false,
                elapsed: t0.elapsed(),
            });
        }
        let elixir = toolchain
            .tool(ToolKind::Elixir)
            .ok_or(PrepareError::UnknownVersion)?;
        let elixirc = elixirc_next_to(&elixir.path);
        if !elixirc.is_file() {
            return Err(PrepareError::NoCompiler(elixirc));
        }
        std::fs::create_dir_all(&self.root)?;
        let tmp = self.root.join(format!(
            ".tmp-{key}-{}-{:x}",
            std::process::id(),
            t0.elapsed().as_nanos() ^ u128::from(source_hash())
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let tmp_ebin = tmp.join("ebin");
        std::fs::create_dir_all(&src)?;
        std::fs::create_dir_all(&tmp_ebin)?;
        let mut files = Vec::with_capacity(SOURCES.len());
        for (name, text) in SOURCES {
            let p = src.join(name);
            std::fs::write(&p, text)?;
            files.push(p);
        }
        // Compiling Iridis's formatter is Iridis's own work: no crash dump (ADR 1200).
        let spec =
            ide_mix::child_env::no_crash_dump(toolchain.apply_env(CommandSpec::new(&elixirc)))
                .arg("--ignore-module-conflict")
                .arg("-o")
                .arg(&tmp_ebin)
                .args(&files)
                .cwd(&tmp)
                .stdout(StdioMode::Piped)
                .stderr(StdioMode::Piped);
        let result = run_bounded(sup, toolchain, &spec, Duration::from_secs(120));
        let result = result.and_then(|()| {
            if BEAMS.iter().all(|b| tmp_ebin.join(b).is_file()) {
                std::fs::write(tmp_ebin.join(STAMP), key.as_bytes())?;
                Ok(())
            } else {
                Err(PrepareError::CompileFailed {
                    exit: Some(ExitInfo::Code(0)),
                    output: "elixirc produced no beams".into(),
                })
            }
        });
        if let Err(e) = result {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&src);
        match std::fs::rename(&tmp, &dir) {
            Ok(()) => {}
            Err(_) if is_complete(&ebin) => {
                // Another process won the race; use its copy.
                let _ = std::fs::remove_dir_all(&tmp);
            }
            Err(e) => {
                // A stale, incomplete directory: replace it.
                let _ = std::fs::remove_dir_all(&dir);
                if std::fs::rename(&tmp, &dir).is_err() {
                    let _ = std::fs::remove_dir_all(&tmp);
                    return Err(e.into());
                }
            }
        }
        Ok(Prepared {
            ebin,
            compiled: true,
            elapsed: t0.elapsed(),
        })
    }
}

fn is_complete(ebin: &Path) -> bool {
    ebin.join(STAMP).is_file() && BEAMS.iter().all(|b| ebin.join(b).is_file())
}

fn elixirc_next_to(elixir: &Path) -> PathBuf {
    let is_bat = elixir
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("bat"));
    elixir.with_file_name(if is_bat || cfg!(windows) {
        "elixirc.bat"
    } else {
        "elixirc"
    })
}

fn run_bounded(
    sup: &Supervisor,
    toolchain: &Toolchain,
    spec: &CommandSpec,
    timeout: Duration,
) -> Result<(), PrepareError> {
    use std::io::Read;
    // The project's toolchain (its version manager's environment) runs only for a trusted
    // project or for no project at all (ADR 0131); a trusted compile is recorded under the
    // grant so revoking trust lists it.
    if !toolchain.trust.may_run() {
        return Err(PrepareError::Untrusted);
    }
    let mut p = match toolchain.trust.project() {
        Some(project) => project.spawn(sup, spec)?,
        None => sup.spawn(spec)?,
    };
    fn drain<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut r) = r {
                let _ = (&mut r).take(64 * 1024).read_to_end(&mut s);
                let _ = io::copy(&mut r, &mut io::sink());
            }
            s
        })
    }
    let out = drain(p.take_stdout());
    let err = drain(p.take_stderr());
    let reader = std::thread::spawn(move || {
        let mut s = out.join().unwrap_or_default();
        s.extend(err.join().unwrap_or_default());
        s
    });
    match p.wait_timeout(timeout)? {
        Some(ExitInfo::Code(0)) => {
            let _ = reader.join();
            Ok(())
        }
        Some(exit) => {
            let output = reader.join().unwrap_or_default();
            Err(PrepareError::CompileFailed {
                exit: Some(exit),
                output: String::from_utf8_lossy(&output).into_owned(),
            })
        }
        None => {
            let _ = p.stop(ide_proc::StopOptions::with_grace(Duration::from_secs(1)));
            Err(PrepareError::Timeout)
        }
    }
}

/// Name of the variable that carries the original `ERL_AFLAGS` to the boot hook.
pub const RESTORE_VAR: &str = "IRIDIS_EXUNIT_ERL_AFLAGS";

/// Why the injection environment could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InjectError {
    /// The cache path contains both `"` and `'`, which `ERL_AFLAGS` cannot quote.
    Unquotable(PathBuf),
    /// The path or the existing `ERL_AFLAGS` is not valid Unicode.
    NotUnicode,
}

impl std::fmt::Display for InjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unquotable(p) => write!(f, "cannot quote {} for ERL_AFLAGS", p.display()),
            Self::NotUnicode => f.write_str("path or ERL_AFLAGS is not valid Unicode"),
        }
    }
}

impl std::error::Error for InjectError {}

/// The environment that loads the formatter from `ebin` into the test VM, given the
/// `ERL_AFLAGS` the VM would otherwise get (`existing`): `ERL_AFLAGS` (existing value
/// first, then ours) and [`RESTORE_VAR`]. Add the channel's variables separately
/// (`Listener::env_vars`).
pub fn injection_env(
    ebin: &Path,
    existing: Option<&OsStr>,
) -> Result<Vec<(OsString, OsString)>, InjectError> {
    let path = ebin.to_str().ok_or(InjectError::NotUnicode)?;
    // erlexec splits ERL_AFLAGS itself: inside "..." everything but `"` is literal
    // (backslashes included, so Windows paths need no escaping); inside '...' everything
    // but `'` is.
    let quoted = if !path.contains('"') {
        format!("\"{path}\"")
    } else if !path.contains('\'') {
        format!("'{path}'")
    } else {
        return Err(InjectError::Unquotable(ebin.to_owned()));
    };
    let ours = format!("-pa {quoted} -s Elixir.Iridis.ExUnit.Boot start");
    let (value, restore) = match existing {
        Some(v) if !v.is_empty() => {
            let v = v.to_str().ok_or(InjectError::NotUnicode)?;
            (format!("{v} {ours}"), format!("1{v}"))
        }
        _ => (ours, "0".to_owned()),
    };
    Ok(vec![
        ("ERL_AFLAGS".into(), value.into()),
        (RESTORE_VAR.into(), restore.into()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injection_appends_and_quotes() {
        let env = injection_env(Path::new("/c/My Cache/ebin"), None).unwrap();
        assert_eq!(
            env[0].1,
            OsString::from("-pa \"/c/My Cache/ebin\" -s Elixir.Iridis.ExUnit.Boot start")
        );
        assert_eq!(env[1].1, OsString::from("0"));
        let env = injection_env(
            Path::new("/x/it\"s"),
            Some(OsStr::new("-kernel shell_history enabled")),
        )
        .unwrap();
        assert_eq!(
            env[0].1,
            OsString::from(
                "-kernel shell_history enabled -pa '/x/it\"s' -s Elixir.Iridis.ExUnit.Boot start"
            )
        );
        assert_eq!(env[1].1, OsString::from("1-kernel shell_history enabled"));
        assert!(injection_env(Path::new("/a'\"b"), None).is_err());
    }

    #[test]
    fn sources_are_embedded() {
        assert_eq!(SOURCES.len(), BEAMS.len());
        assert!(SOURCES.iter().all(|(_, s)| s.contains("defmodule Iridis.")));
        assert_ne!(source_hash(), 0);
    }
}
