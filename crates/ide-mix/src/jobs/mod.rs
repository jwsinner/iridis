//! Job runner and build coordination (ticket C-05; spec MX-03, MX-05, §8.4, T5).
//!
//! One [`JobQueue`] per IDE process runs Mix jobs for trusted projects:
//!
//! - **Trust (G9).** [`JobQueue::submit`] and [`JobQueue::reserve`] take the project's
//!   [`TrustedProject`] and a toolchain resolved trusted for it; every spawn goes through the
//!   token ([`TrustedProject::spawn`]). Without one nothing is queued and nothing runs. A
//!   token revoked while a job waits makes the job end as [`Outcome::Revoked`] unstarted.
//! - **One writer per build root (MX-05).** Jobs that write a build root (project, `MIX_ENV`,
//!   build path; [`BuildRoot`]) run one at a time, in submission order; later ones are
//!   [`JobState::Queued`] with their position, visibly. Jobs on different build roots (dev
//!   and test, two projects) run in parallel. Expert's own build directory is not
//!   coordinated (spec MX-05). An identical user job already queued is not queued twice.
//! - **Mix's own lock (A-08, ADR 0050).** Every supported Mix serializes compiles of one
//!   build path across OS processes and prints `Waiting for lock on the build directory
//!   (held by process N)`; the queue turns that into [`JobState::WaitingForMix`] (contention
//!   with the user's own CLI run or another IDE window) until the job's next output.
//! - **Priority (T5).** While a user compile or test runs, registered [`Background`] work
//!   (Expert) runs at a lower priority ([`PriorityPolicy`], ADR 0171). Warm-on-open jobs
//!   (C-08) run lowered themselves.
//! - **Records (§8.4).** Every job ends with a [`Record`]: cwd/app, argument array,
//!   toolchain identity, `MIX_ENV`, environment variable *names*, run ID, source version,
//!   queued/start/stop times, waits and the outcome. Values of environment variables are
//!   never stored.
//! - **`compile.redundant` (T5, ADR 0172).** A compile the user did not request (origin
//!   [`Origin::Ide`]) is counted ([`Counters::compile_redundant`]) and marked in the trace
//!   ([`ide_perf::Phase::CompileRedundant`]); [`JobQueue::scan_audit`] also counts compiles
//!   that bypassed the queue, from the supervisor's audit log.
//!
//! The API is synchronous and never blocks on a job: each running job has its own thread
//! (plus one per output stream), and state changes arrive as [`JobEvent`]s
//! ([`JobQueue::subscribe`]) or by polling [`JobQueue::jobs`]. Decisions: ADRs 0170–0172.

mod classify;
mod priority;

#[cfg(test)]
pub(crate) mod tests;

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use ide_perf::Phase;
use ide_proc::{
    CommandSpec, ExitInfo, OutputRing, OwnedProcess, Priority, RunId, StdioMode, StopOptions,
    Supervisor, Truncation,
};

use crate::doctor::ToolKind;
use crate::toolchain::{Method, Toolchain};
use crate::trust::{Revocation, TrustedProject, canonical_or_lexical, is_within};

pub use classify::{
    MixLock, compile_task, compiles_with, mix_task, parse_lock_wait, task_compiles,
};
pub use priority::{Background, BackgroundId, PriorityPolicy};

use priority::Coordinator;

/// Output retained per job (stdout and stderr interleaved), by default.
pub const DEFAULT_OUTPUT_CAPACITY: usize = 1 << 20;

/// Finished job records (and their output) the queue keeps, by default.
pub const DEFAULT_RECORD_CAPACITY: usize = 256;

/// How many finished jobs keep their output for [`JobHandle::output`].
const OUTPUT_RETAINED: usize = 32;

/// See `Inner::output_seen`.
const RESUME_GUARD: Duration = Duration::from_millis(100);

/// Grace period for cancelling a running job (a test run's `after_suite`, a compile).
const CANCEL_GRACE: Duration = Duration::from_secs(2);

/// Identifies a job within its [`JobQueue`]. Unique and increasing, starting at 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u64);

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "job-{}", self.0)
    }
}

/// What a job runs (`mix <task>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// `mix compile`.
    Compile,
    /// `mix deps.get`.
    DepsGet,
    /// `mix deps.compile`.
    DepsCompile,
    /// `mix test` (`MIX_ENV` defaults to `test`).
    Test,
    /// `mix format`.
    Format,
    /// Any other Mix task the user selected, e.g. `Task("phx.routes".into())`.
    Task(String),
}

impl JobKind {
    /// The Mix task name.
    pub fn task(&self) -> &str {
        match self {
            JobKind::Compile => "compile",
            JobKind::DepsGet => "deps.get",
            JobKind::DepsCompile => "deps.compile",
            JobKind::Test => "test",
            JobKind::Format => "format",
            JobKind::Task(t) => t,
        }
    }

    /// True if the job compiles the project or may ([`task_compiles`]; `Format` counts: it
    /// compiles when a formatter plugin is not loaded yet).
    pub fn compiles(&self) -> bool {
        task_compiles(self.task())
    }

    /// True if the job writes the build root (or the deps it compiles from) and so must not
    /// overlap another IDE job on the same [`BuildRoot`]. Every kind does, conservatively:
    /// `format` may compile formatter plugins, `deps.get` rewrites `deps/` and `mix.lock`.
    pub fn writes_build_root(&self) -> bool {
        true
    }

    /// True if a user job of this kind is CPU work that Expert should yield to (T5).
    pub fn is_user_cpu_work(&self) -> bool {
        self.compiles()
    }

    /// True if the job is Iridis's tooling rather than the user's own program (ADR 1241):
    /// the build (compile, deps, format), the linters, and the tasks whose output Iridis
    /// reads for its own views (routes, the migrations list). Its VM writes no crash dump
    /// (ADR 1200). Any other task is one the user picked or typed (a migration, a generator,
    /// `run`, the server, `test`, their own task): it keeps OTP's default, as `mix` in a
    /// terminal does.
    pub fn is_tooling(&self) -> bool {
        match self {
            JobKind::Compile | JobKind::DepsGet | JobKind::DepsCompile | JobKind::Format => true,
            JobKind::Test => false,
            JobKind::Task(t) => tooling_task(t),
        }
    }

    fn default_env(&self) -> &'static str {
        match self {
            JobKind::Test => "test",
            _ => "dev",
        }
    }
}

/// Mix tasks that are Iridis's tooling (ADR 1241), matched exactly: Mix's build and
/// dependency maintenance, the linters, and what Iridis's views list.
const TOOLING_TASKS: &[&str] = &[
    "compile",
    "format",
    "deps",
    "deps.get",
    "deps.compile",
    "deps.update",
    "deps.unlock",
    "deps.clean",
    "deps.tree",
    "credo",
    "dialyzer",
    "phx.routes",
    "ecto.migrations",
];

/// Task prefixes that are Hex's and Mix's own installers (`hex.outdated`, `local.hex`).
const TOOLING_PREFIXES: &[&str] = &["hex.", "local."];

fn tooling_task(task: &str) -> bool {
    TOOLING_TASKS.contains(&task) || TOOLING_PREFIXES.iter().any(|p| task.starts_with(p))
}

/// One of a job's two output streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    /// Standard output.
    Stdout = 0,
    /// Standard error.
    Stderr = 1,
}

/// Who asked for a job (T5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The user: a command, button, keybinding, run configuration, test gutter or
    /// save-triggered run the user enabled.
    User,
    /// The opt-in warm-on-open background compile (C-08). Runs at [`Priority::Low`].
    WarmOnOpen,
    /// The IDE on its own. A compile with this origin is a T5 violation and counts in
    /// `compile.redundant`; the reason names the code path that started it.
    Ide {
        /// What started it (for the record and the counter's report).
        reason: &'static str,
    },
}

/// What a running warm-on-open compile does when a user job needs its build root (T5,
/// C-08; ADR 0310). A *queued* warm-on-open job always lets user jobs go first; this decides
/// the case where it is already running. A user job that does not compile (`deps.get`,
/// `deps.update`, `clean`, …) always [`Requeue`](WarmYield::Requeue)s it: the warm job's
/// work is not what that job waits for, and it may invalidate it. A running warm
/// `deps.get` is never stopped (the user's job needs the dependencies as well); it is
/// promoted where priority can be restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarmYield {
    /// Raise the warm job to normal priority and let the user job queue behind it: the user
    /// job would redo the same compile, so nothing is lost. Needs
    /// [`ide_proc::priority_restorable`]; where it is false the warm job keeps running
    /// lowered (as [`Wait`](WarmYield::Wait)).
    Promote,
    /// Requeue at once a warm compile that started less than `requeue_below` ago (Mix
    /// keeps nothing from its first seconds); otherwise let the user job queue behind it for
    /// up to `factor` times as long as it has run, then requeue it as with
    /// [`Requeue`](WarmYield::Requeue). Waiting keeps the work in progress; the bound caps
    /// the user's wait at that bound plus one compile at normal priority, where
    /// [`Wait`](WarmYield::Wait) is unbounded when the lowered job is starved (ADR 0310).
    /// [`WarmYield::bounded`] gives the measured defaults.
    Bounded {
        /// A warm compile younger than this is requeued at once.
        requeue_below: Duration,
        /// The wait allowed, as a multiple of the warm compile's run time so far.
        factor: u32,
    },
    /// Stop the warm job (graceful, 2 s grace), start the user job, and queue the warm job
    /// again behind it. Mix keeps every dependency and module it had finished; the ones in
    /// progress are compiled again.
    Requeue,
    /// Leave the warm job running lowered; the user job queues behind it.
    Wait,
}

impl WarmYield {
    /// [`Promote`](WarmYield::Promote) where priority can be restored (macOS, Windows,
    /// Linux with `CAP_SYS_NICE`), otherwise [`Bounded`](WarmYield::Bounded) (ADR 0310).
    pub fn auto() -> Self {
        if ide_proc::priority_restorable() {
            WarmYield::Promote
        } else {
            WarmYield::bounded()
        }
    }

    /// [`Bounded`](WarmYield::Bounded) with the defaults measured on `phoenix` (ADR 0310):
    /// requeue below 3 s, else wait up to 3× the run time so far.
    pub fn bounded() -> Self {
        WarmYield::Bounded {
            requeue_below: Duration::from_secs(3),
            factor: 3,
        }
    }
}

/// A callback the queue runs right before it starts a job (spawn, or a reservation's
/// grant), with the queue's lock held. ide-hex stamps `mix.exs`/`mix.lock` there, so a
/// change between the snapshot and the fetch's start is told apart from Mix's own (C-13).
///
/// Invariant for implementers: quick (a stat or a small read) and never calls into the
/// queue (it would deadlock).
#[derive(Clone)]
pub struct StartHook(Arc<dyn Fn() + Send + Sync>);

impl StartHook {
    /// Wraps `f`.
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl std::fmt::Debug for StartHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StartHook")
    }
}

/// The directory one Mix job writes: `<build path>/<MIX_ENV>` unless `MIX_BUILD_PATH`
/// names it outright. Two IDE jobs on the same build root never run at once (MX-05).
///
/// Invariant: `dir` is absolute and canonical as far as it exists (symlinks resolved), so
/// two spellings of one directory compare equal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildRoot {
    /// The build directory.
    pub dir: PathBuf,
    /// The Mix project root.
    pub project: PathBuf,
    /// `MIX_ENV`.
    pub mix_env: String,
}

impl BuildRoot {
    /// The build root of a job in `project` with `mix_env`, given the job's extra
    /// environment and an explicit build path (the probe's `build_path`, if the project
    /// sets one). Precedence follows Mix: `MIX_BUILD_PATH`, then `MIX_BUILD_ROOT`/`<env>`,
    /// then `build_path`, then `<project>/_build/<env>`; variables come from `env`, then the
    /// IDE's own environment (which the job inherits).
    pub fn resolve(
        project: &Path,
        mix_env: &str,
        env: &[(OsString, OsString)],
        build_path: Option<&Path>,
    ) -> BuildRoot {
        let project = canonical_or_lexical(project);
        let var = |name: &str| {
            env.iter()
                .rev()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var_os(name))
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let abs = |p: PathBuf| if p.is_absolute() { p } else { project.join(p) };
        let dir = if let Some(p) = var("MIX_BUILD_PATH") {
            abs(p)
        } else if let Some(r) = var("MIX_BUILD_ROOT") {
            abs(r).join(mix_env)
        } else if let Some(b) = build_path {
            abs(b.to_owned())
        } else {
            project.join("_build").join(mix_env)
        };
        BuildRoot {
            dir: canonical_prefix(&dir),
            project,
            mix_env: mix_env.to_owned(),
        }
    }
}

/// `path` with its longest existing prefix canonicalized (the build directory may not
/// exist yet, but `_build` or the project does).
fn canonical_prefix(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(c) = std::fs::canonicalize(cur) {
            let mut out = canonical_or_lexical(&c);
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                cur = parent;
            }
            _ => return path.to_owned(),
        }
    }
}

/// A job to run. Build with [`JobRequest::new`] and the setters.
#[derive(Clone, Debug)]
pub struct JobRequest {
    /// What to run.
    pub kind: JobKind,
    /// Arguments after the task name.
    pub args: Vec<OsString>,
    /// The Mix project root (an umbrella's root for its children: they share `_build`).
    pub project: PathBuf,
    /// Working directory (default: `project`); an umbrella child's directory to run there.
    pub cwd: Option<PathBuf>,
    /// The umbrella application, if the job is scoped to one (recorded).
    pub app: Option<String>,
    /// `MIX_ENV`. `None`: the IDE's inherited `MIX_ENV`, else `test` for [`JobKind::Test`]
    /// and `dev` otherwise. The job always gets an explicit `MIX_ENV`.
    pub mix_env: Option<String>,
    /// Extra environment (values are passed to the job, never recorded).
    pub env: Vec<(OsString, OsString)>,
    /// The project's build path when it is not `_build` (`Mix.Project.build_path()` from
    /// the probe, for this `MIX_ENV`).
    pub build_path: Option<PathBuf>,
    /// Who asked.
    pub origin: Origin,
    /// The caller's version of the sources the job runs (for example the document store's
    /// save generation): runs execute saved files (spec §8.4); recorded.
    pub source_version: Option<u64>,
    /// Output bytes retained (stdout and stderr interleaved).
    pub output_capacity: usize,
    /// Also keep stdout and stderr apart, each up to this many bytes
    /// ([`JobHandle::stream_output`]): for tools that print a machine-readable result on
    /// one stream and progress or warnings on the other (Credo's JSON, Dialyzer's
    /// warnings; C-22).
    pub separate_streams: Option<usize>,
    /// Run right before the job starts ([`StartHook`]).
    pub before_start: Option<StartHook>,
}

impl JobRequest {
    /// A user job of `kind` in the Mix project at `project`.
    pub fn new(kind: JobKind, project: impl Into<PathBuf>) -> Self {
        Self {
            kind,
            args: Vec::new(),
            project: project.into(),
            cwd: None,
            app: None,
            mix_env: None,
            env: Vec::new(),
            build_path: None,
            origin: Origin::User,
            source_version: None,
            output_capacity: DEFAULT_OUTPUT_CAPACITY,
            separate_streams: None,
            before_start: None,
        }
    }

    /// Appends arguments.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_owned()));
        self
    }

    /// Sets the working directory.
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// Sets the umbrella application.
    pub fn app(mut self, app: impl Into<String>) -> Self {
        self.app = Some(app.into());
        self
    }

    /// Sets `MIX_ENV`.
    pub fn mix_env(mut self, env: impl Into<String>) -> Self {
        self.mix_env = Some(env.into());
        self
    }

    /// Adds an environment variable.
    pub fn env(mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env
            .push((name.as_ref().to_owned(), value.as_ref().to_owned()));
        self
    }

    /// Sets the build path (see the field).
    pub fn build_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.build_path = Some(path.into());
        self
    }

    /// Sets the origin.
    pub fn origin(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
    }

    /// Sets the source version.
    pub fn source_version(mut self, v: u64) -> Self {
        self.source_version = Some(v);
        self
    }

    /// Keeps stdout and stderr apart as well, each up to `capacity` bytes (see the field).
    pub fn separate_streams(mut self, capacity: usize) -> Self {
        self.separate_streams = Some(capacity);
        self
    }

    /// Runs `hook` right before the job starts (see [`StartHook`]).
    pub fn before_start(mut self, hook: StartHook) -> Self {
        self.before_start = Some(hook);
        self
    }

    fn effective_env(&self) -> String {
        self.mix_env
            .clone()
            .or_else(|| std::env::var("MIX_ENV").ok().filter(|v| !v.is_empty()))
            .unwrap_or_else(|| self.kind.default_env().to_owned())
    }
}

/// Which toolchain ran a job (spec §8.4 "toolchain identity").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolchainId {
    /// The `mix` executable.
    pub mix: Option<PathBuf>,
    /// The `elixir` executable.
    pub elixir: Option<PathBuf>,
    /// Elixir version.
    pub elixir_version: Option<String>,
    /// OTP release.
    pub otp_version: Option<String>,
    /// How `mix` was found.
    pub method: Option<Method>,
}

impl ToolchainId {
    fn of(tc: &Toolchain) -> Self {
        Self {
            mix: tc.mix.as_ref().map(|t| t.path.clone()),
            elixir: tc.elixir.as_ref().map(|t| t.path.clone()),
            elixir_version: tc.versions.elixir.as_ref().map(ToString::to_string),
            otp_version: tc.versions.otp.as_ref().map(ToString::to_string),
            method: tc.mix.as_ref().map(|t| t.method),
        }
    }
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It ran to its end. `exit` is the root's exit (`Code(0)`: success); `None` when a
    /// reservation's holder did not report one.
    Completed {
        /// Exit of the root process.
        exit: Option<ExitInfo>,
    },
    /// Cancelled by the user (or the IDE closing it).
    Cancelled {
        /// Whether it had started.
        started: bool,
        /// Exit of the root process, if it had started.
        exit: Option<ExitInfo>,
    },
    /// The project's trust was revoked before or while it ran.
    Revoked {
        /// Whether it had started (and was stopped).
        started: bool,
    },
    /// The process could not be started.
    FailedToSpawn {
        /// The OS error kind.
        kind: std::io::ErrorKind,
        /// The OS error message.
        message: String,
    },
}

impl Outcome {
    /// True for a completed job that exited with code 0.
    pub fn success(&self) -> bool {
        matches!(
            self,
            Outcome::Completed {
                exit: Some(ExitInfo::Code(0))
            }
        )
    }
}

/// Where a job is in its life. What the run dock shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobState {
    /// Waiting for an earlier IDE job on the same build root ("Queued: 2nd after compile").
    Queued {
        /// 1 for the next job to start on this build root.
        position: usize,
        /// The job currently holding the build root.
        behind: JobId,
    },
    /// Running (a reservation: granted to its holder).
    Running {
        /// The run, once known (reservations: after [`Reservation::attach_run`]).
        run_id: Option<RunId>,
        /// Root process ID, if spawned by the queue.
        pid: Option<u32>,
    },
    /// Running, but Mix is waiting for a lock another OS process holds (the user's CLI, or
    /// another Iridis window): "Waiting for Mix (held by process N)".
    WaitingForMix {
        /// The run.
        run_id: Option<RunId>,
        /// Which lock.
        lock: MixLock,
        /// The holder's OS PID, as Mix reported it.
        held_by: Option<u32>,
    },
    /// Over.
    Finished(Outcome),
}

/// A job as the run dock lists it ([`JobQueue::jobs`]).
#[derive(Clone, Debug)]
pub struct JobView {
    /// The job.
    pub id: JobId,
    /// What it runs.
    pub kind: JobKind,
    /// Who asked.
    pub origin: Origin,
    /// Its build root.
    pub build_root: BuildRoot,
    /// The exact command (program and arguments).
    pub argv: Vec<OsString>,
    /// Its state.
    pub state: JobState,
}

/// The record of a finished job (spec §8.4).
///
/// Invariant: environment variable *names* only; values are never stored (spec §9.2).
#[derive(Clone, Debug)]
pub struct Record {
    /// The job.
    pub id: JobId,
    /// The run (`None` if it never started, or a reservation that attached none).
    pub run_id: Option<RunId>,
    /// What it ran.
    pub kind: JobKind,
    /// Who asked.
    pub origin: Origin,
    /// Project root.
    pub project: PathBuf,
    /// Working directory.
    pub cwd: PathBuf,
    /// Umbrella application, if scoped to one.
    pub app: Option<String>,
    /// Program and arguments, exactly as run (an argument array, never a shell string).
    pub argv: Vec<OsString>,
    /// Which toolchain.
    pub toolchain: ToolchainId,
    /// `MIX_ENV`.
    pub mix_env: String,
    /// The build root it held.
    pub build_root: BuildRoot,
    /// Names of the environment variables the job set (toolchain, `MIX_ENV`, request), sorted.
    pub env_names: Vec<OsString>,
    /// The caller's source version.
    pub source_version: Option<u64>,
    /// When it was submitted.
    pub queued_at: SystemTime,
    /// When it started (spawned, or granted), if it did.
    pub started: Option<SystemTime>,
    /// When it ended.
    pub stopped: SystemTime,
    /// Time spent queued behind other IDE jobs.
    pub queue_wait: Duration,
    /// Time spent waiting for Mix's lock (another OS process compiling the same build root).
    pub mix_lock_wait: Duration,
    /// Warm-on-open jobs: how often it was stopped and queued again for a user job
    /// ([`WarmYield::Requeue`]).
    pub yields: u32,
    /// Warm-on-open jobs: raised to normal priority for a user job ([`WarmYield::Promote`]).
    pub promoted: bool,
    /// How it ended.
    pub outcome: Outcome,
}

/// A state change, for the run dock. Sent in order per job.
#[derive(Clone, Debug)]
pub enum JobEvent {
    /// The job waits for an earlier job on its build root; sent again when it moves up.
    Queued {
        /// The job.
        id: JobId,
        /// 1 for next.
        position: usize,
        /// The job holding the build root.
        behind: JobId,
    },
    /// The job started (a reservation: was granted).
    Started {
        /// The job.
        id: JobId,
        /// The run, if spawned by the queue.
        run_id: Option<RunId>,
        /// Root PID, if spawned by the queue.
        pid: Option<u32>,
    },
    /// Mix printed that it waits for a lock.
    WaitingForMix {
        /// The job.
        id: JobId,
        /// Which lock.
        lock: MixLock,
        /// The holder's PID.
        held_by: Option<u32>,
    },
    /// Mix got the lock (the job produced output again).
    Resumed {
        /// The job.
        id: JobId,
    },
    /// A running warm-on-open job made way for the user job `to` (ADR 0310): stopped and
    /// queued again (`requeued`, followed by [`JobEvent::Queued`]), or raised to normal
    /// priority so `to` gets its result sooner.
    Yielded {
        /// The warm-on-open job.
        id: JobId,
        /// The user job it made way for.
        to: JobId,
        /// Stopped and queued again (else promoted).
        requeued: bool,
    },
    /// The job ended.
    Finished(Box<Record>),
}

/// Counters for the perf harness and the About/Performance view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Jobs submitted or reserved (coalesced duplicates not counted).
    pub submitted: u64,
    /// Jobs that had to queue behind another IDE job.
    pub queued: u64,
    /// Jobs that waited for Mix's lock.
    pub mix_lock_waits: u64,
    /// Duplicate user jobs answered with the already queued job instead of a new one.
    pub coalesced: u64,
    /// Warm-on-open jobs that made way for a user job (requeued or promoted).
    pub warm_yields: u64,
    /// IDE-started compiles the user did not request (warm-on-open excepted), including
    /// compile commands found in the audit log that did not go through the queue. Must be
    /// 0 (budget `compile.redundant`, T5).
    pub compile_redundant: u64,
}

/// Why a job was not accepted. Nothing was queued or spawned.
#[derive(Debug)]
pub enum SubmitError {
    /// The token is revoked or does not cover the job's directories, or the toolchain was
    /// not resolved trusted for this project (G9: untrusted runs nothing).
    Untrusted,
    /// The toolchain has no usable `mix`.
    NoMix,
    /// The request is malformed (empty task name).
    Invalid(&'static str),
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Untrusted => f.write_str("trust this folder to run project code"),
            Self::NoMix => f.write_str("Mix was not found for this project's toolchain"),
            Self::Invalid(why) => write!(f, "invalid job: {why}"),
        }
    }
}

impl std::error::Error for SubmitError {}

/// Retained output of a job.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// Present when bytes after the requested offset were already discarded.
    pub truncated: Option<Truncation>,
    /// The bytes.
    pub bytes: Vec<u8>,
    /// Pass as `since` next time to get only newer output.
    pub next: u64,
}

/// The IDE's job runner. Cheap to clone; clones share everything.
///
/// Use the same [`Supervisor`] as the rest of the IDE so [`JobQueue::scan_audit`] sees
/// every spawn.
#[derive(Clone)]
pub struct JobQueue {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for JobQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobQueue").finish_non_exhaustive()
    }
}

struct Inner {
    sup: Supervisor,
    coord: Coordinator,
    state: Mutex<State>,
    changed: Condvar,
    record_capacity: usize,
}

struct State {
    next_id: u64,
    /// Queued and running jobs, in submission order.
    active: Vec<Active>,
    /// Finished jobs, oldest first, bounded.
    finished: VecDeque<Finished>,
    subscribers: Vec<Sender<JobEvent>>,
    counters: Counters,
    /// Runs the queue started or a reservation attached, sorted.
    known_runs: Vec<RunId>,
    /// Finished audit records already classified by `scan_audit`, sorted.
    scanned: Vec<RunId>,
    /// What running warm-on-open jobs do for user jobs.
    warm_yield: WarmYield,
}

struct Active {
    id: JobId,
    job: Job,
    phase: ActivePhase,
    output: Arc<Outputs>,
    queued_at: SystemTime,
    queued_instant: Instant,
    started: Option<(SystemTime, Instant)>,
    mix_wait: Option<(MixLock, Option<u32>, Instant)>,
    mix_wait_total: Duration,
    /// Holds a coordinator `enter` (user CPU work running).
    foreground: bool,
    cancel_requested: bool,
    /// Warm-on-open: a stop-and-requeue (at once or at a bound) was sent to its thread.
    yield_requested: bool,
    /// Warm-on-open: times requeued for a user job.
    yields: u32,
    /// Warm-on-open: raised to normal priority for a user job.
    promoted: bool,
}

struct Finished {
    record: Record,
    output: Option<Arc<Outputs>>,
}

/// Everything needed to start a job and record it.
struct Job {
    kind: JobKind,
    origin: Origin,
    project: TrustedProject,
    project_dir: PathBuf,
    cwd: PathBuf,
    app: Option<String>,
    spec: Option<CommandSpec>,
    argv: Vec<OsString>,
    toolchain: ToolchainId,
    build_root: BuildRoot,
    env_names: Vec<OsString>,
    source_version: Option<u64>,
    before_start: Option<StartHook>,
}

enum ActivePhase {
    Queued,
    Running {
        run_id: Option<RunId>,
        pid: Option<u32>,
        control: Option<Sender<Control>>,
    },
}

enum Control {
    Cancel,
    StdoutClosed,
    /// Warm-on-open, [`WarmYield::Promote`]: restore normal priority.
    Raise,
    /// Warm-on-open, [`WarmYield::Requeue`]: stop, then queue again.
    Yield,
    /// Warm-on-open, [`WarmYield::Bounded`]: yield to this user job unless the run ends
    /// within the bound.
    YieldUnlessDone {
        to: JobId,
        requeue_below: Duration,
        factor: u32,
    },
}

impl State {
    /// The user job queued on warm job `warm`'s build root that it should yield to:
    /// `first` if still queued, else the earliest other one.
    fn user_waiting_behind(&self, warm: JobId, first: JobId) -> Option<JobId> {
        let root = &self
            .active
            .iter()
            .find(|a| a.id == warm)?
            .job
            .build_root
            .dir;
        let mut waiting = self.active.iter().filter(|a| {
            a.job.origin == Origin::User
                && a.job.build_root.dir == *root
                && matches!(a.phase, ActivePhase::Queued)
        });
        let earliest = waiting.clone().next().map(|a| a.id);
        if waiting.any(|a| a.id == first) {
            Some(first)
        } else {
            earliest
        }
    }
}

impl JobQueue {
    /// A queue spawning through `sup`, with [`PriorityPolicy::auto`].
    pub fn new(sup: Supervisor) -> Self {
        Self::with_policy(sup, PriorityPolicy::auto())
    }

    /// A queue with an explicit priority policy (measurements, tests).
    pub fn with_policy(sup: Supervisor, policy: PriorityPolicy) -> Self {
        Self {
            inner: Arc::new(Inner {
                sup,
                coord: Coordinator::new(policy),
                state: Mutex::new(State {
                    next_id: 1,
                    active: Vec::new(),
                    finished: VecDeque::new(),
                    subscribers: Vec::new(),
                    counters: Counters::default(),
                    known_runs: Vec::new(),
                    scanned: Vec::new(),
                    warm_yield: WarmYield::auto(),
                }),
                changed: Condvar::new(),
                record_capacity: DEFAULT_RECORD_CAPACITY,
            }),
        }
    }

    /// The priority policy in force.
    pub fn priority_policy(&self) -> PriorityPolicy {
        self.inner.coord.policy()
    }

    /// What a running warm-on-open job does when a user job needs its build root (default
    /// [`WarmYield::auto`]).
    pub fn warm_yield(&self) -> WarmYield {
        self.inner.lock().warm_yield
    }

    /// Sets [`warm_yield`](Self::warm_yield) (measurements, tests).
    pub fn set_warm_yield(&self, y: WarmYield) {
        self.inner.lock().warm_yield = y;
    }

    /// Registers background work (Expert) whose priority follows user jobs. Under
    /// [`PriorityPolicy::Fixed`] it is lowered at once. Unregister when it ends.
    pub fn add_background(&self, b: Arc<dyn Background>) -> BackgroundId {
        self.inner.coord.register(b)
    }

    /// User compiles and tests running now; registered background work yields while this
    /// is above 0 (a status-bar hint: "Expert paused for your build" is not true, it runs
    /// lowered, so say "Expert yields to your build").
    pub fn user_work_running(&self) -> u32 {
        self.inner.coord.active()
    }

    /// Stops controlling a background's priority (it keeps its current one).
    pub fn remove_background(&self, id: BackgroundId) {
        self.inner.coord.unregister(id);
    }

    /// Receives every [`JobEvent`] from now on.
    pub fn subscribe(&self) -> Receiver<JobEvent> {
        let (tx, rx) = mpsc::channel();
        self.inner.lock().subscribers.push(tx);
        rx
    }

    /// Queues `req` for the trusted `project` with `toolchain` (resolved trusted for it).
    /// Starts it at once if its build root is free; otherwise it is [`JobState::Queued`].
    /// An identical user job (same command, directory and environment) that is still queued
    /// is returned instead of queuing a second one.
    pub fn submit(
        &self,
        project: &TrustedProject,
        toolchain: &Toolchain,
        req: JobRequest,
    ) -> Result<JobHandle, SubmitError> {
        let job = self.prepare(project, toolchain, &req, true)?;
        let id = self
            .inner
            .enqueue(job, (req.output_capacity, req.separate_streams), true);
        Ok(JobHandle {
            id,
            inner: self.inner.clone(),
        })
    }

    /// Reserves the build root for a job another component spawns itself (an ExUnit run
    /// through `ide-exunit`, an IEx session): queued like [`submit`](Self::submit), then
    /// granted ([`Reservation::wait_granted`], [`JobEvent::Started`]). The holder spawns
    /// through the same supervisor and `project`, calls [`Reservation::attach_run`], and
    /// [`Reservation::finish`]es when its process ends; dropping the reservation releases
    /// it. The coordination (queueing, Expert's priority, the record) is the same.
    pub fn reserve(
        &self,
        project: &TrustedProject,
        toolchain: &Toolchain,
        req: JobRequest,
    ) -> Result<Reservation, SubmitError> {
        let job = self.prepare(project, toolchain, &req, false)?;
        let id = self.inner.enqueue(job, (1, None), false);
        Ok(Reservation {
            id,
            inner: self.inner.clone(),
            done: false,
        })
    }

    /// Queued and running jobs, in submission order.
    pub fn jobs(&self) -> Vec<JobView> {
        let s = self.inner.lock();
        s.active
            .iter()
            .map(|a| JobView {
                id: a.id,
                kind: a.job.kind.clone(),
                origin: a.job.origin,
                build_root: a.job.build_root.clone(),
                argv: a.job.argv.clone(),
                state: state_of(&s, a),
            })
            .collect()
    }

    /// Records of finished jobs, oldest first (at most [`DEFAULT_RECORD_CAPACITY`]).
    pub fn records(&self) -> Vec<Record> {
        self.inner
            .lock()
            .finished
            .iter()
            .map(|f| f.record.clone())
            .collect()
    }

    /// The counters.
    pub fn counters(&self) -> Counters {
        self.inner.lock().counters
    }

    /// Classifies the supervisor's finished audit records not seen before: every project
    /// compile command ([`compile_task`]) that neither the queue started nor a reservation
    /// attached is a compile the user did not request through the queue. Each one is added
    /// to [`Counters::compile_redundant`], marked in the trace, and returned. Running
    /// records are classified once they finish. Call it at the end of a perf run (the
    /// harness's `compile.redundant` must stay 0) or periodically in debug builds.
    pub fn scan_audit(&self) -> Vec<RunId> {
        let audit = self.inner.sup.audit();
        let mut s = self.inner.lock();
        let mut found = Vec::new();
        for r in audit.iter() {
            if r.state == ide_proc::JobState::Running {
                continue;
            }
            if s.scanned.binary_search(&r.run_id).is_ok() {
                continue;
            }
            let pos = s.scanned.binary_search(&r.run_id).unwrap_err();
            s.scanned.insert(pos, r.run_id);
            if s.known_runs.binary_search(&r.run_id).is_ok() {
                continue;
            }
            if compile_task(&r.argv).is_some() {
                found.push(r.run_id);
            }
        }
        // Forget what the audit log no longer holds (it is bounded).
        if let Some(oldest) = audit.iter().next().map(|r| r.run_id) {
            s.scanned.retain(|r| *r >= oldest);
            s.known_runs.retain(|r| *r >= oldest);
        }
        s.counters.compile_redundant += found.len() as u64;
        drop(s);
        for _ in &found {
            ide_perf::mark(Phase::CompileRedundant);
        }
        found
    }

    /// Ends every job of a revoked project: queued ones as [`Outcome::Revoked`] without
    /// starting, running ones stopped (their records say `Revoked { started: true }`).
    /// Returns the runs being stopped, which the caller need not stop itself (the queue
    /// holds their handles); reservations' runs are the holder's to stop.
    pub fn revoke(&self, revocation: &Revocation) -> Vec<RunId> {
        let mut s = self.inner.lock();
        let ids: Vec<JobId> = s
            .active
            .iter()
            .filter(|a| is_within(&a.job.project_dir, &revocation.root))
            .map(|a| a.id)
            .collect();
        let mut stopping = Vec::new();
        for id in ids {
            if let Some(run) = self.inner.cancel_locked(&mut s, id, true) {
                stopping.push(run);
            }
        }
        stopping
    }

    fn prepare(
        &self,
        project: &TrustedProject,
        toolchain: &Toolchain,
        req: &JobRequest,
        spawn: bool,
    ) -> Result<Job, SubmitError> {
        if req.kind.task().is_empty() {
            return Err(SubmitError::Invalid("empty Mix task name"));
        }
        let cwd = req.cwd.clone().unwrap_or_else(|| req.project.clone());
        if !project.covers(&req.project)
            || !project.covers(&cwd)
            || toolchain.trusted_for(&cwd).is_none()
        {
            return Err(SubmitError::Untrusted);
        }
        let mix_env = req.effective_env();
        let mut spec = toolchain
            .command(ToolKind::Mix)
            .ok_or(SubmitError::NoMix)?
            .arg(req.kind.task())
            .args(&req.args)
            .cwd(&cwd)
            .env("MIX_ENV", &mix_env)
            .stdin(StdioMode::Null)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        for (k, v) in &req.env {
            spec = spec.env(k, v);
        }
        // Iridis's own jobs write no crash dump into the project (ADR 1200); a task the
        // user picked (a test run, a migration, a generator, their own) is their program
        // and keeps OTP's default (ADR 1241).
        if req.kind.is_tooling() {
            spec = crate::child_env::no_crash_dump(spec);
        }
        let mut argv = Vec::with_capacity(spec.get_args().len() + 1);
        argv.push(spec.program().to_owned());
        argv.extend(spec.get_args().iter().cloned());
        let build_root =
            BuildRoot::resolve(&req.project, &mix_env, &req.env, req.build_path.as_deref());
        Ok(Job {
            kind: req.kind.clone(),
            origin: req.origin,
            project: project.clone(),
            project_dir: build_root.project.clone(),
            cwd,
            app: req.app.clone(),
            env_names: spec.env_names(),
            spec: spawn.then_some(spec),
            argv,
            toolchain: ToolchainId::of(toolchain),
            build_root,
            source_version: req.source_version,
            before_start: req.before_start.clone(),
        })
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn enqueue(
        self: &Arc<Self>,
        job: Job,
        (output_capacity, streams): (usize, Option<usize>),
        coalesce: bool,
    ) -> JobId {
        let mut s = self.lock();
        if coalesce
            && job.origin == Origin::User
            && let Some(dup) = s.active.iter().find(|a| {
                matches!(a.phase, ActivePhase::Queued)
                    && a.job.origin == Origin::User
                    && a.job.spec.is_some()
                    && a.job.argv == job.argv
                    && a.job.cwd == job.cwd
                    && a.job.build_root == job.build_root
                    && a.job.spec.as_ref().map(spec_env) == job.spec.as_ref().map(spec_env)
            })
        {
            let id = dup.id;
            s.counters.coalesced += 1;
            return id;
        }
        let id = JobId(s.next_id);
        s.next_id += 1;
        s.counters.submitted += 1;
        let now = SystemTime::now();
        let user = job.origin == Origin::User;
        let compiles = job.kind.compiles();
        let root = job.build_root.dir.clone();
        // User jobs go before queued warm-on-open compiles on their build root (T5, ADR
        // 0310). A queued warm `deps.get` keeps its place: the user's job needs the deps.
        let overtaken = if user {
            s.active.iter().position(|a| {
                matches!(a.phase, ActivePhase::Queued)
                    && a.job.origin == Origin::WarmOnOpen
                    && a.job.kind.compiles()
                    && a.job.build_root.dir == root
            })
        } else {
            None
        };
        let idx = overtaken.unwrap_or(s.active.len());
        s.active.insert(
            idx,
            Active {
                id,
                job,
                phase: ActivePhase::Queued,
                output: Arc::new(Outputs::new(output_capacity, streams)),
                queued_at: now,
                queued_instant: Instant::now(),
                started: None,
                mix_wait: None,
                mix_wait_total: Duration::ZERO,
                foreground: false,
                cancel_requested: false,
                yield_requested: false,
                yields: 0,
                promoted: false,
            },
        );
        match blocker(&s, idx) {
            Some(behind) => {
                s.counters.queued += 1;
                let position = queue_position(&s, idx);
                emit(
                    &mut s,
                    JobEvent::Queued {
                        id,
                        position,
                        behind,
                    },
                );
                if overtaken.is_some() {
                    // The warm-on-open jobs it overtook moved down.
                    emit_positions(&mut s, &root, Some(id));
                }
                if user {
                    self.make_way_locked(&mut s, &root, id, compiles);
                }
            }
            None => self.start_locked(&mut s, idx),
        }
        self.changed.notify_all();
        id
    }

    /// A user job `for_job` waits for build root `root`: a warm-on-open job running there
    /// makes way (ADR 0310). A warm compile follows [`WarmYield`], except that a user job
    /// that does not compile always requeues it; a warm `deps.get` is never stopped (the
    /// user's job needs the dependencies too), only promoted where possible.
    fn make_way_locked(&self, s: &mut State, root: &Path, for_job: JobId, user_compiles: bool) {
        let warm_yield = s.warm_yield;
        let Some(a) = s.active.iter_mut().find(|a| {
            a.job.origin == Origin::WarmOnOpen
                && a.job.build_root.dir == root
                && matches!(a.phase, ActivePhase::Running { .. })
        }) else {
            return;
        };
        let policy = if !a.job.kind.compiles() {
            WarmYield::Promote
        } else if user_compiles {
            warm_yield
        } else {
            WarmYield::Requeue
        };
        if a.cancel_requested || a.yield_requested {
            return;
        }
        let ActivePhase::Running {
            control: Some(control),
            ..
        } = &a.phase
        else {
            return;
        };
        let warm = a.id;
        let requeued = match policy {
            WarmYield::Requeue => {
                a.yield_requested = true;
                let _ = control.send(Control::Yield);
                true
            }
            WarmYield::Promote if !a.promoted && ide_proc::priority_restorable() => {
                a.promoted = true;
                let _ = control.send(Control::Raise);
                if !a.foreground {
                    // A user waits for it: Expert yields to it like to the user's own work.
                    a.foreground = true;
                    self.coord.enter();
                }
                false
            }
            WarmYield::Bounded {
                requeue_below,
                factor,
            } => {
                // The job thread knows the run's age; it requeues at the bound (and reports
                // `Yielded` then).
                a.yield_requested = true;
                let _ = control.send(Control::YieldUnlessDone {
                    to: for_job,
                    requeue_below,
                    factor,
                });
                return;
            }
            WarmYield::Promote | WarmYield::Wait => return,
        };
        s.counters.warm_yields += 1;
        emit(
            s,
            JobEvent::Yielded {
                id: warm,
                to: for_job,
                requeued,
            },
        );
    }

    /// The warm-on-open job `id` was stopped for a user job: queue it again (last on its
    /// build root) and start what is next there.
    fn requeue_locked(self: &Arc<Self>, s: &mut State, id: JobId) {
        let Some(idx) = s.active.iter().position(|a| a.id == id) else {
            return;
        };
        let mut a = s.active.remove(idx);
        if let Some((_, _, since)) = a.mix_wait.take() {
            a.mix_wait_total += since.elapsed();
        }
        a.phase = ActivePhase::Queued;
        a.yield_requested = false;
        a.yields += 1;
        if a.foreground {
            a.foreground = false;
            self.coord.leave();
        }
        let root = a.job.build_root.dir.clone();
        s.active.push(a);
        self.advance_locked(s, &root);
        self.changed.notify_all();
    }

    /// Starts the next queued job on `root` if the root is free, and tells every job still
    /// queued there its position.
    fn advance_locked(self: &Arc<Self>, s: &mut State, root: &Path) {
        if let Some(next) = s
            .active
            .iter()
            .position(|b| matches!(b.phase, ActivePhase::Queued) && b.job.build_root.dir == root)
            && blocker(s, next).is_none()
        {
            self.start_locked(s, next);
        }
        emit_positions(s, root, None);
    }

    /// Starts the queued job at `idx` (its build root is free).
    fn start_locked(self: &Arc<Self>, s: &mut State, idx: usize) {
        let id = s.active[idx].id;
        let token = s.active[idx].job.project.clone();
        if !token.is_valid() {
            self.finish_locked(s, id, Outcome::Revoked { started: false }, None);
            return;
        }
        let now = (SystemTime::now(), Instant::now());
        if let Some(hook) = &s.active[idx].job.before_start {
            (hook.0)();
        }
        let Some(spec) = s.active[idx].job.spec.clone() else {
            // A reservation: granted.
            let a = &mut s.active[idx];
            a.started = Some(now);
            a.phase = ActivePhase::Running {
                run_id: None,
                pid: None,
                control: None,
            };
            if a.job.origin == Origin::User && a.job.kind.is_user_cpu_work() {
                a.foreground = true;
                self.coord.enter();
            }
            note_compile(s, idx);
            emit(
                s,
                JobEvent::Started {
                    id,
                    run_id: None,
                    pid: None,
                },
            );
            return;
        };
        match token.spawn(&self.sup, &spec) {
            Err(e) => {
                let outcome = if token.is_valid() {
                    Outcome::FailedToSpawn {
                        kind: e.kind(),
                        message: e.to_string(),
                    }
                } else {
                    Outcome::Revoked { started: false }
                };
                self.finish_locked(s, id, outcome, None);
            }
            Ok(mut p) => {
                ide_perf::mark(Phase::JobSpawned);
                let run_id = p.run_id();
                let pid = p.pid();
                let pos = s.known_runs.binary_search(&run_id).unwrap_or_else(|e| e);
                s.known_runs.insert(pos, run_id);
                let (tx, rx) = mpsc::channel();
                let a = &mut s.active[idx];
                // A requeued warm-on-open job keeps its first start.
                a.started.get_or_insert(now);
                a.phase = ActivePhase::Running {
                    run_id: Some(run_id),
                    pid: Some(pid),
                    control: Some(tx.clone()),
                };
                match a.job.origin {
                    Origin::WarmOnOpen => {
                        // Background by definition (C-08); never raised, so no restore.
                        let _ = p.lower_priority(Priority::Low);
                    }
                    Origin::User if a.job.kind.is_user_cpu_work() => {
                        a.foreground = true;
                        self.coord.enter();
                    }
                    _ => {}
                }
                let output = a.output.clone();
                note_compile(s, idx);
                emit(
                    s,
                    JobEvent::Started {
                        id,
                        run_id: Some(run_id),
                        pid: Some(pid),
                    },
                );
                let inner = self.clone();
                let spawned = std::thread::Builder::new()
                    .name("iridis-job".into())
                    .spawn(move || inner.run(id, p, tx, rx, output));
                if spawned.is_err() {
                    // The closure (and the process with it) was dropped: the tree is killed.
                    self.finish_locked(
                        s,
                        id,
                        Outcome::FailedToSpawn {
                            kind: std::io::ErrorKind::OutOfMemory,
                            message: "could not start the job's thread".into(),
                        },
                        None,
                    );
                }
            }
        }
    }

    /// The job's thread: drains output, notices Mix's lock message, waits for the end.
    fn run(
        self: Arc<Self>,
        id: JobId,
        mut p: OwnedProcess,
        tx: Sender<Control>,
        rx: Receiver<Control>,
        output: Arc<Outputs>,
    ) {
        let stdout = p.take_stdout().map(|r| {
            let (inner, out, tx) = (self.clone(), output.clone(), tx.clone());
            std::thread::Builder::new()
                .name("iridis-job-out".into())
                .spawn(move || {
                    pump(r, &out, Stream::Stdout, |_| {
                        inner.output_seen(id, Some(Instant::now()))
                    });
                    let _ = tx.send(Control::StdoutClosed);
                })
        });
        let stderr = p.take_stderr().map(|r| {
            let (inner, out) = (self.clone(), output.clone());
            std::thread::Builder::new()
                .name("iridis-job-err".into())
                .spawn(move || {
                    let mut line = Vec::new();
                    pump(r, &out, Stream::Stderr, |chunk| {
                        inner.stderr_chunk(id, &mut line, chunk)
                    });
                })
        });
        drop(tx);
        let run_started = Instant::now();
        let mut cancelled = false;
        let mut yielded = false;
        let mut yield_at: Option<(Instant, JobId)> = None;
        let mut stdout_open = stdout.as_ref().is_some_and(|t| t.is_ok());
        // End of stdout normally coincides with the exit: block on it instead of polling
        // (ide-proc's poll backs off to 32 ms); poll only while a straggler holds stdout.
        let exit = loop {
            let mut wait = if stdout_open {
                Duration::from_millis(250)
            } else {
                Duration::from_millis(10)
            };
            if let Some((at, _)) = yield_at {
                wait = wait.min(at.saturating_duration_since(Instant::now()));
            }
            match rx.recv_timeout(wait) {
                Ok(Control::Cancel) => {
                    cancelled = true;
                    let r = p.stop(StopOptions::with_grace(CANCEL_GRACE));
                    break r.ok().and_then(|r| r.exit);
                }
                Ok(Control::Raise) => {
                    // Fails only where `priority_restorable` is false, which `Promote` checks.
                    let _ = p.restore_priority();
                }
                Ok(Control::Yield) => {
                    if let Ok(Some(e)) = p.try_wait() {
                        break Some(e); // it finished first: an ordinary end
                    }
                    yielded = true;
                    let r = p.stop(StopOptions::with_grace(CANCEL_GRACE));
                    break r.ok().and_then(|r| r.exit);
                }
                Ok(Control::YieldUnlessDone {
                    to,
                    requeue_below,
                    factor,
                }) => {
                    let ran = run_started.elapsed();
                    let bound = if ran < requeue_below {
                        Duration::ZERO
                    } else {
                        ran.saturating_mul(factor)
                    };
                    yield_at = Some((Instant::now() + bound, to));
                }
                Ok(Control::StdoutClosed) | Err(RecvTimeoutError::Disconnected) => {
                    stdout_open = false;
                    match p.wait_timeout(Duration::from_millis(50)) {
                        Ok(Some(e)) => break Some(e),
                        Ok(None) => {}
                        Err(_) => break None,
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Ok(Some(e)) = p.try_wait() {
                        break Some(e);
                    }
                }
            }
            if let Some((at, to)) = yield_at
                && Instant::now() >= at
            {
                if let Ok(Some(e)) = p.try_wait() {
                    break Some(e);
                }
                yield_at = None;
                let mut s = self.lock();
                let Some(to) = s.user_waiting_behind(id, to) else {
                    // The user job went (cancelled): keep running; a new one asks again.
                    if let Some(a) = s.active.iter_mut().find(|a| a.id == id) {
                        a.yield_requested = false;
                    }
                    continue;
                };
                s.counters.warm_yields += 1;
                emit(
                    &mut s,
                    JobEvent::Yielded {
                        id,
                        to,
                        requeued: true,
                    },
                );
                drop(s);
                yielded = true;
                let r = p.stop(StopOptions::with_grace(CANCEL_GRACE));
                break r.ok().and_then(|r| r.exit);
            }
        };
        // Ends the job record and stops stragglers (nothing graceful is owed to leftovers
        // of a finished Mix command).
        if !cancelled && !yielded {
            let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
        }
        drop(p);
        for t in [stdout, stderr].into_iter().flatten().flatten() {
            let _ = t.join();
        }
        ide_perf::mark(Phase::JobExited);
        let mut s = self.lock();
        let (cancel_requested, valid) = s
            .active
            .iter()
            .find(|a| a.id == id)
            .map_or((false, true), |a| {
                (a.cancel_requested, a.job.project.is_valid())
            });
        if yielded && !cancel_requested {
            self.requeue_locked(&mut s, id);
            return;
        }
        let outcome = if cancel_requested && !valid {
            Outcome::Revoked { started: true }
        } else if cancelled || yielded {
            Outcome::Cancelled {
                started: true,
                exit,
            }
        } else {
            Outcome::Completed { exit }
        };
        self.finish_locked(&mut s, id, outcome, None);
    }

    /// Output after Mix's lock message means Mix got the lock (it prints nothing when it
    /// does). stderr is ordered with the message, so any later stderr line counts. stdout
    /// is a different pipe: a chunk written just before the message may be read just after
    /// it, so a stdout chunk counts only when read [`RESUME_GUARD`] after the message.
    fn output_seen(&self, id: JobId, stdout_read_at: Option<Instant>) {
        let mut s = self.lock();
        if let Some(a) = s.active.iter_mut().find(|a| a.id == id)
            && let Some((_, _, since)) = a.mix_wait
            && stdout_read_at.is_none_or(|t| t >= since + RESUME_GUARD)
        {
            a.mix_wait = None;
            a.mix_wait_total += since.elapsed();
            emit(&mut s, JobEvent::Resumed { id });
        }
    }

    fn stderr_chunk(&self, id: JobId, line: &mut Vec<u8>, chunk: &[u8]) {
        let mut waiting = None;
        let mut other = false;
        for part in chunk.split_inclusive(|&b| b == b'\n') {
            if line.len() < 4096 {
                line.extend_from_slice(&part[..part.len().min(4096 - line.len())]);
            }
            if part.ends_with(b"\n") {
                match parse_lock_wait(&String::from_utf8_lossy(line)) {
                    Some(w) => waiting = Some(w),
                    None if !line.iter().all(u8::is_ascii_whitespace) => other = true,
                    None => {}
                }
                line.clear();
            }
        }
        if let Some((lock, held_by)) = waiting {
            let mut s = self.lock();
            if let Some(a) = s.active.iter_mut().find(|a| a.id == id)
                && a.mix_wait.is_none()
            {
                a.mix_wait = Some((lock, held_by, Instant::now()));
                s.counters.mix_lock_waits += 1;
                emit(&mut s, JobEvent::WaitingForMix { id, lock, held_by });
            }
        } else if other {
            self.output_seen(id, None);
        }
    }

    /// Cancels `id`; returns its run if a running process is being stopped.
    fn cancel_locked(self: &Arc<Self>, s: &mut State, id: JobId, revoke: bool) -> Option<RunId> {
        let idx = s.active.iter().position(|a| a.id == id)?;
        let a = &mut s.active[idx];
        if a.cancel_requested {
            return None;
        }
        let (started, stopping) = match &a.phase {
            ActivePhase::Queued => (false, None),
            ActivePhase::Running {
                run_id, control, ..
            } => (true, control.clone().map(|c| (c, *run_id))),
        };
        if let Some((control, run_id)) = stopping {
            // The job's thread stops the tree and records the outcome.
            a.cancel_requested = true;
            let _ = control.send(Control::Cancel);
            return run_id;
        }
        // Queued, or a reservation (whose holder stops its own process): ends now.
        let outcome = if revoke {
            Outcome::Revoked { started }
        } else {
            Outcome::Cancelled {
                started,
                exit: None,
            }
        };
        self.finish_locked(s, id, outcome, None);
        None
    }

    /// Removes job `id`, records it, frees its build root and starts the next job there.
    fn finish_locked(
        self: &Arc<Self>,
        s: &mut State,
        id: JobId,
        outcome: Outcome,
        run_override: Option<RunId>,
    ) {
        let Some(idx) = s.active.iter().position(|a| a.id == id) else {
            return;
        };
        let a = s.active.remove(idx);
        let now = Instant::now();
        let run_id = match &a.phase {
            ActivePhase::Running { run_id, .. } => run_override.or(*run_id),
            ActivePhase::Queued => None,
        };
        let queue_wait = a
            .started
            .map_or(now, |(_, i)| i)
            .saturating_duration_since(a.queued_instant);
        let mix_lock_wait =
            a.mix_wait_total + a.mix_wait.map_or(Duration::ZERO, |(_, _, t)| t.elapsed());
        let record = Record {
            id,
            run_id,
            kind: a.job.kind.clone(),
            origin: a.job.origin,
            project: a.job.project_dir.clone(),
            cwd: a.job.cwd.clone(),
            app: a.job.app.clone(),
            argv: a.job.argv.clone(),
            toolchain: a.job.toolchain.clone(),
            mix_env: a.job.build_root.mix_env.clone(),
            build_root: a.job.build_root.clone(),
            env_names: a.job.env_names.clone(),
            source_version: a.job.source_version,
            queued_at: a.queued_at,
            started: a.started.map(|(t, _)| t),
            stopped: SystemTime::now(),
            queue_wait,
            mix_lock_wait,
            yields: a.yields,
            promoted: a.promoted,
            outcome,
        };
        // Start the next job on this build root before releasing the coordinator, so a
        // queue of user jobs does not restore Expert's priority between them.
        let root = a.job.build_root.dir.clone();
        self.advance_locked(s, &root);
        if a.foreground {
            self.coord.leave();
        }
        let has_output = a.job.spec.is_some();
        s.finished.push_back(Finished {
            record: record.clone(),
            output: has_output.then_some(a.output),
        });
        while s.finished.len() > self.record_capacity {
            s.finished.pop_front();
        }
        let n = s.finished.len();
        for f in s
            .finished
            .iter_mut()
            .take(n.saturating_sub(OUTPUT_RETAINED))
        {
            f.output = None;
        }
        emit(s, JobEvent::Finished(Box::new(record)));
        self.changed.notify_all();
    }

    fn wait_finished(&self, id: JobId, timeout: Duration) -> Option<Record> {
        let deadline = Instant::now() + timeout;
        let mut s = self.lock();
        loop {
            if let Some(f) = s.finished.iter().rev().find(|f| f.record.id == id) {
                return Some(f.record.clone());
            }
            if !s.active.iter().any(|a| a.id == id) {
                return None; // evicted, or unknown
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            s = self
                .changed
                .wait_timeout(s, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    fn state(&self, id: JobId) -> Option<JobState> {
        let s = self.lock();
        if let Some(a) = s.active.iter().find(|a| a.id == id) {
            return Some(state_of(&s, a));
        }
        s.finished
            .iter()
            .rev()
            .find(|f| f.record.id == id)
            .map(|f| JobState::Finished(f.record.outcome.clone()))
    }

    fn output(&self, id: JobId, stream: Option<Stream>, since: u64) -> Option<Output> {
        let outputs = {
            let s = self.lock();
            s.active
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.output.clone())
                .or_else(|| {
                    s.finished
                        .iter()
                        .rev()
                        .find(|f| f.record.id == id)
                        .and_then(|f| f.output.clone())
                })?
        };
        let ring = match stream {
            None => &outputs.all,
            Some(s) => outputs.streams.as_ref()?.get(s as usize)?,
        };
        let ring = ring.lock().unwrap_or_else(|p| p.into_inner());
        let v = ring.since(since);
        let mut bytes = Vec::with_capacity(v.len());
        bytes.extend_from_slice(v.head);
        bytes.extend_from_slice(v.tail);
        Some(Output {
            truncated: v.truncated,
            bytes,
            next: v.end_offset,
        })
    }
}

/// A job's retained output: both streams interleaved, and each on its own when the request
/// asked for it ([`JobRequest::separate_streams`]).
struct Outputs {
    all: Mutex<OutputRing>,
    streams: Option<[Mutex<OutputRing>; 2]>,
}

impl Outputs {
    fn new(capacity: usize, streams: Option<usize>) -> Self {
        Self {
            all: Mutex::new(OutputRing::new(capacity)),
            streams: streams.map(|c| {
                [
                    Mutex::new(OutputRing::new(c)),
                    Mutex::new(OutputRing::new(c)),
                ]
            }),
        }
    }
}

/// Reads `r` (the job's `stream`) to its end into `out`, calling `seen` with every chunk.
fn pump(mut r: impl Read, out: &Outputs, stream: Stream, mut seen: impl FnMut(&[u8])) {
    let mut buf = vec![0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                out.all
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(&buf[..n]);
                if let Some(own) = out.streams.as_ref().map(|s| &s[stream as usize]) {
                    own.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(&buf[..n]);
                }
                seen(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn spec_env(spec: &CommandSpec) -> Vec<(OsString, Option<OsString>)> {
    spec.env_names()
        .into_iter()
        .map(|n| {
            let v = n
                .to_str()
                .and_then(|k| spec.get_env(k))
                .flatten()
                .map(OsStr::to_owned);
            (n, v)
        })
        .collect()
}

/// Counts a compile the user did not request (T5).
fn note_compile(s: &mut State, idx: usize) {
    let a = &s.active[idx];
    if matches!(a.job.origin, Origin::Ide { .. })
        && classify::compiles_with(a.job.kind.task(), &a.job.argv)
    {
        s.counters.compile_redundant += 1;
        ide_perf::mark(Phase::CompileRedundant);
    }
}

/// The running job holding the build root of `active[idx]`, or the earliest job before it
/// on the same build root, if any.
fn blocker(s: &State, idx: usize) -> Option<JobId> {
    let me = &s.active[idx];
    if !me.job.kind.writes_build_root() {
        return None;
    }
    let same = |b: &&Active| {
        b.id != me.id
            && b.job.kind.writes_build_root()
            && b.job.build_root.dir == me.job.build_root.dir
    };
    s.active
        .iter()
        .filter(same)
        .find(|b| matches!(b.phase, ActivePhase::Running { .. }))
        .or_else(|| s.active[..idx].iter().find(same))
        .map(|b| b.id)
}

/// 1-based position of the queued `active[idx]` among queued jobs on its build root.
fn queue_position(s: &State, idx: usize) -> usize {
    let root = &s.active[idx].job.build_root.dir;
    1 + s.active[..idx]
        .iter()
        .filter(|b| matches!(b.phase, ActivePhase::Queued) && &b.job.build_root.dir == root)
        .count()
}

/// Sends [`JobEvent::Queued`] with its current position to every job queued on `root`
/// (except `skip`).
fn emit_positions(s: &mut State, root: &Path, skip: Option<JobId>) {
    for i in 0..s.active.len() {
        if matches!(s.active[i].phase, ActivePhase::Queued)
            && s.active[i].job.build_root.dir == root
            && Some(s.active[i].id) != skip
            && let Some(behind) = blocker(s, i)
        {
            let (id, position) = (s.active[i].id, queue_position(s, i));
            emit(
                s,
                JobEvent::Queued {
                    id,
                    position,
                    behind,
                },
            );
        }
    }
}

fn state_of(s: &State, a: &Active) -> JobState {
    match &a.phase {
        ActivePhase::Queued => {
            let idx = s
                .active
                .iter()
                .position(|b| b.id == a.id)
                .unwrap_or_default();
            JobState::Queued {
                position: queue_position(s, idx),
                behind: blocker(s, idx).unwrap_or(a.id),
            }
        }
        ActivePhase::Running { run_id, pid, .. } => match a.mix_wait {
            Some((lock, held_by, _)) => JobState::WaitingForMix {
                run_id: *run_id,
                lock,
                held_by,
            },
            None => JobState::Running {
                run_id: *run_id,
                pid: *pid,
            },
        },
    }
}

fn emit(s: &mut State, e: JobEvent) {
    s.subscribers.retain(|tx| tx.send(e.clone()).is_ok());
}

/// A job submitted to the queue. Dropping the handle does not cancel the job.
#[derive(Clone)]
pub struct JobHandle {
    id: JobId,
    inner: Arc<Inner>,
}

impl std::fmt::Debug for JobHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("JobHandle").field(&self.id).finish()
    }
}

impl JobHandle {
    /// The job.
    pub fn id(&self) -> JobId {
        self.id
    }

    /// Its state (`None` once its record was evicted).
    pub fn state(&self) -> Option<JobState> {
        self.inner.state(self.id)
    }

    /// Cancels it: a queued job never starts; a running one is stopped (graceful request,
    /// 2 s grace, then forced). Returns at once; the record follows as
    /// [`JobEvent::Finished`].
    pub fn cancel(&self) {
        let mut s = self.inner.lock();
        self.inner.cancel_locked(&mut s, self.id, false);
    }

    /// Blocks until the job ends or `timeout` passes. Not on the UI thread.
    pub fn wait(&self, timeout: Duration) -> Option<Record> {
        self.inner.wait_finished(self.id, timeout)
    }

    /// Output produced since byte offset `since` (0 for everything retained).
    pub fn output(&self, since: u64) -> Option<Output> {
        self.inner.output(self.id, None, since)
    }

    /// One stream's output since byte offset `since` (offsets of that stream), if the
    /// request asked for [`JobRequest::separate_streams`]; `None` otherwise.
    pub fn stream_output(&self, stream: Stream, since: u64) -> Option<Output> {
        self.inner.output(self.id, Some(stream), since)
    }
}

/// A build-root reservation for a process another component spawns (see
/// [`JobQueue::reserve`]). Dropping it releases the build root (outcome
/// `Completed { exit: None }`, or `Cancelled` if it was never granted).
pub struct Reservation {
    id: JobId,
    inner: Arc<Inner>,
    done: bool,
}

impl std::fmt::Debug for Reservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Reservation").field(&self.id).finish()
    }
}

impl Reservation {
    /// The job.
    pub fn id(&self) -> JobId {
        self.id
    }

    /// Its state.
    pub fn state(&self) -> Option<JobState> {
        self.inner.state(self.id)
    }

    /// True once the build root is the holder's: start the process now.
    pub fn is_granted(&self) -> bool {
        matches!(
            self.state(),
            Some(JobState::Running { .. } | JobState::WaitingForMix { .. })
        )
    }

    /// Blocks until granted (true), or until `timeout` passes or it ended (false).
    pub fn wait_granted(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut s = self.inner.lock();
        loop {
            match s.active.iter().find(|a| a.id == self.id) {
                Some(a) if matches!(a.phase, ActivePhase::Running { .. }) => return true,
                Some(_) => {}
                None => return false,
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            s = self
                .inner
                .changed
                .wait_timeout(s, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Records the run the holder started for this reservation (so
    /// [`JobQueue::scan_audit`] knows it was requested, and the record names it), and takes
    /// its argument vector from the audit log. Marks [`Phase::JobSpawned`] (the holder just
    /// spawned it), as the queue does for its own jobs, so perf-e2e can count the run as
    /// toolchain time.
    pub fn attach_run(&self, run_id: RunId) {
        ide_perf::mark(Phase::JobSpawned);
        let argv = self
            .inner
            .sup
            .audit()
            .iter()
            .find(|r| r.run_id == run_id)
            .map(|r| r.argv.clone());
        let mut s = self.inner.lock();
        let pos = s.known_runs.binary_search(&run_id).unwrap_or_else(|e| e);
        if s.known_runs.get(pos) != Some(&run_id) {
            s.known_runs.insert(pos, run_id);
        }
        if let Some(a) = s.active.iter_mut().find(|a| a.id == self.id) {
            if let ActivePhase::Running { run_id: r, .. } = &mut a.phase {
                *r = Some(run_id);
            }
            if let Some(argv) = argv {
                a.job.argv = argv;
            }
        }
    }

    /// Tells the queue the holder's process wrote `line` to stderr, so Mix's lock message
    /// shows as [`JobState::WaitingForMix`]; optional.
    pub fn note_stderr_line(&self, line: &str) {
        let mut buf = Vec::new();
        let mut l = line.to_owned();
        l.push('\n');
        self.inner.stderr_chunk(self.id, &mut buf, l.as_bytes());
    }

    /// The holder's process ended with `exit`: records the job and frees the build root.
    /// Marks [`Phase::JobExited`] when a run was attached (the end of the toolchain span
    /// [`attach_run`](Self::attach_run) began).
    pub fn finish(mut self, exit: Option<ExitInfo>) {
        if self.attached() {
            ide_perf::mark(Phase::JobExited);
        }
        self.release(Outcome::Completed { exit });
    }

    fn attached(&self) -> bool {
        self.inner.lock().active.iter().any(|a| {
            a.id == self.id
                && matches!(
                    a.phase,
                    ActivePhase::Running {
                        run_id: Some(_),
                        ..
                    }
                )
        })
    }

    /// Withdraws the reservation (never started, or the holder gave up).
    pub fn cancel(mut self) {
        self.release(Outcome::Cancelled {
            started: true,
            exit: None,
        });
    }

    fn release(&mut self, completed: Outcome) {
        if self.done {
            return;
        }
        self.done = true;
        let mut s = self.inner.lock();
        let granted = s
            .active
            .iter()
            .find(|a| a.id == self.id)
            .is_some_and(|a| matches!(a.phase, ActivePhase::Running { .. }));
        let outcome = if granted {
            completed
        } else {
            Outcome::Cancelled {
                started: false,
                exit: None,
            }
        };
        self.inner.finish_locked(&mut s, self.id, outcome, None);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.release(Outcome::Completed { exit: None });
    }
}
