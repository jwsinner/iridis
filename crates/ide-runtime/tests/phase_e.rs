//! Phase E core acceptance (E-01..E-05): runtime runs, the supervision tree and process
//! table models with incremental refresh, the lazy state inspector, runtime-to-source
//! links and the node list, against a real dev VM (a copy of `fixtures/otp`).
//!
//! Ignored by default (no BEAM toolchain in plain test runs). Run with one cell's `elixir`
//! and `erl` first on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test phase_e -- --ignored --nocapture
//! ```
//!
//! Each VM runs `mix run --no-halt tests/support/lab.exs` through [`RuntimeRun`]; the
//! script writes a status file and executes commands the test appends to a command file
//! (kill a child, add workers, start distribution, probe the helper). Every VM is stopped
//! by its guard's `Drop` even when an assertion fails.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain, TrustedProject};
use ide_proc::{CommandSpec, OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::channel::CloseReason;
use ide_runtime::helper::inspect::{InspectError, Inspector, InspectorState, RowKind, TermView};
use ide_runtime::helper::model::{
    ChildState, ExpandPolicy, Expansion, PidKey, ProcessTable, SupervisionTree, TreeNodeId,
    refresh_processes, refresh_tree,
};
use ide_runtime::helper::source::{self, BufferState, Difference, Origin};
use ide_runtime::helper::{
    CAP_INCREMENTAL, CAP_SOURCE, CAP_STATE_PATH, ChildrenOptions, Connection, HelperDist,
    LaunchMode, LoadStatus, ObjectCode, PathStep, PeerKind, ProcessOptions, ProcessSelection,
    RunOptions, RunState, RuntimeClient, RuntimeRun, StateOptions, Target, Term, TermTree,
    Uninstrumented,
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

fn tmp() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

/// A compiled copy of `fixtures/otp` (copies can be edited; the fixture is protected).
struct Lab {
    dir: PathBuf,
    build_root: PathBuf,
    project: TrustedProject,
}

struct Env {
    sup: Supervisor,
    tc: Toolchain,
    dist: HelperDist,
    lab: Lab,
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

fn compile(sup: &Supervisor, tc: &Toolchain, dir: &Path, build_root: &Path) {
    let spec = tc
        .command(ToolKind::Mix)
        .unwrap()
        .arg("compile")
        .cwd(dir)
        .env("MIX_BUILD_ROOT", build_root)
        .env("MIX_ENV", "dev");
    let mut p = sup.spawn(&spec).unwrap();
    let out = read_all(&mut p);
    let exit = p.wait().unwrap();
    assert_eq!(
        exit,
        ide_proc::ExitInfo::Code(0),
        "mix compile failed: {out}"
    );
}

fn new_lab(sup: &Supervisor, tc: &Toolchain, tag: &str) -> Lab {
    let ex = tc.versions.elixir.clone().unwrap();
    let otp = tc.versions.otp.clone().unwrap();
    let dir = tmp().join(format!(
        "phase-e-{tag}-{ex}-{}-{}",
        otp.full,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&repo().join("fixtures/otp"), &dir);
    let build_root = dir.join("build");
    compile(sup, tc, &dir, &build_root);
    let project = ide_mix::TrustStore::in_memory()
        .trust(&dir, None)
        .expect("trust the copy");
    Lab {
        dir,
        build_root,
        project,
    }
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
        eprintln!(
            "cell: Elixir {} / OTP {}",
            tc.versions.elixir.as_ref().unwrap(),
            tc.versions.otp.as_ref().unwrap().full
        );
        let dist = HelperDist::install(&tmp().join("helper-cache")).unwrap();
        let lab = new_lab(&sup, &tc, "lab");
        Env { sup, tc, dist, lab }
    })
}

#[derive(Clone, Copy)]
struct Opts<'a> {
    workers: Option<u32>,
    mode: LaunchMode,
    /// Start through `elixir --cookie` (no name: distribution off until `dist_start`).
    cookie: Option<&'a str>,
    dist: Option<&'a HelperDist>,
    lab: Option<&'a Lab>,
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Opts {
            workers: None,
            mode: LaunchMode::Instrumented,
            cookie: None,
            dist: None,
            lab: None,
        }
    }
}

/// A running lab VM; `Drop` stops it (and everything it started).
struct Vm {
    run: RuntimeRun,
    status: PathBuf,
    cmd: PathBuf,
    sent: i64,
    stderr: std::sync::mpsc::Receiver<String>,
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

fn launch(tag: &str, o: Opts<'_>) -> Vm {
    let e = env();
    let lab = o.lab.unwrap_or(&e.lab);
    let dir = tmp().join(format!(
        "phase-e-run-{tag}-{}-{}",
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
    let script = repo().join("crates/ide-runtime/tests/support/lab.exs");
    let mut spec = match o.cookie {
        Some(c) => {
            e.tc.command(ToolKind::Elixir)
                .unwrap()
                .args(["--cookie", c, "-S", "mix"])
        }
        None => e.tc.command(ToolKind::Mix).unwrap(),
    }
    .args(["run", "--no-halt", "--no-compile"])
    .arg(&script)
    .env("MIX_BUILD_ROOT", &lab.build_root)
    .env("MIX_ENV", "dev")
    .env("IRIDIS_STATUS", &status)
    .env("IRIDIS_CMD", &cmd)
    .stdout(StdioMode::Null)
    .stderr(StdioMode::Piped);
    if let Some(w) = o.workers {
        spec = spec.env("OTP_LAB_WORKERS", w.to_string());
    }
    let mut run = RuntimeRun::start(
        &e.sup,
        &lab.project,
        &lab.dir,
        spec,
        o.dist.unwrap_or(&e.dist),
        RunOptions {
            mode: o.mode,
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
        stderr,
    };
    if *vm.run.state() == RunState::Starting {
        let state = vm.run.wait_attached(T).clone();
        if state != RunState::Attached {
            let out: String = vm.stderr.try_iter().collect();
            panic!("helper did not attach: {state:?}\n{out}");
        }
    }
    vm.status();
    vm
}

impl Vm {
    fn client(&self) -> RuntimeClient {
        self.run.client().expect("attached")
    }

    fn wait_status_file(&self) {
        let deadline = Instant::now() + T;
        while !self.status.exists() {
            if Instant::now() >= deadline {
                let out: String = self.stderr.try_iter().collect();
                panic!("VM did not write its status file\n{out}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A status written after now.
    fn status(&self) -> TermTree {
        self.wait_status_file();
        let i0 = int(&read_status(&self.status), "i");
        let deadline = Instant::now() + T;
        loop {
            let s = read_status(&self.status);
            if int(&s, "i") > i0 + 1 {
                return s;
            }
            assert!(Instant::now() < deadline, "VM stopped writing its status");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs one lab command and returns the first status written after it ran.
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
            if int(&s, "done") >= self.sent {
                return s;
            }
            assert!(Instant::now() < deadline, "command {line:?} never ran");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Stops the run and checks nothing it started is left.
    fn finish(mut self) {
        let r = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(5)))
            .unwrap();
        assert!(r.remaining.is_empty(), "left running: {:?}", r.remaining);
        assert!(matches!(
            self.run.state(),
            RunState::Stopped { remaining: 0 }
        ));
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

fn int(t: &TermTree, k: &str) -> i64 {
    t.as_int(t.map_get(t.root(), k).unwrap_or_else(|| panic!("no {k}")))
        .unwrap()
}

fn flag(t: &TermTree, k: &str) -> bool {
    t.as_atom(t.map_get(t.root(), k).unwrap_or_else(|| panic!("no {k}"))) == Some("true")
}

fn atom(t: &TermTree, k: &str) -> String {
    t.as_atom(t.map_get(t.root(), k).unwrap())
        .unwrap()
        .to_owned()
}

fn pid_key(t: &TermTree, k: &str) -> PidKey {
    PidKey::of(t.as_pid(t.map_get(t.root(), k).unwrap()).unwrap())
}

fn pct(v: &mut [Duration], p: usize) -> Duration {
    v.sort();
    v[(v.len() * p / 100).min(v.len() - 1)]
}

// --- E-01 ----------------------------------------------------------------------------

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e01_instrumented_run_header_detach_and_stop() {
    if !enabled() {
        return;
    }
    let mut vm = launch("e01", Opts::default());
    let other = launch("e01b", Opts::default());
    let st = vm.run.status();
    assert_eq!(st.connection, Connection::Connected);
    assert_eq!(st.node.as_deref(), Some("nonode@nohost"));
    assert!(st.distribution_disabled);
    let otp = env().tc.versions.otp.as_ref().unwrap();
    assert_eq!(st.otp, Some(otp.major.to_string()));
    assert_eq!(
        st.elixir,
        Some(env().tc.versions.elixir.as_ref().unwrap().to_string())
    );
    assert!(st.erts.is_some());
    let os_pid: u32 = st.os_pid.as_deref().unwrap().parse().unwrap();
    assert!(os_pid > 0);
    assert!(st.uptime.unwrap() > Duration::ZERO);
    assert!(st.vm_started.unwrap() <= SystemTime::now());
    let id = vm.run.identity();
    assert_eq!(id.root_pid, vm.run.process_mut().pid());
    assert!(id.session != 0 && id.session != other.run.identity().session);
    assert_ne!(id.run_id, other.run.identity().run_id);
    eprintln!(
        "e01: root pid {}, VM os pid {os_pid}, session {:x}",
        id.root_pid, id.session
    );
    drop(other);

    // Instrumented: the helper runs, the token is gone from the environment.
    let p = vm.cmd("probe");
    assert!(int(&p, "helper_procs") >= 1);
    assert!(flag(&p, "helper_cache"));
    assert!(!flag(&p, "env_port") && !flag(&p, "env_token"));

    // Detach: helper gone (processes, cache table, registration), app keeps running.
    let r = vm.run.detach(Duration::from_secs(5)).unwrap();
    assert!(matches!(r, Some(CloseReason::Detached { .. })), "{r:?}");
    assert_eq!(*vm.run.state(), RunState::Detached);
    assert_eq!(vm.run.status().connection, Connection::NotConnected);
    assert!(vm.run.client().is_none());
    let p = vm.cmd("probe");
    assert_eq!(int(&p, "helper_procs"), 0);
    assert!(!flag(&p, "helper_cache") && !flag(&p, "helper"));
    let before = int(&vm.status(), "i");
    assert!(int(&vm.status(), "i") > before, "the app keeps running");
    vm.run.poll();
    assert_eq!(*vm.run.state(), RunState::Detached);
    // Stop: the whole tree goes.
    vm.finish();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e01_plain_run_and_missing_helper_run_uninstrumented() {
    if !enabled() {
        return;
    }
    let mut vm = launch(
        "e01-plain",
        Opts {
            mode: LaunchMode::Plain,
            ..Opts::default()
        },
    );
    assert_eq!(
        *vm.run.state(),
        RunState::Uninstrumented(Uninstrumented::Plain)
    );
    assert_eq!(vm.run.status().connection, Connection::NotConnected);
    let p = vm.cmd("probe");
    assert_eq!(int(&p, "helper_loaded"), 0);
    assert_eq!(int(&p, "helper_procs"), 0);
    assert!(!flag(&p, "env_port") && !flag(&p, "env_token"));
    vm.finish();

    let empty = tmp().join(format!("phase-e-no-helper-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let broken = HelperDist::from_ebin(&empty);
    let mut vm = launch(
        "e01-missing",
        Opts {
            dist: Some(&broken),
            ..Opts::default()
        },
    );
    assert!(
        matches!(vm.run.state(), RunState::Uninstrumented(Uninstrumented::AttachFailed(m)) if m.contains("missing")),
        "{:?}",
        vm.run.state()
    );
    let p = vm.cmd("probe");
    assert_eq!(int(&p, "helper_loaded"), 0);
    let before = int(&vm.status(), "i");
    assert!(int(&vm.status(), "i") > before, "the app runs");
    vm.finish();
}

// --- E-02 ----------------------------------------------------------------------------

fn find_named(tree: &SupervisionTree, under: TreeNodeId, name: &str) -> Option<TreeNodeId> {
    tree.children(under)
        .iter()
        .copied()
        .find(|c| tree.get(*c).and_then(|n| n.name).map(|s| tree.sym(s)) == Some(name))
}

fn worker_kids(tree: &SupervisionTree, ws: TreeNodeId, state: ChildState) -> Vec<PidKey> {
    tree.children(ws)
        .iter()
        .filter_map(|c| tree.get(*c))
        .filter(|n| n.state == state)
        .filter_map(|n| n.pid)
        .collect()
}

/// Refreshes until `done` holds (supervisors restart children asynchronously).
fn refresh_until(
    client: &RuntimeClient,
    tree: &mut SupervisionTree,
    what: &str,
    done: &dyn Fn(&SupervisionTree) -> bool,
) {
    let deadline = Instant::now() + T;
    loop {
        refresh_tree(
            client,
            tree,
            &ChildrenOptions::default(),
            ExpandPolicy::All { max_depth: 8 },
        )
        .unwrap();
        if done(tree) {
            return;
        }
        if Instant::now() >= deadline {
            let mut d = String::new();
            tree.dump(&mut d, true);
            panic!("{what}: never happened\n{d}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e02_tree_detects_restarts_exits_and_new_children() {
    if !enabled() {
        return;
    }
    let mut vm = launch("e02-tree", Opts::default());
    let client = vm.client();
    assert!(client.capabilities() & CAP_INCREMENTAL != 0);
    let mut tree = SupervisionTree::new();
    let all = ExpandPolicy::All { max_depth: 8 };
    let r = refresh_tree(&client, &mut tree, &ChildrenOptions::default(), all).unwrap();
    let top = tree
        .top_supervisor("otp_lab")
        .expect("otp_lab top supervisor");
    assert_eq!(tree.children(top).len(), 8);
    let config = find_named(&tree, top, "Elixir.OtpLab.Config").unwrap();
    let ws = find_named(&tree, top, "Elixir.OtpLab.WorkerSup").unwrap();
    assert!(tree.get(ws).unwrap().is_supervisor);
    assert_eq!(tree.get(ws).unwrap().expansion, Expansion::Listed);
    assert_eq!(worker_kids(&tree, ws, ChildState::Running).len(), 10);
    let s0 = vm.status();
    assert_eq!(tree.get(config).unwrap().pid, Some(pid_key(&s0, "config")));
    eprintln!(
        "e02 first refresh: {:?} in {:?}, {} nodes",
        r.stats,
        r.elapsed,
        tree.len()
    );

    // Nothing changed: every supervisor answers "unchanged", no rows travel.
    let r = refresh_tree(&client, &mut tree, &ChildrenOptions::default(), all).unwrap();
    assert_eq!(r.stats.rows, 0, "{:?}", r.stats);
    assert_eq!(r.stats.unchanged, r.stats.answers);
    assert_eq!(
        (r.stats.restarted, r.stats.added, r.stats.exited),
        (0, 0, 0)
    );
    eprintln!("e02 unchanged refresh: {:?} in {:?}", r.stats, r.elapsed);

    // Our own reads are no change (P-07, ADR 0395): the process table reads every
    // supervisor's row, which costs each one reduction, as the GUI does while the tree
    // refreshes. The next tree refresh still finds every supervisor unchanged; the restart
    // below shows a real change is still seen after such reads.
    let mut table = ProcessTable::new(0);
    for _ in 0..2 {
        refresh_processes(
            &client,
            &mut table,
            &ProcessSelection::All,
            &ProcessOptions::default(),
        )
        .unwrap();
        let r = refresh_tree(&client, &mut tree, &ChildrenOptions::default(), all).unwrap();
        assert_eq!(r.stats.unchanged, r.stats.answers, "{:?}", r.stats);
        assert_eq!(r.stats.rows, 0, "{:?}", r.stats);
    }

    // A supervised restart: same child id, new PID, restart counted.
    let old = tree.get(config).unwrap().pid.unwrap();
    vm.cmd("kill Elixir.OtpLab.Config");
    refresh_until(&client, &mut tree, "Config restart", &|t| {
        t.get(config)
            .is_some_and(|n| n.restarts == 1 && n.state == ChildState::Running)
    });
    let n = tree.get(config).unwrap();
    assert_eq!(n.previous_pid, Some(old));
    assert_ne!(n.pid, Some(old));
    assert_eq!(n.pid, Some(pid_key(&vm.status(), "config")));
    assert_eq!(n.changed, tree.refreshes());

    // A dynamic child terminated: shown as exited for one refresh, then removed.
    let before = worker_kids(&tree, ws, ChildState::Running);
    vm.cmd("stop_worker 1");
    refresh_until(&client, &mut tree, "worker exit", &|t| {
        worker_kids(t, ws, ChildState::Exited).len() == 1
    });
    assert_eq!(worker_kids(&tree, ws, ChildState::Running).len(), 9);
    let r = refresh_tree(&client, &mut tree, &ChildrenOptions::default(), all).unwrap();
    assert_eq!(r.stats.rows, 0, "unchanged again");
    assert!(worker_kids(&tree, ws, ChildState::Exited).is_empty());
    assert_eq!(tree.children(ws).len(), 9);

    // New dynamic children.
    vm.cmd("add_workers 3");
    refresh_until(&client, &mut tree, "new workers", &|t| {
        worker_kids(t, ws, ChildState::Running).len() == 12
    });
    let now = worker_kids(&tree, ws, ChildState::Running);
    assert_eq!(now.iter().filter(|p| !before.contains(p)).count(), 3);

    // A dynamic child killed and restarted: ids are `undefined`, so the identity is the PID:
    // the old one exits and a new one appears.
    let p = vm.cmd("probe");
    assert_eq!(int(&p, "workers"), 12);
    vm.cmd("kill_worker 2");
    refresh_until(&client, &mut tree, "dynamic restart", &|t| {
        worker_kids(t, ws, ChildState::Exited).len() == 1
            && worker_kids(t, ws, ChildState::Running).len() == 12
    });
    vm.finish();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e02_incremental_process_table_equals_full() {
    if !enabled() {
        return;
    }
    let mut vm = launch("e02-procs", Opts::default());
    let client = vm.client();
    let sel = ProcessSelection::All;
    let opts = ProcessOptions::default();
    let mut inc = ProcessTable::new(3);
    let s = refresh_processes(&client, &mut inc, &sel, &opts).unwrap();
    assert!(!s.delta, "first answer is full");
    let s = refresh_processes(&client, &mut inc, &sel, &opts).unwrap();
    assert!(s.delta && s.same > 0, "{s:?}");
    eprintln!(
        "e02 idle delta: {s:?} of {} rows (received/same)",
        inc.rows().len()
    );
    for round in 0..3 {
        vm.cmd("add_workers 5");
        if round == 1 {
            vm.cmd("stop_worker 1");
        }
        let s = refresh_processes(&client, &mut inc, &sel, &opts).unwrap();
        assert!(s.delta);
        let mut full = ProcessTable::new(0);
        full.apply(&client.processes(&sel, &opts).unwrap().wait().unwrap())
            .unwrap();
        // Rows can change between the two requests (reductions); identity and stable
        // fields must agree.
        let a: Vec<_> = inc.rows().iter().map(|r| r.pid).collect();
        let b: Vec<_> = full.rows().iter().map(|r| r.pid).collect();
        let (only_a, only_b): (Vec<_>, Vec<_>) = (
            a.iter().filter(|p| !b.contains(p)).collect(),
            b.iter().filter(|p| !a.contains(p)).collect(),
        );
        // Short-lived processes (the helper's own workers) may differ between requests.
        assert!(
            only_a.len() <= 2 && only_b.len() <= 2,
            "{only_a:?} {only_b:?}"
        );
        for r in full.rows() {
            if let Some(i) = inc.get(r.pid) {
                assert_eq!(
                    i.initial.map(|m| inc.sym(m.module).to_owned()),
                    r.initial.map(|m| full.sym(m.module).to_owned())
                );
                assert_eq!(
                    i.name.map(|s| inc.sym(s).to_owned()),
                    r.name.map(|s| full.sym(s).to_owned())
                );
            }
        }
        assert_eq!(inc.total(), full.total());
    }
    vm.finish();
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e02_ten_thousand_processes_limits_and_refresh_cost() {
    if !enabled() {
        return;
    }
    let mut vm = launch(
        "e02-10k",
        Opts {
            workers: Some(10_000),
            ..Opts::default()
        },
    );
    let client = vm.client();
    let copts = ChildrenOptions::default();
    let all = ExpandPolicy::All { max_depth: 8 };

    // Limits (spec §8.8.2 table): 500 children shown with the rest counted; 2,000 rows.
    let mut tree = SupervisionTree::new();
    refresh_tree(&client, &mut tree, &copts, all).unwrap();
    let top = tree.top_supervisor("otp_lab").unwrap();
    let ws = find_named(&tree, top, "Elixir.OtpLab.WorkerSup").unwrap();
    let n = tree.get(ws).unwrap();
    assert_eq!((n.total, n.omitted), (10_000, 9_500));
    assert_eq!(tree.children(ws).len(), 500);
    let mut table = ProcessTable::new(1);
    refresh_processes(
        &client,
        &mut table,
        &ProcessSelection::All,
        &ProcessOptions::default(),
    )
    .unwrap();
    assert_eq!(table.rows().len(), 2_000);
    assert!(table.total() > 10_000);
    assert_eq!(table.omitted(), table.total() - 2_000);

    // Refresh cost: full (a new model each time) vs incremental (same model).
    let runs = 15;
    let mut tree_full = Vec::new();
    for _ in 0..runs {
        let mut t = SupervisionTree::new();
        tree_full.push(refresh_tree(&client, &mut t, &copts, all).unwrap().elapsed);
    }
    let mut tree_inc = Vec::new();
    let mut unchanged = 0;
    for _ in 0..runs {
        let r = refresh_tree(&client, &mut tree, &copts, all).unwrap();
        unchanged += r.stats.unchanged;
        tree_inc.push(r.elapsed);
    }
    let (mut proc_full, mut apply_full) = (Vec::new(), Vec::new());
    for _ in 0..runs {
        let t0 = Instant::now();
        let list = client
            .processes(&ProcessSelection::All, &ProcessOptions::default())
            .unwrap()
            .wait()
            .unwrap();
        let t1 = Instant::now();
        let mut t = ProcessTable::new(0);
        t.apply(&list).unwrap();
        apply_full.push(t1.elapsed());
        proc_full.push(t0.elapsed());
    }
    // The full reads above bumped every listed process's reductions (signal-path
    // process_info items count one reduction on the target), so the first incremental
    // answer resends those rows once; the steady state follows.
    let warm = refresh_processes(
        &client,
        &mut table,
        &ProcessSelection::All,
        &ProcessOptions::default(),
    )
    .unwrap();
    eprintln!("e02 10k: first delta after other full reads: {warm:?}");
    let mut proc_inc = Vec::new();
    let mut received = 0;
    for _ in 0..runs {
        let t0 = Instant::now();
        let s = refresh_processes(
            &client,
            &mut table,
            &ProcessSelection::All,
            &ProcessOptions::default(),
        )
        .unwrap();
        proc_inc.push(t0.elapsed());
        received += s.received;
    }
    let tf = (pct(&mut tree_full, 50), pct(&mut tree_full, 95));
    let ti = (pct(&mut tree_inc, 50), pct(&mut tree_inc, 95));
    let pf = (pct(&mut proc_full, 50), pct(&mut proc_full, 95));
    let pi = (pct(&mut proc_inc, 50), pct(&mut proc_inc, 95));
    let af = pct(&mut apply_full, 50);
    eprintln!(
        "e02 10k: tree full p50 {:?} p95 {:?}; incremental p50 {:?} p95 {:?} ({unchanged} unchanged answers)",
        tf.0, tf.1, ti.0, ti.1
    );
    eprintln!(
        "e02 10k: 2000 rows full p50 {:?} p95 {:?} (host apply p50 {af:?}); incremental p50 {:?} p95 {:?} ({} rows received per refresh)",
        pf.0,
        pf.1,
        pi.0,
        pi.1,
        received / runs
    );
    assert!(ti.0 < tf.0 && pi.0 < pf.0);

    // Helper overhead in the VM: idle cost and memory (processes + delta cache).
    let a = vm.cmd("probe");
    std::thread::sleep(Duration::from_secs(2));
    let b = vm.cmd("probe");
    let idle = int(&b, "helper_reductions") - int(&a, "helper_reductions");
    eprintln!(
        "e02 10k helper: {} processes, {} B process memory, {} B ETS cache, {} B code, {idle} reductions idle over ~2 s",
        int(&b, "helper_procs"),
        int(&b, "helper_memory"),
        int(&b, "helper_ets"),
        int(&b, "helper_code_bytes"),
    );
    assert!(idle < 1_000, "the helper does nothing while idle: {idle}");
    vm.finish();
}

// --- E-03 ----------------------------------------------------------------------------

fn expand_everything(v: &mut TermView) {
    v.expand_all();
}

fn row_text(v: &TermView, i: usize) -> String {
    let mut s = String::new();
    v.write_row(i, &mut s);
    s
}

fn ready(ins: &Inspector) -> &TermView {
    match ins.state() {
        InspectorState::Ready(v) => v,
        other => panic!("not ready: {other:?}"),
    }
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e03_inspector_fetches_lazily_masks_and_reports_errors() {
    if !enabled() {
        return;
    }
    let mut vm = launch("e03", Opts::default());
    let client = vm.client();
    assert!(client.capabilities() & CAP_STATE_PATH != 0);
    let small = StateOptions {
        depth: 3,
        elements: 20,
        ..StateOptions::default()
    };

    // Big: cut subterms and long collections are fetched on demand.
    let mut ins = Inspector::new();
    ins.request(&client, Target::name("Elixir.OtpLab.Big"), small)
        .unwrap();
    ins.wait();
    expand_everything(ins.view_mut().unwrap());
    let v = ready(&ins);
    let rows0 = v.rows().len();
    let cut = (0..rows0)
        .find(|i| v.rows()[*i].kind == RowKind::Cut && v.rows()[*i].fetchable)
        .expect("a cut subterm");
    let cut_label = row_text(v, cut);
    assert!(ins.fetch(&client, cut).unwrap());
    ins.wait();
    assert_eq!(ins.last_part_error(), None);
    let v = ins.view_mut().unwrap();
    assert_eq!(v.parts().len(), 2);
    expand_everything(v);
    assert!(v.rows().len() > rows0, "the fetched part adds rows");
    eprintln!("e03 fetched {cut_label:?}");
    let v = ready(&ins);
    let more = (0..v.rows().len())
        .find(|i| matches!(v.rows()[*i].kind, RowKind::More { omitted } if omitted > 1000))
        .expect("the 5,000-element list has a More row");
    let RowKind::More { omitted } = v.rows()[more].kind else {
        unreachable!()
    };
    assert!(ins.fetch(&client, more).unwrap());
    ins.wait();
    let v = ready(&ins);
    let left = (0..v.rows().len())
        .filter_map(|i| match v.rows()[i].kind {
            RowKind::More { omitted: o } if o > 1000 => Some(o),
            _ => None,
        })
        .min()
        .unwrap();
    assert_eq!(left, omitted - 20, "one page of 20 more");

    // Vault: secrets masked, also when the path leads straight to them.
    let vault = Target::name("Elixir.OtpLab.Vault");
    let snap = client
        .state_at(
            &vault,
            &StateOptions::default(),
            &[PathStep::AtomKey("password".into())],
            0,
        )
        .unwrap()
        .wait()
        .unwrap();
    assert!(matches!(snap.tree().get(snap.state), Term::Masked { .. }));
    let snap = client
        .state_at(
            &vault,
            &StateOptions::default(),
            &[PathStep::AtomKey("endpoint".into())],
            0,
        )
        .unwrap()
        .wait()
        .unwrap();
    let t = snap.tree();
    assert!(matches!(
        t.get(t.map_get(snap.state, "secret_key_base").unwrap()),
        Term::Masked { .. }
    ));
    let mut ins = Inspector::new();
    ins.request(&client, vault.clone(), StateOptions::default())
        .unwrap();
    ins.wait();
    let v = ins.view_mut().unwrap();
    expand_everything(v);
    let text: String = (0..v.rows().len()).map(|i| row_text(v, i) + "\n").collect();
    assert!(!text.contains("hunter2") && !text.contains("tok_abc") && !text.contains("s3cr3t"));
    assert!(text.contains("**masked**"));

    // Errors: busy process times out, dead process, non-OTP process.
    let mut ins = Inspector::new();
    ins.request(
        &client,
        Target::name("Elixir.OtpLab.Slow"),
        StateOptions {
            timeout: Duration::from_millis(300),
            ..StateOptions::default()
        },
    )
    .unwrap();
    ins.wait();
    assert!(
        matches!(
            ins.state(),
            InspectorState::Failed(InspectError::Timeout(_))
        ),
        "{:?}",
        ins.state()
    );
    let old = vm.status();
    let old_config = Target::Pid(ide_runtime::helper::OwnedPid::from_tree(
        &old,
        old.as_pid(old.map_get(old.root(), "config").unwrap())
            .unwrap(),
    ));
    vm.cmd("kill Elixir.OtpLab.Config");
    ins.request(&client, old_config, StateOptions::default())
        .unwrap();
    ins.wait();
    assert!(
        matches!(
            ins.state(),
            InspectorState::Failed(InspectError::ProcessExited)
        ),
        "{:?}",
        ins.state()
    );
    ins.request(
        &client,
        Target::name("erl_prim_loader"),
        StateOptions::default(),
    )
    .unwrap();
    ins.wait();
    assert!(
        matches!(
            ins.state(),
            InspectorState::Failed(InspectError::NotSupported(_))
        ),
        "{:?}",
        ins.state()
    );

    // Latency of a whole snapshot (request to a ready view).
    let mut lat = Vec::new();
    for _ in 0..50 {
        ins.request(
            &client,
            Target::name("Elixir.OtpLab.Machine"),
            StateOptions::default(),
        )
        .unwrap();
        ins.wait();
        ready(&ins);
        lat.push(ins.latency().unwrap());
    }
    let mut big = Vec::new();
    for _ in 0..20 {
        ins.request(
            &client,
            Target::name("Elixir.OtpLab.Big"),
            StateOptions::default(),
        )
        .unwrap();
        ins.wait();
        ready(&ins);
        big.push(ins.latency().unwrap());
    }
    eprintln!(
        "e03 latency: small state p50 {:?} p95 {:?}; Big (bounded) p50 {:?} p95 {:?}",
        pct(&mut lat, 50),
        pct(&mut lat, 95),
        pct(&mut big, 50),
        pct(&mut big, 95)
    );
    vm.finish();
}

// --- E-04 ----------------------------------------------------------------------------

struct Dirty(PathBuf);

impl BufferState for Dirty {
    fn is_dirty(&self, p: &Path) -> bool {
        p == self.0
    }
}

fn line_of(file: &Path, needle: &str) -> u32 {
    let text = std::fs::read_to_string(file).unwrap();
    text.lines().position(|l| l.contains(needle)).unwrap() as u32 + 1
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e04_source_links_and_staleness() {
    if !enabled() {
        return;
    }
    let e = env();
    let lab = new_lab(&e.sup, &e.tc, "src");
    let vm = launch(
        "e04",
        Opts {
            lab: Some(&lab),
            ..Opts::default()
        },
    );
    let client = vm.client();
    assert!(client.capabilities() & CAP_SOURCE != 0);
    let big_ex = lab.dir.join("lib/otp_lab/big.ex");
    let config_ex = lab.dir.join("lib/otp_lab/config.ex");
    let ask = || {
        client
            .source(
                &[
                    "Elixir.OtpLab.Big",
                    "Elixir.Enum",
                    "erlang",
                    "Elixir.Nope.Missing",
                ],
                &[
                    ("Elixir.OtpLab.Config", "init", 1),
                    ("Elixir.Enum", "map", 2),
                    ("lists", "reverse", 1),
                ],
            )
            .unwrap()
            .wait()
            .unwrap()
    };
    let info = ask();
    let [big, enm, erlang, missing] = &info.modules[..] else {
        panic!("{info:?}")
    };
    assert_eq!(big.status, LoadStatus::Loaded);
    assert!(matches!(&big.object, ObjectCode::File(f) if f.ends_with("Elixir.OtpLab.Big.beam")));
    let l = source::link(big, None, &lab.dir, &()).unwrap();
    assert_eq!(l.origin, Origin::Project);
    assert_eq!(
        std::fs::canonicalize(&l.path).unwrap(),
        std::fs::canonicalize(&big_ex).unwrap()
    );
    assert!(l.differences.is_empty(), "{:?}", l.differences);
    // Elixir annotates the module with its @moduledoc line; the editor refines it.
    assert_eq!(l.line, Some(line_of(&big_ex, "@moduledoc")));
    let text = std::fs::read_to_string(&big_ex).unwrap();
    assert_eq!(
        source::refine_module_line(&text, l.line.unwrap()),
        line_of(&big_ex, "defmodule OtpLab.Big")
    );
    let init = &info.functions[0];
    assert_eq!(init.line, Some(line_of(&config_ex, "def init(:ok)")));
    let le = source::link(enm, info.functions[1].line, &lab.dir, &()).unwrap();
    assert_eq!(le.origin, Origin::Toolchain);
    assert!(info.functions[1].line.is_some(), "Enum.map/2 has a line");
    assert_eq!(erlang.object, ObjectCode::Preloaded);
    assert_eq!(missing.status, LoadStatus::NotLoaded);
    assert!(source::link(missing, None, &lab.dir, &()).is_none());
    let mut d = String::new();
    le.describe(&mut d);
    eprintln!(
        "e04: Enum -> {} (exists {}, remapped {}), map/2 line {:?}; lists:reverse/1 line {:?}; {d}",
        le.path.display(),
        le.exists(),
        le.remapped,
        info.functions[1].line,
        info.functions[2].line
    );

    // Unsaved edits in the editor.
    let l = source::link(big, None, &lab.dir, &Dirty(l.path.clone())).unwrap();
    assert_eq!(l.differences, [Difference::UnsavedEdits]);

    // Source saved after compiling.
    let f = std::fs::File::options().write(true).open(&big_ex).unwrap();
    f.set_modified(SystemTime::now() + Duration::from_secs(120))
        .unwrap();
    drop(f);
    let info = ask();
    let l = source::link(&info.modules[0], None, &lab.dir, &()).unwrap();
    assert!(
        matches!(&l.differences[..], [Difference::SourceChangedAfterCompile { by }] if *by >= Duration::from_secs(100)),
        "{:?}",
        l.differences
    );

    // Recompiled on disk while the VM runs the old code.
    let text = std::fs::read_to_string(&big_ex).unwrap();
    let text = text.replacen("use GenServer", "use GenServer\n  def changed, do: true", 1);
    std::fs::write(&big_ex, text).unwrap();
    compile(&e.sup, &e.tc, &lab.dir, &lab.build_root);
    let info = ask();
    assert_eq!(info.modules[0].status, LoadStatus::Modified);
    let l = source::link(&info.modules[0], None, &lab.dir, &()).unwrap();
    assert!(
        l.differences.contains(&Difference::VmRunsOlderCode),
        "{:?}",
        l.differences
    );
    let mut d = String::new();
    l.describe(&mut d);
    eprintln!("e04 stale: {d}");
    vm.finish();
    let _ = std::fs::remove_dir_all(&lab.dir);
}

// --- E-05 ----------------------------------------------------------------------------

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn e05_node_list_follows_distribution_and_counts_reconnects() {
    if !enabled() {
        return;
    }
    let cookie = "iridis_test_cookie";
    let mut vm = launch(
        "e05",
        Opts {
            cookie: Some(cookie),
            ..Opts::default()
        },
    );
    let table = vm.run.session_mut().unwrap().nodes().unwrap();
    assert!(table.distribution_disabled());
    assert!(vm.run.status().distribution_disabled);

    // The application starts distribution; the helper only observes it.
    let me = format!("iridis_e05_{}", std::process::id());
    let st = vm.cmd(&format!("dist_start {me}"));
    assert!(flag(&st, "alive"));
    let full = atom(&st, "node");
    let table = vm.run.session_mut().unwrap().nodes().unwrap();
    assert!(!table.distribution_disabled());
    assert_eq!(table.own().name, full);
    let rs = vm.run.status();
    assert_eq!(rs.node.as_deref(), Some(full.as_str()));
    assert!(!rs.distribution_disabled);

    // A peer connects, leaves and comes back: generation 2.
    let erl = env().tc.tool(ToolKind::Erl).unwrap().path.clone();
    let peer_name = format!("iridis_e05_peer_{}", std::process::id());
    let host = full.split('@').nth(1).unwrap().to_owned();
    let peer_full = format!("{peer_name}@{host}");
    let start_peer = || {
        let spec = CommandSpec::new(&erl)
            .args(["-sname", &peer_name, "-setcookie", cookie, "-noshell"])
            .args([
                "-eval",
                &format!("pong = net_adm:ping('{full}'), timer:sleep(infinity)."),
            ]);
        env().sup.spawn(&spec).unwrap()
    };
    let wait_peer = |vm: &mut Vm, connected: bool, generation: u32| {
        let deadline = Instant::now() + T;
        loop {
            let t = vm.run.session_mut().unwrap().nodes().unwrap();
            if t.peer(&peer_full)
                .is_some_and(|p| p.connected == connected && p.generation == generation)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "peer never reached connected={connected} generation={generation}: {:?}",
                t.peers()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut p = start_peer();
    wait_peer(&mut vm, true, 1);
    assert_eq!(
        vm.run
            .session()
            .unwrap()
            .node_table()
            .peer(&peer_full)
            .unwrap()
            .kind,
        PeerKind::Visible
    );
    p.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
    wait_peer(&mut vm, false, 1);
    let mut p = start_peer();
    wait_peer(&mut vm, true, 2);
    p.stop(StopOptions::with_grace(Duration::ZERO)).unwrap();
    vm.finish();
}
