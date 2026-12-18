//! Test runs through the C-05 job queue (ticket D-02, spec MX-05, TE-02; ADRs 0170, 0253).
//!
//! [`TestJob::start`] reserves the project's test build root ([`JobQueue::reserve`] with
//! [`JobKind::Test`]) and starts `mix test` only once the reservation is granted, so a test
//! run never overlaps another IDE job writing the same build root (a user test run, a stale
//! run, a test-env compile); queued and "waiting for Mix" states are the queue's
//! ([`TestJob::state`], or `JobQueue::subscribe`). Once running, the job attaches the run to
//! the reservation (the job record names the real command and run ID), forwards stderr lines
//! for Mix-lock detection, and finishes the reservation with the exit status.
//!
//! Cancelling a queued job withdraws the reservation: it ends [`Outcome::Cancelled`] without
//! starting anything. Cancelling a running job cancels the run. Neither is ever a pass.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ide_mix::jobs::{
    JobId, JobKind, JobQueue, JobRequest, JobState, Origin, Reservation, SubmitError,
};
use ide_mix::{Toolchain, TrustedProject};

use crate::model::{Outcome, RunRequest, TestRun};
use crate::runner::{ExUnitRunner, Run, RunEvent, RunOptions, StartError, Stream};

/// What a [`TestJob`] reports.
#[derive(Debug)]
pub enum TestJobEvent {
    /// The queue granted the build root and `mix test` was spawned.
    Started,
    /// An event of the run (output, test events, lost events). [`RunEvent::Finished`] is
    /// not forwarded here: see [`TestJobEvent::Finished`].
    Run(RunEvent),
    /// The run could not start after the reservation was granted (the reservation is
    /// released).
    StartFailed(StartError),
    /// The job is over. Returned exactly once, last. A job cancelled while queued ends
    /// [`Outcome::Cancelled`] with no run.
    Finished(Outcome),
}

/// Options for the queue side of a [`TestJob`].
#[derive(Clone, Debug, Default)]
pub struct JobOptions {
    /// The umbrella application the run is scoped to (recorded).
    pub app: Option<String>,
    /// The caller's source version (e.g. the document store's save generation; recorded).
    pub source_version: Option<u64>,
    /// The project's build path when it is not `_build` (the probe's `build_path`).
    pub build_path: Option<std::path::PathBuf>,
}

/// Cancels a [`TestJob`] from any thread.
#[derive(Clone, Debug)]
pub struct JobCanceller(Arc<AtomicBool>);

impl JobCanceller {
    /// Requests the cancel: withdraws a queued job, stops a running one. Idempotent.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

struct Pending {
    runner: ExUnitRunner,
    toolchain: Toolchain,
    request: RunRequest,
    opts: RunOptions,
}

enum Phase {
    Queued(Box<Pending>),
    Running(Box<Run>),
    Done,
}

/// One test run through the queue. Drive it with [`TestJob::next_event`] on one thread.
/// Dropping an unfinished job cancels it (the reservation is released either way).
pub struct TestJob {
    id: JobId,
    reservation: Option<Reservation>,
    phase: Phase,
    cancel: Arc<AtomicBool>,
    cancel_sent: bool,
    stderr_line: Vec<u8>,
    request: RunRequest,
    finished: Option<Box<Run>>,
}

impl std::fmt::Debug for TestJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestJob")
            .field("id", &self.id)
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

impl TestJob {
    /// Reserves the test build root of the Mix project at `project_root` (an umbrella's root
    /// for its apps: they share `_build`) and returns at once; the run starts when the
    /// reservation is granted. `project` and `toolchain` must be trusted for `request.cwd`
    /// (spec §9.2): otherwise [`SubmitError::Untrusted`] and nothing is queued.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        queue: &JobQueue,
        runner: &ExUnitRunner,
        project: &TrustedProject,
        toolchain: &Toolchain,
        project_root: &std::path::Path,
        request: RunRequest,
        opts: RunOptions,
        job: JobOptions,
    ) -> Result<TestJob, SubmitError> {
        let mut req = JobRequest::new(JobKind::Test, project_root)
            .cwd(&request.cwd)
            .args(&request.args)
            .mix_env("test")
            .origin(Origin::User);
        if let Some(a) = &job.app {
            req = req.app(a.clone());
        }
        if let Some(v) = job.source_version {
            req = req.source_version(v);
        }
        if let Some(b) = &job.build_path {
            req = req.build_path(b.clone());
        }
        for (k, v) in &opts.env {
            req = req.env(k, v);
        }
        let reservation = queue.reserve(project, toolchain, req)?;
        Ok(TestJob {
            id: reservation.id(),
            reservation: Some(reservation),
            phase: Phase::Queued(Box::new(Pending {
                runner: runner.clone(),
                toolchain: toolchain.clone(),
                request: request.clone(),
                opts,
            })),
            cancel: Arc::new(AtomicBool::new(false)),
            cancel_sent: false,
            stderr_line: Vec::new(),
            request,
            finished: None,
        })
    }

    /// The queue's job ID (match it with `JobQueue::subscribe` events and `jobs()` rows).
    pub fn id(&self) -> JobId {
        self.id
    }

    /// What it runs.
    pub fn request(&self) -> &RunRequest {
        &self.request
    }

    /// The queue state (queued with position, running, waiting for Mix, finished).
    pub fn state(&self) -> Option<JobState> {
        self.reservation.as_ref().and_then(Reservation::state)
    }

    /// A handle that cancels this job from another thread.
    pub fn canceller(&self) -> JobCanceller {
        JobCanceller(self.cancel.clone())
    }

    /// Cancels (see [`JobCanceller::cancel`]).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// The run, once started; kept after the end (its console feeds the cockpit).
    pub fn run(&self) -> Option<&Run> {
        match &self.phase {
            Phase::Running(r) => Some(r),
            _ => self.finished.as_deref(),
        }
    }

    /// The run's model: live while running, final after [`TestJobEvent::Finished`] (`None`
    /// if the run never started).
    pub fn model(&self) -> Option<&TestRun> {
        match &self.phase {
            Phase::Running(r) => Some(r.model()),
            _ => self.finished.as_deref().map(Run::model),
        }
    }

    /// Whether [`TestJobEvent::Finished`] has been returned.
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Done)
    }

    /// The next event, waiting up to `timeout`; `None` on timeout (still queued, or nothing
    /// new) or after the end.
    pub fn next_event(&mut self, timeout: Duration) -> Option<TestJobEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            match &mut self.phase {
                Phase::Done => return None,
                Phase::Queued(_) => {
                    if self.cancel.load(Ordering::Acquire) {
                        if let Some(r) = self.reservation.take() {
                            r.cancel();
                        }
                        self.phase = Phase::Done;
                        return Some(TestJobEvent::Finished(Outcome::Cancelled));
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    let slice = left.min(Duration::from_millis(25));
                    let granted = self
                        .reservation
                        .as_ref()
                        .is_some_and(|r| r.wait_granted(slice));
                    if !granted {
                        // Ended without a grant (revoked, or the queue dropped it)?
                        if matches!(self.state(), Some(JobState::Finished(_)) | None) {
                            self.reservation = None;
                            self.phase = Phase::Done;
                            return Some(TestJobEvent::Finished(Outcome::Cancelled));
                        }
                        if Instant::now() >= deadline {
                            return None;
                        }
                        continue;
                    }
                    let Phase::Queued(p) = std::mem::replace(&mut self.phase, Phase::Done) else {
                        unreachable!()
                    };
                    return match p.runner.start(&p.toolchain, p.request, &p.opts) {
                        Ok(run) => {
                            if let Some(r) = &self.reservation {
                                r.attach_run(run.process_run_id());
                            }
                            self.phase = Phase::Running(Box::new(run));
                            Some(TestJobEvent::Started)
                        }
                        Err(e) => {
                            if let Some(r) = self.reservation.take() {
                                r.finish(None);
                            }
                            self.phase = Phase::Done;
                            Some(TestJobEvent::StartFailed(e))
                        }
                    };
                }
                Phase::Running(run) => {
                    if !self.cancel_sent && self.cancel.load(Ordering::Acquire) {
                        self.cancel_sent = true;
                        run.cancel();
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    // Poll in slices so a cancel from another thread is noticed promptly.
                    let ev = run.next_event(left.min(Duration::from_millis(50)));
                    match ev {
                        Some(RunEvent::Finished(outcome)) => {
                            let exit = run.model().exit;
                            if let Some(r) = self.reservation.take() {
                                r.finish(exit);
                            }
                            let Phase::Running(run) =
                                std::mem::replace(&mut self.phase, Phase::Done)
                            else {
                                unreachable!()
                            };
                            self.finished = Some(run);
                            return Some(TestJobEvent::Finished(outcome));
                        }
                        Some(e) => {
                            if let RunEvent::Output {
                                stream: Stream::Stderr,
                                bytes,
                            } = &e
                            {
                                self.forward_stderr(bytes);
                            }
                            return Some(TestJobEvent::Run(e));
                        }
                        None => {
                            if Instant::now() >= deadline {
                                return None;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Runs to the end on this thread, calling `each` for every event; returns the outcome.
    pub fn wait_with(&mut self, mut each: impl FnMut(&TestJobEvent)) -> Outcome {
        loop {
            if let Some(e) = self.next_event(Duration::from_secs(3600)) {
                each(&e);
                match e {
                    TestJobEvent::Finished(o) => return o,
                    TestJobEvent::StartFailed(_) => return Outcome::StartupFailed,
                    _ => {}
                }
            }
            if self.is_finished() {
                return Outcome::Cancelled;
            }
        }
    }

    /// Splits stderr into lines for the queue's Mix-lock detection.
    fn forward_stderr(&mut self, bytes: &[u8]) {
        let Some(r) = &self.reservation else {
            return;
        };
        for &b in bytes {
            if b == b'\n' {
                let line = String::from_utf8_lossy(&self.stderr_line);
                r.note_stderr_line(line.trim_end_matches('\r'));
                self.stderr_line.clear();
            } else if self.stderr_line.len() < 4096 {
                self.stderr_line.push(b);
            }
        }
    }
}

impl Drop for TestJob {
    fn drop(&mut self) {
        if let Phase::Running(run) = &self.phase {
            run.cancel();
        }
        // The reservation releases itself on drop.
    }
}
