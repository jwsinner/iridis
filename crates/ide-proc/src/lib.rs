//! Owned-process supervision, PTY, process groups and Job Objects.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! An **owned process** (spec §1.3) is a process the IDE started plus all its descendants.
//! Each spawn creates one owned tree:
//!
//! - **Linux, macOS:** the root gets its own process group (pipe mode) or its own session
//!   with the PTY as controlling terminal (PTY mode). Members are processes whose process
//!   group or session ID equals the root's PID, plus their descendants by parent PID that
//!   left both with `setsid` (every BEAM port program does, through `erl_child_setup`);
//!   once seen, such a descendant stays owned after its parent exits. A watchdog process
//!   kills the trees if the IDE dies without stopping them (see
//!   [`crash_cleanup_active`]; ADRs 0210, 0211).
//! - **Windows:** the root is placed in a new Job Object before it runs any code
//!   (`CREATE_SUSPENDED`, assign, resume). The job has `KILL_ON_JOB_CLOSE`, so the tree dies
//!   with the IDE.
//!
//! `epmd` is never owned: it is never signalled or killed and never counted as a leak
//! (spec §1.3, §9.2). See `docs/adr/0011-process-supervision.md` for the mechanics.
//!
//! The API is synchronous and uses no async runtime: spawning and signalling are cheap
//! syscalls, and blocking operations ([`OwnedProcess::wait`], [`OwnedProcess::stop`],
//! reading output) are meant to run on a background thread of the caller's choosing.

mod record;
mod ring;
mod spec;
mod sys;

use std::io::{self, Read, Write};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub use record::{AuditSnapshot, ExitInfo, JobRecord, JobState, RunId, TerminatedBy};
pub use ring::{OutputRing, OutputView, Truncation};
pub use spec::{CommandSpec, EnvOp, StdioMode};

/// Default grace period between the graceful stop request and forced termination.
/// Rationale in ADR 0011: matches OTP's default worker shutdown (5000 ms) and Plug's
/// connection drainer, so a well-behaved BEAM app finishes `init:stop/0` in time, while
/// keeping a cancel in an interactive IDE bounded.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(5);

/// Default bound on waiting for the tree to disappear after forced termination.
pub const DEFAULT_KILL_WAIT: Duration = Duration::from_secs(2);

/// Default interval for repeating the graceful signal (Unix); see [`StopOptions::resend`].
pub const DEFAULT_RESEND: Duration = Duration::from_secs(1);

/// Default number of job records the audit log retains.
pub const DEFAULT_AUDIT_CAPACITY: usize = 4096;

/// Starts owned processes and keeps the audit log of every spawn attempt.
///
/// Cheap to clone; clones share the audit log. Invariant: every process this crate starts
/// is started through a `Supervisor` and appears in its audit log (ticket C-01 relies on
/// this to prove untrusted projects spawn nothing).
#[derive(Clone, Debug)]
pub struct Supervisor {
    audit: Arc<record::AuditLog>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

/// Terminal size in character cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtySize {
    /// Rows (height).
    pub rows: u16,
    /// Columns (width).
    pub cols: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        Self { rows: 24, cols: 80 }
    }
}

/// Scheduling priority of an owned tree.
///
/// Platform mapping: Linux nice 0 / 10 / 19; macOS Darwin background state for `Low` and
/// `Idle` (CPU and I/O throttled); Windows `NORMAL` / `BELOW_NORMAL` / `IDLE` priority class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Default priority.
    Normal,
    /// Background work that should yield to the user's work.
    Low,
    /// Run only when nothing else wants the CPU.
    Idle,
}

/// Whether [`OwnedProcess::restore_priority`] can succeed in this IDE process, decided
/// without changing anything.
///
/// Always true on macOS (Darwin background state) and Windows (priority classes). On Linux
/// only with `CAP_SYS_NICE` or an `RLIMIT_NICE` that reaches this process's own nice value;
/// most desktop distributions grant neither (`RLIMIT_NICE` 0), and then a lowered tree stays
/// lowered. Callers that need a reversible change (C-05's build coordination) choose their
/// strategy from this answer instead of finding out from a failed restore (ADR 0171).
pub fn priority_restorable() -> bool {
    sys::priority_restorable()
}

/// Whether owned trees are cleaned up if this IDE process dies without stopping them
/// (crash, SIGKILL, `std::process::exit`).
///
/// Windows: always true (`KILL_ON_JOB_CLOSE`). Linux and macOS: true once the first owned
/// spawn has started the crash reaper, a watchdog process that outlives the IDE just long
/// enough to stop its trees (ADR 0211), and for as long as it runs. False before the first
/// spawn, if `IRIDIS_PROC_CRASH_CLEANUP=off`, or if the reaper could not be started.
pub fn crash_cleanup_active() -> bool {
    sys::crash_cleanup_active()
}

/// The short executable names of every live process on this machine, owned or not
/// (Linux `comm`, macOS `pbi_name`, Windows image name). For a "is any `git` running?"
/// check before removing a lock a killed process left (JB-18, ADR 1124). One scan of the
/// process table: milliseconds; call it off the UI thread.
pub fn process_names() -> io::Result<Vec<String>> {
    sys::process_names()
}

/// Options for [`OwnedProcess::stop`].
#[derive(Clone, Copy, Debug)]
pub struct StopOptions {
    /// How long to wait after the graceful request before forcing. Zero skips the graceful
    /// phase entirely.
    pub grace: Duration,
    /// How long to wait for the tree to disappear after forcing.
    pub kill_wait: Duration,
    /// Unix only: repeat SIGTERM at this interval during the grace period (`None`: send it
    /// once). A signal that arrives while a program is still installing its handlers can be
    /// lost; the BEAM drops a SIGTERM received early in boot (observed with OTP 29). A
    /// repeated SIGTERM is harmless to a program already shutting down, and at worst makes
    /// it exit sooner, which is the point of the request.
    pub resend: Option<Duration>,
}

impl Default for StopOptions {
    fn default() -> Self {
        Self {
            grace: DEFAULT_GRACE,
            kill_wait: DEFAULT_KILL_WAIT,
            resend: Some(DEFAULT_RESEND),
        }
    }
}

impl StopOptions {
    /// Default options with a different grace period.
    pub fn with_grace(grace: Duration) -> Self {
        Self {
            grace,
            ..Self::default()
        }
    }
}

/// A live process in an owned tree, as reported by a leak check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    /// OS process ID.
    pub pid: u32,
    /// Short executable name.
    pub name: String,
}

/// Outcome of [`OwnedProcess::stop`].
#[derive(Clone, Debug)]
pub struct StopReport {
    /// What ended the tree.
    pub terminated_by: TerminatedBy,
    /// Whether a graceful request could be delivered at all. On Windows a GUI-launched
    /// IDE cannot send console control events to pipe-mode children; then this is false
    /// and the stop escalates at once instead of waiting out the grace period.
    pub graceful_delivered: bool,
    /// Exit of the root process, if collected.
    pub exit: Option<ExitInfo>,
    /// Owned processes still alive after `kill_wait` (should be empty; a non-empty list is
    /// a leak, e.g. a process stuck in uninterruptible sleep).
    pub remaining: Vec<ProcessInfo>,
    /// Never-owned processes (`epmd`) found in the tree and deliberately left running.
    pub spared: Vec<ProcessInfo>,
    /// Time from the call to the report.
    pub elapsed: Duration,
}

impl Supervisor {
    /// A supervisor retaining [`DEFAULT_AUDIT_CAPACITY`] job records.
    pub fn new() -> Self {
        Self::with_audit_capacity(DEFAULT_AUDIT_CAPACITY)
    }

    /// A supervisor retaining at most `capacity` job records (at least 1).
    pub fn with_audit_capacity(capacity: usize) -> Self {
        Self {
            audit: Arc::new(record::AuditLog::new(capacity)),
        }
    }

    /// Spawns `spec` as a new owned tree with piped (or null/inherited) stdio.
    pub fn spawn(&self, spec: &CommandSpec) -> io::Result<OwnedProcess> {
        let run_id = self.audit.next_run_id();
        let started = SystemTime::now();
        match sys::spawn_pipes(spec) {
            Ok(s) => {
                self.record(
                    run_id,
                    spec,
                    false,
                    Some(s.leader.pid()),
                    started,
                    JobState::Running,
                );
                Ok(OwnedProcess {
                    run_id,
                    leader: s.leader,
                    tree: s.tree,
                    audit: self.audit.clone(),
                    stdin: s.stdin,
                    stdout: s.stdout,
                    stderr: s.stderr,
                    exit: None,
                    finished: false,
                    saved_priority: None,
                })
            }
            Err(e) => {
                self.record(
                    run_id,
                    spec,
                    false,
                    None,
                    started,
                    JobState::FailedToSpawn(e.kind()),
                );
                Err(e)
            }
        }
    }

    /// Spawns `spec` attached to a new pseudo-terminal of the given size (ConPTY on
    /// Windows). The spec's stdio settings are ignored: all three streams are the terminal.
    pub fn spawn_pty(&self, spec: &CommandSpec, size: PtySize) -> io::Result<PtyProcess> {
        let run_id = self.audit.next_run_id();
        let started = SystemTime::now();
        match sys::spawn_pty(spec, size) {
            Ok((leader, tree, master)) => {
                self.record(
                    run_id,
                    spec,
                    true,
                    Some(leader.pid()),
                    started,
                    JobState::Running,
                );
                let reader = master.reader().ok();
                Ok(PtyProcess {
                    process: OwnedProcess {
                        run_id,
                        leader,
                        tree,
                        audit: self.audit.clone(),
                        stdin: None,
                        stdout: None,
                        stderr: None,
                        exit: None,
                        finished: false,
                        saved_priority: None,
                    },
                    master,
                    reader: reader.map(|inner| PtyReader { inner }),
                    program: std::path::Path::new(&spec.program)
                        .file_name()
                        .map(std::ffi::OsStr::to_os_string)
                        .unwrap_or_else(|| spec.program.clone()),
                })
            }
            Err(e) => {
                self.record(
                    run_id,
                    spec,
                    true,
                    None,
                    started,
                    JobState::FailedToSpawn(e.kind()),
                );
                Err(e)
            }
        }
    }

    /// A copy of the audit log: every retained job record, oldest first.
    pub fn audit(&self) -> AuditSnapshot {
        self.audit.snapshot()
    }

    /// Number of spawn attempts ever made through this supervisor (and its clones).
    pub fn spawn_attempts(&self) -> u64 {
        self.audit.total()
    }

    fn record(
        &self,
        run_id: RunId,
        spec: &CommandSpec,
        pty: bool,
        pid: Option<u32>,
        started: SystemTime,
        state: JobState,
    ) {
        let mut argv = Vec::with_capacity(spec.args.len() + 1);
        argv.push(spec.program.clone());
        argv.extend(spec.args.iter().cloned());
        self.audit.push(JobRecord {
            run_id,
            argv,
            cwd: spec.cwd.clone(),
            env_names: spec.env_names(),
            env_cleared: spec.env_clear,
            pty,
            pid,
            started,
            state,
        });
    }
}

/// An owned process tree started in pipe mode (or the process side of a [`PtyProcess`]).
///
/// Invariants:
/// - Dropping an `OwnedProcess` that has not finished force-kills its whole tree (sparing
///   `epmd`) and records [`TerminatedBy::Forced`]. Owned processes never outlive their
///   handle, on any OS.
/// - The job record is updated exactly once, when the end of the job is observed.
pub struct OwnedProcess {
    run_id: RunId,
    leader: sys::Leader,
    tree: sys::Tree,
    audit: Arc<record::AuditLog>,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    exit: Option<ExitInfo>,
    finished: bool,
    saved_priority: Option<sys::RawPriority>,
}

impl std::fmt::Debug for OwnedProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedProcess")
            .field("run_id", &self.run_id)
            .field("pid", &self.leader.pid())
            .field("exit", &self.exit)
            .finish_non_exhaustive()
    }
}

impl OwnedProcess {
    /// The run ID of this job.
    pub fn run_id(&self) -> RunId {
        self.run_id
    }

    /// OS process ID of the root process.
    pub fn pid(&self) -> u32 {
        self.leader.pid()
    }

    /// Takes the root's stdin pipe (if [`StdioMode::Piped`]). Dropping it closes stdin.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// Takes the root's stdout pipe (if [`StdioMode::Piped`]).
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    /// Takes the root's stderr pipe (if [`StdioMode::Piped`]).
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    /// Exit of the root process if it has exited (non-blocking). Does not finish the job:
    /// descendants may still run; use [`OwnedProcess::stop`] to end the whole tree.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitInfo>> {
        self.poll_leader()
    }

    /// Blocks until the root process exits. If no other owned process remains, the job is
    /// recorded as [`TerminatedBy::Exited`].
    pub fn wait(&mut self) -> io::Result<ExitInfo> {
        let exit = match self.exit {
            Some(e) => e,
            None => {
                let e = self.leader.wait()?;
                self.exit = Some(e);
                e
            }
        };
        if !self.finished && !self.tree.refresh()?.iter().any(sys::Member::owned) {
            self.finish(TerminatedBy::Exited);
        }
        Ok(exit)
    }

    /// Waits up to `timeout` for the root process to exit.
    pub fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitInfo>> {
        let deadline = Instant::now() + timeout;
        let mut backoff = Backoff::new();
        loop {
            if let Some(e) = self.poll_leader()? {
                return Ok(Some(e));
            }
            if !backoff.sleep_until(deadline) {
                return Ok(None);
            }
        }
    }

    /// Leak check: live processes in this owned tree, excluding never-owned ones (`epmd`).
    /// Empty once the tree has fully exited.
    ///
    /// On Unix this includes descendants that left the tree's process group and session
    /// with `setsid` (BEAM port programs) while they still descend from it, and those
    /// remembered by an earlier [`OwnedProcess::refresh_processes`], `stop` or priority
    /// change. Use `refresh_processes` for periodic checks: a descendant whose parent
    /// exits between two checks is otherwise lost to this one.
    pub fn live_processes(&self) -> io::Result<Vec<ProcessInfo>> {
        Ok(self
            .tree
            .members()?
            .into_iter()
            .filter(sys::Member::owned)
            .map(info)
            .collect())
    }

    /// Leak check like [`OwnedProcess::live_processes`] that also remembers every owned
    /// process it finds, so that a `setsid` descendant (a BEAM port program) stays owned,
    /// stopped and leak-checked once its parent exits and it is re-parented. Same cost as
    /// `live_processes` (one process-table scan), plus one pidfd per newly found descendant
    /// on Linux. Windows: the same as `live_processes`.
    pub fn refresh_processes(&mut self) -> io::Result<Vec<ProcessInfo>> {
        Ok(self
            .tree
            .refresh()?
            .into_iter()
            .filter(sys::Member::owned)
            .map(info)
            .collect())
    }

    /// Never-owned processes (`epmd`) currently inside this tree's group/session/job.
    pub fn never_owned_processes(&self) -> io::Result<Vec<ProcessInfo>> {
        Ok(self
            .tree
            .members()?
            .into_iter()
            .filter(|m| m.never_owned)
            .map(info)
            .collect())
    }

    /// Lowers the priority of every process currently in the tree (descendants started
    /// later inherit it on all three OSes). The original priority is saved for
    /// [`OwnedProcess::restore_priority`]. On Linux every thread of each process is set
    /// (nice is per thread there).
    ///
    /// On Unix this also covers descendants that left the tree's process group and session
    /// with `setsid` (never-owned `epmd` excepted): the BEAM starts every port program that
    /// way through `erl_child_setup`, so Expert's engine node, a Phoenix app's watchers and
    /// `mix` subprocesses of a VM would otherwise keep their priority. They are owned like
    /// the rest of the tree (spec §1.3: port programs of an owned VM are owned; ADR 0210).
    pub fn lower_priority(&mut self, to: Priority) -> io::Result<()> {
        if self.saved_priority.is_none() {
            self.saved_priority = Some(self.tree.raw_priority()?);
        }
        let targets = self.tree.priority_targets()?;
        self.tree.set_raw_priority(&targets, sys::raw_for(to))
    }

    /// Restores the priority saved by the first [`OwnedProcess::lower_priority`] call.
    ///
    /// On Linux, raising priority back needs `CAP_SYS_NICE` or an `RLIMIT_NICE` allowing it;
    /// most desktop distributions grant neither, and then this returns
    /// [`io::ErrorKind::PermissionDenied`] and the tree stays lowered (ADR 0011). macOS and
    /// Windows always allow it.
    pub fn restore_priority(&mut self) -> io::Result<()> {
        let Some(saved) = self.saved_priority else {
            return Ok(());
        };
        let targets = self.tree.priority_targets()?;
        self.tree.set_raw_priority(&targets, saved)?;
        self.saved_priority = None;
        Ok(())
    }

    /// Current priority of the root process, as the OS reports it.
    pub fn priority(&self) -> io::Result<Priority> {
        Ok(sys::classify(self.tree.raw_priority()?))
    }

    /// Pipe-mode interrupt: SIGINT to the root's process group on Unix; CTRL_BREAK_EVENT to
    /// its process group on Windows (Windows cannot target CTRL_C at a group, and requires
    /// the IDE to share the child's console). For PTY sessions use [`PtyProcess::interrupt`].
    pub fn interrupt(&self) -> io::Result<()> {
        self.tree.interrupt()
    }

    /// Stops the whole owned tree: a graceful request, a bounded wait of `opts.grace`, then
    /// forced termination and a bounded wait of `opts.kill_wait`. `epmd` is spared.
    /// Blocks for at most `grace + kill_wait` (plus scheduling slack).
    pub fn stop(&mut self, opts: StopOptions) -> io::Result<StopReport> {
        let t0 = Instant::now();
        self.poll_leader()?;
        // Remembers the setsid descendants now, while they still descend from the tree: a
        // port program that ignores its stdin closing is re-parented once its BEAM exits.
        let members = self.tree.refresh()?;
        let owned_left = members.iter().any(sys::Member::owned);
        let mut graceful_delivered = false;
        let terminated_by = if !owned_left && self.exit.is_some() {
            TerminatedBy::Exited
        } else {
            let mut remaining = members;
            if !opts.grace.is_zero() {
                graceful_delivered = self.tree.graceful(&remaining);
                if graceful_delivered {
                    let deadline = Instant::now() + opts.grace;
                    loop {
                        let until = opts
                            .resend
                            .map_or(deadline, |d| deadline.min(Instant::now() + d));
                        remaining = self.wait_empty(until)?;
                        let done = self.exit.is_some() && !remaining.iter().any(sys::Member::owned);
                        if done || Instant::now() >= deadline {
                            break;
                        }
                        self.tree.resend_graceful(&remaining);
                    }
                }
            }
            if self.exit.is_some() && !remaining.iter().any(sys::Member::owned) {
                TerminatedBy::Graceful
            } else {
                let deadline = Instant::now() + opts.kill_wait;
                let mut backoff = Backoff::new();
                // Repeat: processes forked between listing and killing are caught next round.
                loop {
                    self.tree.force(
                        &remaining,
                        deadline.saturating_duration_since(Instant::now()),
                    )?;
                    self.poll_leader()?;
                    remaining = self.tree.refresh()?;
                    let done = self.exit.is_some() && forced_done(&remaining);
                    if done || !backoff.sleep_until(deadline) {
                        break;
                    }
                }
                TerminatedBy::Forced
            }
        };
        let members = self.tree.refresh()?;
        // Console hosts (Windows) are neither: they exit with their last client.
        let (spared, remaining): (Vec<_>, Vec<_>) = members
            .into_iter()
            .filter(|m| m.never_owned || m.owned())
            .partition(|m| m.never_owned);
        self.tree.release(!spared.is_empty());
        self.finish(terminated_by);
        Ok(StopReport {
            terminated_by,
            graceful_delivered,
            exit: self.exit,
            remaining: remaining.into_iter().map(info).collect(),
            spared: spared.into_iter().map(info).collect(),
            elapsed: t0.elapsed(),
        })
    }

    fn poll_leader(&mut self) -> io::Result<Option<ExitInfo>> {
        if self.exit.is_none() {
            self.exit = self.leader.try_wait()?;
        }
        Ok(self.exit)
    }

    /// Waits until no owned process remains or `deadline` passes; returns the last listing.
    /// Returns early when only escaped members are left and they have not been asked to
    /// exit yet (Unix), so the caller can ask them at once.
    fn wait_empty(&mut self, deadline: Instant) -> io::Result<Vec<sys::Member>> {
        let mut backoff = Backoff::new();
        loop {
            // While the root is alive the tree cannot be empty: skip the process-table scan.
            if self.poll_leader()?.is_some() {
                let m = self.tree.refresh()?;
                if !m.iter().any(sys::Member::owned) || self.tree.escaped_pending(&m) {
                    return Ok(m);
                }
                if !backoff.sleep_until(deadline) {
                    return Ok(m);
                }
            } else if !backoff.sleep_until(deadline) {
                return self.tree.refresh();
            }
        }
    }

    fn finish(&mut self, terminated_by: TerminatedBy) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.tree.finished();
        let exit = self.exit;
        self.audit.update(self.run_id, |r| {
            r.state = JobState::Finished {
                stopped: SystemTime::now(),
                exit,
                terminated_by,
            };
        });
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        self.kill_on_drop();
    }
}

impl OwnedProcess {
    /// Drop semantics: an unfinished tree is force-killed (sparing `epmd`). Idempotent.
    fn kill_on_drop(&mut self) {
        if self.finished {
            return;
        }
        let _ = self.poll_leader();
        let members = self.tree.refresh().unwrap_or_default();
        let spared = members.iter().any(|m| m.never_owned);
        if members.iter().any(sys::Member::owned) || self.exit.is_none() {
            // Wait for the kill (Windows) and reap the root briefly so it does not linger as
            // a zombie (Unix); never block long.
            let deadline = Instant::now() + Duration::from_millis(100);
            let _ = self.tree.force(&members, Duration::from_millis(100));
            let mut backoff = Backoff::new();
            while self.poll_leader().ok().flatten().is_none() && backoff.sleep_until(deadline) {}
            self.tree.release(spared);
            self.finish(TerminatedBy::Forced);
        } else {
            self.tree.release(spared);
            self.finish(TerminatedBy::Exited);
        }
    }
}

/// An owned tree whose root runs in a pseudo-terminal.
///
/// Invariants: there is one output reader per PTY (taken with
/// [`PtyProcess::take_reader`]); any number of writers. Dropping the `PtyProcess` kills the
/// tree like dropping an [`OwnedProcess`], then closes the terminal.
pub struct PtyProcess {
    process: OwnedProcess,
    master: sys::PtyMaster,
    reader: Option<PtyReader>,
    /// The started program's file name (`sh` for `/bin/sh`): a root that runs another
    /// program has `exec`ed it.
    program: std::ffi::OsString,
}

impl std::fmt::Debug for PtyProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtyProcess")
            .field("process", &self.process)
            .finish_non_exhaustive()
    }
}

/// Terminal output (everything the session writes). `Ok(0)` means the terminal closed.
pub struct PtyReader {
    inner: sys::PtyRead,
}

impl Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

/// Terminal input (keystrokes, pasted text).
pub struct PtyWriter {
    inner: sys::PtyWrite,
}

impl Write for PtyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl PtyProcess {
    /// The process side: PID, waiting, leak checks, priority.
    pub fn process(&self) -> &OwnedProcess {
        &self.process
    }

    /// Mutable process side.
    pub fn process_mut(&mut self) -> &mut OwnedProcess {
        &mut self.process
    }

    /// Takes the output reader. Returns `None` after the first call. Read it on a
    /// dedicated thread; on Windows an undrained ConPTY output pipe can stall the session.
    pub fn take_reader(&mut self) -> Option<PtyReader> {
        self.reader.take()
    }

    /// A new input writer.
    pub fn writer(&self) -> io::Result<PtyWriter> {
        Ok(PtyWriter {
            inner: self.master.writer()?,
        })
    }

    /// Resizes the terminal; the foreground program receives SIGWINCH (Unix) or a console
    /// buffer-size event (Windows).
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        sys::pty_resize(&self.master, &self.process.tree, size)
    }

    /// Whether the session runs a program other than its root, so stopping it would end
    /// that program too (leaving the folder asks first; ADRs 1230, 1251). Unix: the
    /// terminal's foreground process group is not the root's (a shell with job control
    /// runs a command in its own group; one `tcgetpgrp`), or the tree holds a live process
    /// besides the root (a background job `cmd &`, a command of a shell without job
    /// control), or the root no longer runs the program it started (`exec cmd`); the tree
    /// is one process-table scan. Windows: the job holds a process besides the root and
    /// console hosts (one job query). A false "yes" costs a question; a false "no" ends
    /// the user's work without one, so anything else running counts.
    pub fn runs_a_command(&self) -> io::Result<bool> {
        sys::pty_runs_a_command(
            &self.master,
            &self.process.tree,
            self.process.pid(),
            &self.program,
        )
    }

    /// Sends Ctrl+C: writes ETX (0x03) as typed input. The terminal turns it into SIGINT
    /// for the foreground job (Unix line discipline) or CTRL_C_EVENT (ConPTY); a program in
    /// raw mode receives the byte itself, exactly as in a real terminal.
    pub fn interrupt(&self) -> io::Result<()> {
        self.master.write_all(&[0x03])
    }

    /// Stops the session's whole tree; see [`OwnedProcess::stop`]. On Unix the graceful
    /// request is SIGHUP + SIGTERM; on Windows the pseudoconsole is closed, which sends
    /// CTRL_CLOSE_EVENT to every attached process.
    pub fn stop(&mut self, opts: StopOptions) -> io::Result<StopReport> {
        let report = self.process.stop(opts);
        sys::pty_close(&mut self.master, &mut self.process.tree);
        report
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        // Kill first: on older Windows builds closing a pseudoconsole waits for its clients.
        self.process.kill_on_drop();
        sys::pty_close(&mut self.master, &mut self.process.tree);
    }
}

/// After a forced stop: everything that was killed has exited. That includes console hosts
/// (Windows), which die with the job, except when epmd is in the tree: then they are left
/// running (epmd may be a client) and exit by themselves.
fn forced_done(members: &[sys::Member]) -> bool {
    let epmd = members.iter().any(|m| m.never_owned);
    members
        .iter()
        .all(|m| m.never_owned || (epmd && m.console_host))
}

fn info(m: sys::Member) -> ProcessInfo {
    ProcessInfo {
        pid: m.pid,
        name: m.name,
    }
}

/// Exponential polling backoff: 1 ms doubling to 32 ms. Fast exits are noticed within a
/// millisecond or two; long waits cost at most ~30 wake-ups per second.
struct Backoff {
    delay: Duration,
}

impl Backoff {
    fn new() -> Self {
        Self {
            delay: Duration::from_millis(1),
        }
    }

    /// Sleeps for the next interval, capped at `deadline`. Returns false (without sleeping)
    /// if the deadline has passed.
    fn sleep_until(&mut self, deadline: Instant) -> bool {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(self.delay.min(deadline - now));
        self.delay = (self.delay * 2).min(Duration::from_millis(32));
        true
    }
}

/// The soft open-file limit Iridis asks for at start (ZED-23, ADR 1150): macOS's `OPEN_MAX`.
/// Enough for watchers, language servers, terminals and git at once; not the hard limit,
/// which children inherit too (the BEAM sizes its descriptor tables by it).
pub const OPEN_FILES_WANTED: u64 = 10_240;

/// Raises this process's soft open-file limit (`RLIMIT_NOFILE`) to [`OPEN_FILES_WANTED`],
/// or the hard limit if that is lower. A GUI launch on macOS starts at 256 and most Linux
/// sessions at 1,024. Never lowers it and never touches the hard limit. Returns the soft
/// limit before and after, or `None` if it could not be read (or on Windows, where the C
/// runtime's limit does not apply to handles).
pub fn raise_open_file_limit() -> Option<(u64, u64)> {
    sys::raise_open_file_limit(OPEN_FILES_WANTED)
}

/// Compiles the README examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
