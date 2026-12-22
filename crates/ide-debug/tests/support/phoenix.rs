//! Shared by the gated Phoenix tests (`session_elixir.rs`, DBG-03; `stepping_elixir.rs`,
//! DBG-04): the toolchain, a compiled copy of `fixtures/phoenix` (with the DBG-04 stepping
//! module added as `lib/shop/stepping.ex`; the fixture itself is protected), a running shop
//! VM driven by `session_lab.exs`, and the debug session with the UI's side simulated.
//! Included with `#[path]`; each test uses part of it.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use ide_debug::decode::Status;
use ide_debug::model::{BpState, DebugSnapshot, LinkState, Paused, ProcessHandle};
use ide_debug::session::{DebugSession, SessionConfig, wait_for};
use ide_debug::wire::Scope;
use ide_index::ParsedFile;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain, TrustedProject};
use ide_proc::{OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::helper::{
    CAP_DEBUG, HelperDist, RunOptions, RunState, RuntimeRun, RuntimeSession, TermTree,
};

pub const T: Duration = Duration::from_secs(90);
pub const W: Duration = Duration::from_secs(10);
pub const CONTROLLER: &str = "lib/shop_web/controllers/product_controller.ex";
pub const CATALOG: &str = "lib/shop/catalog.ex";

pub fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1")
        || std::env::var("IRIDIS_CELL").is_ok_and(|v| !v.is_empty());
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 (or IRIDIS_CELL) with Elixir on PATH");
    }
    on
}

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn tmp() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

pub fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64
}

pub fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .map(|s| s.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

pub struct Env {
    pub sup: Supervisor,
    pub tc: Toolchain,
    pub dist: HelperDist,
    pub otp_major: u32,
}

pub fn env() -> &'static Env {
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

pub fn copy_dir(from: &Path, to: &Path) {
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

pub fn read_all(p: &mut OwnedProcess) -> String {
    let mut out = String::new();
    if let Some(mut s) = p.take_stdout() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = p.take_stderr() {
        let _ = s.read_to_string(&mut out);
    }
    out
}

pub fn mix(e: &Env, dir: &Path, args: &[&str]) {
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
pub struct Shop {
    pub dir: PathBuf,
    pub project: TrustedProject,
}

pub fn shop() -> &'static Shop {
    static SHOP: OnceLock<Shop> = OnceLock::new();
    SHOP.get_or_init(|| {
        let e = env();
        let dir = tmp().join(format!("dbg03-shop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        copy_dir(&repo().join("fixtures/phoenix"), &dir);
        // DBG-04's stepping scenarios (fixtures/ is protected, so the module lives with the
        // tests and is added to the copy).
        std::fs::copy(
            repo().join("crates/ide-debug/tests/support/stepping.ex"),
            dir.join("lib/shop/stepping.ex"),
        )
        .unwrap();
        // DBG-05's variables fixture (`Shop.Stepping.Vars`).
        std::fs::copy(
            repo().join("crates/ide-debug/tests/support/variables.ex"),
            dir.join("lib/shop/variables.ex"),
        )
        .unwrap();
        // DBG-07's lab: a GenServer, a module never instrumented, a controller that raises.
        let support = repo().join("crates/ide-debug/tests/support");
        std::fs::copy(
            support.join("beam_lab.ex"),
            dir.join("lib/shop/beam_lab.ex"),
        )
        .unwrap();
        std::fs::copy(
            support.join("beam_lab_controller.ex"),
            dir.join("lib/shop_web/controllers/beam_lab_controller.ex"),
        )
        .unwrap();
        let router = dir.join("lib/shop_web/router.ex");
        let text = std::fs::read_to_string(&router).unwrap();
        let api = "    get \"/products\", ProductController, :index\n";
        assert!(text.contains(api), "the fixture's /api scope");
        let routes = "    get \"/beam_lab/ok\", BeamLabController, :ok\n    \
                      get \"/beam_lab/raise/:n\", BeamLabController, :raise_it\n";
        std::fs::write(&router, text.replace(api, &format!("{api}{routes}"))).unwrap();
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

/// A lock that survives a panic on another thread (the test reports the first failure,
/// not a poisoned-lock follow-on).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// A running shop VM with `+D`; `Drop` stops it.
pub struct Vm {
    pub run: RuntimeRun,
    pub status: PathBuf,
    pub cmd: PathBuf,
    pub sent: i64,
    pub port: u16,
    pub stderr: std::sync::mpsc::Receiver<String>,
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

pub fn launch(tag: &str) -> Vm {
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
    pub fn session(&mut self) -> &mut RuntimeSession {
        self.run.session_mut().expect("attached")
    }

    pub fn cmd(&mut self, line: &str) -> TermTree {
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
pub fn http(port: u16, path: &str) -> u16 {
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

pub fn http_async(port: u16) -> std::thread::JoinHandle<u16> {
    std::thread::spawn(move || http(port, "/api/products"))
}

pub fn pct(v: &[f64], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p / 100.0).round() as usize]
}

pub fn summary(v: &[f64]) -> String {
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
pub type Ticks = Arc<Mutex<Vec<(i64, Vec<(u32, u32)>)>>>;

pub struct Ui {
    pub notified: Arc<Mutex<Vec<i64>>>,
    pub ticks: Ticks,
    pub stop: Arc<AtomicBool>,
    pub ticker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.ticker.take() {
            let _ = t.join();
        }
    }
}

pub fn start(root: &Path) -> (Arc<DebugSession>, Ui) {
    start_with(root, None)
}

/// [`start`] with the project's trust: evaluation, conditions and log points on (DBG-05).
pub fn start_with(root: &Path, trust: Option<TrustedProject>) -> (Arc<DebugSession>, Ui) {
    let notified = Arc::new(Mutex::new(Vec::with_capacity(1 << 16)));
    let n = notified.clone();
    let session = Arc::new(
        DebugSession::start(
            SessionConfig {
                project_root: Some(root.to_path_buf()),
                trust,
                ..SessionConfig::default()
            },
            move || lock(&n).push(now_ns()),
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
                lock(&ticks).push((now_ns(), seen));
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
    ///
    /// The session's worker publishes the snapshot and then calls `notify`, so a test that
    /// sees the change in the snapshot can get here before the redraw request is recorded:
    /// wait for it (bounded), and never panic while holding the lock (a poisoned lock
    /// would fail the notify closure on the worker thread too).
    pub fn notify_after(&self, t: i64) -> i64 {
        let deadline = Instant::now() + W;
        loop {
            {
                let n = lock(&self.notified);
                let i = n.partition_point(|&x| x < t);
                if i < n.len() {
                    return n[i];
                }
            }
            assert!(
                Instant::now() < deadline,
                "no redraw requested within {W:?} after the change"
            );
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// The first frame tick at or after `t` whose snapshot shows `h` paused.
    pub fn tick_showing(&self, h: ProcessHandle, t: i64) -> Option<i64> {
        let deadline = Instant::now() + Duration::from_millis(200);
        loop {
            {
                let ticks = lock(&self.ticks);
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

pub fn source(rel: &str) -> PathBuf {
    shop().dir.join(rel)
}

/// The VM module for `rel`:`line`, from the workspace index's module spans.
pub fn module_of(rel: &str, line: u32) -> String {
    let text = std::fs::read_to_string(source(rel)).unwrap();
    let p = ParsedFile::new(text.clone());
    ide_debug::locate::module_at_line(text.as_bytes(), p.symbols(), line).unwrap()
}

pub fn set(s: &DebugSession, rel: &str, line: u32) {
    s.set_breakpoint(source(rel), line, &module_of(rel, line), Scope::Any)
        .unwrap();
}

pub fn resolved(s: &DebugSession, rel: &str, line: u32) -> (Status, Option<u32>) {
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

pub fn attached(s: &DebugSession) -> Arc<DebugSnapshot> {
    wait_for(s, W, |snap| {
        matches!(snap.state, LinkState::Attached { .. })
    })
    .unwrap_or_else(|snap| panic!("not attached: {:?}", snap.state))
}

/// The paused process stopped at `line` that is not `not`, not being resumed.
pub fn paused_at(s: &DebugSession, line: u32, not: Option<ProcessHandle>) -> Paused {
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

pub fn gone(s: &DebugSession, h: ProcessHandle) {
    wait_for(s, W, |snap| snap.paused(h).is_none()).unwrap_or_else(|snap| {
        let p = snap.paused(h).unwrap();
        panic!(
            "{h:?} still paused: at {:?} ({:?}, resuming {}, condition error {:?}); last error {:?}",
            p.stop.paused.line,
            p.stop.paused.reason,
            p.resuming,
            p.stop.paused.condition_error.map(|e| p.stop.text.get(e)),
            snap.last_error
        )
    });
}

pub fn ms(ns: i64) -> f64 {
    ns as f64 / 1e6
}
