//! Phase D (D-01–D-04) acceptance against a real Elixir/OTP toolchain on `PATH`: catalog
//! reconciliation with real runs, run targets selecting exactly their tests, queued jobs,
//! the failure cockpit on real failures, `mix test --stale` on save, and the IDE-overhead
//! measurements of docs/perf/d-exunit.md.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-exunit --test phase_d -- --ignored --nocapture --test-threads=1
//! # measurements (release build recommended):
//! IRIDIS_ELIXIR_TESTS=1 IRIDIS_EXUNIT_PERF=1 cargo test --release -p ide-exunit --test phase_d perf_ -- --ignored --nocapture --test-threads=1
//! ```

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_exunit::event::Event;
use ide_exunit::{
    AppEntry, Catalog, Discoverer, ExUnitRunner, FailureView, FormatterCache, FrameClass,
    FrameContext, JobOptions, Limits, NodeId, NodeKind, Origin, Outcome, ResultStatus, RunEvent,
    RunOptions, RunReason, RunRequest, StaleContext, StaleDecision, StaleRunner, StaleSettings,
    Status, Target, TestJob, TestJobEvent, TestRun,
};
use ide_mix::jobs::{JobKind, JobQueue, JobRequest, JobState};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{Toolchain, TrustedProject};
use ide_proc::Supervisor;

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1")
        || std::env::var("IRIDIS_CELL").is_ok_and(|v| !v.is_empty());
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 (or IRIDIS_CELL) with Elixir on PATH");
    }
    on
}

fn perf_enabled() -> bool {
    let on = enabled() && std::env::var("IRIDIS_EXUNIT_PERF").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_EXUNIT_PERF=1 as well");
    }
    on
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

/// Supervisor, toolchain trusted for the scratch directory (every test project lives below
/// it), the token, a runner and a queue.
struct Env {
    sup: Supervisor,
    tc: Toolchain,
    token: TrustedProject,
    runner: ExUnitRunner,
    queue: JobQueue,
}

fn env() -> Env {
    let sup = Supervisor::new();
    std::fs::create_dir_all(scratch()).unwrap();
    let token = ide_mix::TrustStore::in_memory()
        .trust(scratch(), None)
        .expect("trust the scratch directory");
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    let runner = ExUnitRunner::new(
        sup.clone(),
        FormatterCache::new(scratch().join("exunit-formatter-cache")),
    );
    let queue = JobQueue::new(sup.clone());
    Env {
        sup,
        tc,
        token,
        runner,
        queue,
    }
}

fn copy_fixture(name: &str, tag: &str) -> PathBuf {
    let dst = scratch()
        .join(format!("phase-d-{tag}-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&repo().join("fixtures").join(name), &dst);
    dst
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if name == "_build" || name == "deps" {
            continue;
        }
        let p = e.path();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &dst.join(&name));
        } else {
            std::fs::copy(&p, dst.join(&name)).unwrap();
        }
    }
}

fn library_catalog(root: &Path) -> Catalog {
    let app = AppEntry {
        name: "sample_bank".into(),
        dir: root.to_owned(),
        test_dirs: vec![root.join("test")],
    };
    Catalog::new(root, false, vec![app])
}

fn umbrella_catalog(root: &Path) -> Catalog {
    let apps = ["ledger", "notify"]
        .iter()
        .map(|a| {
            let dir = root.join("apps").join(a);
            AppEntry {
                name: (*a).to_owned(),
                test_dirs: vec![dir.join("test")],
                dir,
            }
        })
        .collect();
    Catalog::new(root, true, apps)
}

struct Ran {
    outcome: Outcome,
    model: TestRun,
    stdout: String,
    /// Console bytes of the run (for the cockpit).
    console: Vec<u8>,
}

/// Runs `request` through the queue as a `TestJob`, folding events into `cat`.
fn run_job(e: &Env, cat: &mut Catalog, request: RunRequest, reason: RunReason) -> Ran {
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let seq = cat.begin_run(id, &request, reason);
    let mut job = TestJob::start(
        &e.queue,
        &e.runner,
        &e.token,
        &e.tc,
        cat.root(),
        request,
        RunOptions::default(),
        JobOptions::default(),
    )
    .expect("queued");
    let mut stdout = Vec::new();
    let outcome = loop {
        let Some(ev) = job.next_event(Duration::from_secs(120)) else {
            continue;
        };
        match ev {
            TestJobEvent::Run(RunEvent::Test { event, .. }) => {
                cat.apply(seq, job.model().unwrap(), &event);
            }
            TestJobEvent::Run(RunEvent::Output {
                stream: ide_exunit::Stream::Stdout,
                bytes,
            }) => stdout.extend_from_slice(&bytes),
            TestJobEvent::Run(RunEvent::Lost(n)) => panic!("lost {n} events"),
            TestJobEvent::StartFailed(err) => panic!("start failed: {err}"),
            TestJobEvent::Finished(o) => break o,
            _ => {}
        }
    };
    let model = job.model().unwrap().clone();
    cat.finish_run(seq, &model);
    let run = job.run().unwrap();
    let view = run.console(0);
    let mut console = view.head.to_vec();
    console.extend_from_slice(view.tail);
    Ran {
        outcome,
        model,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        console,
    }
}

/// `(module, name)` of the tests the run selected (anything but excluded).
type TestSet = BTreeSet<(String, String)>;

fn selected(model: &TestRun) -> BTreeSet<(String, String)> {
    model
        .tests()
        .iter()
        .filter(|t| !matches!(t.status, Status::Excluded(_) | Status::Pending))
        .map(|t| (t.key.module.clone(), t.key.name.clone()))
        .collect()
}

/// `(module, name)` of the alive test nodes below `n` (or `n` itself).
fn tests_under(c: &Catalog, n: NodeId) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let mut stack = vec![n];
    while let Some(id) = stack.pop() {
        let node = c.node(id);
        if node.is_test() && node.alive && node.kind != NodeKind::Generated {
            out.insert((c.str(node.module).to_owned(), c.str(node.name).to_owned()));
        }
        stack.extend(c.children(id));
        // Runtime tests of a placeholder (generated, doctest) link back to it.
        stack.extend(
            c.nodes()
                .iter()
                .enumerate()
                .filter(|(_, m)| m.generator == Some(id))
                .map(|(j, _)| NodeId(j as u32)),
        );
    }
    out
}

fn check_reconciled(c: &Catalog) {
    for (i, n) in c.nodes().iter().enumerate() {
        if !n.alive {
            continue;
        }
        let what = format!(
            "{:?} {} {} ({:?})",
            n.kind,
            c.str(n.module),
            c.str(n.name),
            n.origin
        );
        assert!(
            !n.missing_at_runtime,
            "static name ExUnit did not register: {what}"
        );
        match n.kind {
            NodeKind::Test if n.origin == Origin::Static => {
                panic!("never reported: {what}");
            }
            // Placeholders (doctest, generated) stay static; their runtime tests link back.
            NodeKind::Doctest | NodeKind::Generated => {
                let id = NodeId(i as u32);
                assert!(
                    c.nodes().iter().any(|m| m.alive && m.generator == Some(id)),
                    "placeholder without runtime tests: {what}"
                );
            }
            NodeKind::Test if n.origin == Origin::Runtime => {
                assert!(
                    n.generator.is_some(),
                    "runtime-only test without its generator/doctest: {what} #{i}"
                );
            }
            _ => {}
        }
        if n.kind == NodeKind::Test {
            assert!(n.result.is_some(), "no result: {what}");
            assert!(n.file().is_some(), "unmapped: {what}");
        }
    }
}

// ---- D-01 ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn catalog_reconciles_real_runs() {
    if !enabled() {
        return;
    }
    let e = env();
    let mut d = Discoverer::new();

    let lib = copy_fixture("library", "reconcile");
    let mut c = library_catalog(&lib);
    c.discover_all(&mut d);
    let statics = c.nodes().iter().filter(|n| n.is_test()).count();
    let ran = run_job(
        &e,
        &mut c,
        RunRequest::new(&lib, ["--seed", "0"]),
        RunReason::User,
    );
    println!(
        "library: {:?} {:?}, {statics} static test nodes, {} nodes after the run",
        ran.outcome,
        ran.model.counts(),
        c.nodes().len()
    );
    assert_eq!(ran.outcome, Outcome::Passed, "{}", ran.stdout);
    check_reconciled(&c);
    // Doctests: the static doctest node is linked to the runtime doctests it generates.
    let doc = c
        .nodes()
        .iter()
        .position(|n| n.kind == NodeKind::Doctest)
        .expect("library has a doctest");
    let generated = c
        .nodes()
        .iter()
        .filter(|n| n.generator == Some(NodeId(doc as u32)))
        .count();
    assert!(generated > 0, "doctests linked to their doctest node");

    let umb = copy_fixture("umbrella", "reconcile");
    let mut c = umbrella_catalog(&umb);
    c.discover_all(&mut d);
    let ran = run_job(
        &e,
        &mut c,
        RunRequest::new(&umb, ["--include", "iridis_failing", "--seed", "0"]),
        RunReason::User,
    );
    println!("umbrella: {:?} {:?}", ran.outcome, ran.model.counts());
    assert_eq!(ran.outcome, Outcome::Failed);
    check_reconciled(&c);
    let generated: Vec<_> = c
        .nodes()
        .iter()
        .filter(|n| n.alive && n.generator.is_some() && n.kind == NodeKind::Test)
        .map(|n| c.str(n.name).to_owned())
        .collect();
    assert!(
        !generated.is_empty(),
        "generated tests linked to their placeholder"
    );
    println!("umbrella generated tests: {generated:?}");
    // Failures are what the catalog says failed.
    let failed: BTreeSet<_> = c
        .failures()
        .map(|n| c.str(c.node(n).name).to_owned())
        .collect();
    let model_failed: BTreeSet<_> = ran
        .model
        .tests()
        .iter()
        .filter(|t| matches!(t.status, Status::Failed | Status::Invalid(_)))
        .map(|t| t.key.name.clone())
        .collect();
    assert_eq!(failed, model_failed);
}

// ---- D-02 ---------------------------------------------------------------------------

/// Every module, describe, doctest, generated placeholder and test of both fixtures, and
/// failed-only: the command runs exactly the target's tests (or a superset with a note).
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn targets_select_exactly_their_tests() {
    if !enabled() {
        return;
    }
    let e = env();
    let mut d = Discoverer::new();
    for (name, include) in [("library", false), ("umbrella", true)] {
        let root = copy_fixture(name, "targets");
        let mut c = if include {
            umbrella_catalog(&root)
        } else {
            library_catalog(&root)
        };
        c.discover_all(&mut d);
        let mut args = vec!["--seed", "0"];
        if include {
            args.extend(["--include", "iridis_failing"]);
        }
        let full = run_job(&e, &mut c, RunRequest::new(&root, args), RunReason::User);
        assert_ne!(full.outcome, Outcome::Cancelled);

        let mut targets: Vec<(String, Target, TestSet)> = Vec::new();
        for (i, n) in c.nodes().iter().enumerate() {
            if !n.alive {
                continue;
            }
            let id = NodeId(i as u32);
            let label = format!("{:?} {} {}", n.kind, c.str(n.module), c.str(n.label));
            targets.push((label, Target::Node(id), tests_under(&c, id)));
        }
        let failed: BTreeSet<_> = c
            .failures()
            .map(|n| {
                let n = c.node(n);
                (c.str(n.module).to_owned(), c.str(n.name).to_owned())
            })
            .collect();
        if !failed.is_empty() {
            targets.push(("failed only".into(), Target::FailedOnly, failed));
        }
        let mut exact = 0;
        let mut wider = 0;
        let t0 = Instant::now();
        for (label, target, want) in &targets {
            let cmd = c.command(*target).expect("command");
            let ran = run_job(&e, &mut c, cmd.request.clone(), RunReason::User);
            let got = selected(&ran.model);
            assert_ne!(ran.outcome, Outcome::Cancelled, "{label}");
            if &got == want {
                exact += 1;
            } else {
                assert!(
                    cmd.note.is_some() && got.is_superset(want),
                    "{name} {label}: `{}` selected {got:?}, want {want:?}\n{}",
                    cmd.display(),
                    ran.stdout
                );
                wider += 1;
            }
        }
        println!(
            "{name}: {} targets, {exact} exact, {wider} wider with a note, {:?}",
            targets.len(),
            t0.elapsed()
        );
    }
}

/// A test job waits for the build root; cancelling it while queued spawns nothing and is
/// not a pass; once the holder finishes, the next job runs.
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn queued_jobs_wait_and_cancel_while_queued() {
    if !enabled() {
        return;
    }
    let e = env();
    let lib = copy_fixture("library", "queue");
    let mut c = library_catalog(&lib);
    c.discover_all(&mut Discoverer::new());
    // Warm the build (and the formatter cache) first.
    let warm = run_job(
        &e,
        &mut c,
        RunRequest::new(&lib, ["--seed", "0"]),
        RunReason::User,
    );
    assert_eq!(warm.outcome, Outcome::Passed, "{}", warm.stdout);

    // Hold the test build root with another reservation.
    let holder = e
        .queue
        .reserve(
            &e.token,
            &e.tc,
            JobRequest::new(JobKind::Test, &lib).mix_env("test"),
        )
        .unwrap();
    assert!(holder.wait_granted(Duration::from_secs(5)));
    let spawned = e.sup.spawn_attempts();

    let start = |e: &Env| {
        TestJob::start(
            &e.queue,
            &e.runner,
            &e.token,
            &e.tc,
            &lib,
            RunRequest::new(&lib, ["--seed", "0"]),
            RunOptions::default(),
            JobOptions::default(),
        )
        .unwrap()
    };
    let mut queued = start(&e);
    assert!(queued.next_event(Duration::from_millis(200)).is_none());
    assert!(
        matches!(queued.state(), Some(JobState::Queued { position: 1, .. })),
        "{:?}",
        queued.state()
    );
    queued.cancel();
    let mut end = None;
    while end.is_none() {
        if let Some(TestJobEvent::Finished(o)) = queued.next_event(Duration::from_secs(5)) {
            end = Some(o);
        }
    }
    assert_eq!(end, Some(Outcome::Cancelled));
    assert!(queued.run().is_none());
    assert_eq!(
        e.sup.spawn_attempts(),
        spawned,
        "cancelled while queued: nothing spawned"
    );

    // Another job queues behind the holder and runs once it is released.
    let mut next = start(&e);
    assert!(next.next_event(Duration::from_millis(200)).is_none());
    let released = Instant::now();
    holder.finish(None);
    let o = next.wait_with(|_| {});
    println!(
        "queued job ran after release in {:?}: {o:?}",
        released.elapsed()
    );
    assert_eq!(o, Outcome::Passed);
}

// ---- D-03 ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn cockpit_on_real_failures() {
    if !enabled() {
        return;
    }
    let e = env();
    let umb = copy_fixture("umbrella", "cockpit");
    let mut c = umbrella_catalog(&umb);
    c.discover_all(&mut Discoverer::new());
    let ran = run_job(
        &e,
        &mut c,
        RunRequest::new(&umb, ["--include", "iridis_failing", "--seed", "4242"]),
        RunReason::User,
    );
    assert_eq!(ran.outcome, Outcome::Failed);
    let ctx = FrameContext::from_catalog(&c, FrameContext::elixir_root_of(&e.tc));
    let console = ide_proc::OutputView {
        truncated: None,
        head: &ran.console,
        tail: &[],
        end_offset: ran.console.len() as u64,
    };
    let view = |module: &str, name: &str| -> FailureView {
        let r = ran
            .model
            .tests()
            .iter()
            .find(|t| t.key.module == module && t.key.name == name)
            .unwrap_or_else(|| panic!("{module} {name}"));
        FailureView::build(&ran.model, r, Some(console), &ctx, &Limits::default())
    };

    // Left/right with a diff on the struct's changed field.
    let v = view("Notify.FailingTest", "test struct comparison");
    let a = v.failures[0].assertion.as_ref().expect("assertion");
    let (left, right) = (
        a.assertion.left.clone().unwrap(),
        a.assertion.right.clone().unwrap(),
    );
    let changed = |s: &str, spans: &[ide_exunit::cockpit::DiffSpan]| -> Vec<String> {
        spans
            .iter()
            .filter(|d| d.kind == ide_exunit::cockpit::SpanKind::Changed)
            .map(|d| s[d.start as usize..d.end as usize].to_owned())
            .collect()
    };
    println!("left {left}\nright {right}");
    assert_eq!(changed(&left, &a.diff.left), ["rent"]);
    assert_eq!(changed(&right, &a.diff.right), ["food"]);
    let f = &v.failures[0];
    let first = &f.frames[f.first_project_frame.expect("a project frame")];
    assert!(matches!(&first.class, FrameClass::Project(app) if app == "notify"));
    let path = first.path.as_ref().expect("resolved");
    assert!(path.exists() && path.ends_with("test/notify/failing_test.exs"));
    // Every frame resolves to an existing file or is a toolchain frame.
    for v in [
        view("Ledger.FailingTest", "test raises"),
        view("Ledger.FailingTest", "test assertion with left and right"),
    ] {
        for fr in &v.failures[0].frames {
            match &fr.class {
                FrameClass::Project(_) | FrameClass::Dependency(_) => {
                    assert!(fr.path.as_ref().is_some_and(|p| p.exists()), "{fr:?}");
                }
                FrameClass::Toolchain(app) => {
                    if let Some(p) = &fr.path {
                        assert!(p.exists(), "{app}: {fr:?}");
                    }
                }
                FrameClass::Unknown => {}
            }
        }
        println!(
            "{}: {} frames, classes {:?}",
            v.name,
            v.failures[0].frames.len(),
            v.failures[0]
                .frames
                .iter()
                .map(|f| match &f.class {
                    FrameClass::Project(a) => format!("project:{a}"),
                    FrameClass::Dependency(a) => format!("dep:{a}"),
                    FrameClass::Toolchain(a) => format!("toolchain:{a}"),
                    FrameClass::Unknown => "unknown".into(),
                })
                .collect::<Vec<_>>()
        );
    }

    // Captured logs.
    let v = view("Ledger.FailingTest", "test fails with captured logs");
    assert!(v.logs.text.contains("disk full"), "{:?}", v.logs);
    assert!(v.logs.marker().is_none());

    // Reproduction: the command reruns the test with its seed and reproduces the value.
    let v = view("Ledger.FailingTest", "test seeded randomness");
    let console_text = v
        .console
        .as_ref()
        .map(|b| b.text.clone())
        .unwrap_or_default();
    let value = console_text
        .lines()
        .find_map(|l| l.strip_prefix("seeded random value: "))
        .map(str::to_owned);
    let repro = v.reproduction.clone().expect("reproduction");
    println!("reproduction: {repro}");
    assert!(repro.contains("--seed 4242"), "{repro}");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(&repro)
        .env("PATH", std::env::var_os("PATH").unwrap())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let again = text
        .lines()
        .find_map(|l| l.strip_prefix("seeded random value: "))
        .map(str::to_owned);
    assert!(again.is_some(), "{text}");
    if let Some(v) = &value {
        assert_eq!(Some(v), again.as_ref(), "same seed, same value");
    } else {
        // Other tests ran concurrently: the console window may miss the line; the full
        // console must have it.
        assert!(
            String::from_utf8_lossy(&ran.console)
                .contains(&format!("seeded random value: {}", again.unwrap())),
            "the reproduction reproduces the run's value"
        );
    }
    // One test ran and failed (1.19: "1 test, 1 failure"; 1.20: "0/1 passed").
    assert!(
        text.contains("1 test, 1 failure") || text.contains("Result: 0/1 passed"),
        "{text}"
    );
    assert_eq!(out.status.code(), Some(2), "{text}");
}

// ---- D-04 ---------------------------------------------------------------------------

/// Drives `stale` until its job ends, folding events into `cat`; returns the model.
fn drive_stale(stale: &mut StaleRunner, cat: &mut Catalog, seq: ide_exunit::RunSeq) -> TestRun {
    loop {
        match stale.next_event(Duration::from_secs(120)) {
            Some(TestJobEvent::Run(RunEvent::Test { event, .. })) => {
                cat.apply(seq, stale.job().unwrap().model().unwrap(), &event);
            }
            Some(TestJobEvent::StartFailed(e)) => panic!("{e}"),
            Some(TestJobEvent::Finished(_)) => {
                let job = stale.take_job().unwrap();
                let m = job.model().unwrap().clone();
                cat.finish_run(seq, &m);
                return m;
            }
            _ => {}
        }
    }
}

fn stale_cx(e: &Env) -> StaleContext<'_> {
    StaleContext {
        queue: &e.queue,
        runner: &e.runner,
        project: Some(&e.token),
        toolchain: &e.tc,
        opts: RunOptions::default(),
        job: JobOptions::default(),
        user_busy: false,
    }
}

fn modules_run(m: &TestRun) -> BTreeSet<String> {
    m.tests()
        .iter()
        .filter(|t| !matches!(t.status, Status::Excluded(_) | Status::Pending))
        .map(|t| t.key.module.clone())
        .collect()
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn stale_run_after_editing_one_module() {
    if !enabled() {
        return;
    }
    let e = env();
    let lib = copy_fixture("library", "stale");
    let mut c = library_catalog(&lib);
    c.discover_all(&mut Discoverer::new());
    let mut stale = StaleRunner::new(
        &lib,
        StaleSettings {
            enabled: true,
            debounce: Duration::from_millis(150),
        },
    );
    let poll_until_start = |stale: &mut StaleRunner, e: &Env| loop {
        let now = Instant::now();
        match stale.tick(now, stale_cx(e)).unwrap() {
            StaleDecision::Start(req) => return req,
            StaleDecision::Waiting { until } => {
                std::thread::sleep(until.saturating_duration_since(Instant::now()))
            }
            other => panic!("{other:?}"),
        }
    };

    // First stale run: nothing recorded yet, so every test file is stale.
    stale.note_save(&lib.join("lib/sample_bank/money.ex"), Instant::now());
    let req = poll_until_start(&mut stale, &e);
    let seq = c.begin_run(1, &req, RunReason::Stale);
    let first = drive_stale(&mut stale, &mut c, seq);
    let all = modules_run(&first);
    println!("first --stale: {all:?}");
    assert!(all.len() >= 4, "{all:?}");

    // Edit Notifier (referenced by StatementTest only) and save.
    let notifier = lib.join("lib/sample_bank/notifier.ex");
    let src = std::fs::read_to_string(&notifier).unwrap();
    let edited = src.replacen(
        "defmodule SampleBank.Notifier do",
        "defmodule SampleBank.Notifier do\n  def __stale_marker__, do: 1\n",
        1,
    );
    assert_ne!(src, edited);
    std::fs::write(&notifier, edited).unwrap();
    let saved = Instant::now();
    assert!(stale.note_save(&notifier, saved));
    // An irrelevant save does not count.
    assert!(!stale.note_save(&lib.join("README.md"), saved));
    let req = poll_until_start(&mut stale, &e);
    let started = saved.elapsed();
    let seq = c.begin_run(2, &req, RunReason::Stale);
    let second = drive_stale(&mut stale, &mut c, seq);
    let ran = modules_run(&second);
    println!(
        "second --stale after editing Notifier: {ran:?} (save → start {started:?}, outcome {:?})",
        second.outcome
    );
    assert_eq!(
        ran,
        BTreeSet::from(["SampleBank.StatementTest".to_owned()]),
        "only the module referencing Notifier"
    );
    // The catalog marks the run as a stale run and keeps earlier results of other tests.
    assert_eq!(c.run(seq).reason, RunReason::Stale);
    let money_results = c
        .nodes()
        .iter()
        .filter(|n| n.is_test() && c.str(n.module) == "SampleBank.MoneyTest")
        .filter(|n| {
            n.result
                .as_ref()
                .is_some_and(|r| r.status == ResultStatus::Passed)
        })
        .count();
    assert!(money_results > 0, "results of the first run kept");

    // Q-02 (ADR 0630): a test file saved right after a stale run ends, most likely in the
    // second Mix stamped its manifest with, is still run. Mix compares whole-second mtimes,
    // so without the settle and the re-stamp this run selected nothing about half the time.
    let money_test = lib.join("test/sample_bank/money_test.exs");
    let mut src = std::fs::read_to_string(&money_test).unwrap();
    src.push_str("\n# edited by stale_run_after_editing_one_module\n");
    std::fs::write(&money_test, src).unwrap();
    assert!(stale.note_save(&money_test, Instant::now()));
    let req = poll_until_start(&mut stale, &e);
    let seq = c.begin_run(3, &req, RunReason::Stale);
    let third = drive_stale(&mut stale, &mut c, seq);
    let ran = modules_run(&third);
    println!("third --stale after editing money_test.exs: {ran:?}");
    assert_eq!(
        ran,
        BTreeSet::from(["SampleBank.MoneyTest".to_owned()]),
        "only the edited test file"
    );

    // Nothing pending: no fourth run.
    assert_eq!(
        stale.tick(Instant::now(), stale_cx(&e)).unwrap(),
        StaleDecision::Idle
    );
}

/// A user run requested during a stale run cancels it; the stale run comes back after.
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn user_run_cancels_an_active_stale_run() {
    if !enabled() {
        return;
    }
    let e = env();
    let root = generated_project("stale-cancel", 4, 20, 50);
    let mut c = library_like(&root);
    let mut stale = StaleRunner::new(
        &root,
        StaleSettings {
            enabled: true,
            debounce: Duration::ZERO,
        },
    );
    stale.note_save(&root.join("lib/generated.ex"), Instant::now());
    let StaleDecision::Start(req) = stale.tick(Instant::now(), stale_cx(&e)).unwrap() else {
        panic!()
    };
    let seq = c.begin_run(1, &req, RunReason::Stale);
    // Wait until it runs tests, then the user asks for a run.
    loop {
        if let Some(TestJobEvent::Run(RunEvent::Test { event, .. })) =
            stale.next_event(Duration::from_secs(60))
        {
            c.apply(seq, stale.job().unwrap().model().unwrap(), &event);
            if matches!(*event, Event::TestFinished(_)) {
                break;
            }
        }
    }
    let asked = Instant::now();
    stale.user_run_requested();
    let user = std::thread::scope(|s| {
        let h = s.spawn(|| {
            let mut job = TestJob::start(
                &e.queue,
                &e.runner,
                &e.token,
                &e.tc,
                &root,
                RunRequest::new(&root, ["test/generated_0_test.exs"]),
                RunOptions::default(),
                JobOptions::default(),
            )
            .unwrap();
            let mut first_start = None;
            let o = job.wait_with(|ev| {
                if matches!(ev, TestJobEvent::Started) && first_start.is_none() {
                    first_start = Some(asked.elapsed());
                }
            });
            (o, first_start)
        });
        let mut outcome = None;
        while outcome.is_none() {
            match stale.next_event(Duration::from_secs(60)) {
                Some(TestJobEvent::Finished(o)) => outcome = Some(o),
                Some(TestJobEvent::Run(RunEvent::Test { event, .. })) => {
                    c.apply(seq, stale.job().unwrap().model().unwrap(), &event);
                }
                _ => {}
            }
        }
        assert_eq!(outcome, Some(Outcome::Cancelled), "never a pass");
        h.join().unwrap()
    });
    println!(
        "user run after cancelling the stale run: {:?}, started {:?} after the request",
        user.0, user.1
    );
    assert_eq!(user.0, Outcome::Passed);
    // Re-armed: the stale run comes back once the user's run is over.
    assert!(stale.scheduler().is_pending());
    let StaleDecision::Start(_) = stale.tick(Instant::now(), stale_cx(&e)).unwrap() else {
        panic!("re-armed stale run")
    };
    let seq = c.begin_run(3, &RunRequest::new(&root, ["--stale"]), RunReason::Stale);
    let m = drive_stale(&mut stale, &mut c, seq);
    println!("re-armed stale run: {:?} {:?}", m.outcome, m.counts());
    assert_eq!(m.outcome, Some(Outcome::Passed));
}

/// A throwaway Mix project with `tests` tests per module; each sleeps `sleep_ms`;
/// `fail_every` > 0 makes every n-th test fail with a map comparison.
fn generated_project_with(
    tag: &str,
    modules: usize,
    tests: usize,
    sleep_ms: u64,
    fail_every: usize,
) -> PathBuf {
    let root = scratch()
        .join(format!("phase-d-{tag}-{}", std::process::id()))
        .join("generated");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("test")).unwrap();
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(
        root.join("mix.exs"),
        "defmodule Generated.MixProject do\n  use Mix.Project\n  def project, do: [app: :generated, version: \"0.1.0\", deps: []]\nend\n",
    )
    .unwrap();
    std::fs::write(
        root.join("lib/generated.ex"),
        "defmodule Generated do\n  def value(n), do: %{id: n, name: \"item #{n}\", tags: [:a, :b]}\nend\n",
    )
    .unwrap();
    std::fs::write(root.join("test/test_helper.exs"), "ExUnit.start()\n").unwrap();
    for m in 0..modules {
        let mut s = format!("defmodule Generated{m}Test do\n  use ExUnit.Case, async: true\n");
        for t in 0..tests {
            let body = if fail_every > 0 && (m * tests + t) % fail_every == fail_every - 1 {
                format!(
                    "assert Generated.value({t}) == %{{id: {t}, name: \"item {t}\", tags: [:a, :c]}}"
                )
            } else {
                format!("assert Generated.value({t}).id == {t}")
            };
            if sleep_ms > 0 {
                s.push_str(&format!(
                    "  test \"t{t}\" do\n    Process.sleep({sleep_ms})\n    {body}\n  end\n"
                ));
            } else {
                s.push_str(&format!("  test \"t{t}\" do\n    {body}\n  end\n"));
            }
        }
        s.push_str("end\n");
        std::fs::write(root.join(format!("test/generated_{m}_test.exs")), s).unwrap();
    }
    root
}

fn generated_project(tag: &str, modules: usize, tests: usize, sleep_ms: u64) -> PathBuf {
    generated_project_with(tag, modules, tests, sleep_ms, 0)
}

fn library_like(root: &Path) -> Catalog {
    let app = AppEntry {
        name: "generated".into(),
        dir: root.to_owned(),
        test_dirs: vec![root.join("test")],
    };
    let mut c = Catalog::new(root, false, vec![app]);
    c.discover_all(&mut Discoverer::new());
    c
}

// ---- performance (docs/perf/d-exunit.md) -----------------------------------------------

fn pct(v: &mut [f64], p: usize) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[(v.len() * p / 100).min(v.len() - 1)]
}

/// IDE overhead on a 5,000-test suite: raw frames captured from a real run are decoded and
/// applied to `TestRun` and `Catalog` offline (repeatedly), and a real run through the
/// queue measures save → spawn and last result → catalog updated.
#[test]
#[ignore = "perf measurement; needs Elixir/OTP on PATH and IRIDIS_EXUNIT_PERF=1"]
fn perf_ide_overhead_5000_tests() {
    use ide_exunit::event::{ENV_PREFIX, PROTOCOL_ID, PROTOCOL_VERSION};
    use ide_runtime::channel::{ChannelConfig, Encoding, Incoming, Listener};
    if !perf_enabled() {
        return;
    }
    let e = env();
    let modules = 50;
    let per = 100;
    let root = generated_project_with("perf", modules, per, 0, 50);
    let mut c = library_like(&root);
    let statics = c.nodes().iter().filter(|n| n.is_test()).count();
    assert_eq!(statics, modules * per);

    // Warm the build and the formatter.
    let warm = run_job(
        &e,
        &mut c,
        RunRequest::new(&root, ["--seed", "1"]),
        RunReason::User,
    );
    assert_eq!(warm.model.counts().failed, (modules * per / 50) as u32);

    // 1. Capture the raw frames of one run.
    let prepared = e.runner.prepare(&e.tc).unwrap();
    let listener = Listener::bind(ChannelConfig {
        env_prefix: ENV_PREFIX,
        protocol: PROTOCOL_ID,
        protocol_versions: (PROTOCOL_VERSION, PROTOCOL_VERSION),
        encodings: &[Encoding::ETF],
        allow_reconnect: false,
        ..ChannelConfig::default()
    })
    .unwrap();
    let mut spec =
        e.tc.command(ide_mix::ToolKind::Mix)
            .unwrap()
            .args([
                "test",
                "--seed",
                "1",
                "--formatter",
                "Iridis.ExUnitFormatter",
            ])
            .cwd(&root)
            .env("MIX_ENV", "test")
            .stdout(ide_proc::StdioMode::Null)
            .stderr(ide_proc::StdioMode::Null);
    for (k, v) in ide_exunit::formatter::injection_env(&prepared.ebin, None).unwrap() {
        spec = spec.env(k, v);
    }
    for (k, v) in listener.env_vars() {
        spec = spec.env(k, v);
    }
    let mut p = e.sup.spawn(&spec).unwrap();
    let conn = listener
        .accept(Duration::from_secs(60))
        .expect("formatter connects");
    let mut frames: Vec<(u16, Vec<u8>)> = Vec::new();
    loop {
        match conn.recv_timeout(Duration::from_secs(60)) {
            Ok(Incoming::Event(m)) => frames.push((m.method, m.payload.to_vec())),
            Ok(Incoming::Closed(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
    let _ = p.wait_timeout(Duration::from_secs(60));
    let bytes: usize = frames.iter().map(|f| f.1.len()).sum();
    println!(
        "captured {} frames, {bytes} payload bytes, {} tests",
        frames.len(),
        modules * per
    );

    // 2. Offline: decode, model, catalog per event (median of rounds).
    let rounds = 9;
    let (mut dec, mut model_t, mut cat_t, mut total) = (vec![], vec![], vec![], vec![]);
    let mut max_event_us: f64 = 0.0;
    for r in 0..rounds {
        let t = Instant::now();
        let events: Vec<Event> = frames
            .iter()
            .map(|(m, p)| Event::decode(*m, p).unwrap())
            .collect();
        let d = t.elapsed();
        let req = RunRequest::new(&root, ["--seed", "1"]);
        let mut model = TestRun::new(100 + r as u64, req.clone());
        let seq = c.begin_run(100 + r as u64, &req, RunReason::User);
        let mut tm = Duration::ZERO;
        let mut tc = Duration::ZERO;
        for ev in &events {
            let a = Instant::now();
            model.apply(ev);
            let b = Instant::now();
            c.apply(seq, &model, ev);
            let z = Instant::now();
            tm += b - a;
            tc += z - b;
            max_event_us = max_event_us.max((z - a).as_secs_f64() * 1e6);
        }
        let n = events.len() as f64;
        dec.push(d.as_secs_f64() * 1e6 / n);
        model_t.push(tm.as_secs_f64() * 1e6 / n);
        cat_t.push(tc.as_secs_f64() * 1e6 / n);
        total.push((d + tm + tc).as_secs_f64() * 1e3);
    }
    println!(
        "per event (median of {rounds}): decode {:.2} µs, TestRun {:.2} µs, Catalog {:.2} µs; \
         whole 5,000-test stream {:.1} ms; slowest single apply {:.1} µs",
        pct(&mut dec, 50),
        pct(&mut model_t, 50),
        pct(&mut cat_t, 50),
        pct(&mut total, 50),
        max_event_us
    );

    // 3. Real runs through the queue: save → spawn, last result → catalog updated.
    let mut pre = vec![];
    let mut tail = vec![];
    let mut wall_ide = vec![];
    for i in 0..5 {
        let mut stale = StaleRunner::new(
            &root,
            StaleSettings {
                enabled: true,
                debounce: Duration::ZERO,
            },
        );
        let saved = Instant::now();
        stale.note_save(&root.join("lib/generated.ex"), saved);
        // Each round edits lib/generated.ex, which every test module references: the
        // whole suite is stale every time.
        let StaleDecision::Start(_) = stale.tick(saved, stale_cx(&e)).unwrap() else {
            panic!()
        };
        let seq = c.begin_run(
            200 + i,
            &RunRequest::new(&root, ["--stale"]),
            RunReason::Stale,
        );
        let mut spawned = None;
        let mut last_result = None;
        let mut last_received_us = 0;
        loop {
            match stale.next_event(Duration::from_secs(120)) {
                Some(TestJobEvent::Started) => spawned = Some(saved.elapsed()),
                Some(TestJobEvent::Run(RunEvent::Test { event, received_us })) => {
                    c.apply(seq, stale.job().unwrap().model().unwrap(), &event);
                    if matches!(*event, Event::TestFinished(_)) {
                        last_result = Some(Instant::now());
                        last_received_us = received_us;
                    }
                }
                Some(TestJobEvent::Finished(_)) => break,
                _ => {}
            }
        }
        let done = Instant::now();
        let m = stale.take_job().unwrap().model().unwrap().clone();
        c.finish_run(seq, &m);
        let now_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64;
        let since_last_result = done.duration_since(last_result.unwrap_or(done));
        let receipt_to_applied_us =
            (now_us - last_received_us) as f64 - since_last_result.as_secs_f64() * 1e6;
        pre.push(spawned.unwrap().as_secs_f64() * 1e3);
        tail.push(receipt_to_applied_us / 1e3);
        wall_ide.push(saved.elapsed().as_secs_f64() * 1e3);
        println!(
            "stale run {i}: {} tests, save → spawn {:?}, last result receipt → catalog {:.3} ms, \
             total {:?}",
            m.tests().len(),
            spawned.unwrap(),
            receipt_to_applied_us / 1e3,
            saved.elapsed()
        );
        // Make the next run stale again.
        let g = root.join("lib/generated.ex");
        let s = std::fs::read_to_string(&g).unwrap();
        std::fs::write(&g, format!("{s}\n")).unwrap();
    }
    println!(
        "save → spawn median {:.1} ms (max {:.1}); last receipt → applied median {:.3} ms",
        pct(&mut pre, 50),
        pct(&mut pre, 100),
        pct(&mut tail, 50)
    );
}

/// Static discovery on large test trees: the generated 5,000-test suite and, when fetched
/// (`cargo xtask fixtures fetch`), phoenix-with-deps' own test files.
#[test]
#[ignore = "perf measurement; IRIDIS_EXUNIT_PERF=1 (no Elixir needed)"]
fn perf_static_discovery() {
    if !std::env::var("IRIDIS_EXUNIT_PERF").is_ok_and(|v| v == "1") {
        eprintln!("skipped: set IRIDIS_EXUNIT_PERF=1");
        return;
    }
    let root = generated_project_with("disc", 50, 100, 0, 50);
    let mut trees: Vec<(String, Catalog)> = vec![("generated 50 × 100".into(), {
        let app = AppEntry {
            name: "generated".into(),
            dir: root.clone(),
            test_dirs: vec![root.join("test")],
        };
        Catalog::new(&root, false, vec![app])
    })];
    let big = std::env::var_os("IRIDIS_FIXTURES_DIR")
        .map_or_else(|| scratch().join("../fixtures"), PathBuf::from)
        .join("phoenix-with-deps");
    if big.exists() {
        // Every `test/` directory of phoenix and its deps, as one app each.
        let mut apps = Vec::new();
        let mut stack = vec![big.clone()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if !e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let name = e.file_name();
                if name == "_build" || name == "node_modules" || name == ".git" {
                    continue;
                }
                if name == "test" {
                    apps.push(AppEntry {
                        name: format!("app{}", apps.len()),
                        dir: d.clone(),
                        test_dirs: vec![p.clone()],
                    });
                } else {
                    stack.push(p);
                }
            }
        }
        trees.push((
            "phoenix-with-deps test dirs".into(),
            Catalog::new(&big, true, apps),
        ));
    } else {
        println!("phoenix-with-deps not fetched; generated suite only");
    }
    for (label, cat) in &mut trees {
        let mut d = Discoverer::new();
        let files = cat.list_test_files();
        let sources: Vec<(PathBuf, Vec<u8>)> = files
            .iter()
            .map(|(_, p)| (p.clone(), std::fs::read(p).unwrap()))
            .collect();
        let bytes: usize = sources.iter().map(|s| s.1.len()).sum();
        // Cold: first discovery (catalog empty); then 9 re-discoveries of changed content
        // (a version bump forces the work) and of unchanged content (skipped by version).
        let t = Instant::now();
        for (p, s) in &sources {
            cat.discover_file(&mut d, p, s);
        }
        let cold = t.elapsed();
        let tests = cat.nodes().iter().filter(|n| n.is_test()).count();
        let mut warm = vec![];
        for r in 0..9 {
            let t = Instant::now();
            for (p, s) in &sources {
                let mut s = s.clone();
                s.extend_from_slice(format!("\n# {r}\n").as_bytes());
                cat.discover_file(&mut d, p, &s);
            }
            warm.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let t = Instant::now();
        for (p, s) in &sources {
            let mut s = s.clone();
            s.extend_from_slice(b"\n# 8\n");
            cat.discover_file(&mut d, p, &s);
        }
        let unchanged = t.elapsed();
        // Including reading the files (what `discover_all` does).
        let mut fresh = trees_clone(cat);
        let t = Instant::now();
        fresh.discover_all(&mut Discoverer::new());
        let with_io = t.elapsed();
        println!(
            "{label}: {} files, {:.1} MiB, {tests} test nodes; cold {:?}, re-discover all \
             (changed) median {:.1} ms, unchanged {:?}, discover_all with reads {:?}",
            sources.len(),
            bytes as f64 / 1048576.0,
            cold,
            pct(&mut warm, 50),
            unchanged,
            with_io
        );
    }
}

fn trees_clone(c: &Catalog) -> Catalog {
    Catalog::new(c.root(), c.is_umbrella(), c.apps().to_vec())
}
