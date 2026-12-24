//! C-22 against the real tools: Credo 1.7.19 and Dialyxir 1.4.9 on `tests/data/lint_demo`
//! (one Credo issue, one Dialyzer warning) through the C-05 job queue, as the IDE runs them.
//!
//! - Credo finds the `IO.inspect` at `lib/lint_demo.ex:14:8`; its disable comment (the
//!   fix) silences it; removing the call and checking the saved file clears it.
//! - Dialyzer finds the wrong `@spec` at `lib/lint_demo/prices.ex:11`, with PLT progress
//!   the first time and "PLT is up to date" after.
//! - An untrusted project runs nothing; a cancelled run stops.
//! - Two projects' first runs, started together on one fresh core PLT folder, build the
//!   shared PLTs once: the second waits for [`PltLock`] (ADR 1163).
//!
//! No network: dependencies come from the local Hex cache (`HEX_OFFLINE=1`, the fixture's
//! `mix.lock`). The project copy (with its `_build`, `deps` and PLTs) is kept per
//! toolchain under `$IRIDIS_C22_DIR` (default: the target's tmp dir), so only the first
//! run builds PLTs (minutes). Ignored by default; needs Elixir 1.18+ on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test lint -- --ignored --nocapture --test-threads=1
//! ```

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::jobs::{JobHandle, JobKind, JobQueue, JobRequest, Outcome, PriorityPolicy, Stream};
use ide_mix::lint::credo::Category;
use ide_mix::lint::dialyzer::{Phase, PltLock, PltPart, Progress};
use ide_mix::lint::disable::CommentStyle;
use ide_mix::lint::{
    IssueKind, Linters, Scope, Tool, credo, credo_request, dialyzer, dialyzer_request, resolve,
};
use ide_mix::project::files;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve as resolve_tc};
use ide_mix::{ToolKind, Toolchain, TrustStore, TrustedProject};
use ide_proc::Supervisor;

const T: Duration = Duration::from_secs(900);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
    }
    on
}

fn fixture_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/lint_demo")
}

fn copy_sources(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if matches!(name.to_str(), Some("_build" | "deps" | "priv")) {
            continue;
        }
        let dst = to.join(&name);
        if e.file_type().unwrap().is_dir() {
            copy_sources(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

struct Env {
    sup: Supervisor,
    _store: TrustStore,
    token: TrustedProject,
    tc: Toolchain,
    queue: JobQueue,
    root: PathBuf,
    linters: Linters,
}

/// The project copy for this toolchain, sources reset, dependencies fetched offline.
fn env(tag: &str) -> Env {
    let sup = Supervisor::new();
    let mut probe = Request::new(None, ide_mix::toolchain::Trust::NoProject);
    probe.method = MethodConfig::Inherited;
    probe.login_shell = LoginShell::Never;
    let any = resolve_tc(&sup, &probe);
    assert!(any.is_usable(), "{}", any.diagnostic_text());
    let cell = format!(
        "elixir-{}-otp-{}",
        any.versions.elixir.as_ref().unwrap(),
        any.versions.otp.as_ref().unwrap().full
    );
    let base = std::env::var_os("IRIDIS_C22_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("c22-lint"));
    let root = base.join(&cell).join(tag);
    let src = root.join("lib");
    let _ = std::fs::remove_dir_all(&src);
    copy_sources(&fixture_src(), &root);
    let root = root.canonicalize().unwrap();
    let mut store = TrustStore::in_memory();
    let token = store.trust(&root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve_tc(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    eprintln!("cell {cell}, project {}", root.display());
    let queue = JobQueue::with_policy(sup.clone(), PriorityPolicy::Off);
    let get = queue
        .submit(
            &token,
            &tc,
            JobRequest::new(JobKind::DepsGet, &root).env("HEX_OFFLINE", "1"),
        )
        .unwrap();
    let rec = get.wait(T).unwrap();
    assert!(
        rec.outcome.success(),
        "deps.get (offline): {}",
        text(&get, None)
    );
    let linters = Linters::detect(&files::detect(&root));
    assert!(linters.credo.is_some() && linters.dialyzer.is_some());
    Env {
        sup,
        _store: store,
        token,
        tc,
        queue,
        root,
        linters,
    }
}

fn text(h: &JobHandle, s: Option<Stream>) -> String {
    let o = match s {
        Some(s) => h.stream_output(s, 0),
        None => h.output(0),
    };
    String::from_utf8_lossy(&o.map(|o| o.bytes).unwrap_or_default()).into_owned()
}

fn run_credo(e: &Env, scope: Scope) -> (Vec<ide_mix::lint::Issue>, Duration) {
    let dep = e.linters.credo.as_ref().unwrap();
    let t0 = Instant::now();
    let h = e
        .queue
        .submit(&e.token, &e.tc, credo_request(dep, &scope))
        .unwrap();
    let rec = h.wait(T).unwrap();
    let took = t0.elapsed();
    assert!(rec.outcome.success(), "credo: {}", text(&h, None));
    let out = h.stream_output(Stream::Stdout, 0).unwrap();
    assert!(out.truncated.is_none());
    let mut issues = credo::parse(&out.bytes, &dep.cwd).unwrap();
    resolve(&mut issues, &CommentStyle::default(), |p| {
        std::fs::read_to_string(p).ok()
    });
    (issues, took)
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn credo_reports_the_issue_and_a_fixed_save_clears_it() {
    if !enabled() {
        return;
    }
    let e = env("credo");
    // A cold first run compiles Credo and its dependencies; the rest are warm.
    let (first, cold) = run_credo(&e, Scope::Project);
    let (issues, warm) = run_credo(&e, Scope::Project);
    eprintln!(
        "credo project run: {:.2} s cold, {:.2} s warm",
        cold.as_secs_f64(),
        warm.as_secs_f64()
    );
    assert_eq!(first, issues);
    assert_eq!(issues.len(), 1, "{issues:#?}");
    let i = &issues[0];
    let file = e.root.join("lib").join("lint_demo.ex");
    assert_eq!(i.path, file);
    assert_eq!((i.line, i.column, i.column_end), (14, Some(8), Some(18)));
    assert_eq!(
        i.span,
        Some((7, 17)),
        "`IO.inspect` on `    |> IO.inspect()`"
    );
    let IssueKind::Credo {
        check, category, ..
    } = &i.kind
    else {
        panic!("{i:?}")
    };
    assert_eq!(check, "Credo.Check.Warning.IoInspect");
    assert_eq!(*category, Category::Warning);

    // The disable comment silences it (a saved-files run, as on save).
    let original = std::fs::read_to_string(&file).unwrap();
    let line = original.lines().nth(13).unwrap();
    let fixed = i.fixes[0].apply(line).unwrap();
    std::fs::write(&file, original.replacen(line, &fixed, 1)).unwrap();
    let (after, t) = run_credo(&e, Scope::Files(vec![file.clone()]));
    eprintln!("credo saved-file run: {:.2} s", t.as_secs_f64());
    assert!(after.is_empty(), "disabled: {after:#?}");

    // Removing the call and saving clears it too.
    std::fs::write(&file, original.replacen("    |> IO.inspect()\n", "", 1)).unwrap();
    let (after, _) = run_credo(&e, Scope::Files(vec![file.clone()]));
    assert!(after.is_empty(), "fixed: {after:#?}");
    std::fs::write(&file, &original).unwrap();
    let (back, _) = run_credo(&e, Scope::Files(vec![file]));
    assert_eq!(back.len(), 1);
}

/// Hardening S (ADR 1200): when Iridis dies, a running Credo's output pipes close; Credo
/// then prints its result, the write fails, the error report fails too, and the VM halts
/// with `erl_crash.dump` in the project (`mid-credo`, seen in 6 of 12 runs under load on
/// main). The control run is the command as main ran it: the dump is written. Iridis's tool
/// command writes none.
#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn credo_whose_output_closes_leaves_no_crash_dump() {
    if !enabled() {
        return;
    }
    let e = env("crash-dump");
    let dump = e.root.join("erl_crash.dump");
    let _ = std::fs::remove_file(&dump);
    let run = |spec: ide_proc::CommandSpec| {
        let spec = spec
            .args(["credo", "--format", "json", "--mute-exit-status"])
            .cwd(&e.root)
            .env("MIX_ENV", "dev")
            .env("HEX_OFFLINE", "1");
        let mut p = e.token.spawn(&e.sup, &spec).unwrap();
        // As when Iridis dies: nobody reads the output any more.
        drop(p.take_stdout());
        drop(p.take_stderr());
        p.wait().unwrap();
        let made = dump.exists();
        let _ = std::fs::remove_file(&dump);
        made
    };
    if std::env::var_os("ERL_CRASH_DUMP").is_none()
        && std::env::var_os("ERL_CRASH_DUMP_SECONDS").is_none()
    {
        assert!(
            run(e.tc.command(ToolKind::Mix).unwrap()),
            "control: the plain command should leave erl_crash.dump"
        );
    }
    assert!(
        !run(e.tc.tool_command(ToolKind::Mix).unwrap()),
        "Iridis's tool command left erl_crash.dump in the project"
    );
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn credo_explanations_are_in_the_installed_check_docs() {
    if !enabled() {
        return;
    }
    let e = env("credo");
    run_credo(&e, Scope::Project);
    // The UI reads the "## Explanation" section of the check's @moduledoc (ADR 0835).
    let ebin = e.root.join("_build/dev/lib/credo/ebin");
    let mut p = e
        .token
        .spawn(
            &e.sup,
            &e.tc
                .command(ToolKind::Elixir)
                .unwrap()
                .args([
                    "-e",
                    "{:docs_v1, _, _, _, %{\"en\" => md}, _, _} = \
                     Code.fetch_docs(hd(System.argv())); IO.write(md)",
                ])
                .arg(ebin.join("Elixir.Credo.Check.Warning.IoInspect.beam"))
                .stdout(ide_proc::StdioMode::Piped),
        )
        .unwrap();
    let mut md = String::new();
    std::io::Read::read_to_string(&mut p.take_stdout().unwrap(), &mut md).unwrap();
    let _ = p.wait_timeout(T);
    assert!(md.contains("\n## Explanation\n"), "{md}");
    assert!(md.contains("IO.inspect"), "{md}");
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn dialyzer_reports_the_warning_with_plt_progress() {
    if !enabled() {
        return;
    }
    let e = env("dialyzer");
    let dep = e.linters.dialyzer.as_ref().unwrap();
    let mut runs = Vec::new();
    for n in 0..2 {
        let t0 = Instant::now();
        let h = e
            .queue
            .submit(&e.token, &e.tc, dialyzer_request(dep))
            .unwrap();
        let mut progress = Progress::default();
        let mut seen: Vec<String> = Vec::new();
        let (mut at, mut partial) = (0u64, String::new());
        loop {
            let done = matches!(h.state(), Some(ide_mix::jobs::JobState::Finished(_)));
            if let Some(o) = h.stream_output(Stream::Stdout, at) {
                at = o.next;
                partial.push_str(&String::from_utf8_lossy(&o.bytes));
                while let Some(i) = partial.find('\n') {
                    let line: String = partial.drain(..=i).collect();
                    progress.feed(&line);
                    let t = progress.text();
                    if seen.last() != Some(&t) {
                        eprintln!("  {:>6.1} s  {t}", t0.elapsed().as_secs_f64());
                        seen.push(t);
                    }
                }
            }
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let rec = h.wait(T).unwrap();
        assert!(rec.outcome.success(), "dialyzer: {}", text(&h, None));
        let warnings = dialyzer::parse(&text(&h, Some(Stream::Stderr)), &dep.cwd);
        let took = t0.elapsed();
        eprintln!("dialyzer run {n}: {:.1} s", took.as_secs_f64());
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        let w = &warnings[0];
        assert_eq!(
            w.path,
            e.root.join("lib").join("lint_demo").join("prices.ex")
        );
        assert_eq!(w.line, 11);
        assert_eq!(w.kind.code(), "invalid_contract");
        assert!(w.message.contains("@spec"), "{}", w.message);
        assert!(matches!(progress.phase, Phase::Done { total: 1, .. }));
        runs.push((progress, seen, took));
    }
    // Built (or found built) the first time; cached the second.
    assert!(runs[1].0.plt_up_to_date, "{:?}", runs[1].1);
    assert!(runs[1].0.built.is_empty());
    assert!(
        runs[0].0.plt_up_to_date || runs[0].1.iter().any(|t| t.starts_with("Building PLT")),
        "{:?}",
        runs[0].1
    );
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn untrusted_runs_nothing_and_a_cancelled_run_stops() {
    if !enabled() {
        return;
    }
    let e = env("cancel");
    // Untrusted: a toolchain resolved without a token hands out no command, and a revoked
    // token is refused; nothing is spawned either way.
    let before = e.sup.audit().records().len();
    let untrusted = resolve_tc(&e.sup, &Request::untrusted(&e.root));
    let dep = e.linters.credo.as_ref().unwrap();
    assert!(
        e.queue
            .submit(&e.token, &untrusted, credo_request(dep, &Scope::Project))
            .is_err()
    );
    let mut other = TrustStore::in_memory();
    let revoked = other.trust(&e.root, None).unwrap();
    other.revoke(&e.root).unwrap();
    for tool in [Tool::Credo, Tool::Dialyzer] {
        let dep = e.linters.get(tool).unwrap();
        let req = match tool {
            Tool::Credo => credo_request(dep, &Scope::Project),
            Tool::Dialyzer => dialyzer_request(dep),
        };
        assert!(e.queue.submit(&revoked, &e.tc, req).is_err());
    }
    assert_eq!(e.sup.audit().records().len(), before, "nothing spawned");

    // Cancel: a Dialyzer run stops within the grace period, recorded as cancelled.
    let h = e
        .queue
        .submit(
            &e.token,
            &e.tc,
            dialyzer_request(e.linters.dialyzer.as_ref().unwrap()),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let t0 = Instant::now();
    h.cancel();
    let rec = h.wait(Duration::from_secs(10)).unwrap();
    eprintln!("cancel took {:.2} s", t0.elapsed().as_secs_f64());
    assert!(
        matches!(rec.outcome, Outcome::Cancelled { started: true, .. }),
        "{:?}",
        rec.outcome
    );
    assert!(t0.elapsed() < Duration::from_secs(5));
}

/// ELS-10: the PLT folder (here the project's `priv/plts`, as `mix.exs` sets) cannot be
/// written. The run fails within seconds, not after a full build, and the reason Problems
/// shows is Dialyzer's own, with the way out, not Dialyxir's misleading last line.
#[cfg(unix)]
#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn an_unwritable_plt_folder_fails_fast_with_the_reason() {
    use std::os::unix::fs::PermissionsExt;
    if !enabled() {
        return;
    }
    let e = env("plt-readonly");
    let plts = e.root.join("priv").join("plts");
    let _ = std::fs::remove_dir_all(&plts);
    std::fs::create_dir_all(&plts).unwrap();
    std::fs::set_permissions(&plts, std::fs::Permissions::from_mode(0o555)).unwrap();
    let t0 = Instant::now();
    let h = e
        .queue
        .submit(
            &e.token,
            &e.tc,
            dialyzer_request(e.linters.dialyzer.as_ref().unwrap()),
        )
        .unwrap();
    let rec = h.wait(T).unwrap();
    let took = t0.elapsed();
    std::fs::set_permissions(&plts, std::fs::Permissions::from_mode(0o755)).unwrap();
    eprintln!("failed in {:.1} s", took.as_secs_f64());
    assert!(!rec.outcome.success(), "{}", text(&h, None));
    let why = dialyzer::failure(&text(&h, Some(Stream::Stderr)))
        .unwrap_or_else(|| panic!("no reason in: {}", text(&h, None)));
    assert!(why.contains("is not writable"), "{why}");
    assert!(why.contains("plt_core_path"), "{why}");
    assert!(took < Duration::from_secs(120), "{took:?}");
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn an_interrupted_dependency_build_is_named_and_rebuilt() {
    use ide_mix::deps_build::{BuildState, failed_dependency, inspect, rebuild_request};
    if !enabled() {
        return;
    }
    let e = env("interrupted");
    // The first Run Credo of a project whose dependencies were fetched, not compiled.
    let _ = std::fs::remove_dir_all(e.root.join("_build"));
    let src = e.root.join("deps/erlex/src");
    let parser = src.join("erlex_parser.erl");
    for f in ["erlex_parser.erl", "erlex_lexer.erl"] {
        let _ = std::fs::remove_file(src.join(f));
    }
    let dep = e.linters.credo.as_ref().unwrap();
    let h = e
        .queue
        .submit(&e.token, &e.tc, credo_request(dep, &Scope::Project))
        .unwrap();
    // Stopped as the IDE stops its jobs (SIGTERM, then SIGKILL after the grace period)
    // while yecc writes the parser.
    let deadline = Instant::now() + T;
    while !parser.exists() && Instant::now() < deadline && h.wait(Duration::ZERO).is_none() {
        std::thread::sleep(Duration::from_millis(1));
    }
    h.cancel();
    let rec = h.wait(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(rec.outcome, Outcome::Cancelled { .. }),
        "{:?}",
        rec.outcome
    );
    let state = inspect(&e.root, "erlex");
    eprintln!("after the stop: {state:?}");
    if state == BuildState::Unknown {
        // The stop missed the write this time: leave the half-written parser it leaves
        // when it lands (the first 36 KB of 130 KB, written, never marked finished).
        let t = std::fs::read(&parser).unwrap_or_default();
        std::fs::write(&parser, &t[..t.len().min(36_317)]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&parser)
            .unwrap()
            .set_modified({
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap();
                std::time::UNIX_EPOCH + Duration::new(now.as_secs(), 123_456_789)
            })
            .unwrap();
        let _ = std::fs::remove_file(e.root.join("_build/dev/lib/erlex/.mix/compile.yecc"));
    }
    assert_eq!(
        inspect(&e.root, "erlex"),
        BuildState::Interrupted(vec!["src/erlex_parser.erl".into()])
    );
    // Every later run fails, and says which dependency.
    let h = e
        .queue
        .submit(&e.token, &e.tc, credo_request(dep, &Scope::Project))
        .unwrap();
    let rec = h.wait(T).unwrap();
    let out = text(&h, None);
    assert!(!rec.outcome.success(), "{out}");
    assert_eq!(failed_dependency(&out).as_deref(), Some("erlex"), "{out}");
    // The rebuild repairs it; Credo then runs.
    let h = e
        .queue
        .submit(
            &e.token,
            &e.tc,
            rebuild_request(&e.root, "erlex", &dep.mix_env),
        )
        .unwrap();
    let rec = h.wait(T).unwrap();
    assert!(rec.outcome.success(), "rebuild: {}", text(&h, None));
    assert_eq!(inspect(&e.root, "erlex"), BuildState::Unknown);
    let (issues, _) = run_credo(&e, Scope::Project);
    assert!(
        issues.iter().any(
            |i| matches!(&i.kind, IssueKind::Credo { check, .. } if check.ends_with("IoInspect"))
        ),
        "{issues:?}"
    );
}

/// One Dialyzer run as the IDE makes it (ADR 1163): wait for the shared-PLT lock (unless
/// `locked` is false: main's behaviour), submit, let go once the progress is past the
/// shared PLTs. The progress, its steps on the shared PLTs, and when the run started,
/// let go of the shared PLTs and ended.
fn dialyzer_run_gated(
    e: &Env,
    core: &Path,
    locks: &Path,
    locked: bool,
    t0: Instant,
) -> (Progress, Vec<String>, [Duration; 3]) {
    let mut lock = None;
    if locked {
        loop {
            if let Some(l) = PltLock::try_take(locks).unwrap() {
                lock = Some(l);
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    let started = t0.elapsed();
    let req = dialyzer_request(e.linters.dialyzer.as_ref().unwrap())
        .env("LINT_DEMO_PLT_CORE", core.as_os_str())
        .env("HEX_OFFLINE", "1");
    let h = e.queue.submit(&e.token, &e.tc, req).unwrap();
    let mut progress = Progress::default();
    let mut shared_steps = Vec::new();
    let mut released = None;
    let (mut at, mut partial) = (0u64, String::new());
    loop {
        let done = matches!(h.state(), Some(ide_mix::jobs::JobState::Finished(_)));
        if let Some(o) = h.stream_output(Stream::Stdout, at) {
            at = o.next;
            partial.push_str(&String::from_utf8_lossy(&o.bytes));
            while let Some(i) = partial.find('\n') {
                let line: String = partial.drain(..=i).collect();
                progress.feed(&line);
                let l = line.trim();
                if !progress.shared_plts_done
                    && (l.starts_with("Creating ")
                        || l.starts_with("Copying ")
                        || l.contains(" modules "))
                {
                    shared_steps.push(l.to_owned());
                }
            }
        }
        if progress.shared_plts_done && released.is_none() {
            released = Some(t0.elapsed());
        }
        if progress.shared_plts_done && lock.take().is_some() {
            eprintln!(
                "  {}: past the shared PLTs at {:.1} s",
                e.root.display(),
                t0.elapsed().as_secs_f64()
            );
        }
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(lock);
    let rec = h.wait(T).unwrap();
    assert!(rec.outcome.success(), "dialyzer: {}", text(&h, None));
    let warnings = dialyzer::parse(
        &text(&h, Some(Stream::Stderr)),
        &e.linters.dialyzer.as_ref().unwrap().cwd,
    );
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    let ended = t0.elapsed();
    (
        progress,
        shared_steps,
        [started, released.unwrap_or(ended), ended],
    )
}

/// ADR 1163: two projects whose first runs start together, on one fresh core PLT folder
/// (`plt_core_path`, as `MIX_HOME` is by default). Without the lock both build the Erlang
/// and Elixir PLTs at once, into the same files (main: each core PLT built twice,
/// concurrently). With it the second run waits until the first is on its own PLT, then
/// finds the Erlang PLT built; its steps on the shared PLTs (Dialyxir may still add to the
/// Elixir one) never overlap the first run's. `IRIDIS_PLT_RACE_UNLOCKED=1` runs main's way.
#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn two_first_runs_build_the_shared_plts_once() {
    if !enabled() {
        return;
    }
    let locked = std::env::var_os("IRIDIS_PLT_RACE_UNLOCKED").is_none();
    let a = env("plt-race-a");
    let b = env("plt-race-b");
    for e in [&a, &b] {
        let _ = std::fs::remove_dir_all(e.root.join("priv").join("plts"));
    }
    let core = a.root.parent().unwrap().join("plt-race-core");
    let locks = a.root.parent().unwrap().join("plt-race-locks");
    let _ = std::fs::remove_dir_all(&core);
    std::fs::create_dir_all(&core).unwrap();
    let t0 = Instant::now();
    let (ra, rb) = std::thread::scope(|s| {
        let ja = s.spawn(|| dialyzer_run_gated(&a, &core, &locks, locked, t0));
        let jb = s.spawn(|| dialyzer_run_gated(&b, &core, &locks, locked, t0));
        (ja.join().unwrap(), jb.join().unwrap())
    });
    for (name, (p, steps, [started, released, ended])) in [("a", &ra), ("b", &rb)] {
        eprintln!(
            "run {name}: started {:.1} s, past the shared PLTs {:.1} s, ended {:.1} s, built {:?}",
            started.as_secs_f64(),
            released.as_secs_f64(),
            ended.as_secs_f64(),
            p.built
        );
        for s in steps {
            eprintln!("    {s}");
        }
    }
    let ([a0, a1, _], [b0, b1, _]) = (ra.2, rb.2);
    assert!(
        a1 <= b0 || b1 <= a0,
        "the runs worked on the shared PLTs at the same time: a {a0:?}..{a1:?}, b {b0:?}..{b1:?}"
    );
    let built = |part| {
        [&ra.0, &rb.0]
            .iter()
            .filter(|p| p.built.iter().any(|(b, _)| *b == part))
            .count()
    };
    assert_eq!(built(PltPart::Erlang), 1, "the Erlang PLT built once");
    assert_eq!(built(PltPart::Deps), 2, "each project builds its own");
    let _ = std::fs::remove_dir_all(&core);
}
