//! A-09 acceptance tests against the real, pinned Expert on the library fixture.
//!
//! Gated: they need an Elixir/OTP toolchain on `PATH`, network for the first Expert
//! download (the test gives download consent) and Hex access for the fixture's dev deps.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh            # a supported cell on PATH
//! IRIDIS_EXPERT_TESTS=1 cargo test -p ide-lsp --test expert -- --nocapture --test-threads=1
//! ```
//!
//! Optional: `IRIDIS_CELL=elixir-1.20/otp-29` (recorded in the report),
//! `IRIDIS_EXPERT_CACHE=<dir>` (Expert binary cache; default `~/.cache/iridis-test/expert`),
//! `IRIDIS_EXPERT_REPORT=<file>` (writes the measurements as JSON),
//! `IRIDIS_TEST_TMP=<dir>` (where the fixture copy goes; default the OS temp dir).
//!
//! The fixture is copied to a temporary directory first: Expert writes `.expert/`,
//! `deps/` and `mix.lock` into the project it serves.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ide_lsp::{
    CompletionTrigger, DownloadConsent, Event, Feature, LspError, ProvisionOptions, Session,
    SessionConfig, Severity, StartError, Status, TextChange, TextPos, TextRange,
};
use ide_mix::toolchain::{MethodConfig, Request};
use ide_proc::{CommandSpec, Supervisor};
use serde_json::json;

const LONG: Duration = Duration::from_secs(300);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_EXPERT_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_EXPERT_TESTS=1 with a supported toolchain on PATH");
    }
    on
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if matches!(
            name.to_str(),
            Some("_build" | "deps" | ".expert" | ".elixir_ls")
        ) {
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

fn fixture_copy(tag: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/library");
    let base = std::env::var_os("IRIDIS_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dst = base.join(format!("iridis-expert-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dst);
    copy_dir(&src, &dst);
    // Canonical, so paths compare equal with what Expert reports (without Windows' `\\?\`
    // verbatim prefix, which is not a path Expert or a file URI uses).
    let c = dst.canonicalize().unwrap();
    match c.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => c,
    }
}

fn expert_cache() -> PathBuf {
    std::env::var_os("IRIDIS_EXPERT_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .unwrap();
            PathBuf::from(home).join(".cache/iridis-test/expert")
        })
}

/// (line, byte column) of the `nth` occurrence of `needle` in `text`, plus `delta` bytes.
fn find(text: &str, needle: &str, nth: usize, delta: u32) -> TextPos {
    let off = text
        .match_indices(needle)
        .nth(nth)
        .unwrap_or_else(|| panic!("{needle:?} #{nth} not in text"))
        .0;
    let line = text[..off].matches('\n').count() as u32;
    let col = (off - text[..off].rfind('\n').map_or(0, |i| i + 1)) as u32;
    TextPos::new(line, col + delta)
}

struct Events {
    rx: Receiver<Event>,
    seen: Vec<String>,
}

impl Events {
    fn wait<T>(
        &mut self,
        what: &str,
        timeout: Duration,
        mut f: impl FnMut(&Event) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(e) => {
                    let r = f(&e);
                    self.note(&e);
                    if let Some(v) = r {
                        return v;
                    }
                }
                Err(_) => panic!(
                    "timed out waiting for {what}; last events:\n{}",
                    self.seen[self.seen.len().saturating_sub(40)..].join("\n")
                ),
            }
        }
    }

    fn note(&mut self, e: &Event) {
        let s = match e {
            Event::Log { text, .. } => {
                format!("log: {}", text.chars().take(200).collect::<String>())
            }
            Event::Progress(p) => format!(
                "progress: {} {:?} {:?} done={}",
                p.title, p.message, p.percentage, p.done
            ),
            other => format!("{other:?}").chars().take(300).collect(),
        };
        self.seen.push(s);
    }

    fn drain(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            self.note(&e);
        }
    }
}

fn start(sup: &Supervisor, root: &Path) -> (Session, Events, Instant) {
    start_with(sup, root, None)
}

fn start_with(
    sup: &Supervisor,
    root: &Path,
    settings: Option<serde_json::Value>,
) -> (Session, Events, Instant) {
    // The test is the user trusting the fixture copy.
    let token = ide_mix::TrustStore::in_memory().trust(root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    let tc = ide_mix::resolve(sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    eprintln!("toolchain: {}", tc.summary());
    let expert = ProvisionOptions {
        cache_root: Some(expert_cache()),
        consent: DownloadConsent::Given, // the test is the user agreeing to the download
        ..ProvisionOptions::default()
    };
    let mut cfg = SessionConfig::new(root, tc, expert);
    cfg.settings = settings;
    // ADR 1232: main's way, for two_experts_build_one_engine_cache_in_turn.
    cfg.engine_lock = std::env::var_os("IRIDIS_EXPERT_RACE_UNLOCKED").is_none();
    let t0 = Instant::now();
    let (s, rx) = Session::start(sup, cfg).unwrap();
    (
        s,
        Events {
            rx,
            seen: Vec::new(),
        },
        t0,
    )
}

fn wait_ready(ev: &mut Events) -> std::sync::Arc<ide_lsp::Capabilities> {
    ev.wait("Ready", LONG, |e| match e {
        Event::Status(Status::Ready(c)) => Some(c.clone()),
        Event::Status(Status::Failed(f)) => panic!("session failed: {f}"),
        _ => None,
    })
}

/// Polls definition until it answers non-empty (Expert answers `null` until its engine has
/// built the project).
fn poll_definition(
    s: &Session,
    path: &Path,
    version: i32,
    pos: TextPos,
    timeout: Duration,
) -> Vec<ide_lsp::Location> {
    let deadline = Instant::now() + timeout;
    loop {
        match s
            .definition(path, version, pos)
            .wait(Duration::from_secs(30))
        {
            Ok(v) if !v.is_empty() => return v,
            Ok(_) | Err(LspError::NotReady) | Err(LspError::ServerCrashed) => {}
            Err(e) => panic!("definition failed: {e}"),
        }
        assert!(Instant::now() < deadline, "definition never answered");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run(sup: &Supervisor, argv: &[&str]) -> bool {
    let mut p = sup
        .spawn(&CommandSpec::new(argv[0]).args(&argv[1..]))
        .unwrap();
    matches!(p.wait(), Ok(ide_proc::ExitInfo::Code(0)))
}

/// Simulates a crash. Unix: kills the server's root process only (the manager BEAM; Burrito
/// execs it), so the session must notice, clean up the orphaned engine and restart.
/// Windows: the root is Burrito's launcher with the BEAM as its child holding the pipes, so
/// the whole tree is killed.
fn kill_server(sup: &Supervisor, pid: u32) {
    let pid = pid.to_string();
    if cfg!(windows) {
        assert!(run(sup, &["taskkill", "/F", "/T", "/PID", &pid]));
    } else {
        assert!(run(sup, &["kill", "-9", &pid]));
    }
}

/// Resident memory of the server's whole process group in MiB (Linux only; informational:
/// Expert documents much higher memory on OTP 27, ADR 0050).
fn group_rss_mib(sup: &Supervisor, pgid: u32) -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    use std::io::Read;
    let spec = CommandSpec::new("ps").args(["-e", "-o", "pgid=,rss="]);
    let mut p = sup.spawn(&spec).ok()?;
    let mut out = String::new();
    p.take_stdout()?.read_to_string(&mut out).ok()?;
    let _ = p.wait();
    let kib: u64 = out
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let g: u32 = it.next()?.parse().ok()?;
            let rss: u64 = it.next()?.parse().ok()?;
            (g == pgid).then_some(rss)
        })
        .sum();
    Some(kib / 1024)
}

/// True if any process is left in the (Unix) process group `pgid`.
fn group_alive(sup: &Supervisor, pgid: u32) -> bool {
    if cfg!(windows) {
        return false; // Job Object teardown is ide-proc's tested invariant
    }
    run(sup, &["kill", "-0", "--", &format!("-{pgid}")])
}

#[test]
fn untrusted_project_is_refused() {
    let sup = Supervisor::new();
    let root = std::env::temp_dir();
    let tc = ide_mix::resolve(&sup, &Request::untrusted(&root));
    let cfg = SessionConfig::new(&root, tc, ProvisionOptions::default());
    assert!(matches!(
        Session::start(&sup, cfg),
        Err(StartError::Untrusted)
    ));
    assert_eq!(
        sup.spawn_attempts(),
        0,
        "nothing may run for an untrusted project"
    );
}

#[test]
fn library_fixture() {
    if !enabled() {
        return;
    }
    let cell = std::env::var("IRIDIS_CELL").unwrap_or_else(|_| "local".into());
    let sup = Supervisor::new();
    let root = fixture_copy("lib");
    let lib = root.join("lib/sample_bank");
    let account = lib.join("account.ex");
    let money = lib.join("money.ex");
    let ledger = lib.join("ledger.ex");
    let account_text = std::fs::read_to_string(&account).unwrap();

    // ---- start, handshake, capabilities -------------------------------------------------
    let (mut s, mut ev, t0) = start(&sup, &root);
    let caps = wait_ready(&mut ev);
    let t_ready = t0.elapsed();
    eprintln!(
        "ready in {t_ready:?}: {:?} {:?}, encoding {:?}, sync {:?}",
        caps.server_name, caps.server_version, caps.position_encoding, caps.sync
    );
    let rows: Vec<_> = caps
        .rows()
        .map(|(f, sup)| (f.name(), format!("{sup:?}")))
        .collect();
    eprintln!("capabilities: {rows:?}");
    for f in [
        Feature::DocumentSync,
        Feature::Definition,
        Feature::Hover,
        Feature::Completion,
        Feature::Formatting,
    ] {
        assert!(caps.support(f).is_available(), "{f} not advertised");
    }

    // ---- definition from a call site to another file (ttw.s3) ---------------------------
    s.open(&account, 1, account_text.clone());
    let call = find(&account_text, "Ledger.record(", 0, "Ledger.".len() as u32);
    let defs = poll_definition(&s, &account, 1, call, LONG);
    let t_def = t0.elapsed();
    let ttw_s3 = ev.wait("SemanticReady", Duration::from_secs(5), |e| match e {
        Event::SemanticReady { since_spawn } => Some(*since_spawn),
        _ => None,
    });
    let ledger_text = std::fs::read_to_string(&ledger).unwrap();
    let want = find(&ledger_text, "def record(", 0, 4);
    assert_eq!(defs[0].path, ledger, "{defs:?}");
    assert_eq!(defs[0].range.start.line, want.line, "{defs:?}");
    eprintln!("definition after {t_def:?}; ttw.s3 toolchain time {ttw_s3:?}");
    let rss = s.server_pid().and_then(|p| group_rss_mib(&sup, p));
    eprintln!("Expert process group RSS: {rss:?} MiB");

    // ---- hover: docs and spec -------------------------------------------------------------
    let add = find(&account_text, "Money.add(", 0, "Money.".len() as u32);
    let h = s
        .hover(&account, 1, add)
        .wait(Duration::from_secs(30))
        .unwrap()
        .expect("hover");
    eprintln!("hover: {:?}", h.markdown);
    assert!(
        h.markdown.contains("Adds two amounts of the same currency"),
        "{}",
        h.markdown
    );
    assert!(
        h.markdown.contains("currency_mismatch"),
        "spec missing: {}",
        h.markdown
    );

    // ---- dirty document: edits not saved shift every line ---------------------------------
    let header = "# unsaved edit 1\n# unsaved edit 2\n# ünïcödé 😀 line\n";
    s.change(&account, 2, vec![TextChange::insert(0, header)]);
    let dirty = format!("{header}{account_text}");
    let call2 = find(&dirty, "Ledger.record(", 0, "Ledger.".len() as u32);
    assert_eq!(call2.line, call.line + 3);
    let defs2 = s
        .definition(&account, 2, call2)
        .wait(Duration::from_secs(30))
        .unwrap();
    assert_eq!(
        defs2.first().map(|d| (&d.path, d.range.start.line)),
        Some((&ledger, want.line)),
        "{defs2:?}"
    );
    let add2 = find(&dirty, "Money.add(", 0, "Money.".len() as u32);
    let h2 = s
        .hover(&account, 2, add2)
        .wait(Duration::from_secs(30))
        .unwrap()
        .expect("hover");
    assert!(h2.markdown.contains("Adds two amounts"), "{}", h2.markdown);
    // A function added only in the buffer, with a non-ASCII line before the call: its
    // definition must point into the unsaved text (UTF-16 ↔ UTF-8 translation on a line
    // with an emoji).
    let tail =
        "\n  def über_dirty(x), do: \"😀\" <> local_helper(x)\n  defp local_helper(x), do: x\n";
    let end = dirty.rfind("end").unwrap();
    s.change(&account, 3, vec![TextChange::insert(end, tail)]);
    let dirty3 = format!("{}{tail}{}", &dirty[..end], &dirty[end..]);
    let use_site = find(&dirty3, "local_helper(x)\n", 0, 0);
    let target = find(&dirty3, "defp local_helper", 0, 5);
    let defs3 = poll_definition(&s, &account, 3, use_site, Duration::from_secs(30));
    assert_eq!(defs3[0].path, account);
    assert_eq!(defs3[0].range.start, target, "{defs3:?}");
    eprintln!("dirty-document definition and hover: ok");

    // ---- completion of module functions ---------------------------------------------------
    let probe = "\n  def probe, do: SampleBank.Money.\n";
    let end3 = dirty3.rfind("end").unwrap();
    s.change(&account, 4, vec![TextChange::insert(end3, probe)]);
    let dirty4 = format!("{}{probe}{}", &dirty3[..end3], &dirty3[end3..]);
    let at = find(
        &dirty4,
        "SampleBank.Money.\n",
        0,
        "SampleBank.Money.".len() as u32,
    );
    let list = s
        .completion(&account, 4, at, CompletionTrigger::Character('.'))
        .wait(Duration::from_secs(30))
        .unwrap();
    let labels: Vec<_> = list.items.iter().map(|i| i.label.as_str()).collect();
    eprintln!(
        "completion: {} items, e.g. {:?}",
        labels.len(),
        &labels[..labels.len().min(8)]
    );
    for f in ["add", "new", "subtract", "interest"] {
        assert!(
            labels.iter().any(|l| l.starts_with(f)),
            "{f} missing from {labels:?}"
        );
    }
    // Restore the buffer to the saved text.
    s.replace(&account, 5, account_text.clone());

    // ---- diagnostics: introduce a compile error, then fix it ------------------------------
    let money_text = std::fs::read_to_string(&money).unwrap();
    s.open(&money, 1, money_text.clone());
    let broken_fn = "  def broken, do: undefined_function_xyz()\n";
    let at_end = money_text.rfind("end").unwrap();
    let broken = format!(
        "{}{broken_fn}{}",
        &money_text[..at_end],
        &money_text[at_end..]
    );
    let t_save = Instant::now();
    std::fs::write(&money, &broken).unwrap();
    s.change(&money, 2, vec![TextChange::insert(at_end, broken_fn)]);
    s.save(&money);
    let diag = ev.wait(
        "compile error diagnostic",
        Duration::from_secs(120),
        |e| match e {
            Event::Diagnostics(d)
                if d.path == money
                    && d.diagnostics.iter().any(|x| x.severity == Severity::Error) =>
            {
                Some(d.clone())
            }
            _ => None,
        },
    );
    let s2f_diag = t_save.elapsed();
    let err = diag
        .diagnostics
        .iter()
        .find(|x| x.severity == Severity::Error)
        .unwrap();
    eprintln!(
        "diagnostic after {s2f_diag:?}: {:?} at {:?}",
        err.message, err.range
    );
    assert!(
        err.message.contains("undefined_function_xyz"),
        "{}",
        err.message
    );
    assert_eq!(
        err.range.start.line,
        find(&broken, "undefined_function_xyz", 0, 0).line
    );
    std::fs::write(&money, &money_text).unwrap();
    s.replace(&money, 3, money_text.clone());
    s.save(&money);
    ev.wait(
        "diagnostics cleared",
        Duration::from_secs(120),
        |e| match e {
            Event::Diagnostics(d)
                if d.path == money
                    && !d.diagnostics.iter().any(|x| x.severity == Severity::Error) =>
            {
                Some(())
            }
            _ => None,
        },
    );
    eprintln!("diagnostics cleared");

    // ---- † capabilities: smoke requests ---------------------------------------------------
    let uri = ide_lsp::uri::path_to_uri(&account);
    // Positions in the saved text (buffer was restored); ASCII lines, so UTF-16 = bytes.
    let p = |t: TextPos| json!({"line": t.line, "character": t.col});
    let deposit = find(&account_text, "def deposit(", 0, 4);
    let smoke = [
        (
            "textDocument/references",
            json!({"textDocument": {"uri": uri}, "position": p(deposit), "context": {"includeDeclaration": true}}),
        ),
        (
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": uri}}),
        ),
        (
            "textDocument/signatureHelp",
            json!({"textDocument": {"uri": uri}, "position": p(find(&account_text, "Money.add(", 0, 10))}),
        ),
        (
            "textDocument/codeAction",
            json!({"textDocument": {"uri": uri}, "range": {"start": p(deposit), "end": p(deposit)}, "context": {"diagnostics": []}}),
        ),
        (
            "textDocument/formatting",
            json!({"textDocument": {"uri": uri}, "options": {"tabSize": 2, "insertSpaces": true}}),
        ),
    ];
    let mut smoke_results = Vec::new();
    for (method, params) in smoke {
        let r = s.request_raw(method, params).wait(Duration::from_secs(60));
        let summary = match &r {
            Ok(v) if v.is_array() => format!("ok ({} entries)", v.as_array().unwrap().len()),
            Ok(v) => format!("ok ({})", if v.is_null() { "null" } else { "object" }),
            Err(e) => format!("error: {e}"),
        };
        eprintln!("{method}: {summary}");
        assert!(r.is_ok(), "{method}: {summary}");
        smoke_results.push((method, summary));
    }

    // ---- kill Expert mid-request: clean error, restart, reopened dirty buffer -------------
    let dirty_again = format!("{header}{account_text}");
    s.change(&account, 6, vec![TextChange::insert(0, header)]);
    let pid = s.server_pid().expect("server running");
    // The killer runs on its own thread (taskkill alone takes ~100 ms on Windows) while this
    // thread keeps requests in flight, so some are guaranteed to be pending when the pipes
    // close. Raw requests are never superseded, so each one must end Ok or with a clean error.
    let inflight = s.definition(&account, 6, call2);
    let killed = std::sync::atomic::AtomicBool::new(false);
    let mut burst = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            kill_server(&sup, pid);
            killed.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let mut after_kill = None;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            burst.push(s.request_raw(
                "textDocument/documentSymbol",
                json!({"textDocument": {"uri": uri}}),
            ));
            std::thread::sleep(Duration::from_millis(2));
            if killed.load(std::sync::atomic::Ordering::SeqCst) {
                let since = *after_kill.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_millis(300) {
                    break;
                }
            }
        }
    });
    let r = inflight.wait(Duration::from_secs(30));
    eprintln!("typed definition at kill: {r:?}");
    assert!(
        matches!(r, Err(LspError::ServerCrashed)) || r.as_ref().is_ok_and(|v| !v.is_empty()),
        "{r:?}"
    );
    let (mut ok, mut crashed, mut not_ready) = (0, 0, 0);
    for p in burst {
        match p.wait(Duration::from_secs(30)) {
            Ok(_) => ok += 1,
            Err(LspError::ServerCrashed) => crashed += 1,
            Err(LspError::NotReady) => not_ready += 1,
            Err(e) => panic!("request around the kill ended with {e:?}"),
        }
    }
    eprintln!(
        "in-flight requests at kill: {crashed} ServerCrashed, {ok} answered before, {not_ready} NotReady after"
    );
    let crash_was_clean = crashed > 0 || matches!(r, Err(LspError::ServerCrashed));
    assert!(crash_was_clean, "no request was in flight at the kill");
    ev.wait("crash", Duration::from_secs(30), |e| match e {
        Event::Status(Status::Crashed { restart_in, .. }) => {
            assert!(restart_in.is_some());
            Some(())
        }
        _ => None,
    });
    ev.wait("restart", Duration::from_secs(30), |e| {
        matches!(e, Event::Status(Status::Starting { attempt: 2 })).then_some(())
    });
    assert!(
        !group_alive(&sup, pid),
        "the crashed server's process group still has processes"
    );
    wait_ready(&mut ev);
    let t_restart = Instant::now();
    // The dirty buffer (version 6) was reopened: the shifted position still resolves.
    let defs4 = poll_definition(&s, &account, 6, call2, LONG);
    assert_eq!(defs4[0].path, ledger);
    let _ = dirty_again;
    let restart_ttw = t_restart.elapsed();
    eprintln!("after restart: definition in {restart_ttw:?}");

    // ---- stop -----------------------------------------------------------------------------
    let pid2 = s.server_pid().unwrap();
    assert!(s.stop_and_wait(Duration::from_secs(15)));
    assert!(!group_alive(&sup, pid2), "processes left after stop");
    ev.drain();

    // ---- second session on the same (now built) project: warm ttw.s3 ----------------------
    let (mut s2, mut ev2, t1) = start(&sup, &root);
    wait_ready(&mut ev2);
    s2.open(&account, 1, account_text.clone());
    poll_definition(&s2, &account, 1, call, LONG);
    let warm = ev2.wait("SemanticReady", Duration::from_secs(5), |e| match e {
        Event::SemanticReady { since_spawn } => Some(*since_spawn),
        _ => None,
    });
    let warm_wall = t1.elapsed();
    assert!(s2.stop_and_wait(Duration::from_secs(15)));
    eprintln!("warm session: ttw.s3 toolchain time {warm:?} (wall {warm_wall:?})");

    let report = json!({
        "cell": cell,
        "expert": caps.server_version,
        "position_encoding": caps.position_encoding.as_str(),
        "capabilities": rows.iter().map(|(f, s)| json!([f, s])).collect::<Vec<_>>(),
        "ready_ms": t_ready.as_millis() as u64,
        "ttw_s3_first_ms": ttw_s3.as_millis() as u64,
        "ttw_s3_warm_ms": warm.as_millis() as u64,
        "diag_after_save_ms": s2f_diag.as_millis() as u64,
        "restart_to_definition_ms": restart_ttw.as_millis() as u64,
        "kill_mid_request_clean_error": crash_was_clean,
        "rss_mib_after_first_definition": rss,
        "smoke": smoke_results.iter().map(|(m, r)| json!([m, r])).collect::<Vec<_>>(),
    });
    eprintln!("REPORT {report}");
    if let Some(p) = std::env::var_os("IRIDIS_EXPERT_REPORT") {
        std::fs::write(p, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Expert under a non-UTF-8 locale (A-13 finding 5, ADR 0240). With `LC_ALL=C` the project's
/// `elixir` printed a latin1 file-name warning that Expert 0.2.6 cannot parse, so it never
/// found the runtime and never answered. The session gives the child a UTF-8 locale and
/// `ELIXIR_ERL_OPTIONS=+fnu`; Expert must reach Ready and answer definition.
#[test]
fn non_utf8_locale() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let root = fixture_copy("locale");
    let account = root.join("lib/sample_bank/account.ex");
    let text = std::fs::read_to_string(&account).unwrap();
    let token = ide_mix::TrustStore::in_memory().trust(&root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    let mut tc = ide_mix::resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    // The user's environment: the C locale everywhere, no ELIXIR_ERL_OPTIONS.
    for (k, v) in [("LC_ALL", "C"), ("LC_CTYPE", "C"), ("LANG", "C")] {
        tc.env.push((k.into(), v.into()));
    }
    let expert = ProvisionOptions {
        cache_root: Some(expert_cache()),
        consent: DownloadConsent::Given,
        ..ProvisionOptions::default()
    };
    let t0 = Instant::now();
    let (mut s, rx) = Session::start(&sup, SessionConfig::new(&root, tc, expert)).unwrap();
    let mut ev = Events {
        rx,
        seen: Vec::new(),
    };
    wait_ready(&mut ev);
    s.open(&account, 1, text.clone());
    let call = find(&text, "Ledger.record(", 0, "Ledger.".len() as u32);
    let defs = poll_definition(&s, &account, 1, call, LONG);
    assert!(defs[0].path.ends_with("ledger.ex"), "{defs:?}");
    eprintln!(
        "LC_ALL=C: definition answered {:?} after start",
        t0.elapsed()
    );
    ev.drain();
    assert!(
        !ev.seen
            .iter()
            .any(|l| l.contains("native name encoding of latin1")),
        "the latin1 warning reached Expert"
    );
    assert!(s.stop_and_wait(Duration::from_secs(10)));
    let _ = std::fs::remove_dir_all(&root);
}

/// C-03 research (ADR 0423): what Expert reports for definitions that macros generate.
/// Adds a module made by a macro and functions made by `unquote` in a `for` to the fixture
/// copy, waits until Expert answers, then asks `textDocument/documentSymbol` and
/// `workspace/symbol` for them and for the fixture's own `use`/`defconst` functions
/// (`SampleBank.InterestScheduler.default_currency/0`, `max_rate_bps/0`). Records what it
/// saw (`IRIDIS_EXPERT_SYMBOLS_REPORT=<file>` writes the raw answers as JSON); asserts only
/// that both requests are answered, so a later Expert that reports more is noticed in the
/// report, not as a failure.
#[test]
fn macro_generated_symbols() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let root = fixture_copy("macrosyms");
    let lib = root.join("lib/sample_bank");
    std::fs::write(
        lib.join("generated.ex"),
        "defmodule SampleBank.Generated do\n  @moduledoc false\n  defmacro defmodule_named(name) do\n    quote do\n      defmodule unquote(name) do\n        def generated?, do: true\n      end\n    end\n  end\nend\n",
    )
    .unwrap();
    let user = lib.join("generated_user.ex");
    let user_text = "defmodule SampleBank.GeneratedUser do\n  require SampleBank.Generated\n  SampleBank.Generated.defmodule_named(SampleBank.MacroMade)\n\n  for name <- [:alpha, :beta] do\n    def unquote(name)(), do: unquote(name)\n  end\n\n  def plain, do: SampleBank.MacroMade.generated?()\nend\n";
    std::fs::write(&user, user_text).unwrap();
    let sched = lib.join("interest_scheduler.ex");
    let sched_text = std::fs::read_to_string(&sched).unwrap();
    let account = lib.join("account.ex");
    let account_text = std::fs::read_to_string(&account).unwrap();

    // `minQueryLength: 0` (Expert's `workspaceSymbols` setting, default 2) makes an empty
    // query list every definition in Expert's search store.
    let (mut s, mut ev, t0) = start_with(
        &sup,
        &root,
        Some(json!({ "workspaceSymbols": { "minQueryLength": 0 } })),
    );
    let caps = wait_ready(&mut ev);
    eprintln!("ready: {:?} {:?}", caps.server_name, caps.server_version);
    s.open(&account, 1, account_text.clone());
    let call = find(&account_text, "Ledger.record(", 0, "Ledger.".len() as u32);
    poll_definition(&s, &account, 1, call, LONG);
    eprintln!("engine answered after {:?}", t0.elapsed());
    s.open(&sched, 1, sched_text);
    s.open(&user, 1, user_text.to_owned());

    // The workspace index fills after the build: wait until it knows a fixture module.
    let ws = |q: &str| {
        s.request_raw("workspace/symbol", json!({ "query": q }))
            .wait(Duration::from_secs(60))
    };
    let deadline = Instant::now() + LONG;
    loop {
        match ws("SampleBank.Ledger") {
            Ok(v) if v.as_array().is_some_and(|a| !a.is_empty()) => break,
            Ok(_) | Err(LspError::NotReady) => {}
            Err(e) => panic!("workspace/symbol: {e}"),
        }
        assert!(Instant::now() < deadline, "workspace/symbol never answered");
        std::thread::sleep(Duration::from_millis(500));
    }
    // Let the indexer settle a little more (it indexes files in batches).
    std::thread::sleep(Duration::from_secs(5));

    let mut report = serde_json::Map::new();
    for path in [&sched, &user] {
        let uri = ide_lsp::uri::path_to_uri(path);
        let r = s
            .request_raw(
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": uri } }),
            )
            .wait(Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("documentSymbol {path:?}: {e}"));
        let key = format!(
            "documentSymbol {}",
            path.file_name().unwrap().to_string_lossy()
        );
        eprintln!("{key}: {r}");
        report.insert(key, r);
    }
    let t_all = Instant::now();
    let all = ws("").unwrap();
    let all_ms = t_all.elapsed().as_secs_f64() * 1000.0;
    let all_n = all.as_array().map_or(0, Vec::len);
    let all_bytes = all.to_string().len();
    let deps = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            e["location"]["uri"]
                .as_str()
                .is_some_and(|u| u.contains("/deps/"))
        })
        .count();
    eprintln!(
        "workspace/symbol \"\" (all): {all_n} entries, {deps} under deps/, {all_bytes} bytes JSON, {all_ms:.1} ms"
    );
    let mut generated: Vec<String> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            let n = e["name"].as_str().unwrap_or("");
            [
                "alpha",
                "beta",
                "max_rate_bps",
                "default_currency",
                "MacroMade",
                "__struct__",
            ]
            .iter()
            .any(|g| n.contains(g))
        })
        .map(|e| {
            format!(
                "{} kind {} line {}",
                e["name"].as_str().unwrap_or("?"),
                e["kind"],
                e["location"]["range"]["start"]["line"]
            )
        })
        .collect();
    generated.sort();
    eprintln!("macro-made in the full list: {generated:#?}");
    for q in [
        "MacroMade",
        "generated?",
        "alpha",
        "max_rate_bps",
        "default_currency",
        "InterestScheduler",
        "__struct__",
        "SampleBank.InterestScheduler.",
        "SampleBank.GeneratedUser.",
        "SampleBank.",
        "SampleBank",
        "a",
    ] {
        let r = ws(q).unwrap_or_else(|e| panic!("workspace/symbol {q:?}: {e}"));
        let n = r.as_array().map_or(0, Vec::len);
        let names: Vec<String> = r
            .as_array()
            .into_iter()
            .flatten()
            .take(40)
            .map(|e| {
                let loc = &e["location"];
                format!(
                    "{} (kind {}, {}:{})",
                    e["name"].as_str().unwrap_or("?"),
                    e["kind"],
                    loc["uri"]
                        .as_str()
                        .unwrap_or("")
                        .rsplit('/')
                        .next()
                        .unwrap_or(""),
                    loc["range"]["start"]["line"]
                )
            })
            .collect();
        eprintln!("workspace/symbol {q:?}: {n} entries {names:?}");
        report.insert(format!("workspace/symbol {q:?}"), r);
    }
    if let Some(out) = std::env::var_os("IRIDIS_EXPERT_SYMBOLS_REPORT") {
        std::fs::write(
            out,
            serde_json::to_string_pretty(&serde_json::Value::Object(report)).unwrap(),
        )
        .unwrap();
    }
    assert!(s.stop_and_wait(Duration::from_secs(30)));
    let _ = std::fs::remove_dir_all(&root);
}

/// O-02 (ADR 0860): Expert's quick fixes come back from `textDocument/codeAction` with the
/// diagnostics as context, with edits, so Ctrl+. can show them next to Iridis's.
#[test]
fn expert_quick_fixes() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let root = fixture_copy("o02-actions");
    let file = root.join("lib/sample_bank/o02_actions.ex");
    let text = "defmodule SampleBank.O02Actions do\n  def total(amount) do\n    discount = 5\n    amount\n  end\nend\n";
    std::fs::write(&file, text).unwrap();
    let (mut s, mut ev, _) = start(&sup, &root);
    wait_ready(&mut ev);
    s.open(&file, 1, text);
    s.save(&file);
    let d = ev.wait(
        "unused variable warning",
        Duration::from_secs(180),
        |e| match e {
            Event::Diagnostics(d) if d.path == file => d
                .diagnostics
                .iter()
                .find(|x| x.message.contains("discount"))
                .cloned(),
            _ => None,
        },
    );
    eprintln!("diagnostic: {:?} at {:?}", d.message, d.range);
    let range = TextRange {
        start: d.range.start,
        end: d.range.end,
    };
    // Expert may need a moment after the diagnostic; poll briefly.
    let deadline = Instant::now() + Duration::from_secs(60);
    let acts = loop {
        let acts = s.code_actions(&file, 1, range).wait(LONG).unwrap();
        if acts.iter().any(|a| a.is_quickfix()) || Instant::now() > deadline {
            break acts;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    for a in &acts {
        eprintln!("action: {:?} {:?} edits={:?}", a.title, a.kind, a.edits);
    }
    let fix = acts
        .iter()
        .find(|a| {
            a.is_quickfix()
                && a.edits
                    .iter()
                    .any(|f| f.edits.iter().any(|e| e.new_text.contains("_discount")))
        })
        .unwrap_or_else(|| panic!("no underscore quick fix in {acts:?}"));
    assert_eq!(fix.edits[0].path, file);
    let _ = s.stop_and_wait(Duration::from_secs(10));
}

/// Writes `files` (relative path, text) under `dir`.
fn write_tree(dir: &Path, files: &[(&str, &str)]) {
    for (rel, text) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// A project whose `mix.exs` is ahead of its `mix.lock`: one git dependency (a bare repo in
/// the test's temp folder, so `deps.get` needs no network) that the lock does not have.
fn project_ahead_of_its_lock(tag: &str, sup: &Supervisor) -> PathBuf {
    let base = std::env::var_os("IRIDIS_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("iridis-expert-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dep = base.join("hi_dep");
    write_tree(
        &dep,
        &[
            (
                "mix.exs",
                "defmodule HiDep.MixProject do\n  use Mix.Project\n  def project, do: [app: :hi_dep, version: \"0.1.0\"]\nend\n",
            ),
            (
                "lib/hi_dep.ex",
                "defmodule HiDep do\n  def hi, do: :hi\nend\n",
            ),
        ],
    );
    let git = |args: &[&str]| {
        let mut argv = vec![
            "git",
            "-C",
            dep.to_str().unwrap(),
            "-c",
            "user.name=t",
            "-c",
        ];
        argv.extend(["user.email=t@example.invalid", "-c", "commit.gpgsign=false"]);
        argv.extend(args);
        assert!(run(sup, &argv), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "dep"]);
    let bare = base.join("hi_dep.git");
    assert!(run(
        sup,
        &[
            "git",
            "clone",
            "-q",
            "--bare",
            dep.to_str().unwrap(),
            bare.to_str().unwrap()
        ]
    ));
    let root = base.join("app");
    let mix_exs = format!(
        "defmodule HiApp.MixProject do\n  use Mix.Project\n\n  def project do\n    [app: :hi_app, version: \"0.1.0\", deps: [{{:hi_dep, git: {:?}}}]]\n  end\nend\n",
        bare.to_string_lossy().replace('\\', "/")
    );
    write_tree(
        &root,
        &[
            ("mix.exs", &mix_exs),
            ("mix.lock", "%{\n}\n"),
            (
                "lib/hi_app.ex",
                "defmodule HiApp do\n  def hi, do: HiDep.hi()\nend\n",
            ),
        ],
    );
    root.canonicalize().unwrap()
}

/// EXP-01 (ADR 1080): Expert 0.2.6 runs `mix deps.get` against the project's own `deps/`
/// and `mix.lock` on each engine start when `hex.pm` resolves (expert-lsp/expert#1066).
/// Iridis starts it with a hosts-file-only resolver, so a project whose `mix.exs` is ahead
/// of its lock keeps its lock byte for byte and gets no `deps/`. Offline: the dependency is
/// a local git repo and `HEX_OFFLINE=1` is set; nothing is fetched from hex.pm either way.
#[test]
fn expert_leaves_deps_and_lock_alone() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let root = project_ahead_of_its_lock("lock", &sup);
    let lock = root.join("mix.lock");
    let before = std::fs::read(&lock).unwrap();
    let (mut s, mut ev, t0) = start(&sup, &root);
    wait_ready(&mut ev);
    // The engine's first build: Expert fetches (0.2.6) before it compiles, inside the
    // "Building" progress.
    ev.wait("the first build to end", LONG, |e| match e {
        Event::Progress(p) if p.done && p.title.starts_with("Building") => Some(()),
        _ => None,
    });
    eprintln!("first build ended {:?} after start", t0.elapsed());
    std::thread::sleep(Duration::from_secs(2));
    ev.drain();
    assert!(s.stop_and_wait(Duration::from_secs(10)));
    let after = std::fs::read(&lock).unwrap();
    let deps = root.join("deps");
    let listing: Vec<_> = std::fs::read_dir(&deps)
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    let log: String = std::fs::read_dir(root.join(".expert"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect();
    let skipped = log.contains("dependencies will not be fetched");
    eprintln!("Expert's log says it skipped fetching: {skipped}");
    assert_eq!(
        String::from_utf8_lossy(&after),
        String::from_utf8_lossy(&before),
        "Expert rewrote mix.lock"
    );
    assert!(listing.is_empty(), "Expert fetched into deps/: {listing:?}");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// EXP-07 (ADR 1081): variables from the user's shell that redirect Erlang or Mix must not
/// reach Expert. An inherited `ERL_ROOTDIR` makes the project's `erl` script exec another
/// OTP's `erlexec` (Expert's engine and every Mix child failed to start), `ERL_LIBS` and
/// `ERL_AFLAGS` apply to Expert's own runtime, `MIX_BUILD_PATH` would point Expert's builds
/// at the user's `_build`. With them all set in the IDE's environment, Expert still answers
/// definition, and nothing is built at `MIX_BUILD_PATH`.
#[test]
fn leaked_environment_does_not_reach_expert() {
    if !enabled() {
        return;
    }
    let sup = Supervisor::new();
    let root = fixture_copy("leak");
    let account = root.join("lib/sample_bank/account.ex");
    let text = std::fs::read_to_string(&account).unwrap();
    let leaked_build = root.join("_build/leaked");
    let vars = [
        ("ERL_ROOTDIR", "/nonexistent/erlang".to_owned()),
        ("ERL_LIBS", "/nonexistent/erl_libs".to_owned()),
        ("ERL_AFLAGS", "-kernel logger_level none".to_owned()),
        ("MIX_OS_DEPS_COMPILE_PARTITION_COUNT", "4".to_owned()),
        (
            "MIX_BUILD_PATH",
            leaked_build.to_string_lossy().into_owned(),
        ),
        ("RELEASE_ROOT", "/nonexistent/release".to_owned()),
    ];
    for (k, v) in &vars {
        // SAFETY: the gated suite runs with --test-threads=1, and the variables are removed
        // again before the test returns; nothing else reads the environment meanwhile.
        unsafe { std::env::set_var(k, v) };
    }
    let result = std::panic::catch_unwind(|| {
        let (mut s, mut ev, t0) = start(&sup, &root);
        wait_ready(&mut ev);
        s.open(&account, 1, text.clone());
        let call = find(&text, "Ledger.record(", 0, "Ledger.".len() as u32);
        let defs = poll_definition(&s, &account, 1, call, LONG);
        assert!(defs[0].path.ends_with("ledger.ex"), "{defs:?}");
        eprintln!(
            "leaked environment: definition {:?} after start",
            t0.elapsed()
        );
        assert!(s.stop_and_wait(Duration::from_secs(10)));
    });
    for (k, _) in &vars {
        // SAFETY: as above.
        unsafe { std::env::remove_var(k) };
    }
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
    assert!(!leaked_build.exists(), "Expert built into MIX_BUILD_PATH");
    let _ = std::fs::remove_dir_all(&root);
}

/// Expert's log lines that say its engine was not built (ADR 1232): the build script
/// failed, or Expert gave up on its dependencies.
fn engine_failure_in(log: &str) -> Option<&str> {
    log.lines().find(|l| {
        l.contains("Engine build script exited")
            || l.contains("Engine build failed for")
            || l.contains("Build failed due to dependency errors")
            || l.contains("Failed to start project node")
    })
}

/// One round of [`two_experts_build_one_engine_cache_in_turn`]: the projects start
/// `stagger` apart on the fresh cache folder in `XDG_CACHE_HOME`. The failures, if any.
fn race_round(sup: &Supervisor, roots: &[PathBuf], stagger: Duration) -> Vec<String> {
    let t0 = Instant::now();
    let mut started = Vec::new();
    for (i, r) in roots.iter().enumerate() {
        if i > 0 {
            std::thread::sleep(stagger);
        }
        started.push(start(sup, r));
    }
    let mut failures = Vec::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = started
            .iter_mut()
            .zip(roots)
            .map(|((s, ev, _), root)| {
                scope.spawn(move || {
                    wait_ready(ev);
                    let account = root.join("lib/sample_bank/account.ex");
                    let text = std::fs::read_to_string(&account).unwrap();
                    s.open(&account, 1, text.clone());
                    let call = find(&text, "Ledger.record(", 0, "Ledger.".len() as u32);
                    let defs = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        poll_definition(s, &account, 1, call, Duration::from_secs(180))
                    }));
                    ev.drain();
                    let reported = ev.seen.iter().any(|l| l.starts_with("EngineFailed"));
                    let engine: Vec<String> = ev
                        .seen
                        .iter()
                        .filter(|l| {
                            l.contains("Preparing engine")
                                || l.contains("Engine build")
                                || l.contains("engine lock")
                                || l.starts_with("EngineWaiting")
                                || (defs.is_err() && !l.contains("before engine"))
                        })
                        .cloned()
                        .collect();
                    (defs.is_ok(), t0.elapsed(), engine, reported)
                })
            })
            .collect();
        for (h, root) in handles.into_iter().zip(roots) {
            let (answered, at, engine, reported) = h.join().unwrap();
            let log: String = std::fs::read_dir(root.join(".expert"))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .collect();
            let failed = engine_failure_in(&log).map(str::to_owned);
            let name = root.file_name().unwrap().to_string_lossy().into_owned();
            if failed.is_some() {
                for l in log.lines().filter(|l| l.contains("[error]")).take(20) {
                    eprintln!(
                        "    expert log: {}",
                        l.chars().take(400).collect::<String>()
                    );
                }
            }
            eprintln!(
                "  {name}: definition {answered} at {at:.1?}; engine failure: {failed:?}; \
                 reported to the client: {reported}"
            );
            for l in &engine {
                eprintln!("    {}", l.chars().take(400).collect::<String>());
            }
            if !answered || failed.is_some() {
                failures.push(format!(
                    "{name}: answered {answered}, log: {failed:?}, reported: {reported}"
                ));
            }
            // A failed engine must never be left looking ready (ADR 1232).
            if failed.is_some() && !reported {
                failures.push(format!(
                    "{name}: the engine failed and the session did not say so"
                ));
            }
        }
    });
    for (s, _, _) in &mut started {
        assert!(s.stop_and_wait(Duration::from_secs(10)));
    }
    failures
}

/// Hardening V (ADR 1232; batch P's finding): two Experts building their engine in one
/// cache folder at once raced, and one build failed ("could not read file stats
/// …/consolidated/Elixir.Enumerable.beam"). Each round starts two projects on a fresh
/// cache folder (`XDG_CACHE_HOME`, so Linux only: Expert takes the folder from
/// `filename:basedir(user_cache, "expert")`), the second 0, 4, 8… s after the first
/// (`IRIDIS_EXPERT_RACE_ROUNDS`, default 4). Both must answer definition, and neither log
/// may report a failed engine build. `IRIDIS_EXPERT_RACE_UNLOCKED=1` starts them main's
/// way, without Iridis's engine lock.
#[test]
fn two_experts_build_one_engine_cache_in_turn() {
    if !enabled() || !cfg!(target_os = "linux") {
        return;
    }
    let rounds: u64 = std::env::var("IRIDIS_EXPERT_RACE_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let base = std::env::var_os("IRIDIS_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let old = std::env::var_os("XDG_CACHE_HOME");
    let sup = Supervisor::new();
    let mut failures = Vec::new();
    for round in 0..rounds {
        let cache = base.join(format!("iridis-expert-xdg-{}-{round}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).unwrap();
        // SAFETY: the gated suite runs with --test-threads=1; restored below.
        unsafe { std::env::set_var("XDG_CACHE_HOME", &cache) };
        let roots = [fixture_copy("race-a"), fixture_copy("race-b")];
        let stagger = Duration::from_secs(4 * round);
        eprintln!("round {round}: the second Expert {stagger:?} after the first");
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            race_round(&sup, &roots, stagger)
        }));
        for r in &roots {
            let _ = std::fs::remove_dir_all(r);
        }
        let _ = std::fs::remove_dir_all(&cache);
        match r {
            Ok(f) => failures.extend(f.into_iter().map(|f| format!("round {round}: {f}"))),
            Err(e) => failures.push(format!("round {round} panicked: {e:?}")),
        }
    }
    // SAFETY: as above.
    unsafe {
        match old {
            Some(v) => std::env::set_var("XDG_CACHE_HOME", v),
            None => std::env::remove_var("XDG_CACHE_HOME"),
        }
    }
    assert!(failures.is_empty(), "engine builds raced: {failures:#?}");
}
