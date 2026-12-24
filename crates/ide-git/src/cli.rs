//! Running the installed `git` for the commands the user asks for (C-09b; ADRs 0810,
//! 0811, 0812): stage, unstage, commit, blame, branches, log, and the argv the terminal
//! runs for fetch, pull and push. Status, markers and diffs stay in-process (ADR 0220).
//!
//! Invariants:
//! - Every process is started through the caller's [`Supervisor`] (its audit log lists it,
//!   and cancelling or a timeout stops the whole tree) and only for an explicit command.
//!   Nothing here runs on a timer.
//! - `git` is the absolute path [`Git::locate`] found: `PATH` entries that are relative or
//!   inside the repository are skipped, so a `git` planted in a project never runs.
//! - Arguments are fixed by this crate; user text (commit messages, paths) goes through
//!   stdin or after `--`, and pathspecs are literal (`--literal-pathspecs`).
//! - In an untrusted folder every command carries the overrides of [`crate::guard`]:
//!   hooks from an empty folder, and the repository's own program-valued config
//!   neutralised (ADR 0811).
//! - Commands never wait for a terminal: no prompt (`GIT_TERMINAL_PROMPT=0`), no editor
//!   (`GIT_EDITOR=:`), no pager, stdin closed after its input, and every run has a timeout.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ide_proc::{CommandSpec, ExitInfo, StdioMode, StopOptions, Supervisor};

use crate::repo::{ErrorKind, GitError, Repo};

/// The oldest `git` Iridis runs: `--show-scope`, `--pathspec-from-file` and `restore`
/// (ADR 0810).
pub const MIN_VERSION: Version = Version {
    major: 2,
    minor: 26,
    patch: 0,
};

/// Default timeout of a command that reads (blame, log, branches).
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// Default timeout of a command that changes the index or a branch.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// Default timeout of a commit: hooks may run tests, signing may wait for a prompt.
pub const COMMIT_TIMEOUT: Duration = Duration::from_secs(600);

/// A `git` version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    /// Major.
    pub major: u32,
    /// Minor.
    pub minor: u32,
    /// Patch.
    pub patch: u32,
}

impl Version {
    /// Parses `git version 2.43.0` (and `2.39.3 (Apple Git-145)`, `2.45.1.windows.1`).
    pub fn parse(text: &str) -> Option<Version> {
        let rest = text.trim().strip_prefix("git version ")?;
        let mut it = rest
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty());
        let major = it.next()?.parse().ok()?;
        let minor = it.next()?.parse().ok()?;
        let patch = it.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        Some(Version {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The installed `git`.
#[derive(Clone, Debug)]
pub struct Git {
    program: PathBuf,
    version: Version,
}

impl Git {
    /// Finds `git` on `path` (the IDE's `PATH` when `None`), then in the usual install
    /// places (Git for Windows; Homebrew and `/usr/bin` on macOS, whose GUI apps don't get
    /// the shell's `PATH`). Relative `PATH` entries and entries inside `exclude` (the
    /// repository) are skipped.
    pub fn locate(path: Option<&OsStr>, exclude: Option<&Path>) -> Option<PathBuf> {
        let env;
        let path = match path {
            Some(p) => p,
            None => {
                env = std::env::var_os("PATH").unwrap_or_default();
                env.as_os_str()
            }
        };
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let ok = |dir: &Path| dir.is_absolute() && exclude.is_none_or(|x| !dir.starts_with(x));
        for dir in std::env::split_paths(path) {
            if !ok(&dir) {
                continue;
            }
            let p = dir.join(name);
            if is_program(&p) {
                return Some(p);
            }
        }
        fallback_locations().into_iter().find(|p| is_program(p))
    }

    /// [`Git::locate`] and `git --version` (one short process), checked against
    /// [`MIN_VERSION`]. `env` is added to the probe's environment (tests isolate config).
    pub fn open(
        sup: &Supervisor,
        path: Option<&OsStr>,
        env: &[(OsString, OsString)],
    ) -> Result<Git, GitError> {
        let Some(program) = Git::locate(path, None) else {
            return Err(GitError::with_kind(
                ErrorKind::GitMissing,
                "git was not found on PATH. Install git (on macOS: the Xcode Command Line \
                 Tools or Homebrew; on Windows: Git for Windows) and restart Iridis.",
            ));
        };
        let mut spec = CommandSpec::new(&program)
            .arg("--version")
            .stdin(StdioMode::Null);
        for (k, v) in env {
            spec = spec.env(k, v);
        }
        let out = run_spec(sup, spec, None, READ_TIMEOUT, &Cancel::new())?;
        let text = String::from_utf8_lossy(&out.stdout);
        let Some(version) = Version::parse(&text) else {
            let mut m = String::from("git did not report its version: ");
            m.push_str(out.stderr_text().trim());
            return Err(GitError::with_kind(ErrorKind::GitMissing, m));
        };
        if version < MIN_VERSION {
            let mut m = String::from("git ");
            m.push_str(&version.to_string());
            m.push_str(" is too old; Iridis needs git ");
            m.push_str(&MIN_VERSION.to_string());
            m.push_str(" or later.");
            return Err(GitError::with_kind(ErrorKind::GitMissing, m));
        }
        Ok(Git { program, version })
    }

    /// A known program and version (tests, callers that probed already).
    pub fn with_program(program: PathBuf, version: Version) -> Git {
        Git { program, version }
    }

    /// The program's absolute path.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Its version.
    pub fn version(&self) -> Version {
        self.version
    }
}

fn is_program(p: &Path) -> bool {
    match std::fs::metadata(p) {
        Ok(m) if m.is_file() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                m.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            {
                true
            }
        }
        _ => false,
    }
}

fn fallback_locations() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramW6432", "LocalAppData"] {
            if let Some(base) = std::env::var_os(var) {
                let base = PathBuf::from(base);
                let base = if var == "LocalAppData" {
                    base.join("Programs")
                } else {
                    base
                };
                v.push(base.join("Git").join("cmd").join("git.exe"));
            }
        }
    } else if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/opt/homebrew/bin/git"));
        v.push(PathBuf::from("/usr/local/bin/git"));
        v.push(PathBuf::from("/usr/bin/git"));
    } else {
        v.push(PathBuf::from("/usr/bin/git"));
        v.push(PathBuf::from("/usr/local/bin/git"));
    }
    v
}

/// A cancel switch shared with a running command (cheap to clone).
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// Not cancelled.
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Stops the command (its process tree) at its next check, within about 25 ms.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`Cancel::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a finished command printed.
#[derive(Clone, Debug)]
pub struct Output {
    /// The exit code (`None`: killed by a signal).
    pub code: Option<i32>,
    /// Standard output.
    pub stdout: Vec<u8>,
    /// Standard error.
    pub stderr: Vec<u8>,
}

impl Output {
    /// Exit code 0.
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// Standard error as text.
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// Standard output as text.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// How the repository's commands run.
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// The folder is trusted (a `TrustedProject` exists): hooks and the repository's own
    /// config apply as git would apply them. Untrusted: [`crate::guard`] overrides.
    pub trusted: bool,
    /// An empty folder for `core.hooksPath` in untrusted folders (the app's data
    /// directory; created when missing, refused when not empty).
    pub no_hooks_dir: Option<PathBuf>,
    /// Added to every command's environment (tests: `GIT_CONFIG_GLOBAL`,
    /// `GIT_CONFIG_NOSYSTEM`).
    pub env: Vec<(OsString, OsString)>,
}

/// Whether a command only reads (output parsed by this crate) or changes the repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Reads: `--no-optional-locks`, `LC_ALL=C` so the output parses.
    Read,
    /// Changes the index, a ref or the working tree: git's messages in the user's language.
    Write,
}

/// One repository's `git`, ready to run commands. Cheap to clone; `Send + Sync`.
#[derive(Clone, Debug)]
pub struct GitCli {
    git: Arc<Git>,
    sup: Supervisor,
    workdir: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    options: Arc<RunOptions>,
    /// Untrusted overrides computed once by [`GitCli::prepare`] (pipe, terminal).
    prepared: Option<Arc<(crate::guard::Overrides, crate::guard::Overrides)>>,
}

impl GitCli {
    /// Commands for `repo`'s working tree.
    pub fn new(git: Git, sup: Supervisor, repo: &Repo, options: RunOptions) -> GitCli {
        let info = repo.info();
        GitCli {
            git: Arc::new(git),
            sup,
            workdir: info.workdir.clone(),
            git_dir: info.git_dir.clone(),
            common_dir: info.common_dir.clone(),
            options: Arc::new(options),
            prepared: None,
        }
    }

    /// A copy that reads the repository's config once and reuses the untrusted overrides
    /// for every command it runs (an operation of several commands). Trusted: itself.
    pub fn prepare(&self, cancel: &Cancel) -> Result<GitCli, GitError> {
        if self.options.trusted || self.prepared.is_some() {
            return Ok(self.clone());
        }
        let entries = self.config_list(cancel)?;
        let hooks = self.no_hooks_dir()?;
        let pipe = crate::guard::overrides(&entries, &hooks, false)?;
        let term = crate::guard::overrides(&entries, &hooks, true)?;
        let mut c = self.clone();
        c.prepared = Some(Arc::new((pipe, term)));
        Ok(c)
    }

    /// The working tree.
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// The repository directory of this working tree.
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// The shared repository directory.
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// Whether the folder is trusted.
    pub fn trusted(&self) -> bool {
        self.options.trusted
    }

    /// The options.
    pub fn options(&self) -> &RunOptions {
        &self.options
    }

    /// The `git` in use.
    pub fn git(&self) -> &Git {
        &self.git
    }

    /// Runs `git <args>` in the working tree with `stdin` as input, and waits up to
    /// `timeout` (then the tree is stopped and the result is [`ErrorKind::TimedOut`]).
    /// Returns the output whatever the exit code; callers decide what a failure means.
    pub fn run(
        &self,
        access: Access,
        args: &[&OsStr],
        stdin: Option<&[u8]>,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Output, GitError> {
        let spec = self.spec(access, args, Mode::Pipe, cancel)?;
        let spec = spec.stdin(if stdin.is_some() {
            StdioMode::Piped
        } else {
            StdioMode::Null
        });
        run_spec(&self.sup, spec, stdin, timeout, cancel)
    }

    /// [`GitCli::run`], failing with git's message when the exit code is not 0.
    pub fn run_ok(
        &self,
        access: Access,
        args: &[&OsStr],
        stdin: Option<&[u8]>,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Output, GitError> {
        let out = self.run(access, args, stdin, timeout, cancel)?;
        if out.success() {
            Ok(out)
        } else {
            Err(self.write_failure(access, &out))
        }
    }

    /// The error for a failed command: [`ErrorKind::IndexLocked`] when a write failed while
    /// `index.lock` exists (git's message is in the user's language, the lock file is not),
    /// else git's message.
    pub(crate) fn write_failure(&self, access: Access, out: &Output) -> GitError {
        let message = failure_message(out);
        if access == Access::Write
            && let Some(lock) = crate::lock::index_lock(&self.git_dir)
        {
            return lock.error(&message);
        }
        GitError::new(message)
    }

    /// The repository's `index.lock`, if it exists (reads the process table).
    pub fn index_lock(&self) -> Option<crate::lock::IndexLock> {
        crate::lock::index_lock(&self.git_dir)
    }

    /// The command line for a terminal (fetch, pull, push): the same program, overrides
    /// and environment as [`GitCli::run`], but git may prompt (it owns a terminal) and runs
    /// the user's editor. In an untrusted folder this reads the config first (one short
    /// process), so call it off the UI thread.
    pub fn terminal_spec(&self, args: &[&OsStr], cancel: &Cancel) -> Result<CommandSpec, GitError> {
        self.spec(Access::Write, args, Mode::Terminal, cancel)
    }

    /// The hooks an untrusted commit skips: the names of the executable files in the
    /// repository's hooks folder (`core.hooksPath` or `<git dir>/hooks`), `*.sample` aside.
    pub fn hooks_present(&self, cancel: &Cancel) -> Vec<String> {
        let dir = self
            .config_list(cancel)
            .ok()
            .and_then(|entries| {
                entries
                    .iter()
                    .rev()
                    .find(|e| e.key == "core.hookspath")
                    .and_then(|e| e.value.clone())
            })
            .map(|v| {
                let p = PathBuf::from(v);
                if p.is_absolute() {
                    p
                } else {
                    self.workdir.join(p)
                }
            })
            .unwrap_or_else(|| self.common_dir.join("hooks"));
        let mut names: Vec<String> = match std::fs::read_dir(&dir) {
            Ok(rd) => rd
                .flatten()
                .filter(|e| is_program(&e.path()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.ends_with(".sample"))
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    /// Every config entry git sees here, with its scope (`git config --list --show-scope`).
    pub(crate) fn config_list(
        &self,
        cancel: &Cancel,
    ) -> Result<Vec<crate::guard::ConfigEntry>, GitError> {
        let mut spec = self.base_spec(Access::Read);
        spec = spec.args(["config", "--list", "--show-scope", "-z"]);
        let out = run_spec(&self.sup, spec, None, READ_TIMEOUT, cancel)?;
        if !out.success() {
            return Err(GitError::new(failure_message(&out)));
        }
        Ok(crate::guard::parse_config_list(&out.stdout))
    }

    /// Program, cwd and environment shared by every command.
    fn base_spec(&self, access: Access) -> CommandSpec {
        let mut spec = CommandSpec::new(self.git.program())
            .cwd(&self.workdir)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped)
            // The IDE may have been started from a hook or a `git` alias.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_PREFIX")
            .env("GIT_PAGER", "cat");
        if access == Access::Read {
            spec = spec
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env("LC_ALL", "C")
                .env("LANGUAGE", "C");
        }
        for (k, v) in &self.options.env {
            spec = spec.env(k, v);
        }
        spec
    }

    fn spec(
        &self,
        access: Access,
        args: &[&OsStr],
        mode: Mode,
        cancel: &Cancel,
    ) -> Result<CommandSpec, GitError> {
        let mut spec = self.base_spec(access);
        if mode == Mode::Pipe {
            spec = spec
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_EDITOR", ":")
                .env("GIT_SEQUENCE_EDITOR", ":")
                // gpg's pinentry would look for the terminal Iridis was started from.
                .env_remove("GPG_TTY");
        }
        let mut pre: Vec<OsString> = vec![
            OsString::from("-c"),
            OsString::from("color.ui=false"),
            OsString::from("-c"),
            OsString::from("core.quotePath=false"),
        ];
        if !self.options.trusted {
            let prepared = match &self.prepared {
                Some(p) => p.clone(),
                None => self.prepare(cancel)?.prepared.unwrap_or_default(),
            };
            let g = if mode == Mode::Terminal {
                &prepared.1
            } else {
                &prepared.0
            };
            pre.extend(g.args.iter().cloned());
            for (k, v) in &g.env {
                spec = spec.env(k, v);
            }
        }
        Ok(spec.args(pre).args(args))
    }

    /// The empty hooks folder, created when missing; an error when it has anything in it.
    fn no_hooks_dir(&self) -> Result<PathBuf, GitError> {
        let Some(dir) = self.options.no_hooks_dir.clone() else {
            return Err(GitError::with_kind(
                ErrorKind::Untrusted,
                "no empty hooks folder was configured for this untrusted folder",
            ));
        };
        std::fs::create_dir_all(&dir).map_err(|e| GitError::new(e.to_string()))?;
        let any = std::fs::read_dir(&dir)
            .map_err(|e| GitError::new(e.to_string()))?
            .next()
            .is_some();
        if any {
            let mut m = String::from("The folder Iridis points core.hooksPath at is not empty: ");
            m.push_str(&dir.to_string_lossy());
            return Err(GitError::with_kind(ErrorKind::Untrusted, m));
        }
        Ok(dir)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Pipe,
    Terminal,
}

/// git's own message for a failed command (stderr, else stdout), trimmed.
pub(crate) fn failure_message(out: &Output) -> String {
    let err = out.stderr_text();
    let text = if err.trim().is_empty() {
        out.stdout_text()
    } else {
        err
    };
    let t = text.trim();
    if t.is_empty() {
        let mut m = String::from("git exited with ");
        match out.code {
            Some(c) => m.push_str(&c.to_string()),
            None => m.push_str("a signal"),
        }
        m
    } else {
        t.to_owned()
    }
}

/// Spawns `spec`, feeds `stdin`, reads both outputs on their own threads and waits,
/// polling the cancel switch every 25 ms; a timeout or cancel stops the tree.
pub(crate) fn run_spec(
    sup: &Supervisor,
    spec: CommandSpec,
    stdin: Option<&[u8]>,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Output, GitError> {
    if cancel.is_cancelled() {
        return Err(GitError::with_kind(ErrorKind::Cancelled, "cancelled"));
    }
    let mut proc = sup.spawn(&spec).map_err(|e| {
        let kind = if e.kind() == std::io::ErrorKind::NotFound {
            ErrorKind::GitMissing
        } else {
            ErrorKind::Other
        };
        let mut m = String::from("could not start git: ");
        m.push_str(&e.to_string());
        GitError::with_kind(kind, m)
    })?;
    let writer = match (stdin, proc.take_stdin()) {
        (Some(input), Some(mut pipe)) => {
            let input = input.to_vec();
            Some(std::thread::spawn(move || {
                // A command that exits early closes the pipe: not an error here.
                let _ = pipe.write_all(&input);
            }))
        }
        _ => None,
    };
    let reader = |r: Option<Box<dyn Read + Send>>| {
        r.map(|mut r| {
            std::thread::spawn(move || {
                let mut v = Vec::new();
                let _ = r.read_to_end(&mut v);
                v
            })
        })
    };
    let out_t = reader(
        proc.take_stdout()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let err_t = reader(
        proc.take_stderr()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let start = Instant::now();
    let stopped = loop {
        match proc.wait_timeout(Duration::from_millis(25)) {
            Ok(Some(exit)) => break Ok(exit),
            Ok(None) => {}
            Err(e) => break Err(GitError::new(e.to_string())),
        }
        let why = if cancel.is_cancelled() {
            Some(ErrorKind::Cancelled)
        } else if start.elapsed() >= timeout {
            Some(ErrorKind::TimedOut)
        } else {
            None
        };
        if let Some(kind) = why {
            let _ = proc.stop(StopOptions {
                grace: Duration::from_millis(500),
                ..StopOptions::default()
            });
            let msg = match kind {
                ErrorKind::Cancelled => String::from("cancelled"),
                _ => {
                    let mut m = String::from("git did not finish in ");
                    m.push_str(&timeout.as_secs().to_string());
                    m.push_str(" s and was stopped");
                    m
                }
            };
            break Err(GitError::with_kind(kind, msg));
        }
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    // A daemon a hook or gpg left behind may hold a pipe open: wait a little, not forever.
    let collect = |t: Option<std::thread::JoinHandle<Vec<u8>>>| -> Vec<u8> {
        let Some(t) = t else { return Vec::new() };
        let until = Instant::now() + Duration::from_secs(2);
        while !t.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        if t.is_finished() {
            t.join().unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let stdout = collect(out_t);
    let stderr = collect(err_t);
    let exit = stopped?;
    Ok(Output {
        code: match exit {
            ExitInfo::Code(c) => Some(c),
            ExitInfo::Signal(_) => None,
        },
        stdout,
        stderr,
    })
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod tests {
    use super::*;

    #[test]
    fn versions_parse() {
        let v = |s| Version::parse(s);
        assert_eq!(
            v("git version 2.43.0\n"),
            Some(Version {
                major: 2,
                minor: 43,
                patch: 0
            })
        );
        assert_eq!(
            v("git version 2.39.3 (Apple Git-145)").map(|v| v.minor),
            Some(39)
        );
        assert_eq!(v("git version 2.45.1.windows.1").map(|v| v.patch), Some(1));
        assert_eq!(v("git version 2.30"), v("git version 2.30.0"));
        assert!(v("git version 2.25.1").unwrap() < MIN_VERSION);
        assert_eq!(v("nope"), None);
    }

    #[test]
    fn locate_skips_relative_and_excluded_entries() {
        let base = std::env::temp_dir().join(format!("ide-git-locate-{}", std::process::id()));
        let (inside, outside) = (base.join("repo/bin"), base.join("tools"));
        for d in [&inside, &outside] {
            std::fs::create_dir_all(d).unwrap();
            let p = d.join(if cfg!(windows) { "git.exe" } else { "git" });
            std::fs::write(&p, b"#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let path = std::env::join_paths([
            PathBuf::from("relative/bin"),
            inside.clone(),
            outside.clone(),
        ])
        .unwrap();
        let got = Git::locate(Some(&path), Some(&base.join("repo"))).unwrap();
        assert!(got.starts_with(&outside), "{got:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
