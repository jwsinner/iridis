//! C-20 acceptance: evaluate and trace in the running app (`helper/src/iridis_helper_live.erl`,
//! `ide_runtime::helper::live`), on a real `mix phx.server` of a copy of `fixtures/phoenix`.
//!
//! Ignored by default (no BEAM toolchain in plain test runs). Run with one cell's `elixir`
//! and `erl` first on `PATH` (OTP 27 or later; no `+D`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --release --test live_elixir -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The fixture's dependencies come from the local Hex cache (`HEX_OFFLINE=1`, never hex.pm).
//! The budgets' metrics are printed as `PERF eval.inline …` and `PERF trace.overhead …`
//! lines (ADR 0645).

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain, TrustStore, TrustedProject};
use ide_proc::{OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::helper::clause::{ClauseMatch, ClauseResult};
use ide_runtime::helper::inspect::TermView;
use ide_runtime::helper::live::{
    CallLog, CallResult, EvalErrorKind, EvalOutcome, EvalRequest, StopReason, TraceSpec,
    TraceState, ValueBounds,
};
use ide_runtime::helper::{
    CAP_CLAUSE, CAP_LIVE, HelperDist, PathStep, RunOptions, RunState, RuntimeClient, RuntimeError,
    RuntimeRun,
};

const T: Duration = Duration::from_secs(120);
const CONTROLLER: &str = "Elixir.ShopWeb.ProductController";
const CONTROLLER_FILE: &str = "lib/shop_web/controllers/product_controller.ex";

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
    otp: String,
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
        let otp = tc.versions.otp.clone().unwrap().full;
        eprintln!(
            "cell: Elixir {} / OTP {otp}",
            tc.versions.elixir.as_ref().unwrap()
        );
        let dist = HelperDist::install(&tmp().join("live-helper-cache")).unwrap();
        Env { sup, tc, dist, otp }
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

/// A compiled copy of `fixtures/phoenix` without the esbuild/tailwind watchers.
struct Shop {
    dir: PathBuf,
    project: TrustedProject,
}

fn shop() -> &'static Shop {
    static SHOP: OnceLock<Shop> = OnceLock::new();
    SHOP.get_or_init(|| {
        let e = env();
        let dir = tmp().join(format!("live-shop-{}", std::process::id()));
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
        let project = TrustStore::in_memory()
            .trust(&dir, None)
            .expect("trust the copy");
        Shop { dir, project }
    })
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// `mix phx.server` with the helper (no `+D`); `Drop` stops it.
struct App {
    run: RuntimeRun,
    port: u16,
    project: TrustedProject,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

fn launch_in(dir: &Path, project: &TrustedProject) -> Result<App, String> {
    let e = env();
    let port = free_port();
    let spec =
        e.tc.command(ToolKind::Mix)
            .unwrap()
            .args(["phx.server", "--no-compile"])
            .env("MIX_ENV", "dev")
            .env("PORT", port.to_string())
            .stdout(StdioMode::Null)
            .stderr(StdioMode::Null);
    let mut run = RuntimeRun::start(
        &e.sup,
        project,
        dir,
        spec,
        &e.dist,
        RunOptions {
            attach_timeout: T,
            ..RunOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    if *run.state() == RunState::Starting {
        let state = run.wait_attached(T).clone();
        assert_eq!(state, RunState::Attached, "helper did not attach");
    }
    let app = App {
        run,
        port,
        project: project.clone(),
    };
    let deadline = Instant::now() + T;
    loop {
        if let Ok(mut c) = Http::connect(port)
            && c.get("/api/products").is_ok_and(|(s, _)| s == 200)
        {
            break;
        }
        assert!(Instant::now() < deadline, "the endpoint did not answer");
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(app)
}

fn launch() -> App {
    let s = shop();
    launch_in(&s.dir, &s.project).unwrap()
}

impl App {
    fn client(&self) -> RuntimeClient {
        self.run.client().expect("attached")
    }
}

/// A keep-alive HTTP/1.1 client (one connection, as a browser tab would).
struct Http {
    s: TcpStream,
    buf: Vec<u8>,
}

impl Http {
    fn connect(port: u16) -> std::io::Result<Http> {
        let s = TcpStream::connect(("127.0.0.1", port))?;
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Http { s, buf: Vec::new() })
    }

    fn get(&mut self, path: &str) -> std::io::Result<(u16, Vec<u8>)> {
        write!(
            self.s,
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\n\r\n"
        )?;
        loop {
            if let Some(i) = find(&self.buf, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&self.buf[..i]).into_owned();
                let status: u16 = head
                    .split(' ')
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    })
                    .unwrap_or(0);
                while self.buf.len() < i + 4 + len {
                    self.fill()?;
                }
                let body = self.buf[i + 4..i + 4 + len].to_vec();
                self.buf.drain(..i + 4 + len);
                return Ok((status, body));
            }
            self.fill()?;
        }
    }

    fn fill(&mut self) -> std::io::Result<()> {
        let mut b = [0u8; 16384];
        let n = self.s.read(&mut b)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.buf.extend_from_slice(&b[..n]);
        Ok(())
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn pct(sorted: &[Duration], p: f64) -> f64 {
    let i = ((sorted.len() as f64 - 1.0) * p / 100.0).round() as usize;
    sorted[i].as_secs_f64() * 1e3
}

fn eval(app: &App, req: &EvalRequest<'_>) -> EvalOutcome {
    app.client()
        .evaluate(&app.project, req)
        .unwrap()
        .wait()
        .unwrap()
}

fn value_text(o: &EvalOutcome) -> &str {
    match o {
        EvalOutcome::Value(v) => &v.preview,
        EvalOutcome::Error(e) => panic!("expected a value, got {e:?}"),
    }
}

/// Acceptance 1: `Shop.Catalog.list_products() |> length()` in the running app shows the
/// count; the file's aliases apply; errors come back at the expression; values page lazily;
/// secrets stay masked. Emits `eval.inline` (request to decoded result).
#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn evaluate_in_the_running_app() {
    if !enabled() {
        return;
    }
    let app = launch();
    assert!(app.client().capabilities() & CAP_LIVE != 0, "no CAP_LIVE");
    let s = shop();
    let file = s.dir.join(CONTROLLER_FILE);

    // The acceptance expression, at the controller's line 7 (inside index/2).
    let mut req = EvalRequest::new("Shop.Catalog.list_products() |> length()");
    req.file = Some(&file);
    req.module = Some(CONTROLLER);
    req.line = 7;
    assert_eq!(value_text(&eval(&app, &req)), "3");

    // The file's `alias Shop.Catalog` is in scope there.
    req.source = "Catalog.list_products() |> Enum.map(& &1.name)";
    assert_eq!(
        value_text(&eval(&app, &req)),
        r#"["Keyboard", "Monitor", "Mouse"]"#
    );

    // A lazy, expandable value: the list's first struct is fetched by path.
    req.source = "Catalog.list_products()";
    req.bounds = ValueBounds {
        depth: 1,
        ..ValueBounds::default()
    };
    let EvalOutcome::Value(v) = eval(&app, &req) else {
        panic!("no value");
    };
    let view = TermView::new(v.part.clone());
    assert!(!view.rows().is_empty());
    let part = app
        .client()
        .eval_value(
            &app.project,
            v.handle,
            &[PathStep::Elem(0)],
            0,
            &ValueBounds::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    let mut s0 = String::new();
    let row = TermView::new(part).rows().len();
    assert!(row > 0);
    view.write_row(0, &mut s0);
    eprintln!("first row: {s0}; part rows {row}");

    // Errors: syntax (with the position), a raise, a timeout.
    req.bounds = ValueBounds::default();
    req.source = "1 +";
    let EvalOutcome::Error(e) = eval(&app, &req) else {
        panic!("1 + evaluated");
    };
    assert_eq!(e.kind, EvalErrorKind::Syntax, "{e:?}");
    assert!(e.line.is_some(), "{e:?}");
    req.source = "Catalog.get_product!(-1)";
    let EvalOutcome::Error(e) = eval(&app, &req) else {
        panic!("no raise");
    };
    assert_eq!(e.kind, EvalErrorKind::Error, "{e:?}");
    assert!(e.message.contains("NotFound"), "{e:?}");
    req.source = "Process.sleep(5_000)";
    req.timeout = Duration::from_millis(300);
    let EvalOutcome::Error(e) = eval(&app, &req) else {
        panic!("no timeout");
    };
    assert_eq!(e.kind, EvalErrorKind::Timeout, "{e:?}");
    req.timeout = Duration::from_secs(5);

    // Secrets (DBG-02's predicate): an expression ending in a secret name is masked whole,
    // a secret-named field by key.
    req.source = "password = \"hunter2\"; password";
    let o = eval(&app, &req);
    assert_eq!(value_text(&o), "*****");
    req.source = "%{user: \"ada\", api_token: \"abc123\"}";
    let t = value_text(&eval(&app, &req)).to_owned();
    assert!(!t.contains("abc123"), "{t}");

    // eval.inline: request to decoded result, 100 runs of the acceptance expression.
    req.source = "Shop.Catalog.list_products() |> length()";
    let mut d = Vec::new();
    for _ in 0..100 {
        let t0 = Instant::now();
        let o = eval(&app, &req);
        d.push(t0.elapsed());
        assert_eq!(value_text(&o), "3");
    }
    d.sort_unstable();
    eprintln!(
        "PERF eval.inline fixture=phoenix otp={} samples={} p50={:.2} ms p95={:.2} ms max={:.2} ms",
        env().otp,
        d.len(),
        pct(&d, 50.0),
        pct(&d, 95.0),
        pct(&d, 100.0)
    );
    assert!(
        pct(&d, 95.0) <= 20.0,
        "eval.inline p95 over 20 ms (ADR 0645)"
    );
}

/// Acceptance 2 and 3: tracing `ProductController.index/2` during 50 requests shows 50
/// bounded entries with args and returns, then stops by itself; the request p50 overhead
/// while tracing stays within `trace.overhead`.
#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn trace_calls_in_the_running_app() {
    if !enabled() {
        return;
    }
    let app = launch();
    let client = app.client();
    let mut http = Http::connect(app.port).unwrap();

    let mut spec = TraceSpec::new(CONTROLLER, Some("index"));
    spec.arity = Some(2);
    spec.max_calls = 50;
    let started = client
        .trace_start(&app.project, &spec)
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(started.functions, vec![("index".to_owned(), 2)]);
    eprintln!("trace setup {:?}", started.setup);

    // A reader long-polls, as the Calls panel does.
    let id = started.id;
    let reader = {
        let client = client.clone();
        std::thread::spawn(move || {
            let mut log = CallLog::new(id);
            let mut reads = 0;
            while !log.finished() {
                let page = client
                    .trace_read(id, log.rev, 200, Duration::from_secs(2))
                    .unwrap()
                    .wait()
                    .unwrap();
                reads += 1;
                log.apply(page);
            }
            (log, reads)
        })
    };
    for _ in 0..50 {
        let (status, _) = http.get("/api/products").unwrap();
        assert_eq!(status, 200);
    }
    let (log, reads) = reader.join().unwrap();
    let last = log.last.as_ref().unwrap();
    assert_eq!(last.state, TraceState::Stopped);
    assert_eq!(last.reason, Some(StopReason::Calls), "{last:?}");
    assert_eq!(log.entries.len(), 50);
    for e in &log.entries {
        assert_eq!((e.function.as_str(), e.arity), ("index", 2));
        assert!(e.args.contains("Plug.Conn"), "{}", e.args);
        assert!(e.args.len() <= 480 + 8, "unbounded args: {}", e.args.len());
        match &e.result {
            CallResult::Returned(r) => assert!(r.contains("Plug.Conn"), "{r}"),
            other => panic!("call {} has no return: {other:?}", e.seq),
        }
        assert!(e.duration.is_some());
    }
    let d = log.durations();
    eprintln!(
        "trace: 50 entries in {reads} reads, index/2 p50 {:.3} ms, first caller {:?}",
        pct(&d, 50.0),
        log.entries[0].caller
    );
    // More requests after the stop are not traced.
    for _ in 0..5 {
        http.get("/api/products").unwrap();
    }
    let after = client
        .trace_read(id, 0, 1000, Duration::ZERO)
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(after.entries.len(), 50);

    // trace.overhead: request p50 with index/2 traced (a trace that does not stop during
    // the run: 1,000 calls, 60 s) over the same requests untraced, in 16 interleaved
    // rounds that alternate which half goes first, so drift in the machine's load cancels.
    let rounds = 16;
    let per = 100;
    let mut ratios = Vec::new();
    let (mut all_off, mut all_on) = (Vec::new(), Vec::new());
    for _ in 0..20 {
        http.get("/api/products").unwrap();
    }
    let mut timed = |n: usize| {
        let mut d = Vec::with_capacity(n);
        for _ in 0..n {
            let t0 = Instant::now();
            http.get("/api/products").unwrap();
            d.push(t0.elapsed());
        }
        d
    };
    let mut spec = TraceSpec::new(CONTROLLER, Some("index"));
    spec.arity = Some(2);
    spec.max_calls = 1000;
    spec.max_time = Duration::from_secs(60);
    for round in 0..rounds {
        let traced_first = round % 2 == 1;
        let mut off = if traced_first { Vec::new() } else { timed(per) };
        let t = client
            .trace_start(&app.project, &spec)
            .unwrap()
            .wait()
            .unwrap();
        let mut on = timed(per);
        let page = client.trace_stop(t.id).unwrap().wait().unwrap();
        assert_eq!(page.calls, per as u64, "{page:?}");
        if traced_first {
            off = timed(per);
        }
        off.sort_unstable();
        on.sort_unstable();
        ratios.push(pct(&on, 50.0) / pct(&off, 50.0));
        all_off.extend(off);
        all_on.extend(on);
    }
    all_off.sort_unstable();
    all_on.sort_unstable();
    ratios.sort_by(f64::total_cmp);
    let ratio = ratios[ratios.len() / 2];
    eprintln!(
        "PERF trace.overhead fixture=phoenix otp={} ratio={ratio:.3} x-floor (rounds {ratios:?}) \
         off p50={:.3} ms on p50={:.3} ms added p50={:.1} us",
        env().otp,
        pct(&all_off, 50.0),
        pct(&all_on, 50.0),
        (pct(&all_on, 50.0) - pct(&all_off, 50.0)) * 1e3
    );
    assert!(
        ratio <= 1.15,
        "trace.overhead {ratio:.3} x-floor (ADR 0645)"
    );
}

/// Acceptance 4: an untrusted folder runs nothing. A revoked grant starts no VM, and a
/// running app's evaluations and traces are refused before anything is sent (the side
/// effect of the expression never happens).
#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn untrusted_folder_runs_nothing() {
    if !enabled() {
        return;
    }
    let s = shop();
    // A store of its own: revoking it leaves the other tests' grant alone.
    let mut store = TrustStore::in_memory();
    let grant = store.trust(&s.dir, None).unwrap();
    let app = launch_in(&s.dir, &grant).unwrap();
    let marker = s.dir.join("c20-marker.txt");
    let _ = std::fs::remove_file(&marker);
    let mut source = String::from("File.write!(\"");
    source.push_str(marker.to_str().unwrap());
    source.push_str("\", \"ran\")");
    let req = EvalRequest::new(&source);

    // Revoke: the same token is now invalid.
    store.revoke(&s.dir).unwrap();
    assert!(!app.project.is_valid());
    let r = app.client().evaluate(&app.project, &req);
    assert!(matches!(r, Err(RuntimeError::Untrusted)), "{r:?}");
    let r = app
        .client()
        .trace_start(&app.project, &TraceSpec::new(CONTROLLER, Some("index")));
    assert!(matches!(r, Err(RuntimeError::Untrusted)), "{r:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !marker.exists(),
        "the expression ran in an untrusted folder"
    );

    // No VM starts for the revoked grant either.
    let started = Instant::now();
    let r = launch_in(&s.dir, &app.project);
    assert!(r.is_err(), "a VM started for a revoked grant");
    assert!(started.elapsed() < Duration::from_secs(2));
    eprintln!("untrusted: refused ({})", r.err().unwrap_or_default());

    // Trusted again: the same expression runs (the gate, not the expression, refused it).
    let fresh = store.trust(&s.dir, None).unwrap();
    let o = app.client().evaluate(&fresh, &req).unwrap().wait().unwrap();
    assert!(matches!(o, EvalOutcome::Value(_)), "{o:?}");
    assert!(marker.exists());
    let _ = std::fs::remove_file(&marker);
}

fn clause_match(app: &App, grant: &TrustedProject, m: &str, f: &str, args: &[&str]) -> ClauseMatch {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    app.client()
        .clause_match(grant, m, f, &args)
        .unwrap()
        .wait()
        .unwrap()
}

/// O-02 (ADR 0858): the clause matcher says which clause head failed for printed
/// arguments, in the running app, without running its code or creating atoms; refused for
/// a revoked grant.
#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn clause_match_in_the_running_app() {
    if !enabled() {
        return;
    }
    let s = shop();
    let mut store = TrustStore::in_memory();
    let grant = store.trust(&s.dir, None).unwrap();
    let app = launch_in(&s.dir, &grant).unwrap();
    assert!(
        app.client().capabilities() & CAP_CLAUSE != 0,
        "no CAP_CLAUSE"
    );
    // The matcher loads nothing (no `on_load` runs): a module that never ran is not
    // loaded in a dev VM, so the test loads it, as raising would have.
    assert_eq!(
        clause_match(
            &app,
            &grant,
            "ShopWeb.ProductLive.Index",
            "handle_event",
            &["1", "2", "3"]
        ),
        ClauseMatch::NotLoaded
    );
    eval(
        &app,
        &EvalRequest::new("Code.ensure_loaded!(ShopWeb.ProductLive.Index)"),
    );
    let socket = "#Phoenix.LiveView.Socket<id: \"phx-F\", endpoint: ShopWeb.Endpoint, assigns: %{__changed__: %{}, ...}, ...>";

    // `handle_event("validate", %{"product" => params}, socket)` and `("save", …)`: an
    // unknown event fails the first argument of both heads.
    let started = Instant::now();
    let m = clause_match(
        &app,
        &grant,
        "ShopWeb.ProductLive.Index",
        "handle_event",
        &["\"delete\"", "%{\"id\" => \"1\"}", socket],
    );
    eprintln!(
        "PERF clause.match {:.1}",
        started.elapsed().as_secs_f64() * 1e3
    );
    let ClauseMatch::Clauses(cs) = m else {
        panic!("{m:?}")
    };
    assert_eq!(cs.len(), 2, "{cs:?}");
    for c in &cs {
        assert_eq!(c.args[0], Some(false), "{c:?}");
        assert_eq!(
            c.args[2],
            Some(true),
            "an opaque value matches a variable: {c:?}"
        );
    }
    // "save" with the wrong map: the second argument fails the second head.
    let m = clause_match(
        &app,
        &grant,
        "ShopWeb.ProductLive.Index",
        "handle_event",
        &["\"save\"", "%{\"item\" => %{}}", socket],
    );
    let ClauseMatch::Clauses(cs) = m else {
        panic!("{m:?}")
    };
    assert_eq!(
        cs[1],
        ClauseResult {
            line: cs[1].line,
            args: vec![Some(true), Some(false), Some(true)],
            guard: Some(true),
            has_guard: false
        }
    );
    assert!(cs[1].line > cs[0].line);

    // An Erlang module (OTP ships debug info), a guard, and other answers.
    let m = clause_match(&app, &grant, ":lists", "seq", &["1", ":a"]);
    assert!(
        matches!(m, ClauseMatch::Clauses(ref cs) if cs.iter().any(|c| c.has_guard && c.guard == Some(false))),
        "{m:?}"
    );
    assert_eq!(
        clause_match(&app, &grant, "No.Such.Module.O02", "f", &["1"]),
        ClauseMatch::NotLoaded
    );
    let m = clause_match(
        &app,
        &grant,
        "ShopWeb.ProductLive.Index",
        "handle_event",
        &["1"],
    );
    assert!(
        matches!(m, ClauseMatch::NoFunction(ref a) if a.contains(&3)),
        "{m:?}"
    );

    // No atoms are created: a name nobody has used is read as text.
    let count = |app: &App| -> u64 {
        value_text(&eval(
            app,
            &EvalRequest::new(":erlang.system_info(:atom_count)"),
        ))
        .trim()
        .parse()
        .unwrap()
    };
    // Warm up (the first calls may load toolchain modules, whose atoms count), then 100
    // calls with 300 fresh names (an atom, a key, an alias each) must add none of them: the
    // count evaluations themselves add a constant few (3 here, with 50 calls or 100).
    let round = |app: &App, tag: &str, n: usize| {
        for i in 0..n {
            let a = format!(":o02_{tag}_never_seen_{i}");
            let k = format!("%{{o02_{tag}_key_{i}: 1}}");
            let m = format!("O02.{tag}.Never{i}");
            let _ = clause_match(
                app,
                &grant,
                "ShopWeb.ProductLive.Index",
                "handle_event",
                &[&a, &k, &m],
            );
        }
    };
    round(&app, "warm", 5);
    let before = count(&app);
    round(&app, "fresh", 100);
    let after = count(&app);
    assert!(
        after < before + 10,
        "atoms were created: {before} -> {after}"
    );

    store.revoke(&s.dir).unwrap();
    let r = app
        .client()
        .clause_match(&grant, "ShopWeb.ProductLive.Index", "handle_event", &[]);
    assert!(matches!(r, Err(RuntimeError::Untrusted)), "{r:?}");
}
