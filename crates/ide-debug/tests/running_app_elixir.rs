//! DBG-09 acceptance: debug the running Phoenix app without a restart.
//!
//! - **Attach and stop:** `mix phx.server` in a copy of the `phoenix` fixture, built the way
//!   the IDE's Run builds it (`ide_runtime::helper::debug_launch`: `+D` in front of the
//!   user's `ERL_AFLAGS` on OTP 29+, then the runtime helper), serves requests with nothing
//!   attached. The debug session then attaches to that VM (same OS process), a breakpoint
//!   is set in `ProductController.index/2`, and a `curl` stops there.
//! - **Reload:** the controller is edited on disk and the next request makes Phoenix's code
//!   reloader recompile it in the VM. That same request stops at the breakpoint, which is
//!   still armed at its resolved line, and its response is the new code's. IEx's
//!   `recompile` (C-10), run in the VM, does the same.
//! - **`debug.idle_overhead`** (ADR 0494's definition): median latency of `GET
//!   /api/products` over 8 keep-alive connections for 10 s, the debuggable VM (`+D`, the
//!   engine attached and registered, no breakpoint, nothing instrumented) divided by the
//!   floor (the same command without `+D` or engine, as Run starts it with the setting
//!   off). Both VMs run at once and the bursts alternate A B B A, so a change in the
//!   machine's load hits both alike; the metric is the median of the rounds' ratios
//!   (ADR 0916).
//! - **Without `+D`** (OTP 27/28, or `debug.enable_on_launch` off): the launch leaves the
//!   flag out, the VM runs, the helper offers no debugger, and attaching reports the VM as
//!   not debuggable (the UI offers "Restart with Debugging").
//!
//! Ignored by default (no BEAM toolchain in plain test runs):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 HEX_OFFLINE=1 cargo test --release -p ide-debug \
//!     --test running_app_elixir -- --ignored --nocapture --test-threads=1
//! ```
//!
//! On an OTP 28 cell only `without_plus_d_the_app_runs_and_offers_a_restart` runs (the
//! others need the engine). Dependencies of the fixture copy come from the local Hex cache
//! (`HEX_OFFLINE=1`), never hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

use ide_debug::decode::Status;
use ide_debug::model::LinkState;
use ide_debug::session::{DebugSession, wait_for};
use ide_mix::ToolKind;
use ide_proc::{StdioMode, StopOptions};
use ide_runtime::helper::debug_launch::{self, DebugFlag, NoDebug};
use ide_runtime::helper::live::EvalRequest;
use ide_runtime::helper::{CAP_DEBUG, RunOptions, RunState, RuntimeRun};
use phoenix::*;

/// The breakpoint: `products = Catalog.list_products()` in `index/2`.
const BP_LINE: u32 = 7;
/// The JSON branch of `index/2`, edited by the reload steps (the line count stays the same).
const JSON_LINE: &str = "      \"json\" -> json(conn, %{data: Enum.map(products, &Map.take(&1, [:id, :name, :price_cents]))})";

/// `mix phx.server` the way the IDE's Run starts it: `debug` is the setting (or Debug).
struct App {
    run: RuntimeRun,
    port: u16,
    flag: DebugFlag,
    out: std::sync::mpsc::Receiver<String>,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

fn start_app(debug: bool) -> App {
    let e = env();
    let s = shop();
    let port = free_port();
    let spec =
        e.tc.command(ToolKind::Mix)
            .unwrap()
            .arg("phx.server")
            .cwd(&s.dir)
            .env("MIX_ENV", "dev")
            .env("HEX_OFFLINE", "1")
            .env("PORT", port.to_string())
            // A user's own flags, which the launch must keep.
            .env("ERL_AFLAGS", "-kernel shell_history disabled")
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
    let otp = e.tc.versions.otp.as_ref();
    let plan = debug_launch::plan(
        if debug { Ok(()) } else { Err(NoDebug::Setting) },
        otp.map(|o| o.major),
        otp.map(|o| o.full.as_str()),
    );
    let (spec, flag) = debug_launch::apply(spec, plan);
    let aflags = spec
        .get_env("ERL_AFLAGS")
        .flatten()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_owned();
    if flag.on() {
        assert_eq!(
            aflags, "+D -kernel shell_history disabled",
            "the user's flags kept"
        );
    } else {
        assert_eq!(aflags, "-kernel shell_history disabled", "no +D: {flag:?}");
    }
    let mut run = RuntimeRun::start(
        &e.sup,
        &s.project,
        &s.dir,
        spec,
        &e.dist,
        RunOptions {
            attach_timeout: T,
            ..RunOptions::default()
        },
    )
    .unwrap();
    let (tx, out) = std::sync::mpsc::channel();
    for r in [
        run.process_mut()
            .take_stdout()
            .map(|r| Box::new(r) as Box<dyn Read + Send>),
        run.process_mut()
            .take_stderr()
            .map(|r| Box::new(r) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut r = r;
            let mut buf = [0u8; 8192];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0
                    || tx
                        .send(String::from_utf8_lossy(&buf[..n]).into_owned())
                        .is_err()
                {
                    break;
                }
            }
        });
    }
    let mut app = App {
        run,
        port,
        flag,
        out,
    };
    if *app.run.state() == RunState::Starting {
        let state = app.run.wait_attached(T).clone();
        if state != RunState::Attached {
            panic!("helper did not attach: {state:?}\n{}", app.output());
        }
    }
    let deadline = Instant::now() + T;
    while get(port, "/api/products").0 != 200 {
        assert!(
            Instant::now() < deadline,
            "the server did not start\n{}",
            app.output()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    app
}

impl App {
    fn output(&self) -> String {
        self.out.try_iter().collect()
    }

    fn pid(&self) -> u32 {
        self.run.identity().root_pid
    }

    fn debuggable(&self) -> bool {
        self.run.client().unwrap().capabilities() & CAP_DEBUG != 0
    }
}

/// A GET on its own connection: status and body.
fn get(port: u16, path: &str) -> (u16, String) {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
        return (0, String::new());
    };
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let _ = write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: localhost\r\naccept: application/json\r\nconnection: close\r\n\r\n"
    );
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let code = text
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    (code, body)
}

/// `curl` (the real one when installed, else the same request in Rust) on another thread:
/// status and body.
fn curl(port: u16) -> std::thread::JoinHandle<(u16, String)> {
    std::thread::spawn(move || {
        let url = format!("http://127.0.0.1:{port}/api/products");
        match Command::new("curl")
            .args(["-s", "-m", "120", "-H", "accept: application/json"])
            .args(["-w", "\n%{http_code}", &url])
            .output()
        {
            Ok(o) if o.status.success() => {
                let text = String::from_utf8_lossy(&o.stdout).into_owned();
                let (body, code) = text.rsplit_once('\n').unwrap_or(("", "0"));
                (code.trim().parse().unwrap_or(0), body.to_owned())
            }
            _ => get(port, "/api/products"),
        }
    })
}

fn attach(app: &mut App) -> (std::sync::Arc<DebugSession>, Ui) {
    let (d, ui) = start_with(&shop().dir, Some(shop().project.clone()));
    d.bind_session(app.run.session_mut().unwrap()).unwrap();
    (d, ui)
}

fn edit_controller(from: &str, to: &str) {
    let path = source(CONTROLLER);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{from:?} in the controller");
    let new = text.replace(from, to);
    assert_eq!(new.lines().count(), text.lines().count(), "no line moves");
    std::fs::write(&path, new).unwrap();
}

/// Puts the fixture copy's controller back (for the next test in this binary).
struct Restore(String);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = std::fs::write(source(CONTROLLER), &self.0);
    }
}

// ---------------------------------------------------------------------------------------

/// The ticket's acceptance: start the app as Run does, attach later (no restart), a `curl`
/// stops; edit the controller and reload it by a request (and by IEx's `recompile`): the
/// same request stops, at the same resolved line, running the new code.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn attach_to_the_running_app_and_keep_breakpoints_across_reloads() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let _restore = Restore(std::fs::read_to_string(source(CONTROLLER)).unwrap());
    let t0 = Instant::now();
    let mut app = start_app(true);
    assert_eq!(app.flag, DebugFlag::Added);
    assert!(app.debuggable(), "OTP 29 + +D offers the debugger");
    let pid = app.pid();
    eprintln!(
        "phx.server up in {:.1} s (pid {pid}, load {})",
        t0.elapsed().as_secs_f64(),
        load()
    );
    // The app serves with nothing attached.
    for _ in 0..3 {
        assert_eq!(get(app.port, "/api/products").0, 200);
    }

    // Attach to the running VM: no restart.
    let ta = Instant::now();
    let (d, _ui) = attach(&mut app);
    let snap = attached(&d);
    let attach_ms = ta.elapsed().as_secs_f64() * 1e3;
    eprintln!("attached in {attach_ms:.1} ms: {:?}", snap.state);
    set(&d, CONTROLLER, BP_LINE);
    let tr = Instant::now();
    assert_eq!(
        resolved(&d, CONTROLLER, BP_LINE),
        (Status::Verified, Some(BP_LINE))
    );
    eprintln!(
        "breakpoint armed in {:.1} ms",
        tr.elapsed().as_secs_f64() * 1e3
    );

    // A curl stops.
    let c = curl(app.port);
    let p = paused_at(&d, BP_LINE, None);
    assert_eq!(
        p.stop.text.get(p.stop.paused.mfa.function),
        "index",
        "stopped in index/2"
    );
    d.resume(p.handle).unwrap();
    let (code, body) = c.join().unwrap();
    assert_eq!(code, 200, "{body}");
    assert!(!body.contains("reloaded"));
    assert_eq!(app.pid(), pid, "the same VM: no restart");
    eprintln!("a curl stopped at line {BP_LINE} in the running app");

    // Edit the controller and reload it by a request: the same request stops.
    edit_controller(
        JSON_LINE,
        &JSON_LINE.replace("%{data:", "%{reloaded: 1, data:"),
    );
    let tq = Instant::now();
    let c = curl(app.port);
    let p = paused_at(&d, BP_LINE, None);
    let reload_ms = tq.elapsed().as_secs_f64() * 1e3;
    assert_eq!(
        resolved(&d, CONTROLLER, BP_LINE),
        (Status::Verified, Some(BP_LINE)),
        "still armed at its resolved line"
    );
    d.resume(p.handle).unwrap();
    let (code, body) = c.join().unwrap();
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"reloaded\":1"), "the new code ran: {body}");
    eprintln!(
        "reload by a request: stopped {reload_ms:.0} ms after the request (compile included)"
    );
    let out = app.output();
    assert!(
        out.contains("Compiling 1 file"),
        "Phoenix's reloader compiled: {out}"
    );

    // And the next request stops too.
    let c = curl(app.port);
    let p = paused_at(&d, BP_LINE, None);
    d.resume(p.handle).unwrap();
    assert_eq!(c.join().unwrap().0, 200);

    // IEx's `recompile` (C-10) in the VM: the next request stops, running the new code.
    // (A different size: Mix compares mtimes in seconds, and this edit comes within one.)
    edit_controller("%{reloaded: 1, data:", "%{reloaded: 22, data:");
    let client = app.run.client().unwrap();
    let mut req = EvalRequest::new("IEx.Helpers.recompile()");
    req.timeout = Duration::from_secs(55);
    let tc = Instant::now();
    let r = client
        .evaluate(&shop().project, &req)
        .unwrap()
        .wait()
        .unwrap();
    let ok = match &r {
        ide_runtime::helper::live::EvalOutcome::Value(v) => format!("{v:?}"),
        ide_runtime::helper::live::EvalOutcome::Error(e) => panic!("recompile failed: {e:?}"),
    };
    eprintln!(
        "recompile in {:.0} ms: {}",
        tc.elapsed().as_secs_f64() * 1e3,
        &ok[..ok.len().min(200)]
    );
    assert_eq!(
        resolved(&d, CONTROLLER, BP_LINE),
        (Status::Verified, Some(BP_LINE))
    );
    let c = curl(app.port);
    let p = paused_at(&d, BP_LINE, None);
    d.resume(p.handle).unwrap();
    let (code, body) = c.join().unwrap();
    assert_eq!(code, 200);
    assert!(
        body.contains("\"reloaded\":22"),
        "recompiled code ran: {body}"
    );
    assert_eq!(app.pid(), pid, "still the same VM");

    // Clearing the breakpoint restores the module; a request no longer stops.
    d.clear_breakpoint(&source(CONTROLLER), BP_LINE).unwrap();
    wait_for(&d, W, |s| s.breakpoints.is_empty()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (code, _) = get(app.port, "/api/products");
    assert_eq!(code, 200);
    assert!(d.snapshot().paused.is_empty());
}

/// `debug.idle_overhead` (ADR 0494, x-floor ≤ 1.05): the debuggable launch with the engine
/// attached and nothing instrumented, against the floor, alternating A B B A.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn idle_overhead_of_a_debuggable_launch() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let rounds: usize = std::env::var("IRIDIS_DBG09_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let secs: u64 = std::env::var("IRIDIS_DBG09_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let floor = start_app(false);
    let mut dbg = start_app(true);
    assert!(!floor.flag.on() && dbg.flag.on());
    let (d, _ui) = attach(&mut dbg);
    attached(&d);
    // The engine is registered (the first DEBUG request started it): nothing instrumented.
    assert!(d.snapshot().breakpoints.is_empty());
    // Warm-up: both VMs JIT the request path.
    for port in [floor.port, dbg.port] {
        let _ = load_burst(port, 8, Duration::from_secs(2));
    }
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for r in 0..rounds {
        for (which, port) in [
            ('A', floor.port),
            ('B', dbg.port),
            ('B', dbg.port),
            ('A', floor.port),
        ] {
            let m = load_burst(port, 8, Duration::from_secs(secs));
            eprintln!(
                "round {r} {which}: median {:.0} µs, {:.0} req/s (load {})",
                m.median_us,
                m.rps,
                load()
            );
            if which == 'A' {
                a.push(m.median_us);
            } else {
                b.push(m.median_us);
            }
        }
    }
    let pairs: Vec<f64> = a
        .chunks(2)
        .zip(b.chunks(2))
        .map(|(a, b)| (b[0] + b[1]) / (a[0] + a[1]))
        .collect();
    // The metric is the median of the rounds' ratios (as `trace.overhead`, ADR 0645): each
    // round's A B B A cancels drift inside it, and a round the shared host stalled in does
    // not decide the result (ADR 0916).
    let ratio = med(&pairs);
    eprintln!(
        "debug.idle_overhead: {ratio:.3} x-floor (median of {} rounds {:?}; medians B {:.0} µs / A {:.0} µs = {:.3})",
        pairs.len(),
        pairs.iter().map(|p| format!("{p:.3}")).collect::<Vec<_>>(),
        med(&b),
        med(&a),
        med(&b) / med(&a)
    );
    if !cfg!(debug_assertions) {
        assert!(ratio <= 1.05, "debug.idle_overhead {ratio:.3} > 1.05");
    }
}

/// Without `+D` (OTP 27/28, or the setting off): the launch leaves it out, the app runs,
/// the helper offers no debugger, and an attach says the VM is not debuggable.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn without_plus_d_the_app_runs_and_offers_a_restart() {
    if !enabled() {
        return;
    }
    let old = env().otp_major < debug_launch::MIN_OTP;
    // On OTP 27/28 the setting is on and the OTP check leaves the flag out; on 29 the
    // setting is off.
    let mut app = start_app(old);
    match &app.flag {
        DebugFlag::Off(NoDebug::Otp(Some(v))) if old => eprintln!("OTP {v}: started without +D"),
        DebugFlag::Off(NoDebug::Setting) if !old => eprintln!("setting off: started without +D"),
        f => panic!("unexpected {f:?}"),
    }
    assert_eq!(get(app.port, "/api/products").0, 200, "the app runs");
    assert!(!app.debuggable(), "no debugger without +D");
    let (d, _ui) = attach(&mut app);
    let snap = wait_for(&d, W, |s| {
        !matches!(s.state, LinkState::Unbound | LinkState::Attaching)
    })
    .unwrap_or_else(|s| panic!("no answer: {:?}", s.state));
    assert_eq!(
        snap.state,
        LinkState::Unavailable,
        "not debuggable: Restart with Debugging"
    );
    assert!(app.output().is_empty() || !app.output().contains("bad flag"));
}

// ---------------------------------------------------------------------------------------
// Load generator: `conns` keep-alive HTTP/1.1 connections, each sending GET /api/products
// back to back for `dur` (the shape of `spikes/dbg-01/bench/httpload.erl`).

struct Burst {
    median_us: f64,
    rps: f64,
}

fn load_burst(port: u16, conns: usize, dur: Duration) -> Burst {
    let deadline = Instant::now() + dur;
    let hs: Vec<_> = (0..conns)
        .map(|_| {
            std::thread::spawn(move || {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                s.set_nodelay(true).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
                let req = b"GET /api/products HTTP/1.1\r\nhost: 127.0.0.1\r\naccept: application/json\r\n\r\n";
                let mut lats = Vec::with_capacity(1 << 16);
                let mut buf = vec![0u8; 64 << 10];
                while Instant::now() < deadline {
                    let t = Instant::now();
                    s.write_all(req).unwrap();
                    read_response(&mut s, &mut buf);
                    lats.push(t.elapsed().as_secs_f64() * 1e6);
                }
                lats
            })
        })
        .collect();
    let mut all: Vec<f64> = hs.into_iter().flat_map(|h| h.join().unwrap()).collect();
    let n = all.len();
    Burst {
        median_us: med_mut(&mut all),
        rps: n as f64 / dur.as_secs_f64(),
    }
}

/// Reads one response (headers, then Content-Length bytes).
fn read_response(s: &mut TcpStream, buf: &mut [u8]) {
    let mut have = 0;
    loop {
        let n = s.read(&mut buf[have..]).unwrap();
        assert!(n > 0, "connection closed");
        have += n;
        if let Some(end) = find(&buf[..have], b"\r\n\r\n") {
            let head = std::str::from_utf8(&buf[..end]).unwrap();
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            let len: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())?
                })
                .expect("content-length");
            let mut body = have - end - 4;
            while body < len {
                let n = s.read(&mut buf[..]).unwrap();
                assert!(n > 0, "connection closed");
                body += n;
            }
            return;
        }
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn med(v: &[f64]) -> f64 {
    med_mut(&mut v.to_vec())
}

fn med_mut(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}
