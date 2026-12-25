//! Hardening M (ADRs 1143, 1144): what the debug engine instruments, stale state, and
//! connecting to named nodes, on a small Mix project with no dependencies, driven over the
//! helper's channel with raw DEBUG requests (as `debug_elixir.rs`). Classes IEX-02, IEX-03,
//! IEX-13, IEX-14, IEX-12 and ELS-04 (docs/testing/issue-mining/). Hardening AD (ADRs 1310,
//! 1312): a module left instrumented at detach, and a tick that raised. Hardening AJ (ADRs
//! 1370, 1371): a test held while it loads a module, and a test stepping while another
//! process is paused. Hardening AN (ADRs 1410-1412): a stepping test that stray messages
//! reach, a raise after a held test was let go, and what holding costs the agent.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # OTP 29 for the debugger
//! IRIDIS_ELIXIR_TESTS=1 HEX_OFFLINE=1 cargo test --release -p ide-runtime --test debug_rules_elixir -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Named nodes register with an epmd of their own on a free port (`ERL_EPMD_PORT`), never
//! the host's, and that epmd is stopped at the end; cookies are scratch values.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, Toolchain, TrustedProject};
use ide_proc::{CommandSpec, OwnedProcess, StdioMode, StopOptions, Supervisor};
use ide_runtime::helper::term::EtfWriter;
use ide_runtime::helper::{HelperDist, NodeId, RunOptions, RunState, RuntimeRun, TermTree};

const T: Duration = Duration::from_secs(90);
const REQ: Duration = Duration::from_secs(10);

const DEBUG_INFO: u16 = 0x0301;
const BREAKPOINT_SET: u16 = 0x0302;
const BREAKPOINT_CLEAR: u16 = 0x0303;
const CONTINUE: u16 = 0x0305;
const DEBUG_DETACH: u16 = 0x0308;
const STEP: u16 = 0x030A;
const EV_STOPPED: u16 = 0x0401;

const RULES: &str = r#"defmodule Rules.LoadOnce do
  @on_load :count

  def count do
    n = :persistent_term.get(:rules_loads, 0) + 1
    :persistent_term.put(:rules_loads, n)
    if n == 1, do: :ok, else: {:error, :upgrade_not_supported}
  end

  def value(x) do
    x * 2
  end
end

defmodule Rules.Plain do
  def f(x) do
    y = x + 1
    y * 10
  end
end

defmodule Rules.Mocked do
  def who do
    :real
  end
end

defmodule Rules.Loopy do
  def start do
    spawn(fn -> loop() end)
  end

  defp loop do
    receive do
      :stop -> :ok
      _ -> loop()
    end
  end

  def work(n) do
    z = n + 2
    z * 3
  end
end

defmodule Rules.LoopyB do
  def start do
    spawn(fn -> loop() end)
  end

  defp loop do
    receive do
      :stop -> :ok
      _ -> loop()
    end
  end

  def work_b(n) do
    n + 20
  end
end

defmodule Rules.LoopyC do
  def start do
    spawn(fn -> loop() end)
  end

  defp loop do
    receive do
      :stop -> :ok
      _ -> loop()
    end
  end

  def work_c(n) do
    n + 30
  end
end

defmodule Rules.Lazy do
  def lazy(x) do
    w = x + 5
    w * 2
  end
end

defmodule Rules.Steppy do
  def run do
    s1 = 1
    s2 = busy(s1)
    Process.sleep(30)
    s3 = s2 + 1
    :persistent_term.put(:steppy, s3)
  end

  def busy(n) do
    Enum.reduce(1..300_000, n, fn x, acc -> rem(acc + x, 1_000_003) end)
  end
end

defmodule Rules.Waity do
  def run do
    r1 = 1
    r2 = receive do {:reply, v} -> v after 500 -> :timeout end
    r3 = {r1, r2}
    :persistent_term.put(:waity, r3)
  end
end

defmodule Rules.Pingy do
  def run(server) do
    p1 = 1
    p2 = pings(server, 100, 0)
    :persistent_term.put(:pingy, {p1, p2})
  end

  def pings(_server, 0, acc), do: acc

  def pings(server, n, acc) do
    send(server, {:ping, self()})

    receive do
      :pong -> pings(server, n - 1, acc + 1)
    end
  end
end

defmodule Rules.Sleepy do
  def run do
    q1 = 1
    :timer.sleep(6000)
    q2 = q1 + 1
    :persistent_term.put(:sleepy, q2)
  end
end
"#;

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
        let otp_major = otp
            .full
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap();
        let dist = HelperDist::install(&tmp().join("dbg-rules-helper-cache")).unwrap();
        Env {
            sup,
            tc,
            dist,
            otp_major,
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

fn mix(dir: &Path, args: &[&str]) {
    let e = env();
    let spec =
        e.tc.command(ToolKind::Mix)
            .unwrap()
            .args(args.iter().copied())
            .cwd(dir)
            .env("MIX_ENV", "dev")
            .env("HEX_OFFLINE", "1");
    let mut p = e.sup.spawn(&spec).unwrap();
    let out = read_all(&mut p);
    assert_eq!(p.wait().unwrap(), ide_proc::ExitInfo::Code(0), "{out}");
}

struct Project {
    dir: PathBuf,
    trust: TrustedProject,
}

/// The compiled `rules` project.
fn project() -> &'static Project {
    static P: OnceLock<Project> = OnceLock::new();
    P.get_or_init(|| {
        let dir = tmp().join(format!("dbg-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(
            dir.join("mix.exs"),
            "defmodule Rules.MixProject do\n  use Mix.Project\n  def project, do: [app: :rules, version: \"0.1.0\", deps: []]\nend\n",
        )
        .unwrap();
        std::fs::write(dir.join("lib/rules.ex"), RULES).unwrap();
        mix(&dir, &["compile"]);
        let trust = ide_mix::TrustStore::in_memory().trust(&dir, None).unwrap();
        Project { dir, trust }
    })
}

/// The 1-based line of the first line of `RULES` (or `text`) that contains `needle`.
fn line_of(text: &str, needle: &str) -> i64 {
    text.lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle:?}")) as i64
        + 1
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

struct Vm {
    run: RuntimeRun,
    status: PathBuf,
    cmd: PathBuf,
    sent: i64,
    events: VecDeque<(u16, TermTree)>,
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self
            .run
            .stop(StopOptions::with_grace(Duration::from_secs(3)));
    }
}

/// A named node: `--sname`, a scratch cookie, an epmd of its own on `epmd_port`.
struct Named<'a> {
    sname: &'a str,
    cookie: &'a str,
    epmd_port: u16,
}

fn launch(tag: &str, named: Option<&Named<'_>>) -> Vm {
    let e = env();
    let p = project();
    let dir = tmp().join(format!(
        "dbg-rules-run-{tag}-{}-{}",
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
    let script = repo().join("crates/ide-runtime/tests/support/rules_lab.exs");
    let mut spec = match named {
        None => e.tc.command(ToolKind::Mix).unwrap(),
        Some(n) => {
            e.tc.command(ToolKind::Elixir)
                .unwrap()
                .args(["--sname", n.sname, "--cookie", n.cookie, "-S", "mix"])
                .env("ERL_EPMD_PORT", n.epmd_port.to_string())
        }
    }
    .args(["run", "--no-halt", "--no-compile"])
    .arg(&script)
    .env("MIX_ENV", "dev")
    .env("IRIDIS_STATUS", &status)
    .env("IRIDIS_CMD", &cmd)
    .env("ERL_AFLAGS", "+D")
    .stdout(StdioMode::Null)
    .stderr(StdioMode::Null);
    spec = spec.cwd(&p.dir);
    let mut run = RuntimeRun::start(
        &e.sup,
        &p.trust,
        &p.dir,
        spec,
        &e.dist,
        RunOptions {
            attach_timeout: T,
            ..RunOptions::default()
        },
    )
    .unwrap();
    let state = run.wait_attached(T).clone();
    assert_eq!(state, RunState::Attached, "the helper attaches");
    let deadline = Instant::now() + T;
    while !status.exists() {
        assert!(Instant::now() < deadline, "the lab did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    Vm {
        run,
        status,
        cmd,
        sent: 0,
        events: VecDeque::new(),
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

fn get(t: &TermTree, n: NodeId, k: &str) -> NodeId {
    t.map_get(n, k).unwrap_or_else(|| panic!("no key {k}"))
}

fn atom_at(t: &TermTree, n: NodeId, k: &str) -> String {
    t.as_atom(get(t, n, k)).unwrap_or("?").to_owned()
}

fn int_at(t: &TermTree, n: NodeId, k: &str) -> i64 {
    t.as_int(get(t, n, k)).unwrap()
}

fn bp_params(module: &str, line: i64) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(2);
    w.atom("module").binary(module.as_bytes());
    w.atom("line").int(line);
    w.finish()
}

fn empty() -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(0);
    w.finish()
}

/// `(status, reason)` of a BREAKPOINT_SET answer.
fn verdict(t: &TermTree) -> (String, String) {
    let r = t.root();
    let reason = t
        .map_get(r, "reason")
        .and_then(|n| t.as_atom(n))
        .unwrap_or("")
        .to_owned();
    (atom_at(t, r, "status"), reason)
}

impl Vm {
    fn ok(&self, method: u16, params: &[u8]) -> TermTree {
        let client = self.run.client().expect("attached");
        let raw = client
            .debug_request(method, params, REQ)
            .and_then(|r| r.wait())
            .unwrap_or_else(|e| panic!("debug method {method:#06x} failed: {e}"));
        TermTree::decode(&raw).expect("ETF answer")
    }

    fn pump(&mut self) {
        for e in self
            .run
            .session_mut()
            .expect("attached")
            .take_debug_events()
        {
            let t = TermTree::decode(&e.payload).expect("ETF event");
            self.events.push_back((e.method, t));
        }
    }

    /// The next STOPPED event at `line` within `within`, if any.
    fn stopped(&mut self, line: i64, within: Duration) -> Option<TermTree> {
        let deadline = Instant::now() + within;
        loop {
            self.pump();
            if let Some(i) = self
                .events
                .iter()
                .position(|(m, t)| *m == EV_STOPPED && int_at(t, t.root(), "line") == line)
            {
                return self.events.remove(i).map(|e| e.1);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn continue_stop(&self, stop: &TermTree) {
        let p = stop.as_pid(get(stop, stop.root(), "pid")).unwrap();
        let mut w = EtfWriter::new();
        w.map(1);
        w.atom("pid");
        w.pid(stop.atom(p.node), p.id, p.serial, p.creation);
        self.ok(CONTINUE, &w.finish());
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
            assert!(Instant::now() < deadline, "command {line} not done");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn int(&mut self, cmd: &str, key: &str) -> i64 {
        let s = self.cmd(cmd);
        int_at(&s, s.root(), key)
    }

    /// `call`, then waits for the result to be `want`.
    fn result_becomes(&mut self, want: i64) {
        let deadline = Instant::now() + REQ;
        loop {
            let s = self.cmd("result");
            if s.as_int(get(&s, s.root(), "result")) == Some(want) {
                return;
            }
            assert!(Instant::now() < deadline, "result never became {want}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// IEX-02, IEX-13, IEX-03, IEX-14: an `@on_load` module is refused without being reloaded
/// (its on_load runs once); Elixir's own modules (Enum, Logger) are refused; a module
/// replaced in memory (as Mimic and Mox do) keeps its replacement; a cleared breakpoint
/// never stops again; after a recompile and a reload the breakpoint follows the new code.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn what_is_instrumented_and_stale_state() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("rules", None);
    vm.ok(DEBUG_INFO, &empty());
    assert_eq!(vm.int("loads", "loads"), 1);

    // IEX-02: on_load.
    let at = line_of(RULES, "x * 2");
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.LoadOnce", at));
    println!("on_load module: {:?}", verdict(&set));
    assert_eq!(verdict(&set), ("unverified".into(), "on_load".into()));
    assert_eq!(vm.int("loads", "loads"), 1, "its on_load never ran again");
    vm.ok(BREAKPOINT_CLEAR, &bp_params("Elixir.Rules.LoadOnce", at));

    // IEX-13, IEX-03: Elixir's own modules.
    let s = vm.cmd("sources");
    for (key, module) in [("enum", "Elixir.Enum"), ("logger", "Elixir.Logger")] {
        let line = int_at(&s, s.root(), key);
        assert!(line > 1, "{module}: no line found");
        let set = vm.ok(BREAKPOINT_SET, &bp_params(module, line));
        println!("{module}:{line}: {:?}", verdict(&set));
        assert_eq!(verdict(&set), ("unverified".into(), "elixir_module".into()));
        vm.ok(BREAKPOINT_CLEAR, &bp_params(module, line));
    }

    // IEX-13: a module replaced in memory keeps its replacement.
    let at = line_of(RULES, ":real");
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Mocked", at));
    println!("replaced in memory: {:?}", verdict(&set));
    assert_eq!(verdict(&set).0, "unverified");
    let s = vm.cmd("mocked");
    assert_eq!(atom_at(&s, s.root(), "mocked"), "mock");
    vm.ok(BREAKPOINT_CLEAR, &bp_params("Elixir.Rules.Mocked", at));

    // IEX-14: set, hit, continue, clear; a cleared breakpoint never stops again.
    let at = line_of(RULES, "y = x + 1");
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Plain", at));
    assert_eq!(verdict(&set).0, "verified");
    vm.cmd("call");
    let stop = vm.stopped(at, REQ).expect("stops at the breakpoint");
    vm.continue_stop(&stop);
    vm.result_becomes(20);
    vm.ok(BREAKPOINT_CLEAR, &bp_params("Elixir.Rules.Plain", at));
    vm.cmd("call");
    assert!(
        vm.stopped(at, Duration::from_secs(2)).is_none(),
        "a cleared breakpoint stopped"
    );
    vm.result_becomes(20);

    // IEX-14: recompiled on disk and reloaded while a breakpoint is set: it follows the new
    // code and stops there; the old instrumented code is never run.
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Plain", at));
    assert_eq!(verdict(&set).0, "verified");
    let p = project();
    std::fs::write(
        p.dir.join("lib/rules.ex"),
        RULES.replace("    y * 10", "    y * 100"),
    )
    .unwrap();
    mix(&p.dir, &["compile"]);
    vm.cmd("reload");
    // The engine's tick notices the reload (at most a second) and re-instruments.
    std::thread::sleep(Duration::from_millis(1500));
    vm.cmd("call");
    let stop = vm
        .stopped(at, REQ)
        .expect("stops in the reloaded code at the same line");
    vm.continue_stop(&stop);
    vm.result_becomes(200);
    vm.ok(BREAKPOINT_CLEAR, &bp_params("Elixir.Rules.Plain", at));
    std::fs::write(p.dir.join("lib/rules.ex"), RULES).unwrap();
    mix(&p.dir, &["compile"]);
}

/// IEX-12, ELS-04: five debug sessions in a row on a node started with `--sname` and a
/// scratch cookie, registered with an epmd of its own: each attaches, stops at the
/// breakpoint and continues, and leaves no process behind. The last VM is killed while
/// paused: requests fail promptly instead of hanging.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn named_nodes_with_their_own_epmd_debug_five_times_in_a_row() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let e = env();
    let epmd_port = free_port();
    let at = line_of(RULES, "y = x + 1");
    let mut times = Vec::new();
    for round in 0..5 {
        let t0 = Instant::now();
        let sname = format!("hm-dbg-{}-{round}", std::process::id());
        let cookie = format!("hm-scratch-{}-{round}", std::process::id());
        let named = Named {
            sname: &sname,
            cookie: &cookie,
            epmd_port,
        };
        let mut vm = launch(&format!("named{round}"), Some(&named));
        let info = vm.ok(DEBUG_INFO, &empty());
        assert!(info.map_get(info.root(), "guard").is_some());
        let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Plain", at));
        assert_eq!(verdict(&set).0, "verified", "round {round}");
        vm.cmd("call");
        let stop = vm.stopped(at, REQ).expect("stops");
        let p = stop.as_pid(get(&stop, stop.root(), "pid")).unwrap();
        let node = stop.atom(p.node).to_owned();
        assert!(node.starts_with(&sname), "a named node's pid: {node}");
        if round < 4 {
            vm.continue_stop(&stop);
            vm.result_becomes(20);
            let pid = vm.run.process().pid();
            let report = vm.run.stop(StopOptions::with_grace(Duration::from_secs(3)));
            assert!(report.is_ok(), "{report:?}");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists() || !cfg!(target_os = "linux"),
                "the VM is gone"
            );
            assert!(
                vm.run
                    .process()
                    .live_processes()
                    .unwrap_or_default()
                    .is_empty(),
                "nothing left of round {round}"
            );
        } else {
            // The node goes away while paused.
            let pid = vm.run.process().pid();
            let _ = if cfg!(windows) {
                std::process::Command::new("taskkill")
                    .args(["/F", "/PID", &pid.to_string()])
                    .status()
            } else {
                std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .status()
            };
            let t = Instant::now();
            let client = vm.run.client();
            let r = client.map(|c| {
                c.debug_request(DEBUG_INFO, &empty(), REQ)
                    .and_then(|r| r.wait())
            });
            assert!(
                !matches!(r, Some(Ok(_))),
                "a request to a dead node answered"
            );
            assert!(
                t.elapsed() < REQ + Duration::from_secs(1),
                "{:?}",
                t.elapsed()
            );
            println!("dead node: request failed in {:?}", t.elapsed());
        }
        times.push(t0.elapsed());
    }
    println!("five named sessions: {times:?}");
    // Stop the epmd our nodes started (only ours: its own port).
    // `epmd` sits beside `erl` in the OTP bin folder the toolchain resolved.
    let erl = e.tc.erl.as_ref().map(|t| t.path.clone());
    let epmd = CommandSpec::new(
        erl.and_then(|p| p.parent().map(|d| d.join("epmd")))
            .filter(|p| p.exists())
            .unwrap_or_else(|| PathBuf::from("epmd")),
    )
    .args(["-port", &epmd_port.to_string(), "-kill"])
    .env("ERL_EPMD_PORT", epmd_port.to_string());
    if let Ok(mut p) = e.sup.spawn(&epmd) {
        let _ = p.wait_timeout(Duration::from_secs(5));
    }
}

/// The atoms of the list at `k` (module names in a DETACH answer).
fn atoms_at(t: &TermTree, k: &str) -> Vec<String> {
    t.map_get(t.root(), k)
        .map(|l| {
            t.list(l)
                .iter()
                .filter_map(|n| t.as_atom(*n).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The modules of DEBUG_INFO's `pending` entries whose `op` is `restore`.
fn pending_restores(t: &TermTree) -> Vec<String> {
    t.map_get(t.root(), "pending")
        .map(|l| {
            t.list(l)
                .iter()
                .filter(|n| t.map_get(**n, "op").and_then(|o| t.as_atom(o)) == Some("restore"))
                .filter_map(|n| {
                    t.map_get(*n, "module")
                        .and_then(|m| t.as_atom(m))
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Vm {
    fn bool(&mut self, cmd: &str, key: &str) -> bool {
        let s = self.cmd(cmd);
        atom_at(&s, s.root(), key) == "true"
    }

    /// Waits up to `within` for `cmd`'s `key` to be true.
    fn becomes_true(&mut self, cmd: &str, key: &str, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            if self.bool(cmd, key) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// `work`, its stop at `at`, continue, and the result 9.
    fn work_stops(&mut self, at: i64) -> bool {
        self.cmd("work");
        let Some(stop) = self.stopped(at, REQ) else {
            return false;
        };
        self.continue_stop(&stop);
        let deadline = Instant::now() + REQ;
        loop {
            let s = self.cmd("work_result");
            if s.as_int(get(&s, s.root(), "work_result")) == Some(9) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Hardening AD, ADR 1310. A process runs a `receive` loop in Rules.Loopy's original code;
/// a breakpoint is set and cleared there, and the debugger detaches: the restore waits for
/// that process. Then:
/// - a new session at once takes the module over (DEBUG_INFO lists it pending restore), and
///   a breakpoint there is verified and stops (before: `unverified`, `stale_beam`, until the
///   app restarted);
/// - after more than 30 s (the old restorer's limit), the loop ends and the module gets its
///   disk code back (before: it stayed instrumented for the VM's life);
/// - the agent killed while a loop runs the original code: the next agent adopts the copy
///   by its mark, the breakpoint stops, and the tick restores the disk code once the loop
///   ends.
///
/// No process is killed or purged for any of it.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_module_left_instrumented_at_detach_is_taken_over_and_restored() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut bad: Vec<String> = Vec::new();
    let mut check = |ok: bool, what: &str| {
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            bad.push(what.to_owned());
        }
    };
    let mut vm = launch("restore", None);
    let at = line_of(RULES, "z = n + 2");
    let bp = || bp_params("Elixir.Rules.Loopy", at);
    vm.ok(DEBUG_INFO, &empty());
    vm.cmd("loopy");
    let set = vm.ok(BREAKPOINT_SET, &bp());
    assert_eq!(verdict(&set).0, "verified");
    let clear = vm.ok(BREAKPOINT_CLEAR, &bp());
    assert_eq!(
        atom_at(&clear, clear.root(), "restored"),
        "pending",
        "the loop runs the original code"
    );
    let detach = vm.ok(DEBUG_DETACH, &empty());
    assert_eq!(atoms_at(&detach, "pending"), ["Elixir.Rules.Loopy"]);

    // A new session at once: the restorer's module is the new agent's, pending restore.
    let info = vm.ok(DEBUG_INFO, &empty());
    check(
        pending_restores(&info) == ["Elixir.Rules.Loopy"],
        "the next session lists the module as pending restore",
    );
    let set = vm.ok(BREAKPOINT_SET, &bp());
    println!("second session: {:?}", verdict(&set));
    let verified = verdict(&set).0 == "verified";
    check(
        verified,
        "a breakpoint in the module is verified in the next session",
    );
    if verified {
        check(vm.work_stops(at), "and stops");
    }
    vm.ok(BREAKPOINT_CLEAR, &bp());
    let detach = vm.ok(DEBUG_DETACH, &empty());
    check(
        atoms_at(&detach, "pending") == ["Elixir.Rules.Loopy"],
        "the second detach leaves it pending again",
    );

    // Longer than the old restorer's 30 s; then the loop ends.
    std::thread::sleep(Duration::from_secs(32));
    check(
        !vm.bool("loopy_disk", "loopy_disk"),
        "still instrumented while the loop runs",
    );
    vm.cmd("loopy_stop");
    let t = Instant::now();
    let back = vm.becomes_true("loopy_disk", "loopy_disk", Duration::from_secs(5));
    println!("disk code back {:?} after the loop ended", t.elapsed());
    check(
        back,
        "the disk code is back once the loop ended, 32 s after the detach",
    );

    // The agent killed while a loop runs the original code: no restorer holds the copy.
    vm.cmd("loopy");
    vm.ok(DEBUG_INFO, &empty());
    let set = vm.ok(BREAKPOINT_SET, &bp());
    assert_eq!(verdict(&set).0, "verified");
    vm.cmd("kill_agent");
    let info = vm.ok(DEBUG_INFO, &empty());
    assert!(pending_restores(&info).is_empty());
    let set = vm.ok(BREAKPOINT_SET, &bp());
    println!("after the agent was killed: {:?}", verdict(&set));
    let verified = verdict(&set).0 == "verified";
    check(verified, "the next agent adopts the copy by its mark");
    if verified {
        check(vm.work_stops(at), "and it stops");
    }
    let clear = vm.ok(BREAKPOINT_CLEAR, &bp());
    println!(
        "clear: restored => {}",
        atom_at(&clear, clear.root(), "restored")
    );
    vm.cmd("loopy_stop");
    check(
        vm.becomes_true("loopy_disk", "loopy_disk", Duration::from_secs(5)),
        "its tick restores the disk code once the loop ended",
    );
    vm.ok(DEBUG_DETACH, &empty());
    assert!(bad.is_empty(), "failed: {bad:?}");
}

/// Hardening AD, ADR 1312: the agent's 1 s tick raises (the test-only fault hook) for a few
/// seconds. Afterwards it still runs: a breakpoint module recompiled on disk and reloaded
/// is re-instrumented and stops in the new code. Before, the first raise stopped the tick
/// for the session, and the reloaded module ran without its breakpoint.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_tick_that_raised_keeps_ticking() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("tick", None);
    vm.ok(DEBUG_INFO, &empty());
    let at = line_of(RULES, "y = x + 1");
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Plain", at));
    assert_eq!(verdict(&set).0, "verified");
    vm.cmd("fault_tick");
    std::thread::sleep(Duration::from_millis(2500));
    vm.cmd("fault_none");
    let p = project();
    std::fs::write(
        p.dir.join("lib/rules.ex"),
        RULES.replace("    y * 10", "    y * 100"),
    )
    .unwrap();
    mix(&p.dir, &["compile"]);
    vm.cmd("reload");
    std::thread::sleep(Duration::from_millis(2000));
    vm.cmd("call");
    let stop = vm.stopped(at, REQ);
    std::fs::write(p.dir.join("lib/rules.ex"), RULES).unwrap();
    mix(&p.dir, &["compile"]);
    let stop = stop.expect("the reloaded module stops: the tick re-instrumented it");
    vm.continue_stop(&stop);
    vm.result_becomes(200);
    vm.ok(BREAKPOINT_CLEAR, &bp_params("Elixir.Rules.Plain", at));
}

impl Vm {
    fn atom(&mut self, cmd: &str, key: &str) -> String {
        let s = self.cmd(cmd);
        atom_at(&s, s.root(), key)
    }

    /// Waits up to `within` for `cmd`'s atom `key` to be `want`; returns the last value.
    fn atom_becomes(&mut self, cmd: &str, key: &str, want: &str, within: Duration) -> String {
        let deadline = Instant::now() + within;
        loop {
            let v = self.atom(cmd, key);
            if v == want || Instant::now() >= deadline {
                return v;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `call`, and its stop at Rules.Plain's first line.
    fn paused_call(&mut self) -> (i64, TermTree) {
        let at = line_of(RULES, "y = x + 1");
        let set = self.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Plain", at));
        assert_eq!(verdict(&set).0, "verified");
        self.cmd("call");
        let stop = self.stopped(at, REQ).expect("the call stops");
        (at, stop)
    }

    /// Breakpoints set and cleared in `modules` while their loops run the original code:
    /// each restore is pending. Then detach: they go to the restorer.
    fn leave_instrumented(&mut self, modules: &[(&str, &str)]) {
        for (m, needle) in modules {
            let bp = bp_params(m, line_of(RULES, needle));
            assert_eq!(verdict(&self.ok(BREAKPOINT_SET, &bp)).0, "verified");
            let clear = self.ok(BREAKPOINT_CLEAR, &bp);
            assert_eq!(atom_at(&clear, clear.root(), "restored"), "pending", "{m}");
        }
        let detach = self.ok(DEBUG_DETACH, &empty());
        assert_eq!(atoms_at(&detach, "pending").len(), modules.len());
    }
}

/// Hardening AG, finding 2 (ADR 1341): a process is paused, and a test process appears in
/// ExUnit's table; the tick that would hold it raises after its test-hold work (the
/// test-only hook) for 2.5 s. When the paused process continues, the test runs again.
/// Before, each failed tick had suspended it once more and the state that knew it was lost
/// with the raise, so the one resume left it suspended until the agent exited.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_tick_that_raised_after_holding_a_test_leaves_it_resumable() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("hold-fault", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_at, stop) = vm.paused_call();
    vm.cmd("fault_after_hold");
    vm.cmd("fake_test");
    std::thread::sleep(Duration::from_millis(2500));
    vm.cmd("fault_none");
    let held = vm.atom_becomes("fake_status", "fake_status", "suspended", REQ);
    assert_eq!(held, "suspended", "held while the call is paused");
    vm.continue_stop(&stop);
    let after = vm.atom_becomes(
        "fake_status",
        "fake_status",
        "waiting",
        Duration::from_secs(3),
    );
    println!("the test process after the continue: {after}");
    vm.ok(DEBUG_DETACH, &empty());
    let after_detach = vm.atom("fake_status", "fake_status");
    assert_eq!(
        after, "waiting",
        "resumed when nothing is paused (after the detach: {after_detach})"
    );
}

/// Hardening AG, finding 5 (ADR 1344): at detach the held test process runs again only
/// after the guard has resumed the paused processes and freed the node's debugger slot.
/// Before, the tests were released first, so a test with little time left on its wait ran
/// (and timed out) while the process it waited for was still paused.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn detach_releases_the_tests_after_the_paused_processes() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("detach-order", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_at, _stop) = vm.paused_call();
    vm.cmd("fake_test");
    let held = vm.atom_becomes("fake_status", "fake_status", "suspended", REQ);
    assert_eq!(held, "suspended", "held while the call is paused");
    vm.cmd("fake_probe");
    vm.ok(DEBUG_DETACH, &empty());
    let probed = vm.atom_becomes("fake_probed", "fake_probed", "free", Duration::from_secs(3));
    println!("the held test ran with the debugger slot {probed}");
    assert_eq!(
        probed, "free",
        "the test ran only after the paused process was resumed"
    );
    vm.result_becomes(20);
}

/// Hardening AG, finding 4 (ADR 1343): the restorer is slow to answer the next agent (here
/// suspended for longer than the agent waits), so the agent gives up taking its modules.
/// The restorer keeps them and restores them once the loop ends. Before, it answered into
/// the void and exited, and the module stayed instrumented for the VM's life.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_restorer_too_slow_for_the_next_agent_keeps_its_modules() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("restorer-slow", None);
    vm.cmd("loopy");
    vm.ok(DEBUG_INFO, &empty());
    vm.leave_instrumented(&[("Elixir.Rules.Loopy", "z = n + 2")]);
    vm.cmd("suspend_restorer");
    // The next agent asks the restorer for its modules and gives up after 2 s.
    let info = vm.ok(DEBUG_INFO, &empty());
    assert!(pending_restores(&info).is_empty(), "the take gave up");
    vm.cmd("resume_restorer");
    std::thread::sleep(Duration::from_millis(500));
    vm.ok(DEBUG_DETACH, &empty());
    vm.cmd("loopy_stop");
    let t = Instant::now();
    let back = vm.becomes_true("loopy_disk", "loopy_disk", Duration::from_secs(12));
    println!(
        "disk code back: {back} ({:?}); restorer registered: {}",
        t.elapsed(),
        vm.bool("restorer", "restorer")
    );
    assert!(back, "the restorer kept the module and restored it");
}

/// Hardening AG, finding 4 (ADR 1343): the registered restorer is leaving (its list just
/// emptied) when a detach hands it a module. The detach sees it go without an answer and
/// starts a new restorer, which restores the module once the loop ends. Before, the module
/// was handed to the leaving restorer and lost.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_restorer_that_was_leaving_loses_no_module() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("restorer-leaving", None);
    vm.cmd("loopy");
    vm.ok(DEBUG_INFO, &empty());
    let bp = bp_params("Elixir.Rules.Loopy", line_of(RULES, "z = n + 2"));
    assert_eq!(verdict(&vm.ok(BREAKPOINT_SET, &bp)).0, "verified");
    vm.ok(BREAKPOINT_CLEAR, &bp);
    vm.cmd("fake_restorer");
    let detach = vm.ok(DEBUG_DETACH, &empty());
    assert_eq!(atoms_at(&detach, "pending"), ["Elixir.Rules.Loopy"]);
    let registered = vm.bool("restorer", "restorer");
    vm.cmd("loopy_stop");
    let back = vm.becomes_true("loopy_disk", "loopy_disk", Duration::from_secs(5));
    println!("a restorer after the detach: {registered}; disk code back: {back}");
    assert!(back, "a new restorer took the module and restored it");
}

/// Hardening AG, finding 3 (ADR 1342): 100,000 idle processes and three modules the agent
/// took over from the restorer, each kept by a loop. The agent's tick checks only the
/// processes in the way, as the restorer does: no `code:soft_purge/1` (which checks every
/// process) for 3 s. Before, each module cost a soft purge and a scan of every process each
/// second. Prints the VM's CPU time over 10 s. When the loops end, the disk code is back.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn adopted_modules_are_not_purged_every_second() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("adopted-cost", None);
    vm.cmd("idle 100000");
    vm.cmd("loopy_all");
    vm.ok(DEBUG_INFO, &empty());
    vm.leave_instrumented(&[
        ("Elixir.Rules.Loopy", "z = n + 2"),
        ("Elixir.Rules.LoopyB", "n + 20"),
        ("Elixir.Rules.LoopyC", "n + 30"),
    ]);
    let info = vm.ok(DEBUG_INFO, &empty());
    assert_eq!(
        pending_restores(&info).len(),
        3,
        "the next agent took them over"
    );
    let cpu = vm.int("runtime 10000", "runtime");
    let purges = vm.int("purges 3000", "purges");
    println!(
        "adopted modules with 100k processes: CPU {cpu} ms in 10 s, {purges} soft purges in 3 s; load {}",
        load()
    );
    vm.cmd("loopy_all_stop");
    let back = vm.becomes_true("loopy_all_disk", "loopy_all_disk", Duration::from_secs(5));
    vm.ok(DEBUG_DETACH, &empty());
    assert_eq!(
        purges, 0,
        "no soft purge while the loops run the original code"
    );
    assert!(back, "the disk code is back once the loops ended");
}

impl Vm {
    /// A request that may fail or time out (`within`): the error as text.
    fn try_ok(&self, method: u16, params: &[u8], within: Duration) -> Result<TermTree, String> {
        let client = self.run.client().expect("attached");
        client
            .debug_request(method, params, within)
            .and_then(|r| r.wait())
            .map(|raw| TermTree::decode(&raw).expect("ETF answer"))
            .map_err(|e| e.to_string())
    }

    /// STEP (`kind`) for the process of `stop`.
    fn step(&self, stop: &TermTree, kind: &str) {
        let p = stop.as_pid(get(stop, stop.root(), "pid")).unwrap();
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("pid");
        w.pid(stop.atom(p.node), p.id, p.serial, p.creation);
        w.atom("kind").atom(kind);
        self.ok(STEP, &w.finish());
    }
}

fn pid_params(stop: &TermTree) -> Vec<u8> {
    let p = stop.as_pid(get(stop, stop.root(), "pid")).unwrap();
    let mut w = EtfWriter::new();
    w.map(1);
    w.atom("pid");
    w.pid(stop.atom(p.node), p.id, p.serial, p.creation);
    w.finish()
}

/// Hardening AJ, finding 1 (ADR 1370): a process is paused, so the agent holds the test
/// processes; one of them is held between the code server's answer to its first load of
/// Rules.Lazy and its `load_ok`, so the module's loading slot stays its own. The user sets
/// a breakpoint in Rules.Lazy: the agent's own load of it waits for that slot. Now the
/// agent loads it in a process of its own and lets the held test finish its load: the
/// breakpoint is verified, the test is held again, and continuing the paused call lets it
/// run. Before, the agent waited in the code server for good: the breakpoint, the continue
/// and the detach timed out, and the test stayed suspended.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_test_held_while_it_loads_a_module_does_not_block_the_agent() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("hold-load", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_at, stop) = vm.paused_call();
    assert!(
        !vm.bool("lazy_loaded", "lazy_loaded"),
        "Rules.Lazy is not loaded yet"
    );
    vm.cmd("fake_loader");
    let held = vm.atom_becomes("loader_held", "loader_held", "true", REQ);
    assert_eq!(
        held, "true",
        "the fake test was held in the middle of its load"
    );
    let at = line_of(RULES, "w = x + 5");
    let wait = Duration::from_secs(5);
    let t = Instant::now();
    let set = vm.try_ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Lazy", at), wait);
    let set_ms = t.elapsed().as_millis();
    let set = set.map(|s| verdict(&s).0);
    println!(
        "breakpoint in the module being loaded: {set:?} in {set_ms} ms; load {}",
        load()
    );
    let s = vm.cmd("agent_stack");
    let stack = s
        .map_get(s.root(), "agent_stack")
        .and_then(|n| s.as_binary(n))
        .map(|b| String::from_utf8_lossy(b).into_owned());
    println!("the agent's stack then: {stack:?}");
    let again = vm.atom("fake_status", "fake_status");
    println!("the test process after the breakpoint was set: {again}");
    let cont = vm.try_ok(CONTINUE, &pid_params(&stop), wait);
    println!(
        "continue the paused call: {:?}",
        cont.as_ref().map(|_| "ok")
    );
    let after = vm.atom_becomes(
        "fake_status",
        "fake_status",
        "waiting",
        Duration::from_secs(3),
    );
    println!("the test process after the continue: {after}");
    let loaded = vm.bool("lazy_loaded", "lazy_loaded");
    assert_eq!(
        set,
        Ok("verified".to_owned()),
        "the breakpoint is set while the test is held"
    );
    assert!(cont.is_ok(), "the continue is answered: {cont:?}");
    assert_eq!(
        after, "waiting",
        "the test runs again once nothing is paused"
    );
    assert!(loaded, "the module was loaded");
    vm.result_becomes(20);
    vm.ok(DEBUG_DETACH, &empty());
}

/// Hardening AJ, finding 1 (ADR 1370): a process that is not a test is suspended (by the
/// lab) in the middle of the first load of Rules.Lazy, so that load cannot finish. A
/// breakpoint there is now answered `unverified` (`not_loaded`) after about 1 s and the
/// agent goes on answering; once the load can finish, the tick arms the breakpoint and it
/// stops. Before, the agent waited in the code server until the load finished: the
/// breakpoint request timed out.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_load_that_cannot_finish_does_not_block_the_agent() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("stuck-load", None);
    vm.ok(DEBUG_INFO, &empty());
    assert!(
        !vm.bool("lazy_loaded", "lazy_loaded"),
        "Rules.Lazy is not loaded yet"
    );
    let stuck = vm.atom("stuck_loader", "loader_stuck");
    assert_eq!(
        stuck, "true",
        "the loader was suspended in the middle of its load"
    );
    let at = line_of(RULES, "w = x + 5");
    let t = Instant::now();
    let set = vm.try_ok(
        BREAKPOINT_SET,
        &bp_params("Elixir.Rules.Lazy", at),
        Duration::from_secs(5),
    );
    let set_ms = t.elapsed().as_millis();
    let set = set.map(|s| verdict(&s));
    println!("breakpoint while the module's load cannot finish: {set:?} in {set_ms} ms");
    let info = vm.try_ok(DEBUG_INFO, &empty(), Duration::from_secs(5));
    vm.cmd("release_loader");
    let deadline = Instant::now() + Duration::from_secs(5);
    let armed = loop {
        let info = vm.ok(DEBUG_INFO, &empty());
        if atoms_at(&info, "modules")
            .iter()
            .any(|m| m == "Elixir.Rules.Lazy")
        {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("armed once the load could finish: {armed}");
    let stopped = armed && {
        vm.cmd("lazy");
        match vm.stopped(at, REQ) {
            Some(stop) => {
                vm.continue_stop(&stop);
                true
            }
            None => false,
        }
    };
    assert_eq!(
        set,
        Ok(("unverified".to_owned(), "not_loaded".to_owned())),
        "the breakpoint is answered while the load cannot finish"
    );
    assert!(set_ms < 3000, "answered in {set_ms} ms");
    assert!(info.is_ok(), "the agent still answers: {info:?}");
    assert!(
        stopped,
        "the tick armed the breakpoint once the module loaded"
    );
    vm.ok(DEBUG_DETACH, &empty());
}

/// Hardening AJ, finding 2 (ADR 1371): a process is paused (Rules.Plain), and a test
/// process stopped at its own breakpoint steps over three lines: a match, a line that
/// computes for a few milliseconds, and `Process.sleep(30)`. Each step reaches its next
/// line; 20 rounds (a continued test is then held until the end, as ADR 1313 holds every
/// test process while another is paused). Before, the stepping test was held too
/// (suspended) while another process was paused, whatever it was stepping over, so a step
/// often never reached its line until the other process was continued.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_test_stepping_while_another_process_is_paused_reaches_its_lines() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("step-held", None);
    vm.ok(DEBUG_INFO, &empty());
    let (plain, mut other) = vm.paused_call();
    let lines = [
        line_of(RULES, "s1 = 1"),
        line_of(RULES, "s2 = busy(s1)"),
        line_of(RULES, "Process.sleep(30)"),
        line_of(RULES, "s3 = s2 + 1"),
    ];
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Steppy", lines[0]));
    assert_eq!(verdict(&set).0, "verified");
    let within = Duration::from_secs(3);
    let mut hangs = Vec::new();
    for round in 0..20 {
        vm.cmd("fake_step_test");
        let mut stop = vm
            .stopped(lines[0], REQ)
            .expect("the test stops at its breakpoint");
        vm.cmd("fake_register");
        for (i, next) in lines[1..].iter().enumerate() {
            let t = Instant::now();
            vm.step(&stop, "over");
            match vm.stopped(*next, within) {
                Some(s) => stop = s,
                None => {
                    let status = vm.atom("fake_status", "fake_status");
                    hangs.push(format!("round {round}, step {} ({status})", i + 1));
                    // Continue the other process: the test runs on to its line.
                    vm.continue_stop(&other);
                    stop = vm
                        .stopped(*next, REQ)
                        .expect("the step ends once nothing else is paused");
                    vm.cmd("call");
                    other = vm.stopped(plain, REQ).expect("the call stops again");
                }
            }
            if i == 0 {
                println!("round {round}: step over a match {:?}", t.elapsed());
            }
        }
        // Continued, the test is held while the other process is paused (ADR 1313).
        vm.continue_stop(&stop);
    }
    println!(
        "steps that did not reach their line within {within:?}: {hangs:?}; load {}",
        load()
    );
    vm.continue_stop(&other);
    vm.result_becomes(20);
    let deadline = Instant::now() + REQ;
    loop {
        let s = vm.cmd("steppy");
        if s.as_int(get(&s, s.root(), "steppy")).is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "the last test finished");
        std::thread::sleep(Duration::from_millis(10));
    }
    vm.ok(DEBUG_DETACH, &empty());
    assert!(hangs.is_empty(), "every step reached its line: {hangs:?}");
}

impl Vm {
    /// The binary (text) at `key` of `cmd`'s answer.
    fn text(&mut self, cmd: &str, key: &str) -> String {
        let s = self.cmd(cmd);
        s.map_get(s.root(), key)
            .and_then(|n| s.as_binary(n))
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default()
    }

    /// Waits up to `within` for `cmd`'s text `key` to be other than `nil`.
    fn text_set(&mut self, cmd: &str, key: &str, within: Duration) -> String {
        let deadline = Instant::now() + within;
        loop {
            let v = self.text(cmd, key);
            if v != "nil" || Instant::now() >= deadline {
                return v;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A fake test (`start`: `fake_wait_test` or `fake_sleep_test`) stopped at `first`, put
    /// into ExUnit's table, and stepped over to `second`: the stop there.
    fn stepping_test(&mut self, start: &str, first: i64, second: i64) -> TermTree {
        vm_set(self, start, first);
        self.cmd(start);
        let stop = self
            .stopped(first, REQ)
            .expect("the test stops at its breakpoint");
        self.cmd("fake_register");
        self.step(&stop, "over");
        self.stopped(second, Duration::from_secs(3))
            .expect("the step over its first line reaches the next")
    }
}

fn vm_set(vm: &Vm, start: &str, line: i64) {
    let module = if start == "fake_wait_test" {
        "Elixir.Rules.Waity"
    } else {
        "Elixir.Rules.Sleepy"
    };
    let set = vm.ok(BREAKPOINT_SET, &bp_params(module, line));
    assert_eq!(verdict(&set).0, "verified");
}

/// Hardening AN, finding 1 (ADR 1410): a process is paused (Rules.Plain), and a test
/// process steps over `receive do {:reply, v} -> v after 500 -> :timeout end` while another
/// process sends it a message its receive ignores every 20 ms. The test stays held: its
/// 500 ms do not run out in 9 s, and it is free well under 200 ms of 4 s. Its reply
/// still reaches it at once (the other process stays paused), and the step ends at the next
/// line. Before, each stray message let it run until the next look (10 ms), so its timer
/// ran in every gap and the receive timed out while the other process was still paused.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_stepping_test_waiting_next_to_a_pause_lets_stray_messages_pass() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("step-stray", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_plain, other) = vm.paused_call();
    let lines = [
        line_of(RULES, "r1 = 1"),
        line_of(RULES, "r2 = receive do"),
        line_of(RULES, "r3 = {r1, r2}"),
    ];
    let stop = vm.stepping_test("fake_wait_test", lines[0], lines[1]);
    vm.cmd("strays 20");
    let t = Instant::now();
    vm.step(&stop, "over");
    let agent = vm.int("agent_reds 2000", "agent_reds");
    let s = vm.cmd("held_share 4000");
    let (held, samples, runs, longest) = (
        int_at(&s, s.root(), "held_samples"),
        int_at(&s, s.root(), "samples"),
        int_at(&s, s.root(), "free_runs"),
        int_at(&s, s.root(), "longest_free_us"),
    );
    let free_ms = int_at(&s, s.root(), "free_us") as f64 / 1000.0;
    let early = vm.stopped(lines[2], Duration::from_secs(3));
    let waited = t.elapsed();
    let timed_out = early.is_some();
    let share = held as f64 / samples.max(1) as f64;
    println!(
        "held in {held} of {samples} samples ({:.2} %; {runs} times free, the longest {longest} µs, {free_ms:.1} ms in all); stop after the receive within {waited:?}: {}; agent reductions in 2 s: {agent}; load {}",
        share * 100.0,
        timed_out,
        load()
    );
    let reached = if early.is_none() {
        let t = Instant::now();
        vm.cmd("reply 7");
        let s = vm.stopped(lines[2], Duration::from_secs(2));
        println!(
            "the reply reached the held test: step ended in {:?}",
            t.elapsed()
        );
        s
    } else {
        early
    };
    vm.cmd("strays_stop");
    if let Some(s) = &reached {
        vm.continue_stop(s);
    }
    vm.continue_stop(&other);
    vm.result_becomes(20);
    let value = vm.text_set("waity", "waity", REQ);
    vm.ok(DEBUG_DETACH, &empty());
    assert!(
        !timed_out,
        "the receive did not end while the other process was paused (it gave {value})"
    );
    assert!(free_ms < 200.0, "free for {free_ms:.1} ms of 4 s");
    assert!(reached.is_some(), "the reply ended the step");
    assert_eq!(value, "{1, 7}");
}

/// Hardening AN, finding 2 (ADR 1412): a process is paused, and a test process held in the
/// middle of its first load of Rules.Lazy is let go while the agent loads that module for a
/// breakpoint; the agent then raises later in the same message (the test-only point
/// `after_let_go`), so the message's state is dropped. The test is held again once its load
/// is done. Before, the dropped state still counted it as held, so it ran free for the rest
/// of the pause.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_raise_after_a_held_test_was_let_go_holds_it_again() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("let-go-raise", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_at, stop) = vm.paused_call();
    vm.cmd("fault_let_go");
    vm.cmd("fake_loader");
    let held = vm.atom_becomes("loader_held", "loader_held", "true", REQ);
    assert_eq!(
        held, "true",
        "the fake test was held in the middle of its load"
    );
    let at = line_of(RULES, "w = x + 5");
    let set = vm.try_ok(
        BREAKPOINT_SET,
        &bp_params("Elixir.Rules.Lazy", at),
        Duration::from_secs(5),
    );
    println!(
        "breakpoint while the raise point is on: {:?}",
        set.as_ref().map(verdict)
    );
    vm.cmd("fault_none");
    let loaded = vm.bool("lazy_loaded", "lazy_loaded");
    let t = Instant::now();
    let again = vm.atom_becomes(
        "fake_status",
        "fake_status",
        "suspended",
        Duration::from_secs(3),
    );
    println!(
        "the test after the raise: {again} ({:?}; Rules.Lazy loaded: {loaded})",
        t.elapsed()
    );
    vm.continue_stop(&stop);
    let after = vm.atom_becomes(
        "fake_status",
        "fake_status",
        "waiting",
        Duration::from_secs(3),
    );
    vm.result_becomes(20);
    vm.ok(DEBUG_DETACH, &empty());
    assert_eq!(again, "suspended", "held again while the call is paused");
    assert_eq!(after, "waiting", "let go once nothing is paused");
}

/// Hardening AN, finding 3 (ADR 1411): a process is paused and ExUnit's table holds 500
/// test processes (all held). A test process steps over `:timer.sleep(6000)` (it runs, so
/// it is not held), then another over a `receive` (it is held): the agent's reductions in
/// 3 s stay near what the 500 held tests cost with no step. Before, the stepping test was
/// looked at by choosing every hold again, every 10 ms while it ran and every 100 ms while
/// it was held: an ETS select and a list check per test each time.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_stepping_test_costs_the_agent_little_next_to_many_held_tests() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let n = std::env::var("IRIDIS_FAKE_TESTS").unwrap_or_else(|_| "500".into());
    let mut vm = launch("hold-cost", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_plain, other) = vm.paused_call();
    vm.cmd(&format!("fake_tests {n}"));
    std::thread::sleep(Duration::from_millis(1500));
    let base = vm.int("agent_reds 3000", "agent_reds");
    let sleepy = [
        line_of(RULES, "q1 = 1"),
        line_of(RULES, ":timer.sleep(6000)"),
        line_of(RULES, "q2 = q1 + 1"),
    ];
    let stop = vm.stepping_test("fake_sleep_test", sleepy[0], sleepy[1]);
    vm.step(&stop, "over");
    std::thread::sleep(Duration::from_millis(200));
    let running = vm.int("agent_reds 3000", "agent_reds");
    let slept = vm.stopped(sleepy[2], Duration::from_secs(5));
    println!("the sleeping test's step ended: {}", slept.is_some());
    if let Some(s) = &slept {
        vm.continue_stop(s);
    }
    let waity = [line_of(RULES, "r1 = 1"), line_of(RULES, "r2 = receive do")];
    let stop = vm.stepping_test("fake_wait_test", waity[0], waity[1]);
    vm.step(&stop, "over");
    std::thread::sleep(Duration::from_millis(200));
    let held = vm.int("agent_reds 3000", "agent_reds");
    println!(
        "agent reductions in 3 s with {n} held tests: no step {base}, a test stepping over a sleep {running}, a test held in its step {held}; load {}",
        load()
    );
    vm.cmd("reply 7");
    if let Some(s) = vm.stopped(line_of(RULES, "r3 = {r1, r2}"), REQ) {
        vm.continue_stop(&s);
    }
    vm.continue_stop(&other);
    vm.result_becomes(20);
    vm.ok(DEBUG_DETACH, &empty());
    assert!(slept.is_some(), "the step over the sleep ended");
    assert!(
        running < base * 2 + 200_000,
        "stepping over a sleep: {running} reductions (no step {base})"
    );
    assert!(
        held < base * 2 + 200_000,
        "held in its step: {held} reductions (no step {base})"
    );
}

/// Hardening AN, finding 4 (ADR 1410): a process is paused, and a test process steps over
/// a line that makes 100 calls to a process that is not paused and answers each after
/// 3–12 ms (random), so the test is often seen blocked, held, and answered around the time
/// it is suspended. Every answer lets it go: the step ends in about the calls' own time.
/// The suspend is checked after it took effect, so a test that got its answer just before
/// is let go at once instead of staying held until the other process continues.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_stepping_test_calling_a_running_process_is_let_go_at_each_answer() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("step-pings", None);
    vm.ok(DEBUG_INFO, &empty());
    let (_plain, other) = vm.paused_call();
    let lines = [
        line_of(RULES, "p1 = 1"),
        line_of(RULES, "p2 = pings(server, 100, 0)"),
        line_of(RULES, ":persistent_term.put(:pingy, {p1, p2})"),
    ];
    let set = vm.ok(BREAKPOINT_SET, &bp_params("Elixir.Rules.Pingy", lines[0]));
    assert_eq!(verdict(&set).0, "verified");
    let rounds = std::env::var("IRIDIS_REPEAT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let mut took = Vec::new();
    let mut stuck = 0;
    for _ in 0..rounds {
        vm.cmd("fake_ping_test");
        let stop = vm
            .stopped(lines[0], REQ)
            .expect("the test stops at its breakpoint");
        vm.cmd("fake_register");
        vm.step(&stop, "over");
        let stop = vm
            .stopped(lines[1], Duration::from_secs(3))
            .expect("the step over its first line reaches the next");
        let t = Instant::now();
        vm.step(&stop, "over");
        match vm.stopped(lines[2], Duration::from_secs(10)) {
            Some(s) => {
                took.push(t.elapsed());
                vm.continue_stop(&s);
            }
            None => {
                stuck += 1;
                break;
            }
        }
    }
    took.sort();
    println!(
        "a step over 100 calls answered in 3-12 ms each, next to a pause: {took:?}; stuck: {stuck}; load {}",
        load()
    );
    vm.continue_stop(&other);
    vm.result_becomes(20);
    vm.ok(DEBUG_DETACH, &empty());
    assert_eq!(stuck, 0, "every step ended");
    assert!(
        took.iter().all(|d| *d < Duration::from_secs(3)),
        "each step took about the calls' own time: {took:?}"
    );
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|_| "?".into())
}
