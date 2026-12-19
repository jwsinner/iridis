//! C-18 acceptance tests: the macro viewer's scratch VM with a real toolchain.
//!
//! Ignored by default (plain CI has no BEAM toolchain). Run with Elixir on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test macro_elixir -- --ignored --nocapture
//! ```
//!
//! `fixtures/library` is compiled with `MIX_ENV=test` (its dependencies are dev-only, so no
//! fetch and no hex.pm) into a build root in the target directory. The Phoenix test also
//! needs `IRIDIS_PHOENIX_FIXTURE`: a copy of `fixtures/phoenix` with its dependencies
//! fetched and compiled (`mix deps.get && mix compile`); it is skipped without it.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain};
use ide_proc::{OwnedProcess, Supervisor};
use ide_runtime::helper::HelperDist;
use ide_runtime::macros::service::{
    MacroService, ServiceConfig, ServiceError, ServiceEvent, VmState,
};
use ide_runtime::macros::{
    Caller, ErrorPhase, ExpandMode, ExpandRequest, Expansion, MarkKind, Outcome, Source,
};

const BOOT: Duration = Duration::from_secs(90);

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

struct Env {
    sup: Supervisor,
    tc: Toolchain,
    dist: HelperDist,
    tmp: PathBuf,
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
        let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("c18-macro");
        std::fs::create_dir_all(&tmp).unwrap();
        let dist = HelperDist::install(&tmp.join("helper-cache")).unwrap();
        Env { sup, tc, dist, tmp }
    })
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

/// The library fixture, compiled once per run (`MIX_ENV=test`, build root under target).
fn library() -> (&'static Path, &'static Path) {
    static LIB: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    let (root, build) = LIB.get_or_init(|| {
        let e = env();
        let root = repo().join("fixtures/library").canonicalize().unwrap();
        let build = e.tmp.join("library-build");
        let spec =
            e.tc.command(ToolKind::Mix)
                .unwrap()
                .arg("compile")
                .cwd(&root)
                .env("MIX_ENV", "test")
                .env("MIX_BUILD_ROOT", &build)
                .stdout(ide_proc::StdioMode::Piped)
                .stderr(ide_proc::StdioMode::Piped);
        let mut p = e.sup.spawn(&spec).unwrap();
        let out = read_all(&mut p);
        assert_eq!(
            p.wait().unwrap(),
            ide_proc::ExitInfo::Code(0),
            "mix compile: {out}"
        );
        (root, build)
    });
    (root, build)
}

struct Svc {
    svc: Option<MacroService>,
    rx: Receiver<ServiceEvent>,
    serial: u64,
}

impl Svc {
    fn start(root: &Path, build: Option<&Path>, mix_env: &str) -> Svc {
        let e = env();
        let project = ide_mix::TrustStore::in_memory()
            .trust(root, None)
            .expect("trust the fixture");
        let mut mix = e.tc.command(ToolKind::Mix).unwrap().env("MIX_ENV", mix_env);
        if let Some(b) = build {
            mix = mix.env("MIX_BUILD_ROOT", b);
        }
        let cfg = ServiceConfig {
            supervisor: e.sup.clone(),
            project,
            root: root.to_path_buf(),
            mix,
            dist: e.dist.clone(),
            scratch_dir: e.tmp.join("scratch"),
            boot_timeout: BOOT,
        };
        let (tx, rx) = mpsc::channel();
        let svc = MacroService::start(
            cfg,
            Box::new(move |ev| {
                let _ = tx.send(ev);
            }),
        );
        let mut s = Svc {
            svc: Some(svc),
            rx,
            serial: 0,
        };
        s.wait_ready();
        s
    }

    fn wait_ready(&mut self) -> Duration {
        let deadline = Instant::now() + BOOT + Duration::from_secs(15);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ServiceEvent::Vm(VmState::Ready { elixir, boot })) => {
                    eprintln!("scratch VM ready: Elixir {elixir}, boot {boot:?}");
                    return boot;
                }
                Ok(ServiceEvent::Vm(VmState::Failed(m))) => panic!("scratch VM failed: {m}"),
                Ok(_) => {}
                Err(_) => panic!("scratch VM not ready in time"),
            }
        }
    }

    fn run(&mut self, req: ExpandRequest) -> (Result<Box<Outcome>, ServiceError>, Duration) {
        self.serial += 1;
        let serial = self.serial;
        self.svc.as_ref().unwrap().expand(serial, req);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ServiceEvent::Done {
                    serial: s,
                    result,
                    latency,
                    ..
                }) if s == serial => return (result, latency),
                Ok(_) => {}
                Err(_) => panic!("no answer in 60 s"),
            }
        }
    }

    fn expand(&mut self, req: ExpandRequest) -> (Expansion, Duration) {
        let (r, latency) = self.run(req);
        match *r.expect("service error") {
            Outcome::Expanded(e) => (e, latency),
            Outcome::Failed(err) => panic!("expansion failed: {err:?}"),
        }
    }
}

impl Drop for Svc {
    fn drop(&mut self) {
        if let Some(s) = self.svc.take() {
            s.shutdown();
        }
    }
}

fn at(path: PathBuf, text: Option<&str>, line: u32, column: u32) -> Caller {
    Caller::At {
        source: Source {
            path,
            text: text.map(Arc::from),
        },
        line,
        column,
    }
}

fn request(caller: Caller) -> ExpandRequest {
    ExpandRequest {
        caller,
        macro_module: None,
        target: None,
        mode: ExpandMode::Auto,
        kernel: false,
        timeout: Duration::from_secs(5),
    }
}

fn slice<'a>(text: &'a str, r: &std::ops::Range<u32>) -> &'a str {
    &text[r.start as usize..r.end as usize]
}

fn p95(v: &mut [Duration]) -> Duration {
    v.sort();
    v[(v.len() * 95).div_ceil(100).saturating_sub(1)]
}

#[test]
#[ignore = "needs Elixir and IRIDIS_ELIXIR_TESTS=1"]
fn library_call_site_authoring_errors_and_kill_switch() {
    if !enabled() {
        return;
    }
    let (root, build) = library();
    let mut s = Svc::start(root, Some(build), "test");
    let caller = root.join("lib/sample_bank/interest_scheduler.ex");
    let macros_path = root.join("lib/sample_bank/macros.ex");
    let macros = std::fs::read_to_string(&macros_path).unwrap();

    // Call site: `defconst :max_rate_bps, 500` (line 11) with the caller's env.
    let (e, _) = s.expand(request(at(caller.clone(), None, 11, 3)));
    assert_eq!(e.call.name, "defconst");
    assert_eq!(e.call.module, "SampleBank.Macros");
    assert_eq!(e.text, "def max_rate_bps() do\n  500\nend");

    // `use SampleBank.Macros, currency: :USD` (line 5): Kernel.use, then __using__.
    let (e, _) = s.expand(request(at(caller.clone(), None, 5, 3)));
    assert_eq!(e.levels, 2, "{}", e.text);
    assert!(e.text.contains("import SampleBank.Macros"), "{}", e.text);
    assert!(e.text.contains("@default_currency :USD"), "{}", e.text);
    // `def default_currency` is a name, not a variable: no variable mark over it.
    assert!(
        !e.marks
            .iter()
            .any(|m| matches!(&m.kind, MarkKind::Var { name, .. } if name == "default_currency"))
    );

    // Authoring: the macro module from its (unsaved) buffer, unquotes tracked.
    let authoring = |text: &str, line: u32| ExpandRequest {
        macro_module: Some(Source {
            path: macros_path.clone(),
            text: Some(Arc::from(text)),
        }),
        target: Some("SampleBank.Macros".into()),
        ..request(at(caller.clone(), None, line, 3))
    };
    let (e, _) = s.expand(authoring(&macros, 11));
    assert_eq!(e.text, "def max_rate_bps() do\n  500\nend");
    let name_site = e
        .unquotes
        .iter()
        .find(|u| slice(&macros, &u.range) == "unquote(name)")
        .expect("unquote(name) site");
    let value_site = e
        .unquotes
        .iter()
        .find(|u| slice(&macros, &u.range) == "unquote(value)")
        .expect("unquote(value) site");
    let outs: Vec<&str> = e
        .outputs_of(name_site.id)
        .map(|r| slice(&e.text, &r))
        .collect();
    assert_eq!(outs, ["max_rate_bps"]);
    let outs: Vec<&str> = e
        .outputs_of(value_site.id)
        .map(|r| slice(&e.text, &r))
        .collect();
    assert_eq!(outs, ["500"]);
    // Hover both ways.
    let five = e.text.find("500").unwrap() as u32;
    assert_eq!(
        e.unquote_at_output(five + 1).map(|m| m.kind.clone()),
        Some(MarkKind::Unquote(value_site.id))
    );
    let inside = name_site.range.start + 9;
    assert_eq!(
        e.unquote_at_source(inside).map(|u| u.id),
        Some(name_site.id)
    );

    // Editing the quote body updates the expansion (the budget's measurement).
    let edited = macros.replace(
        "def unquote(name)(), do: unquote(value)",
        "def unquote(name)(), do: {:const, unquote(value)}",
    );
    assert_ne!(edited, macros);
    let mut lat = Vec::new();
    let mut vm = Vec::new();
    for i in 0..20 {
        // Alternate texts so each run is a real recompile.
        let text = if i % 2 == 0 { &edited } else { &macros };
        let (e, l) = s.expand(authoring(text, 11));
        if i % 2 == 0 {
            assert!(e.text.contains("{:const, 500}"), "{}", e.text);
            let outs: Vec<&str> = e
                .outputs_of(value_site.id)
                .map(|r| slice(&e.text, &r))
                .collect();
            assert_eq!(outs, ["500"]);
        }
        lat.push(l);
        vm.push(Duration::from_micros(e.timings.total_us));
    }
    eprintln!(
        "authoring edit -> expansion: p95 {:?} (vm {:?}), max {:?}",
        p95(&mut lat.clone()),
        p95(&mut vm),
        lat.iter().max().unwrap()
    );

    // A typed example call.
    let typed = ExpandRequest {
        macro_module: Some(Source {
            path: macros_path.clone(),
            text: Some(Arc::from(macros.as_str())),
        }),
        target: Some("SampleBank.Macros".into()),
        ..request(Caller::Typed {
            call: "defconst :answer, 42".into(),
            module: "SampleBank.Macros".into(),
        })
    };
    let (e, _) = s.expand(typed);
    assert_eq!(e.text, "def answer() do\n  42\nend");

    // A macro that raises: the error points into the macro module.
    let raising = macros.replace(
        "  defmacro defconst(name, value) do\n",
        "  defmacro defconst(name, value) do\n    if name == :max_rate_bps, do: raise(ArgumentError, \"no constants today\")\n",
    );
    let (r, _) = s.run(authoring(&raising, 11));
    match *r.unwrap() {
        Outcome::Failed(err) => {
            assert_eq!(err.phase, ErrorPhase::Expand, "{err:?}");
            assert!(err.message.contains("no constants today"), "{err:?}");
            assert!(err.file.ends_with("macros.ex"), "{err:?}");
            assert_eq!(err.line, 13, "{err:?}");
        }
        other => panic!("expected an error, got {other:?}"),
    }

    // A macro that returns invalid code.
    let invalid = macros.replace(
        "def unquote(name)(), do: unquote(value)",
        "def unquote(name)(), do: unquote(make_ref())",
    );
    let (r, _) = s.run(authoring(&invalid, 11));
    match *r.unwrap() {
        Outcome::Expanded(e) => {
            assert!(
                e.errors.iter().any(|x| x.phase == ErrorPhase::InvalidAst),
                "{:?}",
                e.errors
            );
        }
        Outcome::Failed(err) => assert!(
            matches!(err.phase, ErrorPhase::InvalidAst | ErrorPhase::Generated),
            "{err:?}"
        ),
    }

    // A module that does not compile: the error is the compiler's, at its line.
    let broken = macros.replace("defguard is_amount(value)", "defguard is_amount(value, )");
    let (r, _) = s.run(authoring(&broken, 11));
    match *r.unwrap() {
        Outcome::Failed(err) => {
            assert_eq!(err.phase, ErrorPhase::MacroParse, "{err:?}");
            assert_eq!(err.line, 5, "{err:?}");
        }
        other => panic!("expected a parse error, got {other:?}"),
    }

    // No macro call at the cursor (a blank line).
    let (r, _) = s.run(request(at(caller.clone(), None, 10, 1)));
    match *r.unwrap() {
        Outcome::Failed(err) => assert_eq!(err.phase, ErrorPhase::NoCall),
        other => panic!("expected no call, got {other:?}"),
    }

    // The kill switch: a macro that never returns is stopped at its deadline and the VM is
    // replaced; the next request works.
    let looping = macros.replace(
        "  defmacro defconst(name, value) do\n",
        "  defmacro defconst(name, value) do\n    Process.sleep(:infinity)\n",
    );
    let t0 = Instant::now();
    let mut req = authoring(&looping, 11);
    req.timeout = Duration::from_secs(1);
    let (r, _) = s.run(req);
    assert!(matches!(r, Err(ServiceError::TimedOut(_))), "{r:?}");
    assert!(t0.elapsed() < Duration::from_secs(10));
    s.wait_ready();
    let (e, _) = s.expand(request(at(caller.clone(), None, 11, 3)));
    assert_eq!(e.text, "def max_rate_bps() do\n  500\nend");

    // Expansions never leave the edited module behind: the call site sees the disk version.
    let (e, _) = s.expand(request(at(caller, None, 11, 3)));
    assert_eq!(e.text, "def max_rate_bps() do\n  500\nend");
}

#[test]
#[ignore = "needs Elixir and IRIDIS_ELIXIR_TESTS=1"]
fn untrusted_runs_nothing() {
    if !enabled() {
        return;
    }
    let e = env();
    let root = repo().join("fixtures/library").canonicalize().unwrap();
    let dir = e.tmp.join("trust-store");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = ide_mix::TrustStore::open(dir.join("trust.toml")).unwrap();
    let project = store.trust(&root, None).unwrap();
    store.revoke(&root).unwrap();
    assert!(!project.is_valid());
    let sup = Supervisor::new();
    let cfg = ServiceConfig {
        supervisor: sup.clone(),
        project,
        root: root.clone(),
        mix: e.tc.command(ToolKind::Mix).unwrap(),
        dist: e.dist.clone(),
        scratch_dir: e.tmp.join("scratch-untrusted"),
        boot_timeout: BOOT,
    };
    let (tx, rx) = mpsc::channel();
    let svc = MacroService::start(cfg, Box::new(move |ev| drop(tx.send(ev))));
    svc.expand(
        1,
        request(at(
            root.join("lib/sample_bank/interest_scheduler.ex"),
            None,
            11,
            3,
        )),
    );
    let mut answered = false;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(5)) {
        match ev {
            ServiceEvent::Vm(VmState::Ready { .. }) => {
                panic!("a VM started in an untrusted folder")
            }
            ServiceEvent::Done { result, .. } => {
                assert!(matches!(result, Err(ServiceError::NoVm(_))), "{result:?}");
                answered = true;
                break;
            }
            _ => {}
        }
    }
    assert!(answered);
    assert_eq!(sup.spawn_attempts(), 0, "nothing may be spawned");
    svc.shutdown();
}

#[test]
#[ignore = "needs Elixir, IRIDIS_ELIXIR_TESTS=1 and IRIDIS_PHOENIX_FIXTURE"]
fn phoenix_use_and_schema() {
    if !enabled() {
        return;
    }
    let Some(dir) = std::env::var_os("IRIDIS_PHOENIX_FIXTURE") else {
        eprintln!("skipped: set IRIDIS_PHOENIX_FIXTURE to a compiled copy of fixtures/phoenix");
        return;
    };
    let root = PathBuf::from(dir).canonicalize().unwrap();
    let mut s = Svc::start(&root, None, "dev");
    let controller = root.join("lib/shop_web/controllers/product_controller.ex");
    let web = root.join("lib/shop_web.ex");
    let web_text = std::fs::read_to_string(&web).unwrap();

    // `use ShopWeb, :controller`: Kernel.use, then ShopWeb.__using__ (ShopWeb.controller/0).
    let (e, l) = s.expand(request(at(controller.clone(), None, 2, 3)));
    eprintln!(
        "use ShopWeb, :controller: {l:?} (vm {} us)",
        e.timings.total_us
    );
    assert!(
        e.text.starts_with(
            "require ShopWeb\nuse Phoenix.Controller, formats: [:html, :json]\nimport Plug.Conn"
        ),
        "{}",
        e.text
    );
    assert!(e.text.contains("use Phoenix.VerifiedRoutes,"), "{}", e.text);
    assert!(e.more);

    // Ecto: `embedded_schema do ... end` with its fields.
    let product = root.join("lib/shop/catalog/product.ex");
    let (e, l) = s.expand(request(at(product.clone(), None, 9, 3)));
    eprintln!("embedded_schema: {l:?} (vm {} us)", e.timings.total_us);
    assert_eq!(e.call.module, "Ecto.Schema");
    assert!(
        e.text
            .contains("Ecto.Schema.__field__(__MODULE__, :name, :string, [])"),
        "{}",
        e.text
    );
    // Hygiene: the schema's own variables are Ecto.Schema's, not the caller's.
    assert!(e.marks.iter().any(|m| matches!(&m.kind,
        MarkKind::Var { name, context: Some(c), .. } if name == "prefix" && c == "Ecto.Schema")));
    // `field :name, :string` on its own.
    let (e, _) = s.expand(request(at(product, None, 10, 6)));
    assert_eq!(e.call.name, "field");
    assert!(e.text.contains(":name"), "{}", e.text);

    // Authoring ShopWeb: `unquote(verified_routes())` maps to the `use Phoenix.VerifiedRoutes`
    // fragment, and an edit to the quote body shows up.
    let authoring = |text: &str| ExpandRequest {
        macro_module: Some(Source {
            path: web.clone(),
            text: Some(Arc::from(text)),
        }),
        target: Some("ShopWeb".into()),
        ..request(at(controller.clone(), None, 2, 3))
    };
    let (e, _) = s.expand(authoring(&web_text));
    let controller_fn = web_text.find("def controller do").unwrap() as u32;
    let site = e
        .unquotes
        .iter()
        .filter(|u| u.range.start > controller_fn)
        .find(|u| slice(&web_text, &u.range) == "unquote(verified_routes())")
        .expect("the controller's unquote");
    let outs: Vec<&str> = e.outputs_of(site.id).map(|r| slice(&e.text, &r)).collect();
    assert_eq!(outs.len(), 1, "{:?}", e.marks);
    assert!(
        outs[0].starts_with("use Phoenix.VerifiedRoutes,"),
        "{outs:?}"
    );
    assert!(
        outs[0].ends_with("statics: ShopWeb.static_paths()"),
        "{outs:?}"
    );

    let edited = web_text.replacen(
        "      import Plug.Conn\n      unquote(verified_routes())",
        "      import Plug.Conn\n      alias Shop.Catalog\n      unquote(verified_routes())",
        1,
    );
    assert_ne!(edited, web_text);
    let mut lat = Vec::new();
    for i in 0..20 {
        let text = if i % 2 == 0 { &edited } else { &web_text };
        let (e, l) = s.expand(authoring(text));
        if i % 2 == 0 {
            assert!(e.text.contains("alias Shop.Catalog"), "{}", e.text);
        }
        lat.push(l);
    }
    eprintln!(
        "phoenix authoring edit -> expansion: p95 {:?}, max {:?}",
        p95(&mut lat.clone()),
        lat.iter().max().unwrap()
    );
}

/// One measured expansion: the VM's own timings, the channel round trip and the host's
/// decode (C-18b's breakdown, `docs/perf/c-18b-macro-realtime.md`).
#[derive(Clone, Copy)]
struct Sample {
    t: ide_runtime::macros::Timings,
    /// Send to reply (the VM's work plus the channel).
    vm: Duration,
    /// Submit to decoded.
    total: Duration,
}

impl Svc {
    fn sample(&mut self, req: ExpandRequest) -> (Expansion, Sample) {
        self.serial += 1;
        let serial = self.serial;
        self.svc.as_ref().unwrap().expand(serial, req);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ServiceEvent::Done {
                    serial: s,
                    result,
                    latency,
                    vm,
                }) if s == serial => match *result.expect("service error") {
                    Outcome::Expanded(e) => {
                        let t = e.timings;
                        return (
                            e,
                            Sample {
                                t,
                                vm,
                                total: latency,
                            },
                        );
                    }
                    Outcome::Failed(err) => panic!("expansion failed: {err:?}"),
                },
                Ok(_) => {}
                Err(_) => panic!("no answer in 60 s"),
            }
        }
    }
}

fn report(name: &str, samples: &[Sample]) {
    let us = |f: &dyn Fn(&Sample) -> u64| -> (u64, u64, u64) {
        let mut v: Vec<u64> = samples.iter().map(f).collect();
        v.sort_unstable();
        let p = |q: f64| v[((v.len() as f64 - 1.0) * q).round() as usize];
        (p(0.5), p(0.95), *v.last().unwrap())
    };
    type Part<'a> = (&'a str, &'a dyn Fn(&Sample) -> u64);
    let rows: [Part<'_>; 8] = [
        ("macro module compile", &|s| s.t.macro_us),
        ("caller up to the call", &|s| {
            s.t.caller_us.saturating_sub(s.t.expand_us)
        }),
        ("expansion levels", &|s| s.t.expand_us),
        ("two prints + markers", &|s| s.t.format_us),
        ("VM total", &|s| s.t.total_us),
        ("channel (send->reply - VM)", &|s| {
            (s.vm.as_micros() as u64).saturating_sub(s.t.total_us)
        }),
        ("host decode + map", &|s| {
            (s.total.as_micros() as u64).saturating_sub(s.vm.as_micros() as u64)
        }),
        ("submit -> decoded", &|s| s.total.as_micros() as u64),
    ];
    eprintln!(
        "breakdown {name} ({} runs), us p50 / p95 / max:",
        samples.len()
    );
    for (label, f) in rows {
        let (a, b, c) = us(f);
        eprintln!("  {label:<28} {a:>7} {b:>7} {c:>7}");
    }
}

/// C-18b: where an authoring edit's time goes, part by part, on both fixtures.
#[test]
#[ignore = "needs Elixir and IRIDIS_ELIXIR_TESTS=1 (phoenix also IRIDIS_PHOENIX_FIXTURE)"]
fn authoring_latency_breakdown() {
    if !enabled() {
        return;
    }
    let runs: usize = std::env::var("IRIDIS_MACRO_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    let (root, build) = library();
    let caller = root.join("lib/sample_bank/interest_scheduler.ex");
    let macros_path = root.join("lib/sample_bank/macros.ex");
    let macros = std::fs::read_to_string(&macros_path).unwrap();
    let edited = macros.replace("do: unquote(value)", "do: -unquote(value)");
    assert_ne!(edited, macros);
    {
        let mut s = Svc::start(root, Some(build), "test");
        let mut v = Vec::new();
        for i in 0..runs + 4 {
            let text = if i % 2 == 0 { &edited } else { &macros };
            let (e, smp) = s.sample(ExpandRequest {
                macro_module: Some(Source {
                    path: macros_path.clone(),
                    text: Some(Arc::from(text.as_str())),
                }),
                target: Some("SampleBank.Macros".into()),
                ..request(at(caller.clone(), None, 11, 3))
            });
            if i % 2 == 0 {
                assert_eq!(e.text, "def max_rate_bps() do\n  -500\nend");
            }
            // The first few warm the VM's code paths.
            if i >= 4 {
                v.push(smp);
            }
        }
        report("library defconst authoring", &v);
    }
    let Some(dir) = std::env::var_os("IRIDIS_PHOENIX_FIXTURE") else {
        eprintln!("phoenix skipped: set IRIDIS_PHOENIX_FIXTURE");
        return;
    };
    let root = PathBuf::from(dir).canonicalize().unwrap();
    let controller = root.join("lib/shop_web/controllers/product_controller.ex");
    let web = root.join("lib/shop_web.ex");
    let web_text = std::fs::read_to_string(&web).unwrap();
    let edited = web_text.replacen(
        "      import Plug.Conn\n      unquote(verified_routes())",
        "      import Plug.Conn, warn: false\n      unquote(verified_routes())",
        1,
    );
    assert_ne!(edited, web_text);
    let mut s = Svc::start(&root, None, "dev");
    let mut v = Vec::new();
    let mut c = Vec::new();
    for i in 0..runs + 4 {
        let text = if i % 2 == 0 { &edited } else { &web_text };
        let (e, smp) = s.sample(ExpandRequest {
            macro_module: Some(Source {
                path: web.clone(),
                text: Some(Arc::from(text.as_str())),
            }),
            target: Some("ShopWeb".into()),
            ..request(at(controller.clone(), None, 2, 3))
        });
        if i % 2 == 0 {
            assert!(
                e.text.contains("import Plug.Conn, warn: false"),
                "{}",
                e.text
            );
        }
        if i >= 4 {
            v.push(smp);
        }
    }
    // Macro-time code changes: a full compile of the module each time.
    let mut f = Vec::new();
    let code = web_text.replacen(
        "def controller do\n",
        "def controller do\n    _ = :edited\n",
        1,
    );
    assert_ne!(code, web_text);
    for i in 0..runs / 2 + 2 {
        let text = if i % 2 == 0 { &code } else { &web_text };
        let (_, smp) = s.sample(ExpandRequest {
            macro_module: Some(Source {
                path: web.clone(),
                text: Some(Arc::from(text.as_str())),
            }),
            target: Some("ShopWeb".into()),
            ..request(at(controller.clone(), None, 2, 3))
        });
        if i >= 2 {
            f.push(smp);
        }
    }
    // Call sites (the first one restores the code path's ShopWeb).
    for i in 0..runs + 1 {
        let (_, smp) = s.sample(request(at(controller.clone(), None, 2, 3)));
        if i >= 1 {
            c.push(smp);
        }
    }
    report("phoenix controller/0, macro-time edits (full compile)", &f);
    report("phoenix controller/0 authoring", &v);
    report("phoenix `use ShopWeb, :controller` call site", &c);
}

/// C-18b (ADR 0582): quotes run as templates expand exactly like compiled quotes. The
/// expected texts are what plain Elixir prints for `Macro.expand_once` of the same calls with
/// the module compiled normally (`elixir` on `tests/data/tpl_check.ex`), except that the
/// viewer prints an alias the quote resolved (`M`, the macro module's alias) by its full
/// name (ADR 0503), which also shows the template kept the quote's aliases. Each call is
/// expanded, then again after an edit to literal code of a quote (the template path: no
/// compile), then back.
#[test]
#[ignore = "needs Elixir and IRIDIS_ELIXIR_TESTS=1"]
fn templates_expand_like_compiled_quotes() {
    if !enabled() {
        return;
    }
    let (root, build) = library();
    let mut s = Svc::start(root, Some(build), "test");
    let path = root.join("lib/sample_bank/tpl_check.ex");
    let text = include_str!("data/tpl_check.ex");
    let typed = |text: &str, call: &str| ExpandRequest {
        macro_module: Some(Source {
            path: path.clone(),
            text: Some(Arc::from(text)),
        }),
        target: Some("SampleBank.TplCheck".into()),
        ..request(Caller::Typed {
            call: call.into(),
            module: "SampleBank.TplCheck".into(),
        })
    };
    let cases = [
        ("kw :f, [1, 2]", "def f() do\n  [1, 2]\nend"),
        ("nested 3", "{3 * 2, 1 + 3}"),
        (
            "outer()",
            "quote do\n  unquote(:deep) + unquote(unquote(:shallow))\nend",
        ),
        ("bound 5", "v = 5\nv + 1"),
        (
            "hygiene 7",
            "y = 7\n\nif y > 0 do\n  SampleBank.Money.new(y)\nelse\n  var!(z)\nend",
        ),
    ];
    let edited = text.replace(
        "do: [unquote_splicing(list)]",
        "do: [0, unquote_splicing(list)]",
    );
    assert_ne!(edited, text);
    for _ in 0..2 {
        for (call, want) in cases {
            let (e, _) = s.expand(typed(text, call));
            assert_eq!(e.text, want, "{call}");
        }
        let (e, _) = s.expand(typed(&edited, "kw :f, [1, 2]"));
        assert_eq!(e.text, "def f() do\n  [0, 1, 2]\nend");
    }
    // The hygiene marks survive the template: `y` is the macro's.
    let (e, _) = s.expand(typed(text, "hygiene 7"));
    assert!(
        e.marks.iter().any(|m| matches!(&m.kind,
        MarkKind::Var { name, context: Some(c), .. } if name == "y" && c == "SampleBank.TplCheck"))
    );
    // Unquotes still map to their output.
    let (e, _) = s.expand(typed(text, "nested 3"));
    let outs: Vec<&str> = e
        .marks
        .iter()
        .filter(|m| matches!(m.kind, MarkKind::Unquote(_)))
        .map(|m| slice(&e.text, &m.range))
        .collect();
    assert!(outs.contains(&"3 * 2"), "{outs:?}");
    // A call site after authoring sees the code path again (no TplCheck there).
    let caller = root.join("lib/sample_bank/interest_scheduler.ex");
    let (e, _) = s.expand(request(at(caller, None, 11, 3)));
    assert_eq!(e.text, "def max_rate_bps() do\n  500\nend");
}
