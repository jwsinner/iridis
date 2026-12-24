//! Running the wizard's commands (ADR 0485): one `mix` command at a time through the IDE's
//! supervisor, with the toolchain's environment, no stdin, output streamed line by line,
//! and Cancel stopping the whole process tree. Every call blocks: run it on a worker.
//!
//! No project is open yet, so the toolchain is resolved with [`Trust::NoProject`]
//! (`crate::Request::no_project`): the user's own toolchain in a directory of ours. The
//! generator runs in the staging folder ([`super::stage`]), the archive installs and
//! `mix help` in a fresh private empty folder ([`NeutralDir`]), so Mix never loads a
//! `mix.exs` it was not meant to.
//!
//! [`Trust::NoProject`]: crate::Trust::NoProject

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ide_proc::{CommandSpec, ExitInfo, StdioMode, StopOptions, Supervisor};

use super::spec::{MixCommand, PlainDep, Plan};
use super::stage::{StageError, Staging};
use crate::doctor::ToolKind;
use crate::toolchain::Toolchain;

/// Cancels a run from another thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A fresh token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Requested?
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Why a command did not succeed.
#[derive(Debug)]
pub enum RunError {
    /// The toolchain has no usable `mix`.
    NoMix,
    /// It could not be started.
    Spawn(std::io::Error),
    /// Cancelled; the tree was stopped.
    Cancelled,
    /// It exited unsuccessfully.
    Failed(ExitInfo),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoMix => f.write_str("Mix was not found: set up Elixir first"),
            Self::Spawn(e) => write!(f, "could not start mix: {e}"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Failed(ExitInfo::Code(c)) => write!(f, "exited with status {c}"),
            Self::Failed(ExitInfo::Signal(s)) => write!(f, "killed by signal {s}"),
        }
    }
}

/// The process spec `run_mix` starts (exposed so tests and the GUI can show what runs).
pub fn mix_spec(
    tc: &Toolchain,
    cmd: &MixCommand,
    cwd: &Path,
    env: &[(OsString, OsString)],
) -> Option<CommandSpec> {
    let mut spec = tc
        .command(ToolKind::Mix)?
        .args(&cmd.args)
        .cwd(cwd)
        // A stray `MIX_EXS` in the IDE's environment would make Mix load that file.
        .env_remove("MIX_EXS")
        .stdin(StdioMode::Null)
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Piped);
    for (k, v) in env {
        spec = spec.env(k, v);
    }
    // Iridis's own work: no crash dump in the new project (ADR 1200).
    Some(crate::child_env::no_crash_dump(spec))
}

/// Splits a stream into lines (`\n`, and `\r` for spinners and progress, keeping only the
/// last redraw) and sends them.
fn pump<R: Read + Send + 'static>(r: R, tx: mpsc::Sender<String>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut r = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match r.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let s = String::from_utf8_lossy(&buf);
            let s = s.trim_end_matches(['\n', '\r']);
            let last = s.rsplit('\r').next().unwrap_or("");
            let line = strip_ansi(last);
            if tx.send(line).is_err() {
                return;
            }
        }
    })
}

/// Removes ANSI escape sequences (colour, cursor) from a line.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                // CSI: parameters, then one final byte in @..~.
                for d in it.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            } else {
                it.next();
            }
        } else if c != '\u{7}' {
            out.push(c);
        }
    }
    out
}

/// Runs `mix <cmd>` in `cwd` and waits, sending each output line (stdout and stderr) to
/// `line`. Cancel stops the tree at once. Blocking.
pub fn run_mix(
    sup: &Supervisor,
    tc: &Toolchain,
    cmd: &MixCommand,
    cwd: &Path,
    env: &[(OsString, OsString)],
    cancel: &Cancel,
    mut line: impl FnMut(&str),
) -> Result<ExitInfo, RunError> {
    let spec = mix_spec(tc, cmd, cwd, env).ok_or(RunError::NoMix)?;
    if cancel.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    let mut proc = sup.spawn(&spec).map_err(RunError::Spawn)?;
    let (tx, rx) = mpsc::channel();
    let readers = [
        proc.take_stdout().map(|o| pump(o, tx.clone())),
        proc.take_stderr().map(|e| pump(e, tx.clone())),
    ];
    drop(tx);
    let exit = loop {
        while let Ok(l) = rx.try_recv() {
            line(&l);
        }
        if cancel.is_cancelled() {
            let _ = proc.stop(StopOptions {
                grace: Duration::ZERO,
                ..StopOptions::default()
            });
            for r in readers.into_iter().flatten() {
                let _ = r.join();
            }
            return Err(RunError::Cancelled);
        }
        match proc.wait_timeout(Duration::from_millis(50)) {
            Ok(Some(e)) => break e,
            Ok(None) => {}
            Err(e) => return Err(RunError::Spawn(e)),
        }
    };
    // Descendants (Igniter's `System.cmd`) end with the generator; stop any left over,
    // then read the rest of the output (bounded: nothing else should hold the pipes).
    let _ = proc.stop(StopOptions {
        grace: Duration::ZERO,
        ..StopOptions::default()
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(l) => line(&l),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    if exit == ExitInfo::Code(0) {
        Ok(exit)
    } else {
        Err(RunError::Failed(exit))
    }
}

/// A private, empty, freshly created folder (removed on drop) for commands that need no
/// project: Mix would load a `mix.exs` from its working directory, and the system temp
/// folder is writable by others.
#[derive(Debug)]
pub struct NeutralDir(PathBuf);

impl NeutralDir {
    /// Creates one under the system temp folder.
    pub fn new() -> std::io::Result<Self> {
        use std::sync::atomic::AtomicU32;
        static N: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let p = std::env::temp_dir().join(format!(
            "iridis-mix-{:x}-{nanos:x}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        #[cfg(unix)]
        let b = {
            let mut b = std::fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b
        };
        // Windows: the user's temp folder is already private to the user.
        #[cfg(not(unix))]
        let b = std::fs::DirBuilder::new();
        // `create` (not `create_all`) fails if it exists: nobody else's folder is used.
        b.create(&p)?;
        Ok(Self(p))
    }

    /// The folder.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for NeutralDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `mix <cmd>` in a [`NeutralDir`] (archive installs, `mix local.*`, `mix help`).
pub fn run_neutral(
    sup: &Supervisor,
    tc: &Toolchain,
    cmd: &MixCommand,
    env: &[(OsString, OsString)],
    cancel: &Cancel,
    line: impl FnMut(&str),
) -> Result<ExitInfo, RunError> {
    let dir = NeutralDir::new().map_err(RunError::Spawn)?;
    run_mix(sup, tc, cmd, dir.path(), env, cancel, line)
}

/// A step of [`generate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The generator's command line is running.
    Generate,
    /// The planner adds the plain dependencies.
    AddDeps,
    /// The project is moved into place.
    Move,
}

/// Progress of [`generate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A step started.
    Step(Step),
    /// An output line of the generator.
    Line(String),
}

/// Why [`generate`] did not produce a project. In every case nothing is left at the
/// target or in the location.
#[derive(Debug)]
pub enum GenerateError {
    /// Staging or the final move.
    Stage(StageError),
    /// The generator.
    Run(RunError),
    /// Adding the plain dependencies.
    Deps(String),
}

impl std::fmt::Display for GenerateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stage(e) => e.fmt(f),
            Self::Run(e) => write!(f, "the generator failed: {e}"),
            Self::Deps(e) => write!(f, "adding dependencies failed: {e}"),
        }
    }
}

impl GenerateError {
    /// Cancelled by the user.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Run(RunError::Cancelled))
    }
}

/// Generates `plan` in a staging folder beside its target, lets `add_deps` add the plain
/// dependencies to the staged `mix.exs` (the dependency edit planner, in ide-hex), and
/// moves the result into place. Cancel or any failure removes the staging folder.
/// Returns the project folder. Blocking.
pub fn generate(
    sup: &Supervisor,
    tc: &Toolchain,
    plan: &Plan,
    env: &[(OsString, OsString)],
    cancel: &Cancel,
    mut on_event: impl FnMut(Event),
    add_deps: impl FnOnce(&Path, &[PlainDep]) -> Result<(), String>,
) -> Result<PathBuf, GenerateError> {
    let location = plan.target.parent().unwrap_or(Path::new("."));
    let staging = Staging::create(location, &plan.folder).map_err(GenerateError::Stage)?;
    on_event(Event::Step(Step::Generate));
    run_mix(
        sup,
        tc,
        &plan.generate,
        staging.work_dir(),
        env,
        cancel,
        |l| {
            on_event(Event::Line(l.to_owned()));
        },
    )
    .map_err(GenerateError::Run)?;
    if !plan.plain_deps.is_empty() {
        if cancel.is_cancelled() {
            return Err(GenerateError::Run(RunError::Cancelled));
        }
        on_event(Event::Step(Step::AddDeps));
        add_deps(&staging.project_dir(), &plan.plain_deps).map_err(GenerateError::Deps)?;
    }
    if cancel.is_cancelled() {
        return Err(GenerateError::Run(RunError::Cancelled));
    }
    on_event(Event::Step(Step::Move));
    staging.commit().map_err(GenerateError::Stage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_is_stripped() {
        assert_eq!(
            strip_ansi("\u{1b}[32m* creating\u{1b}[0m mix.exs"),
            "* creating mix.exs"
        );
        assert_eq!(strip_ansi("a\u{1b}[2Kb\u{7}"), "ab");
    }

    #[test]
    fn neutral_dirs_are_private_and_removed() {
        let p = {
            let d = NeutralDir::new().unwrap();
            assert!(d.path().is_dir());
            assert!(std::fs::read_dir(d.path()).unwrap().next().is_none());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::metadata(d.path()).unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0);
            }
            d.path().to_owned()
        };
        assert!(!p.exists());
    }
}
