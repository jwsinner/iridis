//! A-11 acceptance tests against a real Elixir/OTP toolchain on `PATH`.
//!
//! Ignored by default (plain CI has no BEAM toolchain). Run one cell at a time with that
//! cell's `elixir` and `erl` first on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-exunit --test elixir -- --ignored --nocapture --test-threads=1
//! ```
//!
//! In CI `IRIDIS_CELL=<cell>` is set instead; the tests then also check that the toolchain
//! is that cell (`capabilities/matrix.toml`). Every test copies its fixture to a temporary
//! directory and checks that the project's files are byte-identical after the run
//! (everything except `_build` and `deps`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_exunit::event::{Event, TestState};
use ide_exunit::{
    ExUnitRunner, FormatterCache, FormatterSource, Outcome, RerunKind, RunEvent, RunOptions,
    RunRequest, Status, TestRun,
};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{ToolKind, Toolchain};
use ide_proc::Supervisor;

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1")
        || std::env::var("IRIDIS_CELL").is_ok_and(|v| !v.is_empty());
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 (or IRIDIS_CELL) with Elixir on PATH");
    }
    on
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The toolchain, resolved trusted for this test binary's scratch directory: every test
/// project lives below it (`copy_fixture`, `generated_project`), and runs require a token
/// covering their directory (ADR 0131). The token comes from an in-memory store, as the
/// IDE's comes from its file store.
fn toolchain(sup: &Supervisor) -> Toolchain {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(scratch).unwrap();
    let token = ide_mix::TrustStore::in_memory()
        .trust(scratch, None)
        .expect("trust the scratch directory");
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    if let Ok(cell) = std::env::var("IRIDIS_CELL")
        && !cell.is_empty()
    {
        let ex = tc.versions.elixir.as_ref().unwrap();
        let otp = tc.versions.otp.as_ref().unwrap();
        assert_eq!(
            format!("elixir-{}.{}/otp-{}", ex.major, ex.minor, otp.major),
            cell,
            "toolchain on PATH is not the cell under test"
        );
    }
    tc
}

fn cell_id(tc: &Toolchain) -> String {
    let ex = tc.versions.elixir.as_ref().unwrap();
    let otp = tc.versions.otp.as_ref().unwrap();
    format!("Elixir {ex} / OTP {}", otp.full)
}

fn runner(sup: &Supervisor) -> ExUnitRunner {
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("exunit-formatter-cache");
    ExUnitRunner::new(sup.clone(), FormatterCache::new(cache))
}

/// A fresh copy of `fixtures/<name>` (without build output).
fn copy_fixture(name: &str, tag: &str) -> PathBuf {
    let dst = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exunit-{tag}-{}", std::process::id()))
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

/// Every file of the project except `_build` and `deps`, with its bytes.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name();
            if name == "_build" || name == "deps" {
                continue;
            }
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                walk(root, &p, out);
            } else {
                out.insert(
                    p.strip_prefix(root).unwrap().to_owned(),
                    std::fs::read(&p).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn assert_unchanged(root: &Path, before: &BTreeMap<PathBuf, Vec<u8>>) {
    let after = snapshot(root);
    let added: Vec<_> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let removed: Vec<_> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    let changed: Vec<_> = before
        .iter()
        .filter(|(k, v)| after.get(*k).is_some_and(|a| a != *v))
        .map(|(k, _)| k)
        .collect();
    assert!(
        added.is_empty() && removed.is_empty() && changed.is_empty(),
        "project changed: added {added:?}, removed {removed:?}, changed {changed:?}"
    );
}

struct Done {
    run: TestRun,
    stdout: String,
    stderr: String,
    events: Vec<(Event, i64)>,
    outcome: Outcome,
    elapsed: Duration,
}

fn run(r: &ExUnitRunner, tc: &Toolchain, cwd: &Path, args: &[&str]) -> Done {
    let t0 = Instant::now();
    let req = RunRequest::new(cwd, args.iter().copied());
    let started = r.start(tc, req, &RunOptions::default()).expect("start");
    finish(started, t0)
}

fn finish(run: ide_exunit::Run, t0: Instant) -> Done {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut events = Vec::new();
    let mut outcome = None;
    let model = run.wait_with(|e| match e {
        RunEvent::Output { stream, bytes } => match stream {
            ide_exunit::Stream::Stdout => stdout.extend_from_slice(bytes),
            ide_exunit::Stream::Stderr => stderr.extend_from_slice(bytes),
        },
        RunEvent::Test { event, received_us } => events.push(((**event).clone(), *received_us)),
        RunEvent::Lost(n) => panic!("lost {n} events"),
        RunEvent::Finished(o) => outcome = Some(*o),
    });
    Done {
        run: model,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        events,
        outcome: outcome.expect("Finished event"),
        elapsed: t0.elapsed(),
    }
}

/// `Running ExUnit with seed: N` lines of the console output.
fn console_seeds(out: &str) -> Vec<u64> {
    out.lines()
        .filter_map(|l| l.split("Running ExUnit with seed: ").nth(1))
        .filter_map(|r| r.split(',').next()?.trim().parse().ok())
        .collect()
}

fn find<'a>(run: &'a TestRun, module: &str, name: &str) -> &'a ide_exunit::TestRecord {
    run.tests()
        .iter()
        .find(|t| t.key.module == module && t.key.name == name)
        .unwrap_or_else(|| panic!("no test {module} {name}"))
}

fn print_summary(label: &str, d: &Done) {
    println!(
        "{label}: {:?} {:?} in {:?}, seed {:?}",
        d.outcome,
        d.run.counts(),
        d.elapsed,
        d.run.suites.iter().map(|s| s.info.seed).collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn library_fixture_events_and_seed() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    println!("cell: {}", cell_id(&tc));
    let r = runner(&sup);
    let p = r.prepare(&tc).expect("formatter compiles");
    println!(
        "formatter: {} (compiled now: {}, {:?})",
        p.ebin.display(),
        p.compiled,
        p.elapsed
    );
    let root = copy_fixture("library", "library");
    let before = snapshot(&root);

    let d = run(&r, &tc, &root, &[]);
    print_summary("library", &d);
    assert_eq!(d.outcome, Outcome::Passed, "{}\n{}", d.stdout, d.stderr);
    assert!(d.run.connected && d.run.vm.is_some());
    let c = d.run.counts();
    assert_eq!(
        (c.passed, c.skipped, c.failed, c.invalid),
        (22, 1, 0, 0),
        "{c:?}"
    );
    assert_eq!(d.run.suites.len(), 1);
    // The seed the formatter reports is the one ExUnit printed.
    assert_eq!(
        console_seeds(&d.stdout),
        vec![d.run.suites[0].info.seed],
        "{}",
        d.stdout
    );
    assert!(
        // 1.20: "22 passed (1 doctest, 21 tests), 1 skipped"; 1.19: "1 doctest, 22 tests,
        // 0 failures, 1 skipped".
        d.stdout.contains("1 skipped") && d.stdout.contains("1 doctest"),
        "console output kept: {}",
        d.stdout
    );
    let doctests = d
        .run
        .tests()
        .iter()
        .filter(|t| t.key.name.starts_with("doctest "))
        .count();
    assert_eq!(doctests, 1);
    for t in d.run.tests() {
        assert!(t.key.file.is_some() && t.key.line.is_some(), "{t:?}");
        assert!(t.result.is_some(), "{t:?}");
    }
    let skipped = d
        .run
        .tests()
        .iter()
        .find(|t| matches!(t.status, Status::Skipped(_)))
        .unwrap();
    assert_eq!(skipped.key.module, "SampleBank.MoneyTest");
    // The test model's suite directory is the project.
    assert_eq!(
        d.run.suites[0].app_dir.canonicalize().unwrap(),
        root.canonicalize().unwrap()
    );

    // An explicit seed is used and reported.
    let d2 = run(&r, &tc, &root, &["--seed", "4242"]);
    assert_eq!(d2.outcome, Outcome::Passed);
    assert_eq!(d2.run.suites[0].info.seed, 4242);
    assert_eq!(console_seeds(&d2.stdout), vec![4242]);
    assert_unchanged(&root, &before);
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn umbrella_fixture_failures_reruns_and_seed() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    println!("cell: {}", cell_id(&tc));
    let r = runner(&sup);
    let root = copy_fixture("umbrella", "umbrella");
    let before = snapshot(&root);

    // Plain run from the root: passes, failing tests excluded.
    let d = run(&r, &tc, &root, &[]);
    print_summary("umbrella (default)", &d);
    assert_eq!(d.outcome, Outcome::Passed, "{}\n{}", d.stdout, d.stderr);
    assert_eq!(d.run.suites.len(), 2);
    assert!(d.run.counts().excluded >= 11, "{:?}", d.run.counts());
    // The project's own formatter (notify's test_helper) still ran.
    assert!(
        d.stdout.contains("notify-counting-formatter: "),
        "project formatter kept: {}",
        d.stdout
    );

    // With the failing tests.
    let d = run(&r, &tc, &root, &["--include", "iridis_failing"]);
    print_summary("umbrella (failing)", &d);
    assert_eq!(d.outcome, Outcome::Failed);
    let run_ = &d.run;
    assert_eq!(run_.suites.len(), 2);
    let seed = run_.suites[0].info.seed;
    assert_eq!(
        run_.suites[1].info.seed, seed,
        "umbrella apps share the seed"
    );
    assert_eq!(console_seeds(&d.stdout), vec![seed, seed]);
    assert!(
        run_.suites[0]
            .info
            .include
            .iter()
            .any(|f| f == "iridis_failing")
    );
    let apps: Vec<_> = run_
        .suites
        .iter()
        .map(|s| s.info.app.clone().unwrap())
        .collect();
    assert_eq!(apps, vec!["ledger", "notify"]);
    for s in &run_.suites {
        assert!(
            s.app_dir
                .ends_with(Path::new("apps").join(s.info.app.as_ref().unwrap()))
        );
    }
    let c = run_.counts();
    assert_eq!((c.failed, c.invalid, c.skipped), (8, 2, 2), "{c:?}");

    // Structured assertion.
    let a = find(
        run_,
        "Ledger.FailingTest",
        "test assertion with left and right",
    );
    assert_eq!(a.status, Status::Failed);
    let f = &a.failures()[0];
    assert_eq!(f.kind, "error");
    assert_eq!(f.exception.as_deref(), Some("ExUnit.AssertionError"));
    let asr = f.assertion.as_ref().unwrap();
    assert_eq!(asr.left.as_deref(), Some("10"));
    assert_eq!(asr.right.as_deref(), Some("11"));
    assert!(asr.expr.as_deref().unwrap().contains("Ledger.total"));
    assert!(f.stacktrace.iter().any(|fr| {
        fr.line == Some(13)
            && fr
                .file
                .as_deref()
                .is_some_and(|p| p.ends_with("failing_test.exs"))
    }));
    let formatted = a.result.as_ref().unwrap().formatted.as_deref().unwrap();
    assert!(
        formatted.contains("Assertion with == failed"),
        "{formatted}"
    );

    let st = find(run_, "Notify.FailingTest", "test struct comparison");
    let asr = st.failures()[0].assertion.as_ref().unwrap();
    assert!(asr.left.as_deref().unwrap().contains("rent"));
    assert!(asr.right.as_deref().unwrap().contains("food"));

    let raised = find(run_, "Ledger.FailingTest", "test raises").failures()[0].clone();
    assert_eq!(raised.exception.as_deref(), Some("ArgumentError"));
    assert_eq!(raised.message.as_deref(), Some("ledger is closed"));
    let thrown = &find(run_, "Ledger.FailingTest", "test throws").failures()[0];
    assert_eq!(thrown.kind, "throw");
    assert_eq!(thrown.message.as_deref(), Some("{:unexpected, :value}"));
    let exited = &find(run_, "Ledger.FailingTest", "test exits").failures()[0];
    assert_eq!(exited.kind, "exit");
    let logs = &find(run_, "Ledger.FailingTest", "test fails with captured logs")
        .result
        .as_ref()
        .unwrap()
        .logs;
    assert!(logs.contains("disk full"), "{logs}");

    // Invalid: setup_all failed.
    let inv = find(run_, "Ledger.InvalidTest", "test never runs (invalid) one");
    assert!(matches!(inv.status, Status::Invalid(_)), "{:?}", inv.status);
    assert!(run_.module_failures.iter().any(|m| {
        m.module == "Ledger.InvalidTest"
            && m.formatted
                .as_deref()
                .is_some_and(|f| f.contains("setup_all failed on purpose"))
    }));

    // Duplicate test names in distinct modules have distinct keys.
    let dup: Vec<_> = run_
        .tests()
        .iter()
        .filter(|t| t.key.name == "test formats amount")
        .collect();
    assert_eq!(dup.len(), 4, "{dup:?}");
    let mut keys: Vec<_> = dup.iter().map(|t| &t.key).collect();
    keys.dedup();
    assert_eq!(keys.len(), 4);

    // --- Rerun test (same seed): the seeded random value is reproduced.
    let seeded = find(run_, "Ledger.FailingTest", "test seeded randomness");
    let value = |out: &str| {
        // The line can follow ExUnit's progress dots.
        out.lines().find_map(|l| {
            let v = l.split("seeded random value: ").nth(1)?;
            Some(
                v.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>(),
            )
        })
    };
    let original_value = value(&d.stdout).expect("value printed");
    let cmd = run_.rerun_test(&seeded.key).unwrap();
    println!(
        "rerun test: (cd {}) {}",
        cmd.request.cwd.display(),
        cmd.display()
    );
    assert_eq!(cmd.kind, RerunKind::Test);
    assert!(cmd.request.cwd.ends_with("apps/ledger"));
    assert_eq!(
        cmd.request.args,
        vec![
            "test/ledger/failing_test.exs:34",
            "--seed",
            &seed.to_string()
        ]
    );
    let re = run(&r, &tc, &cmd.request.cwd, &as_strs(&cmd.request.args));
    assert_eq!(re.outcome, Outcome::Failed);
    assert_eq!(re.run.counts().failed, 1);
    assert_eq!(re.run.counts().passed, 0, "only the selected test ran");
    assert_eq!(re.run.suites[0].info.seed, seed);
    assert_eq!(value(&re.stdout).as_deref(), Some(original_value.as_str()));

    // Ambiguous location (three tests on one line): selected by name.
    let generated = find(run_, "Notify.GeneratedTest", "test generated 2");
    let cmd = run_.rerun_test(&generated.key).unwrap();
    println!("rerun generated: {}", cmd.display());
    assert_eq!(
        cmd.request.args,
        vec![
            "test/notify/generated_test.exs",
            "--only",
            "test:test generated 2",
            "--seed",
            &seed.to_string()
        ]
    );
    let re = run(&r, &tc, &cmd.request.cwd, &as_strs(&cmd.request.args));
    assert_eq!(re.outcome, Outcome::Passed);
    let ran: Vec<_> = re
        .run
        .tests()
        .iter()
        .filter(|t| t.status == Status::Passed)
        .map(|t| t.key.name.as_str())
        .collect();
    assert_eq!(ran, vec!["test generated 2"]);

    // --- Rerun original selection (same seed): same per-module order.
    let cmd = run_.rerun_selection().unwrap();
    println!(
        "rerun selection: (cd {}) {}",
        cmd.request.cwd.display(),
        cmd.display()
    );
    assert_eq!(
        cmd.request.args,
        vec!["--include", "iridis_failing", "--seed", &seed.to_string()]
    );
    let re = run(&r, &tc, &cmd.request.cwd, &as_strs(&cmd.request.args));
    assert_eq!(per_module_order(&re.events), per_module_order(&d.events));
    assert_eq!(re.run.counts(), d.run.counts());

    // --- Rerun all failed: exactly the failed and invalid tests again.
    let cmd = run_.rerun_failed().unwrap();
    println!(
        "rerun failed: (cd {}) {}",
        cmd.request.cwd.display(),
        cmd.display()
    );
    let re = run(&r, &tc, &cmd.request.cwd, &as_strs(&cmd.request.args));
    let failed = |run: &TestRun| {
        let mut v: Vec<_> = run.failed().map(|t| t.key.clone()).collect();
        v.sort_by(|a, b| (&a.module, &a.name).cmp(&(&b.module, &b.name)));
        v
    };
    assert_eq!(failed(&re.run), failed(run_));
    assert_eq!(re.run.counts().passed, 0, "only the failures ran");

    // Latency of this run's events, host-received minus formatter timestamp.
    let mut lat: Vec<i64> = d
        .events
        .iter()
        .filter(|(e, _)| e.at_us() > 0)
        .map(|(e, rcv)| rcv - e.at_us())
        .collect();
    lat.sort_unstable();
    println!(
        "event latency (µs): p50 {} p95 {} max {} over {}",
        lat[lat.len() / 2],
        lat[lat.len() * 95 / 100],
        lat[lat.len() - 1],
        lat.len()
    );
    assert_unchanged(&root, &before);
}

fn as_strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// For each module, the order its tests finished in.
fn per_module_order(events: &[(Event, i64)]) -> BTreeMap<String, Vec<String>> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (e, _) in events {
        if let Event::TestFinished(t) = e {
            m.entry(t.id.module.clone())
                .or_default()
                .push(t.id.name.clone());
        }
    }
    m
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn umbrella_app_directory_run_keeps_project_formatters() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    let r = runner(&sup);
    let root = copy_fixture("umbrella", "umbrella-app");
    let before = snapshot(&root);
    let app = root.join("apps/notify");
    let started = r
        .start(
            &tc,
            RunRequest::new(&app, Vec::<String>::new()),
            &RunOptions::default(),
        )
        .unwrap();
    assert!(
        matches!(started.formatters().source, FormatterSource::File(ref p, _) if p.ends_with("test/test_helper.exs")),
        "{:?}",
        started.formatters()
    );
    assert_eq!(
        started.formatters().formatters,
        vec!["ExUnit.CLIFormatter", "Notify.CountingFormatter"]
    );
    println!("spawned: {}", started.command_line().join(" "));
    let d = finish(started, Instant::now());
    print_summary("notify app", &d);
    assert_eq!(d.outcome, Outcome::Passed);
    assert!(
        d.stdout.contains("notify-counting-formatter: 8 tests"),
        "{}",
        d.stdout
    );
    assert_eq!(d.run.counts().excluded, 2);
    let t = find(&d.run, "NotifyTest", "test formats amount");
    let cmd = d.run.rerun_test(&t.key).unwrap();
    assert_eq!(cmd.request.args[0], "test/notify_test.exs:7");
    assert_unchanged(&root, &before);
}

/// A throwaway Mix project with `tests` sync tests per module; each sleeps `sleep_ms`.
fn generated_project(tag: &str, modules: usize, tests: usize, sleep_ms: u64) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exunit-{tag}-{}", std::process::id()))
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
        "defmodule Generated do\nend\n",
    )
    .unwrap();
    std::fs::write(root.join("test/test_helper.exs"), "ExUnit.start()\n").unwrap();
    for m in 0..modules {
        let mut s = format!("defmodule Generated{m}Test do\n  use ExUnit.Case, async: true\n");
        for t in 0..tests {
            if sleep_ms > 0 {
                s.push_str(&format!(
                    "  test \"t{t}\" do\n    Process.sleep({sleep_ms})\n    assert {t} == {t}\n  end\n"
                ));
            } else {
                s.push_str(&format!("  test \"t{t}\", do: assert({t} == {t})\n"));
            }
        }
        s.push_str("end\n");
        std::fs::write(root.join(format!("test/generated_{m}_test.exs")), s).unwrap();
    }
    root
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn cancel_mid_run_is_never_a_pass() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    let r = runner(&sup);
    let root = generated_project("cancel", 1, 40, 100);
    let before = snapshot(&root);
    let mut run_ = r
        .start(
            &tc,
            RunRequest::new(&root, Vec::<String>::new()),
            &RunOptions::default(),
        )
        .unwrap();
    let canceller = run_.canceller();
    let t0 = Instant::now();
    let mut outcome = None;
    let mut cancel_at = None;
    while outcome.is_none() {
        match run_.next_event(Duration::from_secs(60)) {
            Some(RunEvent::Test { event, .. })
                if matches!(*event, Event::TestFinished(_)) && cancel_at.is_none() =>
            {
                if run_.model().counts().passed >= 3 {
                    cancel_at = Some(Instant::now());
                    canceller.cancel();
                }
            }
            Some(RunEvent::Finished(o)) => outcome = Some(o),
            Some(_) => {}
            None => panic!("no progress"),
        }
    }
    let m = run_.model();
    let c = m.counts();
    println!(
        "cancel: {outcome:?} {c:?}; cancel took {:?}; run {:?}",
        cancel_at.unwrap().elapsed(),
        t0.elapsed()
    );
    assert_eq!(outcome, Some(Outcome::Cancelled));
    assert!(c.passed >= 3 && c.passed < 40, "{c:?}");
    assert!(c.not_run + c.interrupted > 0, "{c:?}");
    assert_eq!(c.in_progress, 0);
    assert_unchanged(&root, &before);
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn host_vanishing_does_not_fail_the_test_run() {
    use ide_exunit::event::{ENV_PREFIX, PROTOCOL_ID, PROTOCOL_VERSION};
    use ide_runtime::channel::{ChannelConfig, Encoding, Incoming, Listener};
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    let r = runner(&sup);
    let prepared = r.prepare(&tc).unwrap();
    let root = generated_project("vanish", 2, 30, 5);
    let listener = Listener::bind(ChannelConfig {
        env_prefix: ENV_PREFIX,
        protocol: PROTOCOL_ID,
        protocol_versions: (PROTOCOL_VERSION, PROTOCOL_VERSION),
        encodings: &[Encoding::ETF],
        allow_reconnect: false,
        ..ChannelConfig::default()
    })
    .unwrap();
    let mut spec = tc
        .command(ToolKind::Mix)
        .unwrap()
        .args([
            "test",
            "--formatter",
            "Iridis.ExUnitFormatter",
            "--formatter",
            "ExUnit.CLIFormatter",
        ])
        .cwd(&root)
        .env("MIX_ENV", "test")
        .stdout(ide_proc::StdioMode::Piped)
        .stderr(ide_proc::StdioMode::Piped);
    for (k, v) in ide_exunit::formatter::injection_env(&prepared.ebin, None).unwrap() {
        spec = spec.env(k, v);
    }
    for (k, v) in listener.env_vars() {
        spec = spec.env(k, v);
    }
    let mut p = sup.spawn(&spec).unwrap();
    let mut out = p.take_stdout().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut out, &mut s).unwrap();
        s
    });
    let conn = listener
        .accept(Duration::from_secs(60))
        .expect("formatter connects");
    // Take a few test events, then vanish without DETACH.
    let mut finished = 0;
    while finished < 3 {
        match conn.recv_timeout(Duration::from_secs(60)).unwrap() {
            Incoming::Event(m) => {
                if let Ok(Event::TestFinished(_)) = Event::decode(m.method, &m.payload) {
                    finished += 1;
                }
            }
            other => panic!("{other:?}"),
        }
    }
    drop(conn);
    drop(listener);
    let exit = p
        .wait_timeout(Duration::from_secs(120))
        .unwrap()
        .expect("exits");
    let stdout = reader.join().unwrap();
    println!("host vanished after 3 results; mix test exit {exit:?}");
    assert_eq!(exit, ide_proc::ExitInfo::Code(0), "{stdout}");
    assert!(
        stdout.contains("60 tests, 0 failures") || stdout.contains("60 passed"),
        "{stdout}"
    );
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn compile_errors_are_startup_failures() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    let r = runner(&sup);
    // A test file that does not compile: the suite starts, then Mix aborts it.
    let root = generated_project("loadfail", 1, 2, 0);
    std::fs::write(
        root.join("test/broken_test.exs"),
        "defmodule BrokenTest do\n  use ExUnit.Case\n  test \"x\", do: undefined_fun()\nend\n",
    )
    .unwrap();
    let d = run(&r, &tc, &root, &[]);
    print_summary("test file compile error", &d);
    assert_eq!(
        d.outcome,
        Outcome::StartupFailed,
        "{}\n{}",
        d.stdout,
        d.stderr
    );
    assert!(d.run.connected);
    // A project that does not compile: no suite at all.
    let root = generated_project("compilefail", 1, 2, 0);
    std::fs::write(
        root.join("lib/generated.ex"),
        "defmodule Generated do\n  def x, do: (\nend\n",
    )
    .unwrap();
    let d = run(&r, &tc, &root, &[]);
    print_summary("project compile error", &d);
    assert_eq!(d.outcome, Outcome::StartupFailed);
    assert!(d.run.connected, "the VM connected before Mix compiled");
    assert!(d.run.suites.is_empty());
}

/// Measures formatter overhead and event latency on 1,000 trivial tests (docs/perf/
/// a-11-exunit.md). Needs `IRIDIS_EXUNIT_PERF=1` as well.
#[test]
#[ignore = "perf measurement; needs Elixir/OTP on PATH and IRIDIS_EXUNIT_PERF=1"]
fn perf_thousand_tests() {
    if !std::env::var("IRIDIS_EXUNIT_PERF").is_ok_and(|v| v == "1") {
        eprintln!("skipped: set IRIDIS_EXUNIT_PERF=1");
        return;
    }
    let sup = Supervisor::new();
    let tc = toolchain(&sup);
    println!("cell: {}", cell_id(&tc));
    let r = runner(&sup);
    let root = generated_project("perf", 20, 50, 0);
    let rounds: usize = std::env::var("IRIDIS_EXUNIT_PERF_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);
    // Compile once.
    let warm = run(&r, &tc, &root, &[]);
    assert_eq!(warm.outcome, Outcome::Passed);
    assert_eq!(warm.run.counts().passed, 1000);

    let plain = |args: &[&str]| -> (Duration, u64) {
        let spec = tc
            .command(ToolKind::Mix)
            .unwrap()
            .arg("test")
            .args(args)
            .cwd(&root)
            .env("MIX_ENV", "test")
            .stdout(ide_proc::StdioMode::Piped)
            .stderr(ide_proc::StdioMode::Null);
        let t0 = Instant::now();
        let mut p = sup.spawn(&spec).unwrap();
        let mut out = p.take_stdout().unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut out, &mut s).unwrap();
        assert_eq!(p.wait().unwrap(), ide_proc::ExitInfo::Code(0));
        let run_us = s
            .lines()
            .find_map(|l| l.strip_prefix("Finished in "))
            .and_then(|r| r.split(' ').next()?.parse::<f64>().ok())
            .map_or(0, |secs| (secs * 1e6) as u64);
        (t0.elapsed(), run_us)
    };

    let mut with_wall = Vec::new();
    let mut with_run = Vec::new();
    let mut without_wall = Vec::new();
    let mut without_run = Vec::new();
    let mut lat_finished: Vec<i64> = Vec::new();
    for i in 0..rounds {
        let seed = (1000 + i).to_string();
        let (w, run_us) = plain(&["--seed", &seed]);
        without_wall.push(w);
        without_run.push(run_us);
        let d = run(&r, &tc, &root, &["--seed", &seed]);
        assert_eq!(d.outcome, Outcome::Passed);
        with_wall.push(d.elapsed);
        with_run.push(d.run.suites[0].times.unwrap().run_us.unwrap());
        for (e, rcv) in &d.events {
            if let Event::TestFinished(t) = e {
                assert_eq!(t.state, TestState::Passed);
                lat_finished.push(rcv - t.id.at_us);
            }
        }
    }
    with_wall.sort();
    without_wall.sort();
    with_run.sort();
    without_run.sort();
    lat_finished.sort_unstable();
    let med = |v: &[Duration]| v[v.len() / 2];
    let medu = |v: &[u64]| v[v.len() / 2];
    let pct = |p: usize| lat_finished[(lat_finished.len() * p / 100).min(lat_finished.len() - 1)];
    println!("rounds: {rounds}, 1000 tests each (20 async modules x 50)");
    println!(
        "wall, mix test end to end: with formatter median {:?} (min {:?}), without {:?} (min {:?})",
        med(&with_wall),
        with_wall[0],
        med(&without_wall),
        without_wall[0]
    );
    println!(
        "ExUnit run time (suite_finished run_us / console): with median {} µs, without {} µs",
        medu(&with_run),
        medu(&without_run)
    );
    let per_test =
        (med(&with_wall).as_secs_f64() - med(&without_wall).as_secs_f64()) * 1e6 / 1000.0;
    println!("per-test overhead (wall medians): {per_test:.1} µs");
    println!(
        "test_finished → host received (µs) over {}: p50 {} p95 {} p99 {} max {}",
        lat_finished.len(),
        pct(50),
        pct(95),
        pct(99),
        lat_finished[lat_finished.len() - 1]
    );
}
