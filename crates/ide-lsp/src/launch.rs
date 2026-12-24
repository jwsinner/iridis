//! Starting the server process. The session asks a [`Launch`] for byte streams; the real
//! one runs Expert through [`ide_proc::Supervisor`] (ADR 0011: never `std::process`, so
//! the audit log sees it), tests use in-process pipes.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use ide_mix::TrustedProject;
use ide_proc::{CommandSpec, OwnedProcess, StdioMode, Supervisor};

use crate::provision::{self, ExpertBinary, ProvisionOptions};
use crate::types::{Event, Failure, Status};

/// Streams of a started server.
pub(crate) struct Launched {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Option<Box<dyn Read + Send>>,
    /// The owned process tree, if a real process (stopped and reaped by the session).
    pub process: Option<OwnedProcess>,
    /// The server's CPU time, for the watchdog (tests; `None`: read from `process`).
    pub cpu: Option<CpuProbe>,
}

/// Reports a server's total CPU time so far (the watchdog's busy check, ADR 1082).
pub(crate) type CpuProbe = Box<dyn FnMut() -> Option<std::time::Duration> + Send>;

/// Something that can start the server, possibly after provisioning it.
pub(crate) trait Launch: Send + 'static {
    /// Called before each start until it succeeds once. May block (download); emits
    /// [`Status::Provisioning`] and [`Event::Download`] through `emit`, which returns
    /// `false` when the session is being stopped (cancel).
    fn prepare(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), Failure>;
    /// Starts one server process.
    fn launch(&mut self) -> io::Result<Launched>;
    /// Gives download consent for the next `prepare`.
    fn grant_consent(&mut self) {}
    /// Where this server's engine lock lives (ADR 1232): Expert's cache folder in the
    /// server's environment. `None`: no lock.
    fn engine_lock_dir(&self) -> Option<PathBuf> {
        None
    }
}

/// Expert, provisioned per [`ProvisionOptions`], run in the project root with the
/// project's toolchain environment.
pub(crate) struct ExpertLauncher {
    pub sup: Supervisor,
    /// The project's trust token: every (re)start goes through it, so a revoked project's
    /// Expert is never restarted and revocation lists the running one (ADR 0131).
    pub trust: TrustedProject,
    pub provision: ProvisionOptions,
    pub binary: Option<ExpertBinary>,
    pub root: PathBuf,
    /// [`ide_mix::Toolchain::env`]: `PATH` with the resolved toolchain first, plus the
    /// version manager's variables.
    pub env: Vec<(OsString, OsString)>,
}

impl Launch for ExpertLauncher {
    fn prepare(&mut self, emit: &mut dyn FnMut(Event) -> bool) -> Result<(), Failure> {
        if self.binary.is_some() {
            return Ok(());
        }
        let found = provision::locate(&self.provision).map_err(Failure::Provision)?;
        let bin = match found {
            Some(b) => b,
            None => {
                if self.provision.consent == provision::DownloadConsent::Given {
                    emit(Event::Status(Status::Provisioning));
                }
                provision::provision(&self.provision, &mut |p| {
                    emit(Event::Download {
                        received: p.received,
                        total: p.total,
                    })
                })
                .map_err(Failure::Provision)?
            }
        };
        self.binary = Some(bin);
        // Once per IDE process: what older Expert versions left in the cache (EXP-08).
        static CLEANED: std::sync::Once = std::sync::Once::new();
        CLEANED.call_once(|| {
            let r = provision::clean_old_versions(&self.provision);
            if !r.removed.is_empty() || !r.kept.is_empty() {
                emit(Event::Log {
                    level: crate::MessageLevel::Log,
                    text: format!(
                        "Iridis: removed {} old Expert download(s) from the cache ({} MB); kept {:?}",
                        r.removed.len(),
                        r.bytes >> 20,
                        r.kept
                    ),
                });
            }
        });
        Ok(())
    }

    fn launch(&mut self) -> io::Result<Launched> {
        let bin = self
            .binary
            .as_ref()
            .ok_or_else(|| io::Error::other("Expert is not provisioned"))?;
        let mut spec = CommandSpec::new(&bin.path)
            .arg("--stdio")
            .cwd(&self.root)
            .stdin(StdioMode::Piped)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        // The IDE's Erlang flags, release and Mix build variables are about the user's own
        // runtime and builds; they break or redirect Expert's (ADR 1081). The toolchain's
        // variables, applied next, still win.
        let inherited: Vec<OsString> = std::env::vars_os().map(|(k, _)| k).collect();
        for name in ide_mix::child_env::expert_removals(inherited.iter().map(OsString::as_os_str)) {
            spec = spec.env_remove(name);
        }
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        // Expert 0.2.6 cannot parse the latin1 warning `elixir` prints under a non-UTF-8
        // locale ("Failed to determine Elixir/OTP runtime"): give the child a UTF-8 one
        // (ADR 0240).
        let env = &self.env;
        let lookup = |name: &str| {
            env.iter()
                .rev()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var_os(name))
        };
        for (k, v) in utf8_env(&lookup, HostOs::current()) {
            spec = spec.env(k, v);
        }
        // Without SHELL, Expert takes PATH from its environment instead of starting the
        // user's interactive login shell in the project to ask for one (ADR 0082): the
        // engine then runs exactly the toolchain the doctor resolved, and no shell rc files
        // run (or slow the start).
        if cfg!(unix) {
            spec = spec.env_remove("SHELL");
        }
        // Expert 0.2.6 runs `mix local.hex`, `local.rebar` and `deps.get` against the
        // project's own `deps/` and `mix.lock` on every engine start when `hex.pm`
        // resolves (expert-lsp/expert#1066). Its resolver is told to use the hosts file
        // only, so the check fails and nothing is fetched or locked (ADR 1080).
        match no_dns_inetrc(&self.provision) {
            Ok(rc) => spec = spec.env("ERL_INETRC", rc),
            Err(e) => {
                return Err(io::Error::other(format!(
                    "Expert not started: its resolver configuration could not be written: {e}"
                )));
            }
        }
        // Expert's VMs (its own and the engine it starts in `.expert/`) write no crash dump
        // into the project (ADR 1200).
        let spec = ide_mix::child_env::no_crash_dump(spec);
        let mut p = self.trust.spawn(&self.sup, &spec)?;
        let stdin = p
            .take_stdin()
            .ok_or_else(|| io::Error::other("no stdin pipe"))?;
        let stdout = p
            .take_stdout()
            .ok_or_else(|| io::Error::other("no stdout pipe"))?;
        let stderr = p.take_stderr();
        Ok(Launched {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: stderr.map(|s| Box::new(s) as Box<dyn Read + Send>),
            process: Some(p),
            cpu: None,
        })
    }

    fn grant_consent(&mut self) {
        self.provision.consent = provision::DownloadConsent::Given;
    }

    fn engine_lock_dir(&self) -> Option<PathBuf> {
        let env = &self.env;
        let lookup = |name: &str| {
            env.iter()
                .rev()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var_os(name))
        };
        crate::engine::cache_dir(&lookup, &self.root)
    }
}

/// Erlang's resolver configuration for Expert's runtimes (ADR 1080): look names up in the
/// hosts file only. `localhost` and `127.0.0.1` (Expert's node names) still resolve;
/// `hex.pm` does not, so Expert 0.2.6 skips fetching and locking the project's
/// dependencies.
pub(crate) const NO_DNS_INETRC: &str =
    "%% Written by Iridis (ADR 1080): no DNS for Expert.\n{lookup, [file]}.\n";

/// Writes [`NO_DNS_INETRC`] into the Expert cache (once; rewritten if it differs) and
/// returns its path.
pub(crate) fn no_dns_inetrc(opts: &ProvisionOptions) -> io::Result<PathBuf> {
    let root = opts
        .cache_root
        .clone()
        .or_else(provision::default_cache_root)
        .ok_or_else(|| io::Error::other("no cache directory"))?;
    let path = root.join("iridis-inetrc");
    if std::fs::read(&path).is_ok_and(|b| b == NO_DNS_INETRC.as_bytes()) {
        return Ok(path);
    }
    std::fs::create_dir_all(&root)?;
    let tmp = root.join(format!("iridis-inetrc.{}.tmp", std::process::id()));
    std::fs::write(&tmp, NO_DNS_INETRC)?;
    std::fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(path)
}

/// The OS family whose locale rules [`utf8_env`] applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostOs {
    /// glibc/musl Linux and other Unix: `C.UTF-8` is built in (glibc ≥ 2.35; Debian,
    /// Ubuntu, Fedora and Alpine ship it).
    Unix,
    /// macOS has no `C.UTF-8`; `en_US.UTF-8` is always installed.
    MacOs,
    /// Windows: the VM's file names are UTF-16/UTF-8 whatever the locale.
    Windows,
}

impl HostOs {
    pub(crate) fn current() -> HostOs {
        if cfg!(windows) {
            HostOs::Windows
        } else if cfg!(target_os = "macos") {
            HostOs::MacOs
        } else {
            HostOs::Unix
        }
    }
}

/// The variable that makes `elixir` start its VM with UTF-8 file names whatever the locale
/// (the remedy Elixir's own warning names).
pub(crate) const ELIXIR_ERL_OPTIONS: &str = "ELIXIR_ERL_OPTIONS";

fn is_utf8_locale(v: &std::ffi::OsStr) -> bool {
    let v = v.to_string_lossy().to_ascii_lowercase();
    v.contains("utf-8") || v.contains("utf8")
}

/// Environment changes that give Expert's child processes a UTF-8 locale (ADR 0240), given
/// the environment the child would otherwise get (`get`: the toolchain's variables over the
/// IDE's own).
///
/// - `ELIXIR_ERL_OPTIONS` gains `+fnu` (kept as is if it already has it): every `elixir`
///   Expert runs then has UTF-8 native file names and prints no latin1 warning.
/// - On Unix, when the effective `LC_CTYPE` (`LC_ALL`, else `LC_CTYPE`, else `LANG`) is not a
///   UTF-8 locale, the child gets one: `LC_ALL` is replaced if it is what overrides, else only
///   `LC_CTYPE` is set, so the user's messages, collation and number formats stay.
pub(crate) fn utf8_env(
    get: &dyn Fn(&str) -> Option<OsString>,
    os: HostOs,
) -> Vec<(OsString, OsString)> {
    let mut out = Vec::new();
    let opts = get(ELIXIR_ERL_OPTIONS).unwrap_or_default();
    let has_fnu = opts
        .to_string_lossy()
        .split_ascii_whitespace()
        .any(|w| w.starts_with("+fn"));
    if !has_fnu {
        let mut v = opts.clone();
        if !v.is_empty() {
            v.push(" ");
        }
        v.push("+fnu");
        out.push((OsString::from(ELIXIR_ERL_OPTIONS), v));
    }
    let utf8 = match os {
        HostOs::Windows => return out,
        HostOs::MacOs => "en_US.UTF-8",
        HostOs::Unix => "C.UTF-8",
    };
    let set = |name: &str| get(name).filter(|v| !v.is_empty());
    let (name, value) = match (set("LC_ALL"), set("LC_CTYPE"), set("LANG")) {
        (Some(v), _, _) => ("LC_ALL", Some(v)),
        (None, Some(v), _) => ("LC_CTYPE", Some(v)),
        (None, None, v) => ("LC_CTYPE", v),
    };
    if !value.as_deref().is_some_and(is_utf8_locale) {
        out.push((OsString::from(name), OsString::from(utf8)));
    }
    out
}

#[cfg(test)]
mod locale_tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    fn render(v: Vec<(OsString, OsString)>) -> Vec<(String, String)> {
        v.into_iter()
            .map(|(k, v)| (k.into_string().unwrap(), v.into_string().unwrap()))
            .collect()
    }

    #[test]
    fn utf8_locale_is_kept() {
        let got = render(utf8_env(&env(&[("LANG", "en_GB.UTF-8")]), HostOs::Unix));
        assert_eq!(got, [("ELIXIR_ERL_OPTIONS".into(), "+fnu".into())]);
        let got = render(utf8_env(
            &env(&[
                ("LC_ALL", "de_DE.utf8"),
                ("ELIXIR_ERL_OPTIONS", "+fnu +sbwt none"),
            ]),
            HostOs::Unix,
        ));
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn non_utf8_ctype_gets_a_utf8_one() {
        // Nothing set: the C locale (latin1 file names in the VM).
        let got = render(utf8_env(&env(&[]), HostOs::Unix));
        assert_eq!(
            got,
            [
                ("ELIXIR_ERL_OPTIONS".into(), "+fnu".into()),
                ("LC_CTYPE".into(), "C.UTF-8".into())
            ]
        );
        // LANG=C with the user's messages kept: only LC_CTYPE changes.
        let got = render(utf8_env(
            &env(&[("LANG", "C"), ("ELIXIR_ERL_OPTIONS", "+sbwt none")]),
            HostOs::Unix,
        ));
        assert_eq!(
            got,
            [
                ("ELIXIR_ERL_OPTIONS".into(), "+sbwt none +fnu".into()),
                ("LC_CTYPE".into(), "C.UTF-8".into())
            ]
        );
        // LC_ALL overrides LC_CTYPE, so it is the one replaced.
        let got = render(utf8_env(
            &env(&[("LC_ALL", "POSIX"), ("LC_CTYPE", "en_US.UTF-8")]),
            HostOs::Unix,
        ));
        assert_eq!(got[1], ("LC_ALL".into(), "C.UTF-8".into()));
        // A non-UTF-8 LC_CTYPE under a UTF-8 LANG.
        let got = render(utf8_env(
            &env(&[("LC_CTYPE", "en_US.ISO-8859-1"), ("LANG", "en_US.UTF-8")]),
            HostOs::MacOs,
        ));
        assert_eq!(got[1], ("LC_CTYPE".into(), "en_US.UTF-8".into()));
    }

    #[test]
    fn inetrc_is_written_once_into_the_cache() {
        let dir = std::env::temp_dir().join(format!("ide-lsp-inetrc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let opts = ProvisionOptions {
            cache_root: Some(dir.clone()),
            ..ProvisionOptions::default()
        };
        let p = no_dns_inetrc(&opts).unwrap();
        assert_eq!(p, dir.join("iridis-inetrc"));
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("{lookup, [file]}."), "{text}");
        std::fs::write(&p, "{lookup, [dns]}.\n").unwrap();
        assert_eq!(no_dns_inetrc(&opts).unwrap(), p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), NO_DNS_INETRC);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_only_gets_the_vm_flag() {
        let got = render(utf8_env(&env(&[("LANG", "C")]), HostOs::Windows));
        assert_eq!(got, [("ELIXIR_ERL_OPTIONS".into(), "+fnu".into())]);
    }
}
