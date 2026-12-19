//! DBG-02 acceptance: the debug engine in the runtime helper (`helper/src/iridis_dbg*.erl`)
//! on a real Phoenix app, driven over the helper's framed channel with raw DEBUG requests
//! (the typed session is DBG-03's `ide-debug`).
//!
//! Ignored by default (no BEAM toolchain in plain test runs). Run with one cell's `elixir`
//! and `erl` first on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test debug_elixir -- --ignored --nocapture
//! ```
//!
//! On an OTP 29+ cell the scenario runs against a copy of `fixtures/phoenix`, its
//! dependencies fetched with `HEX_OFFLINE=1` from the local Hex cache (never hex.pm), started
//! with `+D` by [`RuntimeRun`] through `mix run --no-start --no-halt tests/support/dbg_lab.exs`.
//! On every cell, a VM without the debugger (OTP 27/28, or no `+D`) must not offer it.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain, TrustedProject};
use ide_proc::{OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::channel::ErrorCode;
use ide_runtime::helper::term::EtfWriter;
use ide_runtime::helper::{
    CAP_DEBUG, HelperDist, NodeId, Pid, RunOptions, RunState, RuntimeClient, RuntimeError,
    RuntimeRun, TermTree, code,
};

const T: Duration = Duration::from_secs(90);
const REQ: Duration = Duration::from_secs(10);

// DEBUG methods and events (docs/debug-protocol.md).
const DEBUG_INFO: u16 = 0x0301;
const BREAKPOINT_SET: u16 = 0x0302;
const BREAKPOINT_CLEAR: u16 = 0x0303;
const CONTINUE: u16 = 0x0305;
const FRAMES: u16 = 0x0306;
const PAUSED: u16 = 0x0307;
const DEBUG_DETACH: u16 = 0x0308;
const STEP_OPTIONS: u16 = 0x030C;
const EV_STOPPED: u16 = 0x0401;
const EV_RESUMED: u16 = 0x0402;
const EV_INSTRUMENT_PENDING: u16 = 0x0405;

const CONTROLLER: &str = "Elixir.ShopWeb.ProductController";
const CATALOG: &str = "Elixir.Shop.Catalog";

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
            "cell: Elixir {} / OTP {}",
            tc.versions.elixir.as_ref().unwrap(),
            otp.full
        );
        let otp_major = otp
            .full
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap();
        let dist = HelperDist::install(&tmp().join("dbg-helper-cache")).unwrap();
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
        let dir = tmp().join(format!("dbg-shop-{}", std::process::id()));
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

/// A running shop VM; `Drop` stops it.
struct Vm {
    run: RuntimeRun,
    status: PathBuf,
    cmd: PathBuf,
    sent: i64,
    port: u16,
    events: VecDeque<(u16, TermTree, SystemTime)>,
    stderr: std::sync::mpsc::Receiver<String>,
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

fn launch(tag: &str, plus_d: bool) -> Vm {
    let e = env();
    let s = shop();
    let dir = tmp().join(format!(
        "dbg-run-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let status = dir.join("status.etf");
    let cmd = dir.join("cmd.txt");
    std::fs::write(&cmd, "").unwrap();
    let port = free_port();
    let script = repo().join("crates/ide-runtime/tests/support/dbg_lab.exs");
    let mut spec =
        e.tc.command(ToolKind::Mix)
            .unwrap()
            .args(["run", "--no-start", "--no-halt", "--no-compile"])
            .arg(&script)
            .env("MIX_ENV", "dev")
            .env("PORT", port.to_string())
            .env("IRIDIS_STATUS", &status)
            .env("IRIDIS_CMD", &cmd)
            .stdout(StdioMode::Null)
            .stderr(StdioMode::Piped);
    if plus_d {
        spec = spec.env("ERL_AFLAGS", "+D");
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
        events: VecDeque::new(),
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
    vm
}

fn read_status(p: &Path) -> TermTree {
    loop {
        if let Ok(b) = std::fs::read(p)
            && let Ok(t) = TermTree::decode(&b)
        {
            return t;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---------------------------------------------------------------------------------------
// Term helpers

fn get(t: &TermTree, n: NodeId, k: &str) -> NodeId {
    t.map_get(n, k).unwrap_or_else(|| panic!("no key {k}"))
}

fn atom_at(t: &TermTree, n: NodeId, k: &str) -> String {
    t.as_atom(get(t, n, k)).unwrap_or("?").to_owned()
}

fn int_at(t: &TermTree, n: NodeId, k: &str) -> i64 {
    t.as_int(get(t, n, k)).unwrap()
}

fn bin_at(t: &TermTree, n: NodeId, k: &str) -> String {
    String::from_utf8_lossy(t.as_binary(get(t, n, k)).unwrap()).into_owned()
}

fn pid_at(t: &TermTree, n: NodeId, k: &str) -> Pid {
    t.as_pid(get(t, n, k)).unwrap()
}

/// `{M, F, A}` as text.
fn mfa(t: &TermTree, n: NodeId) -> String {
    let e = t.tuple(n);
    format!(
        "{}.{}/{}",
        t.as_atom(e[0]).unwrap(),
        t.as_atom(e[1]).unwrap(),
        t.as_int(e[2]).unwrap()
    )
}

/// The variables of a frame: (name, preview, rebound).
fn vars(t: &TermTree, frame: NodeId) -> Vec<(String, String, i64)> {
    t.list(get(t, frame, "vars"))
        .iter()
        .map(|&v| {
            (
                bin_at(t, v, "name"),
                bin_at(t, v, "value"),
                int_at(t, v, "rebound"),
            )
        })
        .collect()
}

fn names(vs: &[(String, String, i64)]) -> Vec<&str> {
    vs.iter().map(|v| v.0.as_str()).collect()
}

/// A PID written back into a request (same node name, numbers and creation).
fn write_pid(w: &mut EtfWriter, t: &TermTree, p: Pid) {
    w.pid(t.atom(p.node), p.id, p.serial, p.creation);
}

fn same_pid(a: Pid, at: &TermTree, b: Pid, bt: &TermTree) -> bool {
    at.atom(a.node) == bt.atom(b.node)
        && a.id == b.id
        && a.serial == b.serial
        && a.creation == b.creation
}

fn bp_params(module: &str, line: i64, scope_name: Option<&str>) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(if scope_name.is_some() { 3 } else { 2 });
    w.atom("module").binary(module.as_bytes());
    w.atom("line").int(line);
    if let Some(n) = scope_name {
        w.atom("scope").tuple(2).atom("name").binary(n.as_bytes());
    }
    w.finish()
}

fn pid_params(t: &TermTree, p: Pid, frame: Option<i64>) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(if frame.is_some() { 2 } else { 1 });
    w.atom("pid");
    write_pid(&mut w, t, p);
    if let Some(f) = frame {
        w.atom("frame").int(f);
    }
    w.finish()
}

fn linger_params(ms: i64) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(1);
    w.atom("linger_ms").int(ms);
    w.finish()
}

fn empty() -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(0);
    w.finish()
}

// ---------------------------------------------------------------------------------------
// The VM

impl Vm {
    fn client(&self) -> RuntimeClient {
        self.run.client().expect("attached")
    }

    fn req(&self, method: u16, params: &[u8]) -> Result<TermTree, RuntimeError> {
        let raw = self.client().debug_request(method, params, REQ)?.wait()?;
        Ok(TermTree::decode(&raw).expect("ETF answer"))
    }

    fn ok(&self, method: u16, params: &[u8]) -> TermTree {
        self.req(method, params)
            .unwrap_or_else(|e| panic!("debug method {method:#06x} failed: {e}"))
    }

    fn pump(&mut self) {
        let now = SystemTime::now();
        for e in self
            .run
            .session_mut()
            .expect("attached")
            .take_debug_events()
        {
            let t = TermTree::decode(&e.payload).expect("ETF event");
            self.events.push_back((e.method, t, now));
        }
    }

    /// The first queued (or next) event of this kind that satisfies `pred`.
    fn event(&mut self, method: u16, pred: impl Fn(&TermTree) -> bool) -> (TermTree, SystemTime) {
        let deadline = Instant::now() + REQ;
        loop {
            self.pump();
            if let Some(i) = self
                .events
                .iter()
                .position(|(m, t, _)| *m == method && pred(t))
            {
                let (_, t, at) = self.events.remove(i).unwrap();
                return (t, at);
            }
            if Instant::now() >= deadline {
                let out: String = self.stderr.try_iter().collect();
                panic!("no event {method:#06x} (queued: {:?})\n{out}", self.kinds());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn kinds(&self) -> Vec<u16> {
        self.events.iter().map(|e| e.0).collect()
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
            let s = read_status(&self.status);
            if s.as_int(get(&s, s.root(), "done")).unwrap() >= self.sent {
                return s;
            }
            assert!(Instant::now() < deadline, "command {line:?} never ran");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The loaded module's MD5 equals its .beam's.
    fn disk_code_loaded(&mut self, module: &str) -> bool {
        let s = self.cmd(&format!("md5 {module}"));
        let r = s.root();
        s.as_binary(get(&s, r, "md5_loaded")) == s.as_binary(get(&s, r, "md5_disk"))
    }
}

/// A plain HTTP/1.1 GET on its own connection: (status, body).
fn http(port: u16, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: localhost\r\naccept: application/json, text/html\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    (status, body)
}

fn http_async(port: u16, path: &'static str) -> std::thread::JoinHandle<(u16, String)> {
    std::thread::spawn(move || http(port, path))
}

fn status_of(t: &TermTree) -> (String, Option<i64>) {
    let r = t.root();
    (atom_at(t, r, "status"), t.as_int(get(t, r, "line")))
}

/// Milliseconds from the VM's `t_hit` (system time, ns) to `at`.
fn since_hit_ms(t: &TermTree, at: SystemTime) -> f64 {
    let hit = int_at(t, t.root(), "t_hit") as i128;
    let now = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i128;
    (now - hit) as f64 / 1e6
}

fn stopped_pid(vm: &mut Vm, line: i64) -> (TermTree, Pid) {
    let (t, at) = vm.event(EV_STOPPED, |t| int_at(t, t.root(), "line") == line);
    eprintln!(
        "  stopped at line {line}; hit -> decoded {:.3} ms",
        since_hit_ms(&t, at)
    );
    let p = pid_at(&t, t.root(), "pid");
    (t, p)
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let i = ((v.len() as f64 - 1.0) * p / 100.0).round() as usize;
    v[i]
}

// ---------------------------------------------------------------------------------------
// Tests

/// The spike's scenario, one-line funs, detach, restore and the second-debugger rules, on
/// one VM (ticket DBG-02 acceptance).
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn breakpoints_stops_and_lifecycle_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("core", true);
    let port = vm.port;
    assert!(
        vm.client().capabilities() & CAP_DEBUG != 0,
        "OTP 29 + +D offers the debugger"
    );

    // Product ids, before any breakpoint.
    let (st, body) = http(port, "/api/products");
    assert_eq!(st, 200, "{body}");
    let id: i64 = body
        .split("\"id\":")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|s| s.parse().ok())
        .expect("a product id");

    // Attach (first DEBUG request) and the node's debugger slot.
    let info = vm.ok(DEBUG_INFO, &empty());
    let guard = pid_at(&info, info.root(), "guard");
    let s = vm.cmd("second_debugger");
    let r = s.root();
    let reg = get(&s, r, "second_register");
    assert_eq!(
        s.as_atom(s.tuple(reg)[1]),
        Some("already_exists"),
        "a second debugger is refused"
    );
    assert!(
        same_pid(pid_at(&s, r, "second_whereis"), &s, guard, &info),
        "and is told the holder (our guard)"
    );

    eprintln!("== the spike's scenario: ProductController.index, line 7 then 9");
    let set7 = vm.ok(BREAKPOINT_SET, &bp_params(CONTROLLER, 7, None));
    assert_eq!(status_of(&set7), ("verified".into(), Some(7)));
    let set9 = vm.ok(BREAKPOINT_SET, &bp_params(CONTROLLER, 9, None));
    assert_eq!(status_of(&set9), ("verified".into(), Some(9)));
    // Line 8 is blank: it moves to the next breakable line of index/2.
    let set8 = vm.ok(BREAKPOINT_SET, &bp_params(CONTROLLER, 8, None));
    assert_eq!(status_of(&set8), ("moved".into(), Some(9)));
    vm.ok(BREAKPOINT_CLEAR, &bp_params(CONTROLLER, 8, None));
    // Line 3 is between functions.
    let set3 = vm.ok(BREAKPOINT_SET, &bp_params(CONTROLLER, 3, None));
    assert_eq!(status_of(&set3).0, "unverified");
    assert_eq!(atom_at(&set3, set3.root(), "reason"), "not_in_function");
    vm.ok(BREAKPOINT_CLEAR, &bp_params(CONTROLLER, 3, None));

    let req = http_async(port, "/api/products");
    let (stop, p) = stopped_pid(&mut vm, 7);
    let root = stop.root();
    assert_eq!(
        mfa(&stop, get(&stop, root, "mfa")),
        "Elixir.ShopWeb.ProductController.index/2"
    );
    let frames = stop.list(get(&stop, root, "frames"));
    let top = frames[0];
    assert!(bin_at(&stop, top, "file").ends_with("lib/shop_web/controllers/product_controller.ex"));
    let v = vars(&stop, top);
    assert_eq!(names(&v), ["_params", "conn"], "{v:?}");
    assert_eq!(v[0].1, "%{}");
    assert!(v[1].1.starts_with("%Plug.Conn{"), "{}", v[1].1);
    assert!(
        frames
            .iter()
            .skip(1)
            .all(|&f| stop.map_get(f, "vars").is_none()),
        "only the top frame carries variables"
    );
    assert_eq!(
        mfa(&stop, get(&stop, frames[1], "mfa")),
        "Elixir.ShopWeb.ProductController.action/2"
    );

    // Non-stop: unrelated requests are served while it is paused.
    let others: Vec<_> = (0..20).map(|_| http_async(port, "/products/new")).collect();
    for h in others {
        assert_eq!(h.join().unwrap().0, 200);
    }
    let paused = vm.ok(PAUSED, &empty());
    let pl = paused.list(get(&paused, paused.root(), "paused"));
    assert_eq!(pl.len(), 1);
    assert!(same_pid(pid_at(&paused, pl[0], "pid"), &paused, p, &stop));

    // Another frame's variables, on request.
    let fr = vm.ok(
        FRAMES,
        &pid_params(&stop, p, Some(int_at(&stop, frames[1], "frame"))),
    );
    let ff = fr.list(get(&fr, fr.root(), "frames"));
    assert!(fr.map_get(ff[1], "vars").is_some());

    vm.ok(CONTINUE, &pid_params(&stop, p, None));
    vm.event(EV_RESUMED, |_| true);
    let (stop9, p9) = stopped_pid(&mut vm, 9);
    assert!(same_pid(p9, &stop9, p, &stop), "the same request process");
    let top9 = stop9.list(get(&stop9, stop9.root(), "frames"))[0];
    let v9 = vars(&stop9, top9);
    assert_eq!(names(&v9), ["_params", "conn", "products"], "{v9:?}");
    assert!(v9[2].1.contains("Keyboard"), "{}", v9[2].1);
    vm.ok(CONTINUE, &pid_params(&stop9, p9, None));
    assert_eq!(req.join().unwrap().0, 200, "continue returns the request");
    vm.ok(BREAKPOINT_CLEAR, &bp_params(CONTROLLER, 9, None));

    eprintln!("== a module a paused process is in stays instrumented (DBG-04)");
    // Modules are restored as soon as nothing uses them (no linger after steps, ADR 0561).
    vm.ok(STEP_OPTIONS, &linger_params(0));
    let a = http_async(port, "/api/products");
    let (stop_a, pa) = stopped_pid(&mut vm, 7);
    let clr = vm.ok(BREAKPOINT_CLEAR, &bp_params(CONTROLLER, 7, None));
    assert_eq!(atom_at(&clr, clr.root(), "restored"), "false");
    assert_eq!(
        atom_at(&clr, clr.root(), "kept"),
        "in_use",
        "the paused process may still step through it"
    );
    assert!(!vm.disk_code_loaded(CONTROLLER));
    vm.ok(CONTINUE, &pid_params(&stop_a, pa, None));
    assert_eq!(a.join().unwrap().0, 200);
    let deadline = Instant::now() + REQ;
    while !vm.disk_code_loaded(CONTROLLER) {
        assert!(Instant::now() < deadline, "not restored once unused");
        std::thread::sleep(Duration::from_millis(100));
    }

    eprintln!("== restore, and a load pending on old code");
    // A request blocks inside Shop.Catalog's disk code (the catalog Agent is suspended);
    // instrumenting Catalog makes that code old, so restoring it must wait for the request.
    vm.cmd("suspend_catalog");
    let r = http_async(port, "/api/products");
    let deadline = Instant::now() + REQ;
    loop {
        let q = vm.cmd("catalog_queue");
        if int_at(&q, q.root(), "catalog_queue") > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the request never reached the catalog"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let set33 = vm.ok(BREAKPOINT_SET, &bp_params(CATALOG, 33, None));
    assert_eq!(status_of(&set33), ("verified".into(), Some(33)));
    let clr = vm.ok(BREAKPOINT_CLEAR, &bp_params(CATALOG, 33, None));
    assert_eq!(atom_at(&clr, clr.root(), "restored"), "pending");
    let (pend, _) = vm.event(EV_INSTRUMENT_PENDING, |t| {
        atom_at(t, t.root(), "op") == "restore"
    });
    assert_eq!(
        pend.as_atom(get(&pend, pend.root(), "module")),
        Some(CATALOG)
    );
    assert!(
        !pend.list(get(&pend, pend.root(), "pids")).is_empty(),
        "the pending restore names the process in old code"
    );
    vm.cmd("resume_catalog");
    assert_eq!(r.join().unwrap().0, 200, "no process was killed");
    let deadline = Instant::now() + REQ;
    while !vm.disk_code_loaded(CATALOG) {
        assert!(Instant::now() < deadline, "the pending restore never ran");
        std::thread::sleep(Duration::from_millis(100));
    }
    let again = vm.ok(BREAKPOINT_SET, &bp_params(CONTROLLER, 7, None));
    assert_eq!(status_of(&again), ("verified".into(), Some(7)));
    let b = http_async(port, "/api/products");
    let (stop_b, pb) = stopped_pid(&mut vm, 7);
    vm.ok(CONTINUE, &pid_params(&stop_b, pb, None));
    assert_eq!(b.join().unwrap().0, 200);
    vm.ok(BREAKPOINT_CLEAR, &bp_params(CONTROLLER, 7, None));
    assert!(vm.disk_code_loaded(CONTROLLER));

    eprintln!("== one-line fun: Shop.Catalog line 33 scoped to the catalog Agent");
    let set33 = vm.ok(BREAKPOINT_SET, &bp_params(CATALOG, 33, Some(CATALOG)));
    assert_eq!(status_of(&set33), ("verified".into(), Some(33)));
    let before = vm.ok(DEBUG_INFO, &empty());
    let filtered0 = int_at(&before, before.root(), "filtered");
    let show: &'static str = Box::leak(format!("/products/{id}").into_boxed_str());
    let c = http_async(port, show);
    let (stop_c, pc) = stopped_pid(&mut vm, 33);
    assert_eq!(
        mfa(&stop_c, get(&stop_c, stop_c.root(), "mfa")),
        "Elixir.Shop.Catalog.-get_product!/1-fun-0-/2"
    );
    assert_eq!(
        atom_at(&stop_c, stop_c.root(), "registered_name"),
        "Elixir.Shop.Catalog",
        "the Agent's own process stopped"
    );
    let vc = vars(
        &stop_c,
        stop_c.list(get(&stop_c, stop_c.root(), "frames"))[0],
    );
    assert_eq!(names(&vc), ["&1", "id"], "{vc:?}");
    assert_eq!(vc[1].1, id.to_string());
    let info_c = vm.ok(DEBUG_INFO, &empty());
    assert_eq!(
        info_c.list(get(&info_c, info_c.root(), "paused")).len(),
        1,
        "the request process passed line 33 unpaused"
    );
    assert!(int_at(&info_c, info_c.root(), "filtered") > filtered0);
    assert_eq!(http(port, "/products/new").0, 200, "unrelated work goes on");
    vm.ok(CONTINUE, &pid_params(&stop_c, pc, None));
    assert_eq!(c.join().unwrap().0, 200);
    vm.ok(BREAKPOINT_CLEAR, &bp_params(CATALOG, 33, Some(CATALOG)));

    eprintln!("== detach with two paused processes");
    vm.ok(BREAKPOINT_SET, &bp_params(CONTROLLER, 7, None));
    let d1 = http_async(port, "/api/products");
    let (s1, p1) = stopped_pid(&mut vm, 7);
    let d2 = http_async(port, "/api/products");
    let (s2, p2) = stopped_pid(&mut vm, 7);
    assert!(!same_pid(p1, &s1, p2, &s2));
    let det = vm.ok(DEBUG_DETACH, &empty());
    assert_eq!(int_at(&det, det.root(), "resumed"), 2);
    assert_eq!(d1.join().unwrap().0, 200);
    assert_eq!(d2.join().unwrap().0, 200);
    assert_eq!(http(port, "/api/products").0, 200, "the node keeps serving");
    assert!(
        vm.disk_code_loaded(CONTROLLER),
        "detach restored the module"
    );

    eprintln!("== another tool holds the slot");
    let h = vm.cmd("hold_debugger");
    let holder = pid_at(&h, h.root(), "holder");
    match vm.req(DEBUG_INFO, &empty()) {
        Err(RuntimeError::Remote(e)) => {
            assert_eq!(e.code, code::DEBUGGER_BUSY);
            let d = TermTree::decode(&e.detail).unwrap();
            assert!(same_pid(pid_at(&d, d.root(), "holder"), &d, holder, &h));
        }
        other => panic!("expected DEBUGGER_BUSY, got {other:?}"),
    }
    vm.cmd("release_debugger");
    let fresh = vm.ok(DEBUG_INFO, &empty());
    assert!(
        fresh
            .list(get(&fresh, fresh.root(), "breakpoints"))
            .is_empty()
    );
}

/// `debug.instrument` (ADR 0494): arming a breakpoint in a project module that is not
/// instrumented yet, request sent -> answer decoded, over the fixture's project modules.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn debug_instrument_budget_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let vm = launch("instrument", true);
    // The first `def` line of each module in lib/.
    let mut targets: Vec<(String, i64)> = Vec::new();
    let mut files = vec![shop().dir.join("lib")];
    while let Some(d) = files.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                files.push(p);
            } else if p.extension().is_some_and(|x| x == "ex") {
                let text = std::fs::read_to_string(&p).unwrap();
                let mut module: Option<String> = None;
                for (i, l) in text.lines().enumerate() {
                    let t = l.trim_start();
                    if let Some(rest) = t.strip_prefix("defmodule ") {
                        module = rest
                            .split_whitespace()
                            .next()
                            .map(|m| format!("Elixir.{m}"));
                    } else if (t.starts_with("def ") || t.starts_with("defp "))
                        && let Some(m) = module.take()
                    {
                        targets.push((m, i as i64 + 1));
                    }
                }
            }
        }
    }
    targets.sort();
    assert!(targets.len() >= 10, "{targets:?}");
    let mut ms = Vec::new();
    let mut agent_ms = Vec::new();
    let mut resolved = 0;
    for _round in 0..5 {
        for (m, line) in &targets {
            let t0 = Instant::now();
            let r = vm.ok(BREAKPOINT_SET, &bp_params(m, *line, None));
            ms.push(t0.elapsed().as_secs_f64() * 1e3);
            agent_ms.push(int_at(&r, r.root(), "set_us") as f64 / 1e3);
            let (s, _) = status_of(&r);
            if s == "verified" || s == "moved" {
                resolved += 1;
            } else {
                eprintln!("  {m}:{line} -> {s} ({})", atom_at(&r, r.root(), "reason"));
            }
            let c = vm.ok(BREAKPOINT_CLEAR, &bp_params(m, *line, None));
            assert_ne!(atom_at(&c, c.root(), "restored"), "pending");
        }
    }
    let n = ms.len();
    let (p50, p95, max) = (pct(&mut ms, 50.0), pct(&mut ms, 95.0), pct(&mut ms, 100.0));
    let (a50, a95) = (pct(&mut agent_ms, 50.0), pct(&mut agent_ms, 95.0));
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    eprintln!(
        "PERF debug.instrument modules={} samples={n} resolved={resolved} p50={p50:.2} ms \
         p95={p95:.2} ms max={max:.2} ms (agent-side p50={a50:.2} p95={a95:.2} ms) load={}",
        targets.len(),
        load.split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ")
    );
    assert!(resolved * 10 >= n * 9, "most first-def lines resolve");
    assert!(p95 <= 100.0, "debug.instrument p95 {p95:.2} ms > 100 ms");
}

/// Without OTP 29+ and `+D` the debugger is not offered and DEBUG methods are unknown; the
/// helper's other operations are unaffected (their own tests run unchanged).
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn no_debugger_without_otp29_and_plus_d() {
    if !enabled() {
        return;
    }
    let e = env();
    let dir = tmp().join(format!("dbg-plain-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = ide_mix::TrustStore::in_memory().trust(&dir, None).unwrap();
    let spec =
        e.tc.command(ToolKind::Elixir)
            .unwrap()
            .args(["-e", "Process.sleep(:infinity)"])
            .stdout(StdioMode::Null)
            .stderr(StdioMode::Null);
    let mut run = RuntimeRun::start(
        &e.sup,
        &project,
        &dir,
        spec,
        &e.dist,
        RunOptions {
            attach_timeout: T,
            ..RunOptions::default()
        },
    )
    .unwrap();
    assert_eq!(*run.wait_attached(T), RunState::Attached);
    let client = run.client().unwrap();
    assert_eq!(client.capabilities() & CAP_DEBUG, 0, "no +D: no debugger");
    match client
        .debug_request(DEBUG_INFO, &empty(), REQ)
        .unwrap()
        .wait()
    {
        Err(RuntimeError::Remote(r)) => assert_eq!(r.code, ErrorCode::UNKNOWN_METHOD),
        other => panic!("expected UNKNOWN_METHOD, got {other:?}"),
    }
    // The helper still answers its own operations.
    assert!(client.info().unwrap().wait().is_ok());
    let _ = run.stop(StopOptions::with_grace(Duration::from_secs(3)));
}
