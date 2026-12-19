//! DBG-03 acceptance on a real Phoenix app: the typed [`DebugSession`] against the runtime
//! helper's debug engine (DBG-02), over the real channel.
//!
//! - `debug.break` and `debug.step` (ADR 0494, `perf/budgets.toml`), with the wait for a
//!   simulated 60 Hz frame tick reported beside them (not budgeted, ADR 0430);
//! - a STOPPED sent while the helper answers a ~2 MiB PROCESSES request reaches the model
//!   before that answer is decoded;
//! - after the helper's connection is lost and a new helper connects, the breakpoint store
//!   is re-armed with the same resolutions and old handles are stale.
//!
//! Ignored by default (no BEAM toolchain in plain test runs). Budgets are asserted only in
//! a release build (the budgets are for the host release build):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test session_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use ide_debug::decode::Status;
use ide_debug::model::{
    BpState, DebugSnapshot, LinkState, Paused, ProcessHandle, Rearm, SourceCheck,
};
use ide_debug::session::{DebugSession, SessionConfig, wait_for};
use ide_debug::wire::Scope;
use ide_index::ParsedFile;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain, TrustedProject};
use ide_proc::{OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::helper::{
    CAP_DEBUG, HelperDist, ProcessOptions, ProcessSelection, RunOptions, RunState, RuntimeListener,
    RuntimeRun, RuntimeSession, TermTree, take_reply_times,
};

const T: Duration = Duration::from_secs(90);
const W: Duration = Duration::from_secs(10);
const CONTROLLER: &str = "lib/shop_web/controllers/product_controller.ex";
const CATALOG: &str = "lib/shop/catalog.ex";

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

fn tmp() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .map(|s| s.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

struct Env {
    sup: Supervisor,
    tc: Toolchain,
    dist: HelperDist,
    otp_major: u32,
}

fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    ENV.get_or_init(|| {
        let sup = Supervisor::new();
        let mut req = Request::new(None, Trust::NoProject);
        req.method = MethodConfig::Inherited;
        req.login_shell = LoginShell::Never;
        let tc = resolve(&sup, &req);
        assert!(tc.is_usable(), "{}", tc.diagnostic_text());
        let otp = tc.versions.otp.clone().unwrap();
        eprintln!(
            "cell: Elixir {} / OTP {}; {} build",
            tc.versions.elixir.as_ref().unwrap(),
            otp.full,
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        let otp_major = otp
            .full
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap();
        let dist = HelperDist::install(&tmp().join("dbg03-helper-cache")).unwrap();
        Env {
            sup,
            tc,
            dist,
            otp_major,
        }
    })
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if name == "_build" || name == "deps" {
            continue;
        }
        let dst = to.join(&name);
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

fn read_all(p: &mut OwnedProcess) -> String {
    let mut out = String::new();
    if let Some(mut s) = p.take_stdout() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = p.take_stderr() {
        let _ = s.read_to_string(&mut out);
    }
    out
}

fn mix(e: &Env, dir: &Path, args: &[&str]) {
    let spec =
        e.tc.command(ToolKind::Mix)
            .unwrap()
            .args(args.iter().copied())
            .cwd(dir)
            .env("MIX_ENV", "dev")
            // Dependencies come from the local Hex cache only (never hex.pm).
            .env("HEX_OFFLINE", "1");
    let mut p = e.sup.spawn(&spec).unwrap();
    let out = read_all(&mut p);
    let exit = p.wait().unwrap();
    assert_eq!(
        exit,
        ide_proc::ExitInfo::Code(0),
        "mix {args:?} failed (with HEX_OFFLINE=1 the packages must be in the local Hex \
         cache: run `mix deps.get` once in a copy of fixtures/phoenix): {out}"
    );
}

/// A compiled copy of `fixtures/phoenix` (the fixture is protected; the copy's dev config
/// has no esbuild/tailwind watchers, which would download binaries).
struct Shop {
    dir: PathBuf,
    project: TrustedProject,
}

fn shop() -> &'static Shop {
    static SHOP: OnceLock<Shop> = OnceLock::new();
    SHOP.get_or_init(|| {
        let e = env();
        let dir = tmp().join(format!("dbg03-shop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        copy_dir(&repo().join("fixtures/phoenix"), &dir);
        let cfg = dir.join("config/dev.exs");
        let text = std::fs::read_to_string(&cfg).unwrap();
        let start = text.find("  watchers: [").unwrap();
        let end = start + text[start..].find("\n  ],").unwrap() + "\n  ],".len();
        std::fs::write(
            &cfg,
            format!("{}  watchers: [],{}", &text[..start], &text[end..]),
        )
        .unwrap();
        mix(e, &dir, &["deps.get"]);
        mix(e, &dir, &["compile"]);
        let project = ide_mix::TrustStore::in_memory()
            .trust(&dir, None)
            .expect("trust the copy");
        Shop { dir, project }
    })
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// A running shop VM with `+D`; `Drop` stops it.
struct Vm {
    run: RuntimeRun,
    status: PathBuf,
    cmd: PathBuf,
    sent: i64,
    port: u16,
    stderr: std::sync::mpsc::Receiver<String>,
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

fn launch(tag: &str) -> Vm {
    let e = env();
    let s = shop();
    let dir = tmp().join(format!(
        "dbg03-run-{tag}-{}-{}",
        std::process::id(),
        now_ns()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let status = dir.join("status.etf");
    let cmd = dir.join("cmd.txt");
    std::fs::write(&cmd, "").unwrap();
    let port = free_port();
    let script = repo().join("crates/ide-debug/tests/support/session_lab.exs");
    let spec =
        e.tc.command(ToolKind::Mix)
            .unwrap()
            .args(["run", "--no-start", "--no-halt", "--no-compile"])
            .arg(&script)
            .env("MIX_ENV", "dev")
            .env("PORT", port.to_string())
            .env("IRIDIS_STATUS", &status)
            .env("IRIDIS_CMD", &cmd)
            .env("ERL_AFLAGS", "+D")
            .stdout(StdioMode::Null)
            .stderr(StdioMode::Piped);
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
    let (tx, stderr) = std::sync::mpsc::channel();
    let mut err = run.process_mut().take_stderr().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = err.read(&mut buf) {
            if n == 0
                || tx
                    .send(String::from_utf8_lossy(&buf[..n]).into_owned())
                    .is_err()
            {
                break;
            }
        }
    });
    let mut vm = Vm {
        run,
        status,
        cmd,
        sent: 0,
        port,
        stderr,
    };
    if *vm.run.state() == RunState::Starting {
        let state = vm.run.wait_attached(T).clone();
        if state != RunState::Attached {
            let out: String = vm.stderr.try_iter().collect();
            panic!("helper did not attach: {state:?}\n{out}");
        }
    }
    let deadline = Instant::now() + T;
    while !vm.status.exists() {
        if Instant::now() >= deadline {
            let out: String = vm.stderr.try_iter().collect();
            panic!("the shop did not start\n{out}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        vm.run.client().unwrap().capabilities() & CAP_DEBUG != 0,
        "OTP 29 + +D offers the debugger"
    );
    vm
}

impl Vm {
    fn session(&mut self) -> &mut RuntimeSession {
        self.run.session_mut().expect("attached")
    }

    fn cmd(&mut self, line: &str) -> TermTree {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.cmd)
            .unwrap();
        writeln!(f, "{line}").unwrap();
        drop(f);
        self.sent += 1;
        let deadline = Instant::now() + T;
        loop {
            if let Ok(b) = std::fs::read(&self.status)
                && let Ok(s) = TermTree::decode(&b)
                && s.as_int(s.map_get(s.root(), "done").unwrap()).unwrap() >= self.sent
            {
                return s;
            }
            assert!(Instant::now() < deadline, "command {line:?} never ran");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A plain HTTP/1.1 GET on its own connection: the status code.
fn http(port: u16, path: &str) -> u16 {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: localhost\r\naccept: application/json\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out)
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0)
}

fn http_async(port: u16) -> std::thread::JoinHandle<u16> {
    std::thread::spawn(move || http(port, "/api/products"))
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p / 100.0).round() as usize]
}

fn summary(v: &[f64]) -> String {
    format!(
        "n={} p50={:.3} p95={:.3} max={:.3} ms",
        v.len(),
        pct(v, 50.0),
        pct(v, 95.0),
        pct(v, 100.0)
    )
}

// ---------------------------------------------------------------------------------------
// The session under test, with the UI's side simulated: `notify` (the redraw request) is
// timestamped, and a 60 Hz "frame tick" thread reads the snapshot as a GPUI frame would.

/// Frame ticks: (tick time, paused processes (link, pid id) visible in the snapshot then).
type Ticks = Arc<Mutex<Vec<(i64, Vec<(u32, u32)>)>>>;

struct Ui {
    notified: Arc<Mutex<Vec<i64>>>,
    ticks: Ticks,
    stop: Arc<AtomicBool>,
    ticker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.ticker.take() {
            let _ = t.join();
        }
    }
}

fn start(root: &Path) -> (Arc<DebugSession>, Ui) {
    let notified = Arc::new(Mutex::new(Vec::with_capacity(1 << 16)));
    let n = notified.clone();
    let session = Arc::new(
        DebugSession::start(
            SessionConfig {
                project_root: Some(root.to_path_buf()),
                ..SessionConfig::default()
            },
            move || n.lock().unwrap().push(now_ns()),
        )
        .unwrap(),
    );
    let ticks = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (s, ticks, stop) = (session.clone(), ticks.clone(), stop.clone());
        std::thread::spawn(move || {
            let period = Duration::from_nanos(16_666_667);
            let mut next = Instant::now() + period;
            while !stop.load(Ordering::SeqCst) {
                let now = Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                }
                next += period;
                let snap = s.snapshot();
                let seen = snap
                    .paused
                    .iter()
                    .map(|p| (p.handle.link, p.handle.pid.id))
                    .collect();
                ticks.lock().unwrap().push((now_ns(), seen));
            }
        })
    };
    (
        session,
        Ui {
            notified,
            ticks,
            stop,
            ticker: Some(ticker),
        },
    )
}

impl Ui {
    /// The first redraw request at or after `t`.
    fn notify_after(&self, t: i64) -> i64 {
        let n = self.notified.lock().unwrap();
        let i = n.partition_point(|&x| x < t);
        assert!(i < n.len(), "no redraw requested after the change");
        n[i]
    }

    /// The first frame tick at or after `t` whose snapshot shows `h` paused.
    fn tick_showing(&self, h: ProcessHandle, t: i64) -> Option<i64> {
        let deadline = Instant::now() + Duration::from_millis(200);
        loop {
            {
                let ticks = self.ticks.lock().unwrap();
                let i = ticks.partition_point(|(x, _)| *x < t);
                if let Some((at, _)) = ticks[i..]
                    .iter()
                    .find(|(_, seen)| seen.contains(&(h.link, h.pid.id)))
                {
                    return Some(*at);
                }
            }
            if Instant::now() >= deadline {
                return None; // resumed before a tick saw it
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn source(rel: &str) -> PathBuf {
    shop().dir.join(rel)
}

/// The VM module for `rel`:`line`, from the workspace index's module spans.
fn module_of(rel: &str, line: u32) -> String {
    let text = std::fs::read_to_string(source(rel)).unwrap();
    let p = ParsedFile::new(text.clone());
    ide_debug::locate::module_at_line(text.as_bytes(), p.symbols(), line).unwrap()
}

fn set(s: &DebugSession, rel: &str, line: u32) {
    s.set_breakpoint(source(rel), line, &module_of(rel, line), Scope::Any)
        .unwrap();
}

fn resolved(s: &DebugSession, rel: &str, line: u32) -> (Status, Option<u32>) {
    let file = source(rel);
    let snap = wait_for(s, W, |snap| {
        snap.breakpoint_at(&file, line)
            .is_some_and(|b| matches!(b.state, BpState::Resolved { .. }))
    })
    .unwrap_or_else(|snap| {
        panic!(
            "{rel}:{line} not resolved: {:?}",
            snap.breakpoint_at(&file, line)
        )
    });
    match &snap.breakpoint_at(&file, line).unwrap().state {
        BpState::Resolved { status, line, .. } => (*status, *line),
        _ => unreachable!(),
    }
}

fn attached(s: &DebugSession) -> Arc<DebugSnapshot> {
    wait_for(s, W, |snap| {
        matches!(snap.state, LinkState::Attached { .. })
    })
    .unwrap_or_else(|snap| panic!("not attached: {:?}", snap.state))
}

/// The paused process stopped at `line` that is not `not`, not being resumed.
fn paused_at(s: &DebugSession, line: u32, not: Option<ProcessHandle>) -> Paused {
    let snap = wait_for(s, W, |snap| {
        snap.paused
            .iter()
            .any(|p| p.stop.paused.line == Some(line) && !p.resuming && Some(p.handle) != not)
    })
    .unwrap_or_else(|snap| panic!("no stop at line {line}: {:?}", snap.state));
    snap.paused
        .iter()
        .find(|p| p.stop.paused.line == Some(line) && !p.resuming && Some(p.handle) != not)
        .unwrap()
        .clone()
}

fn gone(s: &DebugSession, h: ProcessHandle) {
    wait_for(s, W, |snap| snap.paused(h).is_none())
        .unwrap_or_else(|_| panic!("{h:?} still paused"));
}

fn ms(ns: i64) -> f64 {
    ns as f64 / 1e6
}

// ---------------------------------------------------------------------------------------

/// `debug.break` (hit -> decoded in the model, redraw requested) and `debug.step` (the
/// command leaves the IDE -> the next stop decoded, redraw requested) on phoenix; ADR 0494
/// budgets, asserted in a release build.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn debug_break_and_step_budgets_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("budgets");
    let (s, ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    let snap = attached(&s);
    eprintln!("attached: {:?}", snap.state);
    assert_eq!(module_of(CONTROLLER, 7), "Elixir.ShopWeb.ProductController");
    set(&s, CONTROLLER, 7);
    set(&s, CONTROLLER, 9);
    assert_eq!(resolved(&s, CONTROLLER, 7), (Status::Verified, Some(7)));
    assert_eq!(resolved(&s, CONTROLLER, 9), (Status::Verified, Some(9)));
    // The step variant's temporary breakpoint goes in Catalog.list_products/0; a breakpoint
    // the requests never reach keeps Catalog instrumented, so clearing the temporary one
    // does not restore the module each round.
    let catalog_line = 27;
    assert_eq!(module_of(CATALOG, catalog_line), "Elixir.Shop.Catalog");
    set(&s, CATALOG, 33);
    assert_eq!(resolved(&s, CATALOG, 33), (Status::Verified, Some(33)));

    const WARMUP: usize = 5;
    const ROUNDS: usize = 60;
    let (mut brk, mut brk_model, mut step, mut step_scoped, mut tick) =
        (vec![], vec![], vec![], vec![], vec![]);
    let mut model_only = vec![];
    for round in 0..WARMUP + ROUNDS {
        let req = http_async(vm.port);
        let p7 = paused_at(&s, 7, None);
        let hit = p7.timing.t_hit_ns.expect("t_hit");
        let redraw = ui.notify_after(p7.timing.model_ns);
        let shown = ui.tick_showing(p7.handle, redraw);
        assert!(p7.stop.frames.frames.len() > 1, "frames decoded");
        assert!(
            p7.stop
                .frames
                .vars_of(&p7.stop.frames.frames[0])
                .iter()
                .any(|v| p7.stop.text.get(v.name) == "conn"),
            "the top frame's Elixir variables are decoded"
        );

        // Step over line 7 (a CONTINUE to the next line's breakpoint; DBG-04 adds real
        // steps): the command leaves the IDE -> the stop at 9 is in the model.
        let t_cmd = now_ns();
        s.resume(p7.handle).unwrap();
        let p9 = paused_at(&s, 9, None);
        assert_eq!(p9.handle.pid, p7.handle.pid);
        let step_redraw = ui.notify_after(p9.timing.model_ns);

        s.resume(p9.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200);
        gone(&s, p9.handle);

        if round >= WARMUP {
            brk.push(ms(redraw - hit));
            brk_model.push(ms(p7.timing.model_ns - hit));
            model_only.push(ms(p7.timing.model_ns - p7.timing.popped_ns));
            step.push(ms(step_redraw - t_cmd));
            if let Some(at) = shown {
                tick.push(ms(at - redraw));
            }
        }
    }

    // Step variant, closer to DBG-04's steps: stopped at 7, set a breakpoint at Catalog:27
    // scoped to this process and resume at once (two requests pipelined); the stop inside
    // list_products/0 is a "step into". Reported, not budgeted here.
    s.clear_breakpoint(&source(CONTROLLER), 9).unwrap();
    for round in 0..WARMUP + ROUNDS / 2 {
        let req = http_async(vm.port);
        let p7 = paused_at(&s, 7, None);
        let scope = Scope::Process(p7.handle.pid);
        let t_cmd = now_ns();
        s.set_breakpoint(
            source(CATALOG),
            catalog_line,
            &module_of(CATALOG, catalog_line),
            scope,
        )
        .unwrap();
        s.resume(p7.handle).unwrap();
        let p27 = paused_at(&s, catalog_line, None);
        assert_eq!(p27.handle.pid, p7.handle.pid);
        let redraw = ui.notify_after(p27.timing.model_ns);
        s.clear_breakpoint(&source(CATALOG), catalog_line).unwrap();
        s.resume(p27.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200);
        gone(&s, p27.handle);
        if round >= WARMUP {
            step_scoped.push(ms(redraw - t_cmd));
        }
    }

    let snap = s.snapshot();
    eprintln!(
        "debug.break  (t_hit -> model + redraw requested): {}",
        summary(&brk)
    );
    eprintln!(
        "  t_hit -> in the model:                         {}",
        summary(&brk_model)
    );
    eprintln!(
        "  lane pop -> in the model (decode + apply):     {}",
        summary(&model_only)
    );
    eprintln!(
        "debug.step   (CONTINUE 7 -> stop at 9, redraw):   {}",
        summary(&step)
    );
    eprintln!(
        "  scoped breakpoint + CONTINUE pipelined (7 -> Catalog:27): {}",
        summary(&step_scoped)
    );
    eprintln!(
        "frame-tick wait (redraw requested -> a 60 Hz tick shows it, not budgeted): {}",
        summary(&tick)
    );
    eprintln!("stats: {:?}; load {}", snap.stats, load());
    assert_eq!(snap.stats.decode_errors, 0);
    if cfg!(debug_assertions) {
        eprintln!("debug build: budgets not asserted (host release build only)");
        return;
    }
    let (b95, s95) = (pct(&brk, 95.0), pct(&step, 95.0));
    assert!(b95 <= 10.0, "debug.break p95 {b95:.3} ms > 10 ms");
    assert!(s95 <= 15.0, "debug.step p95 {s95:.3} ms > 15 ms");
}

/// A STOPPED sent while the helper builds or sends a ~2 MiB PROCESSES answer reaches the
/// model before that answer is decoded (ticket DBG-03, priority).
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_stop_overtakes_a_2mib_processes_answer_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("priority");
    let st = vm.cmd("spawn_idle 20000");
    eprintln!(
        "processes in the VM: {}",
        st.as_int(st.map_get(st.root(), "processes").unwrap())
            .unwrap()
    );
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    attached(&s);
    set(&s, CONTROLLER, 7);
    resolved(&s, CONTROLLER, 7);
    let client = vm.run.client().unwrap();
    let opts = ProcessOptions {
        limit: 100_000,
        refs_limit: 8,
        // Just under the channel's 2 MiB frame limit.
        budget: 2_000_000,
    };
    const ROUNDS: usize = 30;
    let (mut overlapped, mut lead) = (0, vec![]);
    let mut rows = 0;
    let mut decode_ms = vec![];
    for round in 0..ROUNDS {
        let req = http_async(vm.port);
        // Stagger: the hit lands at different points of the answer's life.
        std::thread::sleep(Duration::from_micros(500 * (round % 10) as u64));
        let _ = take_reply_times();
        let t0 = now_ns();
        let list = client
            .processes(&ProcessSelection::All, &opts)
            .unwrap()
            .wait()
            .unwrap();
        let t = take_reply_times();
        let answered = t0 + t.waited.as_nanos() as i64;
        let decoded = answered + t.decoded.as_nanos() as i64;
        rows = list.rows.len();
        decode_ms.push(ms(decoded - answered));
        let p = paused_at(&s, 7, None);
        let sent = p.timing.t_sent_ns.expect("t_sent");
        if sent < answered {
            // Sent before the answer was fully received: it must be in the model before
            // the answer is decoded.
            overlapped += 1;
            assert!(
                p.timing.model_ns < decoded,
                "round {round}: stop in the model {:.3} ms after the answer was decoded",
                ms(p.timing.model_ns - decoded)
            );
            lead.push(ms(decoded - p.timing.model_ns));
        }
        s.resume(p.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200);
        gone(&s, p.handle);
    }
    eprintln!(
        "PROCESSES answer: {rows} rows (budget {} bytes), decoded in {}",
        opts.budget,
        summary(&decode_ms)
    );
    eprintln!(
        "{overlapped}/{ROUNDS} stops sent before the answer arrived; each in the model before \
         the answer was decoded, by {}; load {}",
        if lead.is_empty() {
            "-".into()
        } else {
            summary(&lead)
        },
        load()
    );
    assert!(rows >= 10_000, "the answer is large ({rows} rows)");
    assert!(overlapped > 0, "no stop overlapped the answer");
    assert_eq!(s.snapshot().stats.decode_errors, 0);
}

/// After the helper's connection is lost and a new helper connects to the same VM, every
/// stored breakpoint is re-armed with the same resolution; old handles are stale.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn reconnect_rearms_with_the_same_resolutions_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("reconnect");
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    let first = attached(&s).link;
    let points = [
        (CONTROLLER, 7),
        (CONTROLLER, 8),
        (CONTROLLER, 3),
        (CATALOG, 33),
    ];
    for (f, l) in points {
        set(&s, f, l);
    }
    let before: Vec<_> = points.iter().map(|&(f, l)| resolved(&s, f, l)).collect();
    eprintln!("resolutions: {before:?}");
    assert_eq!(before[0], (Status::Verified, Some(7)));
    assert_eq!(before[1].0, Status::Moved);
    assert_eq!(before[2].0, Status::Unverified);
    assert_eq!(before[3], (Status::Verified, Some(33)));

    // A process is paused when the connection goes away: the engine resumes it.
    let req = http_async(vm.port);
    let old = paused_at(&s, 7, None).handle;

    let listener = RuntimeListener::bind().unwrap();
    let [(_, port), (_, token)] = listener.env_vars();
    let t_lost = Instant::now();
    vm.cmd(&format!("reattach {port} {token}"));
    let mut s2 = listener.accept(T).expect("the new helper connects");
    wait_for(&s, W, |snap| {
        matches!(snap.state, LinkState::Lost(_)) || snap.link > first
    })
    .unwrap();
    assert_eq!(req.join().unwrap(), 200, "the paused request was resumed");
    s.bind_session(&mut s2).unwrap();
    let snap = wait_for(&s, W, |snap| {
        snap.link > first
            && snap
                .breakpoints
                .iter()
                .all(|b| matches!(b.state, BpState::Resolved { .. }))
    })
    .unwrap_or_else(|snap| panic!("not re-armed: {:?}", snap.breakpoints));
    eprintln!(
        "re-armed {} breakpoints in {:.1} ms after the loss",
        snap.breakpoints.len(),
        t_lost.elapsed().as_secs_f64() * 1e3
    );
    for (&(f, l), was) in points.iter().zip(&before) {
        let b = snap.breakpoint_at(&source(f), l).unwrap();
        assert_eq!(b.rearm, Rearm::Same, "{f}:{l}");
        assert_eq!(resolved(&s, f, l), *was, "{f}:{l}");
        assert_eq!(b.link, snap.link);
    }
    // Old handles are stale; the new link stops and resumes.
    assert!(matches!(
        s.resume(old),
        Err(ide_debug::model::CommandError::Stale { .. })
    ));
    let req = http_async(vm.port);
    let p = paused_at(&s, 7, None);
    assert_eq!(p.handle.link, snap.link);
    s.resume(p.handle).unwrap();
    // Line 8's breakpoint moved to 9.
    let p9 = paused_at(&s, 9, None);
    assert_eq!(p9.handle.pid, p.handle.pid);
    s.resume(p9.handle).unwrap();
    assert_eq!(req.join().unwrap(), 200);
    gone(&s, p9.handle);

    // E-04: the VM compiled both modules from the files the breakpoints are in, and the
    // instrumented code keeps that link.
    let snap = wait_for(&s, W, |snap| {
        snap.breakpoints
            .iter()
            .filter(|b| b.state.is_armed())
            .all(|b| matches!(b.source, SourceCheck::Matches(_)))
    })
    .unwrap_or_else(|snap| panic!("source not checked: {:?}", snap.breakpoints));
    for b in snap.breakpoints.iter().filter(|b| b.state.is_armed()) {
        assert_eq!(b.source, SourceCheck::Matches(vec![]), "{:?}", b);
    }
    drop(s);
    drop(s2);
}
