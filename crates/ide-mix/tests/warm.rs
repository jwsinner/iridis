//! C-08 warm-on-open against a real Mix: the background compile runs lowered through the
//! queue, the user's later compile finds nothing to do, and a user compile that arrives
//! while the warm compile runs gets the build root at once (ADR 0310).
//!
//! Ignored by default (needs Elixir 1.18+ on `PATH`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test warm -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::jobs::{JobKind, JobQueue, JobRequest, JobState, Origin, PriorityPolicy, WarmYield};
use ide_mix::project::files;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::warm::{self, StepResult, WarmSettings};
use ide_mix::{Toolchain, TrustStore, TrustedProject};
use ide_proc::Supervisor;

const T: Duration = Duration::from_secs(180);

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
    }
    on
}

/// A project whose compile takes about `secs` seconds (one module sleeps at compile time)
/// and writes `started` when it begins.
fn project(tag: &str, secs: f64) -> Dir {
    let dir = Dir(std::env::temp_dir().join(format!("iridis-warm-{tag}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(dir.0.join("lib")).unwrap();
    std::fs::write(
        dir.0.join("mix.exs"),
        "defmodule WarmProbe.MixProject do\n  use Mix.Project\n  \
         def project, do: [app: :warm_probe, version: \"0.1.0\"]\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.0.join("lib/slow.ex"),
        format!(
            "defmodule Slow do\n  File.write!(Path.join(__DIR__, \"../started\"), \"\")\n  \
             Process.sleep({})\n  def hi, do: :ok\nend\n",
            (secs * 1000.0) as u64
        ),
    )
    .unwrap();
    dir
}

fn trusted(root: &Path) -> (Supervisor, TrustStore, TrustedProject, Toolchain) {
    let sup = Supervisor::new();
    let mut store = TrustStore::in_memory();
    let token = store.trust(root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    (sup, store, token, tc)
}

fn on() -> WarmSettings {
    WarmSettings {
        enabled: true,
        ..WarmSettings::default()
    }
}

#[cfg(target_os = "linux")]
fn nice(pid: u32) -> Option<i32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    s.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(16)?
        .parse()
        .ok()
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn warm_compile_runs_lowered_and_the_first_run_finds_it_done() {
    if !enabled() {
        return;
    }
    let dir = project("done", 1.0);
    let (sup, _store, token, tc) = trusted(&dir.0);
    let q = JobQueue::with_policy(sup.clone(), PriorityPolicy::Off);
    let model = files::detect(token.root());
    let run = warm::start(&q, &token, &tc, &model, &on()).expect("enabled and trusted");
    // Running, lowered (Linux: nice 10).
    let t0 = Instant::now();
    let pid = loop {
        if let Some(j) = q
            .jobs()
            .into_iter()
            .find(|j| j.origin == Origin::WarmOnOpen)
            && let JobState::Running { pid: Some(pid), .. } = j.state
        {
            break pid;
        }
        assert!(t0.elapsed() < T, "the warm compile never started");
        std::thread::sleep(Duration::from_millis(5));
    };
    #[cfg(target_os = "linux")]
    assert_eq!(nice(pid), Some(10));
    let _ = pid;
    let rep = run.wait(T);
    assert!(rep.success(), "{rep:?}");
    let StepResult::Ran(warm_rec) = &rep.steps[0].1 else {
        panic!("{rep:?}");
    };
    assert_eq!(warm_rec.kind, JobKind::Compile);
    // The run dock lists the warm-up's jobs from their handles (C-08 GUI).
    let jobs = run.jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id(), warm_rec.id);
    assert!(jobs[0].wait(Duration::ZERO).is_some());
    assert!(
        token
            .root()
            .join("_build/dev/lib/warm_probe/ebin/Elixir.Slow.beam")
            .exists()
    );
    // The user's first run: nothing left to compile.
    let t1 = Instant::now();
    let u = q
        .submit(
            &token,
            &tc,
            JobRequest::new(JobKind::Task("run".into()), token.root()).args(["-e", ":ok"]),
        )
        .unwrap();
    let rec = u.wait(T).unwrap();
    assert!(rec.outcome.success(), "{rec:?}");
    let out = String::from_utf8(u.output(0).unwrap().bytes).unwrap();
    assert!(!out.contains("Compiling"), "{out}");
    eprintln!(
        "warm compile {:?}; first run after it {:?}",
        warm_rec
            .stopped
            .duration_since(warm_rec.started.unwrap())
            .unwrap(),
        t1.elapsed()
    );
    assert_eq!(q.counters().compile_redundant, 0);
    assert!(
        q.scan_audit().is_empty(),
        "every compile went through the queue"
    );
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn a_user_compile_arriving_mid_warm_up_gets_the_build_root() {
    if !enabled() {
        return;
    }
    let dir = project("yield", 3.0);
    let (sup, _store, token, tc) = trusted(&dir.0);
    let q = JobQueue::with_policy(sup.clone(), PriorityPolicy::Off);
    q.set_warm_yield(WarmYield::Requeue);
    let model = files::detect(token.root());
    let run = warm::start(&q, &token, &tc, &model, &on()).unwrap();
    let started = token.root().join("started");
    let t0 = Instant::now();
    while !started.exists() {
        assert!(t0.elapsed() < T, "the warm compile never reached Slow");
        std::thread::sleep(Duration::from_millis(10));
    }
    let t1 = Instant::now();
    let u = q
        .submit(&token, &tc, JobRequest::new(JobKind::Compile, token.root()))
        .unwrap();
    let ru = u.wait(T).unwrap();
    let user_wait = t1.elapsed();
    assert!(ru.outcome.success(), "{ru:?}");
    // It started at once (after the warm compile's stop), not after the warm compile's
    // remaining ~3 s plus its own.
    assert!(ru.queue_wait < Duration::from_secs(2), "{ru:?}");
    let rep = run.wait(T);
    assert!(rep.success(), "{rep:?}");
    let StepResult::Ran(rw) = &rep.steps[0].1 else {
        panic!("{rep:?}");
    };
    assert_eq!(rw.yields, 1, "{rw:?}");
    assert!(
        rw.stopped >= ru.stopped,
        "requeued behind the user's compile"
    );
    // Mix's lock never saw two compiles at once.
    assert_eq!(ru.mix_lock_wait, Duration::ZERO);
    assert_eq!(rw.mix_lock_wait, Duration::ZERO);
    assert!(
        token
            .root()
            .join("_build/dev/lib/warm_probe/ebin/Elixir.Slow.beam")
            .exists()
    );
    eprintln!(
        "user compile waited {:?} in the queue, done after {user_wait:?}; warm job requeued {} time(s)",
        ru.queue_wait, rw.yields
    );
    assert_eq!(q.counters().compile_redundant, 0);
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn untrusted_project_gets_no_warm_up() {
    if !enabled() {
        return;
    }
    let dir = project("g9", 0.0);
    let (sup, mut store, token, tc) = trusted(&dir.0);
    let q = JobQueue::new(sup.clone());
    let model = files::detect(token.root());
    store.revoke(token.root()).unwrap().unwrap();
    let before = sup.spawn_attempts();
    assert!(warm::start(&q, &token, &tc, &model, &on()).is_none());
    assert_eq!(sup.spawn_attempts(), before);
    assert!(!token.root().join("_build").exists());
}
