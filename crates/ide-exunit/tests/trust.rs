//! Spec §9.2 / G9 (ADR 0131): test runs and the formatter compile need a trusted
//! toolchain. Runs without Elixir: every refusal happens before anything is spawned.

use std::path::Path;

use ide_exunit::{ExUnitRunner, FormatterCache, PrepareError, RunOptions, RunRequest, StartError};
use ide_mix::toolchain::{Request, resolve};
use ide_mix::{HostEnv, TrustStore};
use ide_proc::Supervisor;

fn scratch(tag: &str) -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exunit-trust-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(d.join("project")).unwrap();
    d
}

#[test]
fn untrusted_and_no_project_toolchains_start_no_test_run() {
    let dir = scratch("start");
    let project = dir.join("project");
    let sup = Supervisor::new();
    let runner = ExUnitRunner::new(sup.clone(), FormatterCache::new(dir.join("cache")));
    let empty = HostEnv::from_vars([("PATH", dir.join("no-bin").into_os_string())]);

    let mut untrusted = Request::untrusted(&project);
    untrusted.env = empty.clone();
    let mut no_project = Request::no_project();
    no_project.env = empty.clone();
    for req in [untrusted, no_project] {
        let tc = resolve(&sup, &req);
        let r = runner.start(
            &tc,
            RunRequest::new(&project, Vec::<String>::new()),
            &RunOptions::default(),
        );
        assert!(matches!(r, Err(StartError::Untrusted)), "{:?}", r.err());
    }

    // A token for another folder does not cover this one.
    let other = dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let token = TrustStore::in_memory().trust(&other, None).unwrap();
    let mut req = Request::trusted(&token);
    req.env = empty;
    let tc = resolve(&sup, &req);
    let r = runner.start(
        &tc,
        RunRequest::new(&project, Vec::<String>::new()),
        &RunOptions::default(),
    );
    assert!(matches!(r, Err(StartError::Untrusted)), "{:?}", r.err());

    assert_eq!(sup.spawn_attempts(), 0, "{:?}", sup.audit().records());
}

#[test]
fn revoked_trust_starts_nothing() {
    let dir = scratch("revoked");
    let project = dir.join("project");
    let sup = Supervisor::new();
    let runner = ExUnitRunner::new(sup.clone(), FormatterCache::new(dir.join("cache")));
    let mut store = TrustStore::in_memory();
    let token = store.trust(&project, None).unwrap();
    let mut req = Request::trusted(&token);
    req.env = HostEnv::from_vars([("PATH", dir.join("no-bin").into_os_string())]);
    let tc = resolve(&sup, &req);
    assert!(tc.trusted_for(&project).is_some());
    store.revoke(&project).unwrap().expect("was trusted");
    assert!(tc.trusted_for(&project).is_none());
    let r = runner.start(
        &tc,
        RunRequest::new(&project, Vec::<String>::new()),
        &RunOptions::default(),
    );
    assert!(matches!(r, Err(StartError::Untrusted)), "{:?}", r.err());
    // The formatter compile is refused too.
    let p = runner.prepare(&tc);
    assert!(matches!(p, Err(PrepareError::Untrusted)), "{p:?}");
    assert_eq!(sup.spawn_attempts(), 0, "{:?}", sup.audit().records());
}

#[test]
fn queued_test_jobs_need_live_trust() {
    use ide_exunit::{JobOptions, TestJob};
    use ide_mix::jobs::{JobQueue, SubmitError};
    let dir = scratch("job");
    let project = dir.join("project");
    let sup = Supervisor::new();
    let runner = ExUnitRunner::new(sup.clone(), FormatterCache::new(dir.join("cache")));
    let queue = JobQueue::new(sup.clone());
    let mut store = TrustStore::in_memory();
    let token = store.trust(&project, None).unwrap();
    let mut req = Request::trusted(&token);
    req.env = HostEnv::from_vars([("PATH", dir.join("no-bin").into_os_string())]);
    let tc = resolve(&sup, &req);
    store.revoke(&project).unwrap().expect("was trusted");
    let r = TestJob::start(
        &queue,
        &runner,
        &token,
        &tc,
        &project,
        RunRequest::new(&project, Vec::<String>::new()),
        RunOptions::default(),
        JobOptions::default(),
    );
    assert!(matches!(r, Err(SubmitError::Untrusted)), "{r:?}");
    assert!(queue.jobs().is_empty(), "nothing queued");
    assert_eq!(sup.spawn_attempts(), 0, "{:?}", sup.audit().records());
}

#[test]
fn stale_runs_never_start_untrusted() {
    use ide_exunit::{JobOptions, StaleContext, StaleDecision, StaleRunner, StaleSettings};
    use ide_mix::jobs::JobQueue;
    use std::time::{Duration, Instant};
    let dir = scratch("stale");
    let project = dir.join("project");
    let sup = Supervisor::new();
    let runner = ExUnitRunner::new(sup.clone(), FormatterCache::new(dir.join("cache")));
    let queue = JobQueue::new(sup.clone());
    let mut store = TrustStore::in_memory();
    let token = store.trust(&project, None).unwrap();
    let mut req = Request::trusted(&token);
    req.env = HostEnv::from_vars([("PATH", dir.join("no-bin").into_os_string())]);
    let tc = resolve(&sup, &req);
    let settings = StaleSettings {
        enabled: true,
        ..StaleSettings::default()
    };
    let t0 = Instant::now();
    let later = t0 + Duration::from_secs(5);
    let cx = |project| StaleContext {
        queue: &queue,
        runner: &runner,
        project,
        toolchain: &tc,
        opts: RunOptions::default(),
        job: JobOptions::default(),
        user_busy: false,
    };

    // No token (untrusted project): the save is dropped, nothing queued.
    let mut stale = StaleRunner::new(&project, settings);
    assert!(stale.note_save(&project.join("lib/a.ex"), t0));
    assert_eq!(stale.tick(later, cx(None)).unwrap(), StaleDecision::Idle);

    // A revoked token: the same.
    store.revoke(&project).unwrap().expect("was trusted");
    assert!(stale.note_save(&project.join("lib/a.ex"), t0));
    assert_eq!(
        stale.tick(later, cx(Some(&token))).unwrap(),
        StaleDecision::Idle
    );
    assert!(stale.job().is_none());
    assert!(queue.jobs().is_empty(), "nothing queued");
    assert_eq!(sup.spawn_attempts(), 0, "{:?}", sup.audit().records());
}
