//! A-12 acceptance tests: the Erlang runtime helper inside a real dev VM (`fixtures/otp`).
//!
//! Ignored by default (plain CI has no BEAM toolchain). Run with one cell's `elixir` and
//! `erl` first on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test helper_elixir -- --ignored --nocapture
//! ```
//!
//! In CI `IRIDIS_CELL=<cell>` is set instead and the toolchain must be that cell. The VM
//! runs `mix run --no-halt tests/support/truth.exs` in `fixtures/otp` with `MIX_BUILD_ROOT`
//! in the target directory; the script records what `:sys`/`Supervisor` report in the same
//! VM (the truth the helper's answers are compared with) and keeps writing a status file
//! (connected nodes, distribution state, helper alive).

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain};
use ide_proc::{CommandSpec, OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::channel::CloseReason;
use ide_runtime::channel::client::{ClientOptions, TestClient};
use ide_runtime::helper::{
    Behaviour, ChildProcess, ChildType, ChildrenOptions, CutReason, Distribution, HelperDist,
    NodeId, OwnedPid, PeerKind, ProcessOptions, ProcessSelection, ProcessStatus, RuntimeError,
    RuntimeListener, RuntimeSession, StateOptions, Target, Term, TermTree,
};

const T: Duration = Duration::from_secs(60);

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

fn fixture() -> PathBuf {
    repo().join("fixtures/otp")
}

struct Env {
    sup: Supervisor,
    tc: Toolchain,
    /// Trust for the fixture (runtime launches need it; ADR 0191). From an in-memory store,
    /// as the IDE's comes from its file store.
    project: ide_mix::TrustedProject,
    build_root: PathBuf,
    dist: HelperDist,
}

/// Toolchain, compiled fixture and installed helper, shared by all tests of a run.
fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    ENV.get_or_init(|| {
        let sup = Supervisor::new();
        let mut req = Request::new(None, Trust::NoProject);
        req.method = MethodConfig::Inherited;
        req.login_shell = LoginShell::Never;
        let tc = resolve(&sup, &req);
        assert!(tc.is_usable(), "{}", tc.diagnostic_text());
        let ex = tc.versions.elixir.clone().unwrap();
        let otp = tc.versions.otp.clone().unwrap();
        if let Ok(cell) = std::env::var("IRIDIS_CELL")
            && !cell.is_empty()
        {
            assert_eq!(
                format!("elixir-{}.{}/otp-{}", ex.major, ex.minor, otp.major),
                cell
            );
        }
        eprintln!("cell: Elixir {ex} / OTP {}", otp.full);
        let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let build_root = tmp.join(format!("otp_lab-build-{}-{}", ex, otp.full));
        let dist = HelperDist::install(&tmp.join("helper-cache")).unwrap();
        let spec = tc
            .command(ToolKind::Mix)
            .unwrap()
            .arg("compile")
            .cwd(fixture())
            .env("MIX_BUILD_ROOT", &build_root)
            .env("MIX_ENV", "dev");
        let mut p = sup.spawn(&spec).unwrap();
        let out = read_all(&mut p);
        let exit = p.wait().unwrap();
        assert_eq!(
            exit,
            ide_proc::ExitInfo::Code(0),
            "mix compile failed: {out}"
        );
        let project = ide_mix::TrustStore::in_memory()
            .trust(&fixture(), None)
            .expect("trust the fixture");
        Env {
            sup,
            tc,
            project,
            build_root,
            dist,
        }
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

/// A running, instrumented fixture VM.
struct Vm {
    proc: OwnedProcess,
    session: Option<RuntimeSession>,
    truth: PathBuf,
    status: PathBuf,
    stderr: std::sync::mpsc::Receiver<String>,
}

#[derive(Default)]
struct Launch<'a> {
    sname: Option<&'a str>,
    workers: Option<u32>,
    token: Option<&'a str>,
}

fn launch(tag: &str, opts: Launch<'_>) -> Vm {
    let e = env();
    let listener = RuntimeListener::bind().unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "helper-{tag}-{}-{}",
        std::process::id(),
        listener.listener().port()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let truth = dir.join("truth.etf");
    let status = dir.join("status.etf");
    let script = repo().join("crates/ide-runtime/tests/support/truth.exs");
    let mut spec = match opts.sname {
        Some(n) => e.tc.command(ToolKind::Elixir).unwrap().args([
            "--sname",
            n,
            "--cookie",
            "iridis_test_cookie",
            "-S",
            "mix",
        ]),
        None => e.tc.command(ToolKind::Mix).unwrap(),
    }
    .args(["run", "--no-halt", "--no-compile"])
    .arg(&script)
    .env("MIX_BUILD_ROOT", &e.build_root)
    .env("MIX_ENV", "dev")
    .env("IRIDIS_TRUTH", &truth)
    .env("IRIDIS_STATUS", &status)
    .stdout(StdioMode::Null)
    .stderr(StdioMode::Piped);
    if let Some(w) = opts.workers {
        spec = spec.env("OTP_LAB_WORKERS", w.to_string());
    }
    let mut proc = match opts.token {
        // Wrong-token tests override the listener's variable after instrumenting, so they
        // spawn through the token themselves.
        Some(t) => {
            let spec = listener
                .instrument(spec.cwd(fixture()), &e.dist)
                .unwrap()
                .env("IRIDIS_RUNTIME_TOKEN", t);
            e.project.spawn(&e.sup, &spec).unwrap()
        }
        None => listener
            .launch(&e.sup, &e.project, &fixture(), spec, &e.dist)
            .unwrap(),
    };
    let (tx, stderr) = std::sync::mpsc::channel();
    let mut err = proc.take_stderr().unwrap();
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
    let session = if opts.token.is_some() {
        None
    } else {
        Some(listener.accept(T).unwrap_or_else(|err| {
            let out: String = stderr.try_iter().collect();
            panic!("helper did not attach: {err}\n{out}")
        }))
    };
    let vm = Vm {
        proc,
        session,
        truth,
        status,
        stderr,
    };
    vm.wait_file(&vm.truth);
    vm
}

impl Vm {
    fn s(&mut self) -> &mut RuntimeSession {
        self.session.as_mut().unwrap()
    }

    fn wait_file(&self, p: &Path) {
        let deadline = Instant::now() + T;
        while !p.exists() {
            assert!(
                Instant::now() < deadline,
                "VM did not write {}",
                p.display()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn truth(&self) -> TermTree {
        TermTree::decode(&std::fs::read(&self.truth).unwrap()).unwrap()
    }

    /// A status written after now.
    fn status(&self) -> TermTree {
        self.wait_file(&self.status);
        let first = read_status(&self.status);
        let i0 = first
            .as_int(first.map_get(first.root(), "i").unwrap())
            .unwrap();
        loop {
            let s = read_status(&self.status);
            if s.as_int(s.map_get(s.root(), "i").unwrap()).unwrap() > i0 + 1 {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop(mut self) {
        if let Some(s) = self.session.take() {
            let _ = s.detach(Duration::from_secs(5));
        }
        let _ = self
            .proc
            .stop(StopOptions::with_grace(Duration::from_secs(5)));
    }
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

fn field(t: &TermTree, k: &str) -> NodeId {
    t.map_get(t.root(), k)
        .unwrap_or_else(|| panic!("truth has no {k}"))
}

fn atom_set(t: &TermTree, list: NodeId) -> BTreeSet<String> {
    t.list(list)
        .iter()
        .map(|n| t.as_atom(*n).unwrap().to_owned())
        .collect()
}

fn pid_target(t: &TermTree, n: NodeId) -> Target {
    Target::Pid(OwnedPid::from_tree(t, t.as_pid(n).unwrap()))
}

// ---------------------------------------------------------------------------------------

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn attach_reports_identity_and_applications() {
    if !enabled() {
        return;
    }
    let mut vm = launch("identity", Launch::default());
    let info = vm.s().info().clone();
    assert_eq!(info.node, "nonode@nohost");
    assert_eq!(info.distribution, Distribution::Disabled);
    let otp = env().tc.versions.otp.as_ref().unwrap();
    assert_eq!(info.otp_release, otp.major.to_string());
    assert_eq!(
        info.elixir_vsn.as_deref(),
        Some(
            env()
                .tc
                .versions
                .elixir
                .as_ref()
                .unwrap()
                .to_string()
                .as_str()
        )
    );
    assert!(info.process_count > 10 && info.process_limit > info.process_count);
    let apps = vm.s().client().applications().unwrap().wait().unwrap();
    let lab = apps
        .apps
        .iter()
        .find(|a| a.name == "otp_lab")
        .expect("otp_lab running");
    let truth = vm.truth();
    let top = OwnedPid::from_tree(
        &truth,
        truth.as_pid(field(&truth, "top_supervisor")).unwrap(),
    );
    assert_eq!(lab.top_supervisor.as_ref(), Some(&top));
    assert!(apps.apps.iter().any(|a| a.name == "kernel"));
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn children_and_state_match_sys_and_supervisor() {
    if !enabled() {
        return;
    }
    let mut vm = launch("truth", Launch::default());
    let truth = vm.truth();
    let client = vm.s().client().clone();

    // Supervisor.which_children(OtpLab.Supervisor) vs the helper's expansion, child by child.
    for (target, key) in [
        (Target::name("Elixir.OtpLab.Supervisor"), "children"),
        (Target::name("Elixir.OtpLab.WorkerSup"), "worker_children"),
        (Target::name("Elixir.OtpLab.Registry"), "registry_children"),
    ] {
        let got = client
            .children(&target, &ChildrenOptions::default())
            .unwrap()
            .wait()
            .unwrap();
        let want = truth.list(field(&truth, key));
        assert_eq!(got.rows.len(), want.len(), "{key}");
        assert_eq!((got.total, got.omitted), (want.len() as u64, 0));
        let gt = got.tree();
        for (row, w) in got.rows.iter().zip(want) {
            let [id, child, ty, modules] = truth.tuple(*w) else {
                panic!("child tuple")
            };
            assert!(gt.same(row.id, &truth, *id), "{key}: child id");
            assert!(gt.same(row.modules, &truth, *modules), "{key}: modules");
            match row.process {
                ChildProcess::Pid(p) => {
                    assert_eq!(
                        Some(p).map(|p| OwnedPid::from_tree(gt, p)),
                        truth.as_pid(*child).map(|p| OwnedPid::from_tree(&truth, p))
                    )
                }
                other => panic!("{key}: child not running: {other:?}"),
            }
            let want_ty = match truth.as_atom(*ty) {
                Some("supervisor") => ChildType::Supervisor,
                _ => ChildType::Worker,
            };
            assert_eq!(row.child_type, want_ty);
        }
    }
    // Named children are reported with their names and supervisor-ness.
    let top = client
        .children(
            &Target::name("Elixir.OtpLab.Supervisor"),
            &ChildrenOptions::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    let names: BTreeSet<_> = top
        .rows
        .iter()
        .filter_map(|r| r.name.map(|a| top.atom(a).to_owned()))
        .collect();
    assert!(names.contains("Elixir.OtpLab.Config") && names.contains("Elixir.OtpLab.Machine"));
    let worker_sup = top
        .rows
        .iter()
        .find(|r| r.name.map(|a| top.atom(a)) == Some("Elixir.OtpLab.WorkerSup"))
        .unwrap();
    assert!(worker_sup.is_supervisor);

    // :sys.get_state vs the helper's snapshot: gen_server by name, gen_statem by PID.
    let snap = client
        .state(
            &Target::name("Elixir.OtpLab.Config"),
            &StateOptions::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(snap.behaviour, Behaviour::GenServer);
    assert_eq!(
        snap.module.map(|m| snap.atom(m)),
        Some("Elixir.OtpLab.Config")
    );
    assert!(!snap.truncated && snap.masked == 0);
    assert!(
        snap.tree()
            .same(snap.state, &truth, field(&truth, "config_state"))
    );
    let machine = top
        .rows
        .iter()
        .find(|r| r.name.map(|a| top.atom(a)) == Some("Elixir.OtpLab.Machine"))
        .unwrap();
    let snap = client
        .state(&top.target(machine).unwrap(), &StateOptions::default())
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(snap.behaviour, Behaviour::GenStatem);
    assert!(
        snap.tree()
            .same(snap.state, &truth, field(&truth, "machine_state"))
    );
    // A supervisor's own state (Elixir's DynamicSupervisor struct).
    let snap = client
        .state(
            &Target::name("Elixir.OtpLab.WorkerSup"),
            &StateOptions::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(snap.behaviour, Behaviour::Supervisor);

    // Process rows for the named processes match their names and behaviours.
    let config = pid_target(&truth, field(&truth, "config_pid"));
    let Target::Pid(config_pid) = &config else {
        unreachable!()
    };
    let rows = client
        .processes(
            &ProcessSelection::Pids(vec![config_pid.clone()]),
            &ProcessOptions::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    let r = &rows.rows[0];
    assert_eq!(r.name.map(|a| rows.atom(a)), Some("Elixir.OtpLab.Config"));
    assert_eq!(r.behaviour, Some(Behaviour::GenServer));
    assert_eq!(r.status, ProcessStatus::Waiting);
    assert!(r.memory > 0 && r.reductions > 0 && r.links >= 1);
    assert_eq!(
        r.initial.map(|m| (
            rows.atom(m.module).to_owned(),
            rows.atom(m.function).to_owned()
        )),
        Some(("Elixir.OtpLab.Config".into(), "init".into()))
    );
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn helper_is_absent_from_the_project_and_its_build() {
    if !enabled() {
        return;
    }
    let listing = |dir: &Path| -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        let mut stack = vec![dir.to_owned()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p.clone());
                }
                out.insert(p);
            }
        }
        out
    };
    let before = listing(&fixture());
    let mix_exs = std::fs::read(fixture().join("mix.exs")).unwrap();
    let vm = launch("absent", Launch::default());
    let _ = vm.status();
    vm.stop();
    assert_eq!(listing(&fixture()), before, "the project directory changed");
    assert_eq!(std::fs::read(fixture().join("mix.exs")).unwrap(), mix_exs);
    assert!(!String::from_utf8_lossy(&mix_exs).contains("iridis"));
    let build = listing(&env().build_root);
    assert!(
        build.iter().any(|p| p.ends_with("otp_lab.app")),
        "build output exists"
    );
    assert!(
        !build.iter().any(|p| p
            .strip_prefix(&env().build_root)
            .unwrap()
            .to_string_lossy()
            .contains("iridis")),
        "helper files in the build output"
    );
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn unauthenticated_connections_are_rejected_and_the_app_keeps_running() {
    if !enabled() {
        return;
    }
    // A local process that does not know the token gets no session.
    let listener = RuntimeListener::bind().unwrap();
    let wrong = "f".repeat(64);
    let r = TestClient::connect(
        listener.listener().port(),
        &wrong,
        &ClientOptions::default(),
    );
    assert!(r.is_err(), "wrong token accepted");
    assert!(listener.accept(Duration::from_millis(300)).is_err());
    // A VM given a wrong token: the helper is refused, prints why, and the app runs on.
    let vm = launch(
        "badtoken",
        Launch {
            token: Some(&"0".repeat(64)),
            ..Launch::default()
        },
    );
    let status = vm.status();
    assert_eq!(status.as_atom(field(&status, "helper")), Some("false"));
    let mut err = String::new();
    let deadline = Instant::now() + T;
    while !err.contains("iridis_helper: not connected") {
        assert!(Instant::now() < deadline, "no helper diagnostic: {err}");
        if let Ok(s) = vm.stderr.recv_timeout(Duration::from_millis(100)) {
            err.push_str(&s);
        }
    }
    assert!(!err.contains(&"0".repeat(64)), "token printed");
    let truth = vm.truth();
    assert!(truth.as_pid(field(&truth, "top_supervisor")).is_some());
    vm.stop();
}

fn find_cut(t: &TermTree, id: NodeId, pred: &dyn Fn(Term<'_>) -> bool, depth: usize) -> bool {
    let term = t.get(id);
    if pred(term) {
        return true;
    }
    let kids: &[NodeId] = match term {
        Term::Tuple { elems, .. } | Term::List { elems, .. } => elems,
        Term::Map { pairs, .. } => pairs,
        _ => &[],
    };
    depth < 64 && kids.iter().any(|k| find_cut(t, *k, pred, depth + 1))
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn bounds_produce_truncation_markers() {
    if !enabled() {
        return;
    }
    let mut vm = launch("bounds", Launch::default());
    let client = vm.s().client().clone();
    let big = Target::name("Elixir.OtpLab.Big");
    let snap = client
        .state(&big, &StateOptions::default())
        .unwrap()
        .wait()
        .unwrap();
    let t = snap.tree();
    assert!(snap.truncated && t.is_truncated(snap.state));
    let list = t.map_get(snap.state, "list").unwrap();
    assert!(matches!(t.get(list), Term::List { elems, omitted: 4_900, .. } if elems.len() == 100));
    let blob = t.map_get(snap.state, "blob").unwrap();
    assert!(matches!(t.get(blob), Term::Binary { bytes, total: 100_000 } if bytes.len() == 4096));
    let map = t.map_get(snap.state, "map").unwrap();
    assert!(matches!(t.get(map), Term::Map { pairs, omitted: 400 } if pairs.len() == 200));
    let tuple = t.map_get(snap.state, "tuple").unwrap();
    assert!(matches!(t.get(tuple), Term::Tuple { elems, omitted: 100 } if elems.len() == 100));
    let deep = t.map_get(snap.state, "deep").unwrap();
    assert!(find_cut(
        t,
        deep,
        &|x| matches!(
            x,
            Term::Cut {
                reason: CutReason::Depth,
                kind: ide_runtime::helper::TermKind::Map,
                ..
            }
        ),
        0
    ));
    // A small budget cuts by size, evenly: every top-level key is still present.
    let small = StateOptions {
        budget: 4096,
        ..StateOptions::default()
    };
    let snap = client.state(&big, &small).unwrap().wait().unwrap();
    let t = snap.tree();
    for k in ["list", "rows", "deep", "blob", "map", "tuple"] {
        assert!(t.map_get(snap.state, k).is_some(), "{k} kept");
    }
    assert!(find_cut(
        t,
        snap.state,
        &|x| matches!(
            x,
            Term::Cut {
                reason: CutReason::Budget,
                ..
            }
        ) || matches!(x, Term::List { omitted, .. } if omitted > 0),
        0
    ));
    // Row and children limits are reported as omitted counts.
    let rows = client
        .processes(
            &ProcessSelection::All,
            &ProcessOptions {
                limit: 5,
                ..ProcessOptions::default()
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(rows.rows.len(), 5);
    assert_eq!(rows.omitted, rows.total - 5);
    let kids = client
        .children(
            &Target::name("Elixir.OtpLab.WorkerSup"),
            &ChildrenOptions {
                limit: 3,
                ..ChildrenOptions::default()
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!((kids.rows.len(), kids.total, kids.omitted), (3, 10, 7));
    // Scale guards: beyond the tested scale the helper refuses unless confirmed.
    let r = client
        .children(
            &Target::name("Elixir.OtpLab.WorkerSup"),
            &ChildrenOptions {
                max_children: 5,
                ..ChildrenOptions::default()
            },
        )
        .unwrap()
        .wait();
    assert!(
        matches!(
            r,
            Err(RuntimeError::TooLarge {
                actual: 10,
                limit: 5,
                ..
            })
        ),
        "{r:?}"
    );
    let kids = client
        .children(
            &Target::name("Elixir.OtpLab.WorkerSup"),
            &ChildrenOptions {
                max_children: 5,
                confirm: true,
                ..ChildrenOptions::default()
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(kids.rows.len(), 10);
    let r = client
        .state(
            &big,
            &StateOptions {
                max_memory: 1024,
                ..StateOptions::default()
            },
        )
        .unwrap()
        .wait();
    assert!(
        matches!(r, Err(RuntimeError::TooLarge { limit: 1024, .. })),
        "{r:?}"
    );
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn slow_state_call_times_out_cleanly_and_cancel_works() {
    if !enabled() {
        return;
    }
    let mut vm = launch("slow", Launch::default());
    let client = vm.s().client().clone();
    let slow = Target::name("Elixir.OtpLab.Slow");
    let t0 = Instant::now();
    let r = client
        .state(
            &slow,
            &StateOptions {
                timeout: Duration::from_millis(300),
                ..StateOptions::default()
            },
        )
        .unwrap()
        .wait();
    let took = t0.elapsed();
    assert!(matches!(r, Err(RuntimeError::Timeout(_))), "{r:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    // Default 2 s timeout.
    let t0 = Instant::now();
    let r = client
        .state(&slow, &StateOptions::default())
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::Timeout(_))), "{r:?}");
    assert!(t0.elapsed() >= Duration::from_secs(2) && t0.elapsed() < Duration::from_secs(3));
    // Cancel a long one: the helper kills its worker and answers CANCELLED; the session
    // keeps working.
    let p = client
        .state(
            &slow,
            &StateOptions {
                timeout: Duration::from_secs(30),
                ..StateOptions::default()
            },
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    p.cancel();
    let ok = client
        .state(
            &Target::name("Elixir.OtpLab.Config"),
            &StateOptions::default(),
        )
        .unwrap()
        .wait();
    assert!(ok.is_ok());
    // The mailbox fixture shows a queue.
    let rows = client
        .processes(&ProcessSelection::All, &ProcessOptions::default())
        .unwrap()
        .wait()
        .unwrap();
    let mb = rows
        .rows
        .iter()
        .find(|r| r.name.map(|a| rows.atom(a)) == Some("Elixir.OtpLab.Mailbox"))
        .unwrap();
    assert!(mb.message_queue_len > 0);
    let slow_row = rows
        .rows
        .iter()
        .find(|r| r.name.map(|a| rows.atom(a)) == Some("Elixir.OtpLab.Slow"))
        .unwrap();
    // Busy (sleeping in handle_info), still detected as a GenServer from its module.
    assert_eq!(slow_row.behaviour, Some(Behaviour::GenServer));
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn dead_pid_is_process_not_found() {
    if !enabled() {
        return;
    }
    let mut vm = launch("dead", Launch::default());
    let truth = vm.truth();
    let dead = pid_target(&truth, field(&truth, "dead_pid"));
    let client = vm.s().client().clone();
    let r = client
        .state(&dead, &StateOptions::default())
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::NotFound(_))), "{r:?}");
    let r = client
        .children(&dead, &ChildrenOptions::default())
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::NotFound(_))), "{r:?}");
    let Target::Pid(p) = &dead else {
        unreachable!()
    };
    let rows = client
        .processes(
            &ProcessSelection::Pids(vec![p.clone()]),
            &ProcessOptions::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(rows.rows[0].status, ProcessStatus::Dead);
    let r = client
        .state(&Target::name("Elixir.NoSuchName"), &StateOptions::default())
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::NotFound(_))), "{r:?}");
    // Not a supervisor: refused without sending it anything.
    let r = client
        .children(
            &Target::name("Elixir.OtpLab.Config"),
            &ChildrenOptions::default(),
        )
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::NotSupported(_))), "{r:?}");
    // A PID of another node is refused without contacting it. (`kernel` is an atom that
    // exists in every VM; a node name the VM has never seen cannot even be decoded, since
    // the helper never creates atoms.)
    let remote = Target::Pid(OwnedPid {
        node: "kernel".into(),
        id: 1,
        serial: 0,
        creation: 1,
    });
    let r = client
        .state(&remote, &StateOptions::default())
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::NotLocal(_))), "{r:?}");
    let unknown = Target::Pid(OwnedPid {
        node: "never_seen@nowhere".into(),
        id: 1,
        serial: 0,
        creation: 1,
    });
    let r = client
        .state(&unknown, &StateOptions::default())
        .unwrap()
        .wait();
    assert!(matches!(r, Err(RuntimeError::BadRequest(_))), "{r:?}");
    // The helper itself is fine afterwards.
    assert!(client.info().unwrap().wait().is_ok());
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn secret_fields_are_masked() {
    if !enabled() {
        return;
    }
    let mut vm = launch("mask", Launch::default());
    let client = vm.s().client().clone();
    let vault = Target::name("Elixir.OtpLab.Vault");
    let snap = client
        .state(&vault, &StateOptions::default())
        .unwrap()
        .wait()
        .unwrap();
    let t = snap.tree();
    let s = snap.state;
    let masked = |id: NodeId| matches!(t.get(id), Term::Masked { .. });
    assert!(masked(t.map_get(s, "password").unwrap()));
    assert!(masked(t.map_get(s, "api_key").unwrap()));
    let repo = t.list(t.map_get(s, "repo").unwrap());
    let token = repo
        .iter()
        .find(|kv| t.as_atom(t.tuple(**kv)[0]) == Some("token"))
        .unwrap();
    assert!(masked(t.tuple(*token)[1]));
    let url = t.map_get(s, "url").unwrap();
    assert!(
        matches!(t.get(url), Term::MaskedUrl { bytes } if bytes == b"ecto://admin:*****@db.local:5432/app")
    );
    let endpoint = t.map_get(s, "endpoint").unwrap();
    assert!(masked(t.map_get(endpoint, "secret_key_base").unwrap()));
    assert_eq!(
        t.as_binary(t.map_get(endpoint, "host").unwrap()),
        Some(&b"example.com"[..])
    );
    assert_eq!(
        t.as_binary(t.map_get(s, "public").unwrap()),
        Some(&b"visible"[..])
    );
    assert_eq!(
        t.as_binary(t.map_get(s, "user").unwrap()),
        Some(&b"admin"[..])
    );
    assert_eq!(snap.masked, 5);
    assert_eq!(t.masked_count(s), 5);
    // Explicit reveal.
    let revealed = client
        .state(
            &vault,
            &StateOptions {
                unmask: true,
                ..StateOptions::default()
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    let rt = revealed.tree();
    assert_eq!(
        rt.as_binary(rt.map_get(revealed.state, "password").unwrap()),
        Some(&b"hunter2"[..])
    );
    assert_eq!(revealed.masked, 0);
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn node_list_unnamed_vm_says_distribution_disabled() {
    if !enabled() {
        return;
    }
    let mut vm = launch("unnamed", Launch::default());
    let table = vm.s().nodes().unwrap();
    assert!(table.distribution_disabled());
    assert!(table.peers().is_empty());
    assert_eq!(table.own().name, "nonode@nohost");
    // Observing did not start distribution.
    let status = vm.status();
    assert_eq!(status.as_atom(field(&status, "alive")), Some("false"));
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn node_list_named_vm_lists_peers_without_connecting() {
    if !enabled() {
        return;
    }
    let sname = format!("iridis_dev_{}", std::process::id());
    let mut vm = launch(
        "named",
        Launch {
            sname: Some(&sname),
            ..Launch::default()
        },
    );
    let me = vm.s().info().node.clone();
    assert!(matches!(
        vm.s().info().distribution,
        Distribution::Enabled { .. }
    ));
    let before = vm.status();
    assert!(
        before.list(field(&before, "nodes")).is_empty(),
        "no peers before"
    );
    let table = vm.s().nodes().unwrap();
    assert!(!table.distribution_disabled() && table.peers().is_empty());
    assert_eq!(table.own().name, me);

    // Peers the test starts connect to the dev VM; the helper only observes.
    let erl = env().tc.tool(ToolKind::Erl).unwrap().path.clone();
    let peer = |name: &str, hidden: bool| {
        let mut spec = CommandSpec::new(&erl).args([
            "-sname",
            name,
            "-setcookie",
            "iridis_test_cookie",
            "-noshell",
        ]);
        if hidden {
            spec = spec.arg("-hidden");
        }
        let eval = format!("pong = net_adm:ping('{me}'), timer:sleep(infinity).");
        env().sup.spawn(&spec.args(["-eval", &eval])).unwrap()
    };
    let vis = format!("iridis_peer_v_{}", std::process::id());
    let hid = format!("iridis_peer_h_{}", std::process::id());
    let mut pv = peer(&vis, false);
    let mut ph = peer(&hid, true);
    let host = me.split('@').nth(1).unwrap().to_owned();
    let (vis_full, hid_full) = (format!("{vis}@{host}"), format!("{hid}@{host}"));
    let deadline = Instant::now() + T;
    loop {
        let t = vm.s().nodes().unwrap();
        if t.peer(&vis_full).is_some_and(|p| p.connected)
            && t.peer(&hid_full).is_some_and(|p| p.connected)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "peers never showed up: {:?}",
            t.peers()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let t = vm.s().node_table();
    assert_eq!(t.peer(&vis_full).unwrap().kind, PeerKind::Visible);
    assert_eq!(t.peer(&hid_full).unwrap().kind, PeerKind::Hidden);
    assert_eq!(t.peer(&vis_full).unwrap().generation, 1);
    // The VM's connections are exactly the peers we started: nothing the helper made.
    let after = vm.status();
    let nodes = atom_set(&after, field(&after, "nodes"));
    assert_eq!(nodes, BTreeSet::from([vis_full.clone(), hid_full.clone()]));
    // Peer goes away: nodedown event reconciles to disconnected.
    pv.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
    let deadline = Instant::now() + T;
    loop {
        vm.s().poll_events();
        if vm
            .s()
            .node_table()
            .peer(&vis_full)
            .is_some_and(|p| !p.connected)
        {
            break;
        }
        assert!(Instant::now() < deadline, "nodedown never arrived");
        std::thread::sleep(Duration::from_millis(50));
    }
    let t = vm.s().nodes().unwrap();
    assert!(!t.peer(&vis_full).unwrap().connected && t.peer(&hid_full).unwrap().connected);
    let after = vm.status();
    assert_eq!(
        atom_set(&after, field(&after, "nodes")),
        BTreeSet::from([hid_full])
    );
    ph.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
    vm.stop();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn helper_never_imports_distribution_or_cookie_functions() {
    if !enabled() {
        return;
    }
    // Static proof for spec §8.8.4 / G13: the helper's beams import no function that
    // connects, issues RPC or touches cookies.
    let erl = env().tc.tool(ToolKind::Erl).unwrap().path.clone();
    let ebin = env().dist.ebin().to_string_lossy().replace('\\', "/");
    let eval = format!(
        "{{ok, Fs}} = file:list_dir(\"{ebin}\"), \
         [begin {{ok, {{_, [{{imports, I}}]}}}} = beam_lib:chunks(filename:join(\"{ebin}\", F), [imports]), \
          [io:format(\"~s:~s/~b~n\", [M, Fn, A]) || {{M, Fn, A}} <- I] end || F <- Fs], halt()."
    );
    let mut p = env()
        .sup
        .spawn(&CommandSpec::new(&erl).args(["-noshell", "-eval", &eval]))
        .unwrap();
    let out = read_all(&mut p);
    assert_eq!(p.wait().unwrap(), ide_proc::ExitInfo::Code(0), "{out}");
    assert!(out.contains("sys:get_state/2"), "imports listed: {out}");
    for bad in [
        "net_kernel:connect_node",
        "net_kernel:start",
        "net_kernel:stop",
        "net_adm:",
        "rpc:",
        "erpc:",
        "erlang:set_cookie",
        "erlang:get_cookie",
        "auth:",
        "global:",
        "erlang:spawn/4",
        "erlang:monitor_node",
        "erlang:disconnect_node",
        "erlang:binary_to_atom",
        "erlang:list_to_atom",
        "erlang:binary_to_existing_atom",
        "erlang:list_to_existing_atom",
    ] {
        assert!(
            !out.lines().any(|l| l.starts_with(bad)),
            "helper imports {bad}: {out}"
        );
    }
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn detach_stops_the_helper_and_a_crashed_vm_fails_pending_requests() {
    if !enabled() {
        return;
    }
    let mut vm = launch("detach", Launch::default());
    assert_eq!(
        vm.status().as_atom(field(&vm.status(), "helper")),
        Some("true")
    );
    let reason = vm
        .session
        .take()
        .unwrap()
        .detach(Duration::from_secs(5))
        .unwrap();
    assert!(matches!(reason, CloseReason::Detached { .. }), "{reason:?}");
    let status = vm.status();
    assert_eq!(status.as_atom(field(&status, "helper")), Some("false"));
    // The application keeps running.
    let truth = vm.truth();
    assert!(truth.as_pid(field(&truth, "top_supervisor")).is_some());
    vm.stop();

    // Crash: kill the VM while a request is outstanding.
    let mut vm = launch("crash", Launch::default());
    let client = vm.s().client().clone();
    let pending = client
        .state(
            &Target::name("Elixir.OtpLab.Slow"),
            &StateOptions {
                timeout: Duration::from_secs(20),
                ..StateOptions::default()
            },
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    vm.proc
        .stop(StopOptions::with_grace(Duration::ZERO))
        .unwrap();
    let r = pending.wait();
    assert!(
        matches!(r, Err(RuntimeError::TargetDown(CloseReason::PeerClosed))),
        "{r:?}"
    );
    let deadline = Instant::now() + T;
    while vm.s().ended().is_none() {
        vm.s().poll_events();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(vm.s().ended(), Some(&CloseReason::PeerClosed));
    let r = client.info().map(|_| ());
    assert!(matches!(r, Err(RuntimeError::TargetDown(_))), "{r:?}");
}

/// Spec §9.1: runtime refresh on the 500-process fixture within ~1 s. One refresh = the
/// application list, every supervisor of `otp_lab` expanded, and process rows for all
/// processes. Printed for docs/perf/a-12-runtime.md.
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn refresh_500_process_fixture() {
    if !enabled() {
        return;
    }
    let mut vm = launch(
        "refresh500",
        Launch {
            workers: Some(500),
            ..Launch::default()
        },
    );
    let client = vm.s().client().clone();
    let mut samples = Vec::new();
    let mut parts = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let mut rows_n = 0;
    for _ in 0..20 {
        let t0 = Instant::now();
        let apps = client.applications().unwrap().wait().unwrap();
        let t1 = Instant::now();
        let top = apps
            .apps
            .iter()
            .find(|a| a.name == "otp_lab")
            .unwrap()
            .top_supervisor
            .clone()
            .unwrap();
        let mut queue = vec![Target::Pid(top)];
        let mut children = 0;
        while let Some(sup) = queue.pop() {
            let c = client
                .children(&sup, &ChildrenOptions::default())
                .unwrap()
                .wait()
                .unwrap();
            children += c.rows.len();
            queue.extend(
                c.rows
                    .iter()
                    .filter(|r| r.is_supervisor)
                    .filter_map(|r| c.target(r)),
            );
        }
        let t2 = Instant::now();
        let rows = client
            .processes(&ProcessSelection::All, &ProcessOptions::default())
            .unwrap()
            .wait()
            .unwrap();
        let t3 = Instant::now();
        rows_n = rows.rows.len();
        assert!(
            children >= 500 && rows_n >= 500,
            "{children} children, {rows_n} rows"
        );
        assert_eq!(rows.omitted, 0);
        samples.push(t3 - t0);
        parts.0 += t1 - t0;
        parts.1 += t2 - t1;
        parts.2 += t3 - t2;
    }
    samples.sort();
    let n = samples.len() as u32;
    eprintln!(
        "refresh500: {rows_n} rows; p50 {:?}, max {:?}; mean apps {:?}, tree {:?}, rows {:?}",
        samples[samples.len() / 2],
        samples[samples.len() - 1],
        parts.0 / n,
        parts.1 / n,
        parts.2 / n
    );
    assert!(samples[samples.len() - 1] < Duration::from_secs(1));
    vm.stop();
}

/// Runs without Elixir: an untrusted, revoked or foreign token starts nothing (ADR 0191).
#[test]
fn launch_requires_trust_for_the_directory() {
    use ide_runtime::helper::LaunchError;
    let sup = Supervisor::new();
    let tmp =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("launch-trust-{}", std::process::id()));
    let (a, b) = (tmp.join("a"), tmp.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let dist = HelperDist::install(&tmp.join("cache")).unwrap();
    let mut store = ide_mix::TrustStore::in_memory();
    let token = store.trust(&a, None).unwrap();
    let listener = RuntimeListener::bind().unwrap();
    let spec = || ide_proc::CommandSpec::new("erl").args(["-noshell", "-s", "init", "stop"]);
    // `b` is not covered by the token for `a`.
    let r = listener.launch(&sup, &token, &b, spec(), &dist);
    assert!(matches!(r, Err(LaunchError::Untrusted)), "{:?}", r.err());
    // Revoked.
    store.revoke(&a).unwrap().unwrap();
    let r = listener.launch(&sup, &token, &a, spec(), &dist);
    assert!(matches!(r, Err(LaunchError::Untrusted)), "{:?}", r.err());
    assert_eq!(sup.spawn_attempts(), 0, "{:?}", sup.audit().records());
}
