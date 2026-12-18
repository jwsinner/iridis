//! One thread per test job: drives [`TestJob::next_event`] and folds what it returns into
//! the [`Shared`] state, a burst per lock (ADR 0270).
//!
//! The thread blocks in `next_event` without the lock. When an event arrives it takes the
//! lock, folds it and every event already waiting (at most [`BURST`], zero timeout), then
//! releases the lock and wakes the UI thread once (a bounded(1) channel, so a busy UI is
//! woken once however many bursts pass). The UI draws at most once per frame, whatever the
//! event rate: streaming 5,000 results costs the UI a few frames' row reads, not 10,000
//! updates. Between events the thread serves [`ViewRequest`]s (a failure view of a test of
//! the running job). When the job ends it is parked in its [`RunEntry`] so failure views
//! of that run can still read the model and console.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ide_exunit::{Event, RunEvent, RunSeq, TestJob, TestJobEvent, TestState};
use ide_mix::jobs::JobId;

use super::shared::{BURST, RunPhase, Shared, SharedRef, ViewRequest, lock};

/// How long one wait for an event lasts before requests are served again.
const SLICE: Duration = Duration::from_millis(30);

/// Starts the driver thread of `job` (registered as run `id` / catalog run `seq`).
pub fn spawn(
    mut job: TestJob,
    id: JobId,
    seq: RunSeq,
    shared: SharedRef,
    requests: Receiver<ViewRequest>,
    wake: async_channel::Sender<()>,
) {
    let spawned = std::thread::Builder::new()
        .name("iridis-test-run".into())
        .spawn(move || {
            run(&mut job, id, seq, &shared, &requests, &wake);
            // Park the finished job (model + console) for the cockpit.
            let mut s = lock(&shared);
            if let Some(r) = s.run_mut(id) {
                r.requests = None;
                r.job = Some(job);
            }
            s.trim_jobs();
            s.generation += 1;
            drop(s);
            let _ = wake.try_send(());
        });
    if let Err(e) = spawned {
        log::warn!("could not start a test run thread: {e}");
    }
}

fn run(
    job: &mut TestJob,
    id: JobId,
    seq: RunSeq,
    shared: &SharedRef,
    requests: &Receiver<ViewRequest>,
    wake: &async_channel::Sender<()>,
) {
    loop {
        while let Ok(req) = requests.try_recv() {
            req(job);
        }
        let Some(first) = job.next_event(SLICE) else {
            if job.is_finished() {
                return;
            }
            continue;
        };
        let now = Instant::now();
        let mut s = lock(shared);
        let mut over = fold(&mut s, job, id, seq, first, now);
        let mut n = 1;
        while !over && n < BURST {
            match job.next_event(Duration::ZERO) {
                Some(ev) => {
                    over = fold(&mut s, job, id, seq, ev, now);
                    n += 1;
                }
                None => break,
            }
        }
        s.touched(now);
        drop(s);
        let _ = wake.try_send(());
        if over {
            return;
        }
    }
}

/// Folds one event; returns whether the job is over.
fn fold(
    s: &mut Shared,
    job: &TestJob,
    id: JobId,
    seq: RunSeq,
    ev: TestJobEvent,
    now: Instant,
) -> bool {
    match ev {
        TestJobEvent::Started => {
            if let Some(r) = s.run_mut(id) {
                r.started = Some(now);
                if matches!(r.phase, RunPhase::Queued { .. }) {
                    r.phase = RunPhase::Running;
                }
            }
            false
        }
        TestJobEvent::Run(RunEvent::Output { bytes, .. }) => {
            if let Some(r) = s.run_mut(id) {
                r.output.push(&bytes);
            }
            false
        }
        TestJobEvent::Run(RunEvent::Test { event, .. }) => {
            if let Some(model) = job.model() {
                s.catalog.apply(seq, model, &event);
            }
            if let Some(r) = s.run_mut(id) {
                match &*event {
                    Event::TestFinished(t) => match t.state {
                        TestState::Passed => r.counts.passed += 1,
                        TestState::Failed | TestState::Invalid(_) => r.counts.failed += 1,
                        TestState::Excluded(_) => r.counts.excluded += 1,
                        _ => r.counts.skipped += 1,
                    },
                    Event::ModuleStarted(m) => r.counts.announced += m.test_count,
                    Event::SuiteStarted(info) => {
                        r.seed.get_or_insert(info.seed);
                    }
                    _ => {}
                }
            }
            false
        }
        TestJobEvent::Run(RunEvent::Lost(n)) => {
            if let Some(r) = s.run_mut(id) {
                r.lost += n;
            }
            false
        }
        TestJobEvent::Run(RunEvent::Finished(_)) => false,
        TestJobEvent::StartFailed(e) => {
            if let Some(r) = s.run_mut(id) {
                r.phase = RunPhase::StartFailed(e.to_string());
                r.ended = Some(now);
            }
            s.ended_undrawn = Some((seq, s.catalog.run(seq).reason));
            true
        }
        TestJobEvent::Finished(outcome) => {
            if let Some(model) = job.model() {
                s.catalog.finish_run(seq, model);
            }
            if let Some(r) = s.run_mut(id) {
                r.phase = RunPhase::Finished(outcome);
                r.ended = Some(now);
            }
            s.ended_undrawn = Some((seq, s.catalog.run(seq).reason));
            true
        }
    }
}
