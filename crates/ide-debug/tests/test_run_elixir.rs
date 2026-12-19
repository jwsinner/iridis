//! DBG-08 acceptance on a real Phoenix app: "Debug" on one test.
//!
//! `mix test <file>:<line>` runs under `+D` with the runtime helper (`ide_exunit::DebugRun`),
//! and a [`DebugSession`](ide_debug::session::DebugSession) in test-run mode binds to it:
//!
//! - a breakpoint in the test body (a module compiled in memory from the `.exs`) and one in
//!   the controller it calls both stop, set before the VM started (ADRs 0610, 0611);
//! - the result still reaches the runner's result stream (the test tree's source);
//! - cancelling while paused ends the run (`Outcome::Cancelled`) and no VM is left;
//! - start to first stop, and the run's wall time next to a plain run, are reported.
//!
//! Ignored by default (no BEAM toolchain in plain test runs):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test test_run_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_debug::model::{BpState, LinkState};
use ide_debug::session::{DebugSession, wait_for};
use ide_exunit::{
    DebugRun, Event, ExUnitRunner, FormatterCache, Outcome, Run, RunEvent, RunOptions, RunRequest,
    TestState,
};
use ide_mix::Toolchain;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_runtime::helper::{RuntimeListener, RuntimeSession};
use phoenix::*;

const TEST_FILE: &str = "test/shop_web/controllers/product_controller_test.exs";
/// `test "GET /products lists products"`; its body's first line is 5.
const TEST_LINE: u32 = 4;
const BODY_LINE: u32 = 5;
/// `products = Catalog.list_products()` in `index/2`.
const CONTROLLER_LINE: u32 = 7;

/// The toolchain resolved trusted for the shop copy (runs need a token for their folder).
fn trusted_tc() -> &'static Toolchain {
    static TC: std::sync::OnceLock<Toolchain> = std::sync::OnceLock::new();
    TC.get_or_init(|| {
        let e = env();
        let s = shop();
        let mut req = Request::trusted(&s.project);
        req.method = MethodConfig::Inherited;
        req.login_shell = LoginShell::Never;
        let tc = resolve(&e.sup, &req);
        assert!(tc.is_usable(), "{}", tc.diagnostic_text());
        // The test environment's build, once, outside the measured runs.
        let spec = tc
            .command(ide_mix::ToolKind::Mix)
            .unwrap()
            .args(["compile"])
            .cwd(&s.dir)
            .env("MIX_ENV", "test")
            .env("HEX_OFFLINE", "1");
        let mut p = e.sup.spawn(&spec).unwrap();
        let out = read_all(&mut p);
        assert_eq!(
            p.wait().unwrap(),
            ide_proc::ExitInfo::Code(0),
            "MIX_ENV=test mix compile: {out}"
        );
        tc
    })
}

fn runner() -> ExUnitRunner {
    ExUnitRunner::new(
        env().sup.clone(),
        FormatterCache::new(tmp().join("dbg08-formatter-cache")),
    )
}

fn request() -> RunRequest {
    let mut loc = String::from(TEST_FILE);
    loc.push(':');
    loc.push_str(&TEST_LINE.to_string());
    RunRequest::new(&shop().dir, [loc])
}

fn offline() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    vec![("HEX_OFFLINE".into(), "1".into())]
}

/// A debug run of the one test with the session bound in test-run mode (as the IDE does:
/// the helper's connection is accepted while the VM boots).
struct Debugged {
    run: Run,
    session: Arc<DebugSession>,
    _ui: Ui,
    /// The helper's connection (the session's transport); kept open for the run.
    rt: Arc<std::sync::Mutex<Option<RuntimeSession>>>,
    started: Instant,
}

fn debug_run(bps: &[(&str, u32)]) -> Debugged {
    let e = env();
    let tc = trusted_tc();
    let (session, ui) = start(&shop().dir);
    for (rel, line) in bps {
        set(&session, rel, *line);
    }
    let listener = RuntimeListener::bind().unwrap();
    let opts = RunOptions {
        env: offline(),
        debug: Some(DebugRun {
            helper: e.dist.clone(),
            channel_env: listener.env_vars().to_vec(),
        }),
        ..RunOptions::default()
    };
    let started = Instant::now();
    let run = runner().start(tc, request(), &opts).unwrap();
    let rt = Arc::new(std::sync::Mutex::new(None));
    {
        let (session, rt) = (session.clone(), rt.clone());
        std::thread::spawn(move || {
            let mut rs = listener.accept(T).expect("the helper connects");
            session.bind_test_run_session(&mut rs).ok();
            *lock(&rt) = Some(rs);
        });
    }
    Debugged {
        run,
        session,
        _ui: ui,
        rt,
        started,
    }
}

fn drain(run: &mut Run, deadline: Duration) -> (Outcome, Vec<Event>) {
    let end = Instant::now() + deadline;
    let mut tests = Vec::new();
    loop {
        assert!(Instant::now() < end, "the run did not finish");
        match run.next_event(Duration::from_millis(200)) {
            Some(RunEvent::Finished(o)) => return (o, tests),
            Some(RunEvent::Test { event, .. }) => tests.push(*event),
            Some(RunEvent::Output { bytes, .. }) => {
                eprint!("{}", String::from_utf8_lossy(&bytes));
            }
            _ => {}
        }
    }
}

fn passed(tests: &[Event]) -> bool {
    tests.iter().any(|e| {
        matches!(e, Event::TestFinished(r)
            if r.id.name.contains("GET /products lists products") && r.state == TestState::Passed)
    })
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn breakpoints_in_the_test_body_and_the_controller_stop() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let _ = trusted_tc();
    let body = module_of(TEST_FILE, BODY_LINE);
    assert_eq!(body, "Elixir.ShopWeb.ProductControllerTest");

    // Plain runs first: the reference for the debug run's wall time (the formatter is
    // compiled before, outside the measurement).
    runner().prepare(trusted_tc()).unwrap();
    const ROUNDS: usize = 3;
    let mut plain_ms = Vec::new();
    for _ in 0..ROUNDS {
        let t0 = Instant::now();
        let mut plain = runner()
            .start(
                trusted_tc(),
                request(),
                &RunOptions {
                    env: offline(),
                    ..RunOptions::default()
                },
            )
            .unwrap();
        let (o, tests) = drain(&mut plain, T);
        plain_ms.push(t0.elapsed().as_secs_f64() * 1e3);
        assert_eq!(o, Outcome::Passed, "plain run");
        assert!(passed(&tests));
    }

    let (mut first_stop_ms, mut debug_ms) = (Vec::new(), Vec::new());
    for _ in 0..ROUNDS {
        let mut d = debug_run(&[(TEST_FILE, BODY_LINE), (CONTROLLER, CONTROLLER_LINE)]);
        let p5 = paused_at_within(&d.session, BODY_LINE, T);
        first_stop_ms.push(d.started.elapsed().as_secs_f64() * 1e3);
        assert_eq!(
            p5.stop.text.get(p5.stop.paused.mfa.module),
            "Elixir.ShopWeb.ProductControllerTest"
        );
        // Both breakpoints are resolved (the test module from its captured bytecode).
        for (rel, line) in [(TEST_FILE, BODY_LINE), (CONTROLLER, CONTROLLER_LINE)] {
            let snap = d.session.snapshot();
            assert!(
                matches!(
                    snap.breakpoint_at(&source(rel), line).map(|b| &b.state),
                    Some(BpState::Resolved { .. })
                ),
                "{rel}:{line}: {:?}",
                snap.breakpoint_at(&source(rel), line)
            );
        }
        d.session.resume(p5.handle).unwrap();
        let p7 = paused_at_within(&d.session, CONTROLLER_LINE, W);
        assert_eq!(
            p7.stop.text.get(p7.stop.paused.mfa.module),
            "Elixir.ShopWeb.ProductController"
        );
        d.session.resume(p7.handle).unwrap();

        let (o, tests) = drain(&mut d.run, T);
        debug_ms.push(d.started.elapsed().as_secs_f64() * 1e3);
        assert_eq!(o, Outcome::Passed, "debug run");
        assert!(passed(&tests), "the result reaches the result stream");
        drop(lock(&d.rt).take());
    }
    eprintln!(
        "dbg08: plain run {}; debug run (two stops, resumed at once) {}; start -> first stop \
         {}; load {}",
        summary(&plain_ms),
        summary(&debug_ms),
        summary(&first_stop_ms),
        load()
    );
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn cancel_while_paused_ends_the_run_and_the_vm() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut d = debug_run(&[(TEST_FILE, BODY_LINE)]);
    let p5 = paused_at_within(&d.session, BODY_LINE, T);
    let os_pid = lock(&d.rt)
        .as_ref()
        .map(|rs| rs.info().os_pid.clone())
        .expect("attached");
    // The IDE's Stop on a debug test run: detach (resumes everything, removes the
    // breakpoints), then cancel the run.
    let t = Instant::now();
    d.session.detach().unwrap();
    let _ = wait_for(&d.session, W, |s| {
        matches!(s.state, LinkState::Detached | LinkState::Lost(_))
    });
    d.run.canceller().cancel();
    let (o, _) = drain(&mut d.run, T);
    let stop_ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(o, Outcome::Cancelled);
    drop(lock(&d.rt).take());
    assert!(!vm_alive(&os_pid), "VM {os_pid} is gone");
    eprintln!(
        "dbg08: cancel while paused -> Finished(Cancelled) {stop_ms:.0} ms; load {}",
        load()
    );
    let _ = p5;
}

fn vm_alive(os_pid: &str) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(os_pid).exists()
    } else {
        false
    }
}

fn paused_at_within(s: &DebugSession, line: u32, within: Duration) -> ide_debug::model::Paused {
    let snap = wait_for(s, within, |snap| {
        snap.paused
            .iter()
            .any(|p| p.stop.paused.line == Some(line) && !p.resuming)
    })
    .unwrap_or_else(|snap| {
        panic!(
            "no stop at line {line}: {:?}; breakpoints {:?}",
            snap.state, snap.breakpoints
        )
    });
    snap.paused
        .iter()
        .find(|p| p.stop.paused.line == Some(line) && !p.resuming)
        .unwrap()
        .clone()
}

/// The run dock's own Stop cancels without detaching: the VM still ends (SIGTERM, then
/// the kill after the grace period) and nothing is left.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn cancel_while_paused_without_detach_leaves_no_vm() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut d = debug_run(&[(TEST_FILE, BODY_LINE)]);
    let _p5 = paused_at_within(&d.session, BODY_LINE, T);
    let os_pid = lock(&d.rt)
        .as_ref()
        .map(|rs| rs.info().os_pid.clone())
        .expect("attached");
    let t = Instant::now();
    d.run.canceller().cancel();
    let (o, _) = drain(&mut d.run, T);
    let stop_ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(o, Outcome::Cancelled);
    drop(lock(&d.rt).take());
    assert!(!vm_alive(&os_pid), "VM {os_pid} is gone");
    eprintln!(
        "dbg08: cancel while paused, no detach -> Finished(Cancelled) {stop_ms:.0} ms; load {}",
        load()
    );
}
