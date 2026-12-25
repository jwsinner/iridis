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
    request_for(TEST_FILE, TEST_LINE)
}

fn request_for(file: &str, line: u32) -> RunRequest {
    let mut loc = String::from(file);
    loc.push(':');
    loc.push_str(&line.to_string());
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
    /// What the run sent while the test waited for a stop (kept for [`Debugged::finish`]).
    tests: Vec<Event>,
    output: String,
    finished: Option<Outcome>,
    /// Stops already returned by [`paused_at`] (process, line): one resumed a moment ago may
    /// still be in the snapshot.
    seen: Vec<(ide_debug::model::ProcessHandle, Option<u32>)>,
}

fn debug_run(bps: &[(&str, u32)]) -> Debugged {
    debug_run_of(request(), bps)
}

fn debug_run_of(req: RunRequest, bps: &[(&str, u32)]) -> Debugged {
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
    let run = runner().start(tc, req, &opts).unwrap();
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
        tests: Vec::new(),
        output: String::new(),
        finished: None,
        seen: Vec::new(),
    }
}

impl Debugged {
    /// Takes what the run sent within `wait` (one event at most).
    fn pump(&mut self, wait: Duration) {
        if self.finished.is_some() {
            std::thread::sleep(wait);
            return;
        }
        match self.run.next_event(wait) {
            Some(RunEvent::Finished(o)) => self.finished = Some(o),
            Some(RunEvent::Test { event, .. }) => self.tests.push(*event),
            Some(RunEvent::Output { bytes, .. }) => {
                let t = String::from_utf8_lossy(&bytes);
                eprint!("{t}");
                self.output.push_str(&t);
            }
            _ => {}
        }
    }

    /// The run's outcome and test events (those seen while waiting for stops included).
    fn finish(&mut self, deadline: Duration) -> (Outcome, Vec<Event>) {
        let end = Instant::now() + deadline;
        while self.finished.is_none() {
            assert!(Instant::now() < end, "the run did not finish");
            self.pump(Duration::from_millis(200));
        }
        (self.finished.unwrap(), std::mem::take(&mut self.tests))
    }

    /// Fails the test now, saying why, with no VM left behind for the next test: the run
    /// is cancelled and waited for before the panic.
    fn fail(&mut self, why: String) -> ! {
        let snap = self.session.snapshot();
        self.run.canceller().cancel();
        let end = Instant::now() + W;
        while self.finished.is_none() && Instant::now() < end {
            self.pump(Duration::from_millis(100));
        }
        let tail: String = {
            let lines: Vec<&str> = self.output.lines().collect();
            lines[lines.len().saturating_sub(40)..].join("\n")
        };
        panic!(
            "{why} after {:.1} s (load {}); link {:?}; breakpoints {:?}; paused at {:?}; \
             run output (last 40 lines):\n{tail}",
            self.started.elapsed().as_secs_f64(),
            load(),
            snap.state,
            snap.breakpoints,
            snap.paused
                .iter()
                .map(|p| p.stop.paused.line)
                .collect::<Vec<_>>()
        )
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
        let p5 = paused_at(&mut d, BODY_LINE, T);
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
        let p7 = paused_at(&mut d, CONTROLLER_LINE, W);
        assert_eq!(
            p7.stop.text.get(p7.stop.paused.mfa.module),
            "Elixir.ShopWeb.ProductController"
        );
        d.session.resume(p7.handle).unwrap();

        let (o, tests) = d.finish(T);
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
    let p5 = paused_at(&mut d, BODY_LINE, T);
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
    let (o, _) = d.finish(T);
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

/// `assert_receive` in a debug run (ADR 0985): the test waits for a message from a process
/// that is paused at a breakpoint, well past ExUnit's 100 ms default; once resumed, the
/// message comes and the test passes. Before, it failed at 100 ms while the sender was
/// paused.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn assert_receive_waits_while_the_sender_is_paused() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    const FILE: &str = "test/shop_web/iridis_receive_test.exs";
    const SEND_LINE: u32 = 7;
    const TEST_AT: u32 = 10;
    std::fs::copy(
        repo().join("crates/ide-debug/tests/support/receive_test.exs"),
        source(FILE),
    )
    .unwrap();
    let mut d = debug_run_of(request_for(FILE, TEST_AT), &[(FILE, SEND_LINE)]);
    let p = paused_at(&mut d, SEND_LINE, T);
    // The test process is in `assert_receive` all this time.
    std::thread::sleep(Duration::from_millis(1500));
    d.session.resume(p.handle).unwrap();
    let (o, tests) = d.finish(T);
    drop(lock(&d.rt).take());
    let _ = std::fs::remove_file(source(FILE));
    assert_eq!(o, Outcome::Passed, "debug run: {}", d.output);
    assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
        if r.id.name.contains("assert_receive waits") && r.state == TestState::Passed)));
    eprintln!(
        "dbg08: assert_receive waited 1.5 s for a paused sender and passed; load {}",
        load()
    );
}

/// ADR 1313: a timeout written in the test (`assert_receive msg, 200`) waits too while the
/// sender is paused: the engine holds the test process, so its timer stands still. Before
/// (ADR 0985 raised only the default wait), it failed at 200 ms while the sender was paused.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_written_timeout_waits_while_the_sender_is_paused() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    const FILE: &str = "test/shop_web/iridis_receive_test.exs";
    const SEND_LINE: u32 = 17;
    const TEST_AT: u32 = 20;
    std::fs::copy(
        repo().join("crates/ide-debug/tests/support/receive_test.exs"),
        source(FILE),
    )
    .unwrap();
    let mut d = debug_run_of(request_for(FILE, TEST_AT), &[(FILE, SEND_LINE)]);
    let p = paused_at(&mut d, SEND_LINE, T);
    std::thread::sleep(Duration::from_millis(1500));
    d.session.resume(p.handle).unwrap();
    let (o, tests) = d.finish(T);
    drop(lock(&d.rt).take());
    let _ = std::fs::remove_file(source(FILE));
    assert_eq!(o, Outcome::Passed, "debug run: {}", d.output);
    assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
        if r.id.name.contains("a written timeout waits") && r.state == TestState::Passed)));
    eprintln!(
        "had: assert_receive with a written 200 ms waited 1.5 s for a paused sender and passed; load {}",
        load()
    );
}

/// ADR 1313: in a debug run with nothing paused, an `assert_receive` whose message never
/// comes fails at ExUnit's default wait, as in a plain run. Before (ADR 0985), the default
/// was raised to 5 minutes and, with `--trace`'s timeouts off, the run looked hung.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_message_that_never_comes_fails_at_once_in_a_debug_run() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    const FILE: &str = "test/shop_web/iridis_receive_test.exs";
    const TEST_AT: u32 = 26;
    std::fs::copy(
        repo().join("crates/ide-debug/tests/support/receive_test.exs"),
        source(FILE),
    )
    .unwrap();
    // A breakpoint elsewhere in the file, never reached: the run is a real debug run.
    let mut d = debug_run_of(request_for(FILE, TEST_AT), &[(FILE, 7)]);
    let t = Instant::now();
    let mut failed_at = None;
    while d.finished.is_none() && t.elapsed() < Duration::from_secs(60) {
        d.pump(Duration::from_millis(100));
        if failed_at.is_none()
            && d.tests.iter().any(|e| {
                matches!(e, Event::TestFinished(r)
                if r.id.name.contains("never comes") && r.state == TestState::Failed)
            })
        {
            failed_at = Some(t.elapsed());
        }
    }
    if d.finished.is_none() {
        d.fail("the failing assert_receive did not fail within 60 s".into());
    }
    let (o, _) = d.finish(T);
    drop(lock(&d.rt).take());
    let _ = std::fs::remove_file(source(FILE));
    assert_eq!(o, Outcome::Failed, "debug run: {}", d.output);
    assert!(
        d.output.contains("no matching message after 100ms"),
        "ExUnit's default wait: {}",
        d.output
    );
    eprintln!(
        "had: a message that never comes failed {:.1} s after the run started (the run took {:.1} s); load {}",
        failed_at.unwrap_or_default().as_secs_f64(),
        t.elapsed().as_secs_f64(),
        load()
    );
}

fn vm_alive(os_pid: &str) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(os_pid).exists()
    } else {
        false
    }
}

/// The stop at `line`, waited for at most `within`. Fails at once, saying why, when the run
/// can no longer stop there: it ended, the VM went away, the test's barrier gave up (its
/// stderr line), or a process stopped at another line first (the breakpoint at `line` was
/// not armed when its code ran).
fn paused_at(d: &mut Debugged, line: u32, within: Duration) -> ide_debug::model::Paused {
    let end = Instant::now() + within;
    loop {
        let snap = d.session.snapshot();
        let fresh = |p: &&ide_debug::model::Paused| {
            !p.resuming && !d.seen.contains(&(p.handle, p.stop.paused.line))
        };
        if let Some(p) = snap
            .paused
            .iter()
            .filter(fresh)
            .find(|p| p.stop.paused.line == Some(line))
        {
            d.seen.push((p.handle, p.stop.paused.line));
            return p.clone();
        }
        if let Some(p) = snap.paused.iter().find(fresh) {
            d.fail(format!(
                "stopped at line {:?} while waiting for line {line}: the breakpoint at {line} \
                 was not armed when its code ran",
                p.stop.paused.line
            ));
        }
        if let LinkState::Lost(why) = &snap.state {
            let why = why.clone();
            d.fail(format!("no stop at line {line}: the link was lost ({why})"));
        }
        if let Some(o) = d.finished {
            d.fail(format!(
                "no stop at line {line}: the run ended first ({o:?})"
            ));
        }
        if let Some(l) = d.output.lines().find(|l| l.starts_with("Iridis: ")) {
            let l = l.to_owned();
            d.fail(format!("no stop at line {line}: the barrier gave up ({l})"));
        }
        if Instant::now() >= end {
            d.fail(format!("no stop at line {line} within {within:?}"));
        }
        d.pump(Duration::from_millis(20));
    }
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
    let _p5 = paused_at(&mut d, BODY_LINE, T);
    let os_pid = lock(&d.rt)
        .as_ref()
        .map(|rs| rs.info().os_pid.clone())
        .expect("attached");
    let t = Instant::now();
    d.run.canceller().cancel();
    let (o, _) = d.finish(T);
    let stop_ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(o, Outcome::Cancelled);
    drop(lock(&d.rt).take());
    assert!(!vm_alive(&os_pid), "VM {os_pid} is gone");
    eprintln!(
        "dbg08: cancel while paused, no detach -> Finished(Cancelled) {stop_ms:.0} ms; load {}",
        load()
    );
}

/// Hardening AG: the step-call test file, copied into the fixture.
const STEP_CALL_FILE: &str = "test/shop_web/iridis_step_call_test.exs";
const STEP_CALL_SRC: &str = include_str!("support/step_call_test.exs");
const STEPPING_SRC: &str = include_str!("support/stepping.ex");
const STEPPING: &str = "lib/shop/stepping.ex";

/// The 1-based line of the first line of `text` containing `needle`.
fn line_in(text: &str, needle: &str) -> u32 {
    text.lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle:?}")) as u32
        + 1
}

/// How many times the step tests run their scenario (`IRIDIS_REPEAT`, default 1): their
/// races are timing-dependent, so hardening runs them 20 times in one VM's fixture.
fn repeats() -> usize {
    std::env::var("IRIDIS_REPEAT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

/// `Shop.Stepping.Counter.handle_call/3`'s first line (`total = total + n`).
fn counter_line() -> u32 {
    let at = line_in(STEPPING_SRC, "def handle_call({:add, n}, _from, total)");
    at + 1
}

/// Runs the step-call test at `marker`'s test, stops the test at the call line, steps
/// (`into`: step into, else step over with a breakpoint in the server), keeps the server
/// paused 2.5 s (the call's timeout is 1 s), resumes it, and returns the run's outcome and
/// whether the test stopped at its next line after the call.
fn step_call(marker: &str, into: bool) -> (Outcome, Vec<Event>, bool, String) {
    step_call_paused(marker, into, Duration::from_millis(2500))
}

/// [`step_call`] with the server paused for `pause`.
fn step_call_paused(
    marker: &str,
    into: bool,
    pause: Duration,
) -> (Outcome, Vec<Event>, bool, String) {
    std::fs::write(source(STEP_CALL_FILE), STEP_CALL_SRC).unwrap();
    let call = line_in(STEP_CALL_SRC, marker);
    let test_at = call - 1;
    let server = counter_line();
    let mut bps = vec![(STEP_CALL_FILE, call)];
    if !into {
        bps.push((STEPPING, server));
    }
    let mut d = debug_run_of(request_for(STEP_CALL_FILE, test_at), &bps);
    let p = paused_at(&mut d, call, T);
    if into {
        d.session.step_into(p.handle).unwrap();
    } else {
        d.session.step_over(p.handle).unwrap();
    }
    let s = paused_at(&mut d, server, W);
    std::thread::sleep(pause);
    d.session.resume(s.handle).unwrap();
    // The test's step goes on once the reply came: it stops at the line after the call.
    let end = Instant::now() + W;
    let mut next = false;
    while Instant::now() < end && d.finished.is_none() {
        let snap = d.session.snapshot();
        if let Some(q) = snap
            .paused
            .iter()
            .find(|q| !q.resuming && q.stop.paused.line == Some(call + 1))
        {
            next = true;
            d.session.resume(q.handle).unwrap();
            break;
        }
        d.pump(Duration::from_millis(20));
    }
    let (o, tests) = d.finish(T);
    drop(lock(&d.rt).take());
    let _ = std::fs::remove_file(source(STEP_CALL_FILE));
    (o, tests, next, std::mem::take(&mut d.output))
}

/// Hardening AG, finding 1 (ADR 1340): the test, stopped at a `GenServer.call(…, 1000)`,
/// steps into it; the step follows into the server, which stops there. While the server is
/// paused (2.5 s), the stepping test is held too, so its call does not time out: once the
/// server is resumed, the test stops at its next line and passes. Before, a stepping
/// process was never held, and the call exited with a timeout after 1 s.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_test_stepping_into_a_genserver_call_waits_while_the_server_is_paused() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    for _ in 0..repeats() {
        let (o, tests, next, output) = step_call("# step-into", true);
        assert!(next, "the test stopped after the call: {output}");
        assert_eq!(o, Outcome::Passed, "debug run: {output}");
        assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
            if r.id.name.contains("stepped into waits") && r.state == TestState::Passed)));
        eprintln!(
            "hag: step into a GenServer.call (1 s timeout), server paused 2.5 s: passed; load {}",
            load()
        );
    }
}

/// The same with step over: the server stops at its own breakpoint while the test's step
/// over the call is in flight.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_test_stepping_over_a_genserver_call_waits_while_the_server_is_paused() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    for _ in 0..repeats() {
        let (o, tests, next, output) = step_call("# step-over", false);
        assert!(next, "the test stopped after the call: {output}");
        assert_eq!(o, Outcome::Passed, "debug run: {output}");
        assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
            if r.id.name.contains("stepped over waits") && r.state == TestState::Passed)));
        eprintln!(
            "hag: step over a GenServer.call (1 s timeout), server paused 2.5 s: passed; load {}",
            load()
        );
    }
}

/// Hardening AN, finding 1 (ADR 1410): the test starts `:timer.send_interval(20, :tick)`
/// and steps over `GenServer.call(…, 200)`; the server stops at its breakpoint and stays
/// paused 5 s. The ticks reach the test every 20 ms, and its call ignores them: it stays
/// held, so the call does not time out, and once the server is resumed the test stops at
/// its next line and passes. Before, each tick let it run until the next look (10 ms), so
/// its 200 ms ran out while the server was still paused.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_test_stepping_over_a_call_waits_while_other_messages_arrive() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    for _ in 0..repeats() {
        let (o, tests, next, output) =
            step_call_paused("# ticks-call", false, Duration::from_secs(5));
        assert!(next, "the test stopped after the call: {output}");
        assert_eq!(o, Outcome::Passed, "debug run: {output}");
        assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
            if r.id.name.contains("ticks arriving") && r.state == TestState::Passed)));
        eprintln!(
            "han: step over a GenServer.call (200 ms timeout) with a tick every 20 ms, server paused 5 s: passed; load {}",
            load()
        );
    }
}

/// Hardening AG, finding 1's second case (ADR 1340): the sender is paused while the test
/// waits in `assert_receive` (100 ms), and the user steps the sender over a line that takes
/// 300 ms. The test stays held while that step runs (for up to 2 s), so it passes. Before,
/// a step in flight released every test, and the test failed at 100 ms.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_step_in_the_sender_keeps_the_test_held() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    for _ in 0..repeats() {
        std::fs::write(source(STEP_CALL_FILE), STEP_CALL_SRC).unwrap();
        let slow = line_in(STEP_CALL_SRC, "# slow line");
        let test_at = line_in(STEP_CALL_SRC, "a step in the sender holds the test");
        let mut d = debug_run_of(
            request_for(STEP_CALL_FILE, test_at),
            &[(STEP_CALL_FILE, slow)],
        );
        let p = paused_at(&mut d, slow, T);
        d.session.step_over(p.handle).unwrap();
        let q = paused_at(&mut d, slow + 1, W);
        d.session.resume(q.handle).unwrap();
        let (o, tests) = d.finish(T);
        drop(lock(&d.rt).take());
        let _ = std::fs::remove_file(source(STEP_CALL_FILE));
        assert_eq!(o, Outcome::Passed, "debug run: {}", d.output);
        assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
            if r.id.name.contains("a step in the sender") && r.state == TestState::Passed)));
        eprintln!(
            "hag: the sender stepped over a 300 ms line while the test waited (100 ms): passed; load {}",
            load()
        );
    }
}

/// The stops at every one of `lines` (one process each), waited for at most `within`, in
/// the order of `lines`; another fresh stop fails the test.
fn paused_all(d: &mut Debugged, lines: &[u32], within: Duration) -> Vec<ide_debug::model::Paused> {
    let end = Instant::now() + within;
    loop {
        let snap = d.session.snapshot();
        let fresh: Vec<_> = snap
            .paused
            .iter()
            .filter(|p| !p.resuming && !d.seen.contains(&(p.handle, p.stop.paused.line)))
            .cloned()
            .collect();
        if let Some(p) = fresh
            .iter()
            .find(|p| !p.stop.paused.line.is_some_and(|l| lines.contains(&l)))
        {
            d.fail(format!(
                "stopped at line {:?} while waiting for lines {lines:?}",
                p.stop.paused.line
            ));
        }
        let found: Vec<_> = lines
            .iter()
            .filter_map(|l| fresh.iter().find(|p| p.stop.paused.line == Some(*l)))
            .cloned()
            .collect();
        if found.len() == lines.len() {
            for p in &found {
                d.seen.push((p.handle, p.stop.paused.line));
            }
            return found;
        }
        if let Some(o) = d.finished {
            d.fail(format!(
                "no stops at lines {lines:?}: the run ended first ({o:?})"
            ));
        }
        if Instant::now() >= end {
            d.fail(format!("no stops at lines {lines:?} within {within:?}"));
        }
        d.pump(Duration::from_millis(20));
    }
}

/// Hardening AJ, finding 2 (ADR 1371): a task the test started is paused at its own
/// breakpoint, and the test, stopped at its own, steps over `Process.sleep(50)` and a line
/// that computes; each step reaches its next line. Then it steps over `Task.await(task)`
/// while the task is still paused: the test waits there, held, for 5.5 s (longer than
/// `Task.await`'s 5 s), the task is resumed, and the test stops at its next line and
/// passes. Before, with the task paused the stepping test was held whatever its line, so
/// the first step never reached its line.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_test_stepping_while_a_task_is_paused_runs_its_lines() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    for _ in 0..repeats() {
        std::fs::write(source(STEP_CALL_FILE), STEP_CALL_SRC).unwrap();
        let task_line = line_in(STEP_CALL_SRC, "# task line");
        let sleep_line = line_in(STEP_CALL_SRC, "# test sleep line");
        let busy_line = line_in(STEP_CALL_SRC, "# busy line");
        let await_line = line_in(STEP_CALL_SRC, "# await line");
        let assert_line = line_in(STEP_CALL_SRC, "# assert line");
        let test_at = line_in(
            STEP_CALL_SRC,
            "a step in the test runs while a task is paused",
        );
        let mut d = debug_run_of(
            request_for(STEP_CALL_FILE, test_at),
            &[(STEP_CALL_FILE, task_line), (STEP_CALL_FILE, sleep_line)],
        );
        let both = paused_all(&mut d, &[task_line, sleep_line], T);
        let (task, test) = (both[0].clone(), both[1].clone());
        let step = Duration::from_secs(3);
        let t = Instant::now();
        d.session.step_over(test.handle).unwrap();
        let p = paused_at(&mut d, busy_line, step);
        let over_sleep = t.elapsed();
        let t = Instant::now();
        d.session.step_over(p.handle).unwrap();
        let p = paused_at(&mut d, await_line, step);
        let over_busy = t.elapsed();
        d.session.step_over(p.handle).unwrap();
        std::thread::sleep(Duration::from_millis(5500));
        d.session.resume(task.handle).unwrap();
        let p = paused_at(&mut d, assert_line, W);
        d.session.resume(p.handle).unwrap();
        let (o, tests) = d.finish(T);
        drop(lock(&d.rt).take());
        let _ = std::fs::remove_file(source(STEP_CALL_FILE));
        assert_eq!(o, Outcome::Passed, "debug run: {}", d.output);
        assert!(tests.iter().any(|e| matches!(e, Event::TestFinished(r)
            if r.id.name.contains("a step in the test runs") && r.state == TestState::Passed)));
        eprintln!(
            "haj: with a task paused, step over Process.sleep(50) {over_sleep:?}, over a busy line \
             {over_busy:?}; over Task.await with the task paused 5.5 s: passed; load {}",
            load()
        );
    }
}
