//! Hardening M (ADRs 1140, 1141): the test runner tells the truth, against a real
//! Elixir/OTP toolchain on `PATH`. Classes IEX-16, IEX-15, JB-29, IEX-08, ELS-08 and the
//! test routing of ELS-09 (docs/testing/issue-mining/).
//!
//! - A run where nothing ran, a test that halts the VM, a lost finish, a compile error in
//!   `test/support` or a broken `setup_all` is never a pass.
//! - Exotic failures (huge, binary, non-UTF-8 and deeply nested terms, improper lists, a
//!   hand-built stacktrace, an assertion in a `Task`) arrive as failures, with no formatter
//!   error.
//! - Every tree node, every **Rerun test** and **Failed only** select exactly their tests
//!   on odd names (quotes, newlines, Unicode, regex metacharacters, interpolation), doctests,
//!   comprehensions, a shared line, several modules in one file and an umbrella's apps.
//! - After an edit moves a failed test, **Rerun test** runs it at its new line.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 HEX_OFFLINE=1 cargo test --release -p ide-exunit --test truth -- --ignored --nocapture --test-threads=1
//! ```

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_exunit::{
    AppEntry, Catalog, Discoverer, ExUnitRunner, FormatterCache, NodeId, NodeKind, Outcome,
    RunEvent, RunOptions, RunReason, RunRequest, Status, Target, TestRun,
};
use ide_mix::Toolchain;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_proc::Supervisor;

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1")
        || std::env::var("IRIDIS_CELL").is_ok_and(|v| !v.is_empty());
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 (or IRIDIS_CELL) with Elixir on PATH");
    }
    on
}

fn scratch() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

struct Env {
    tc: Toolchain,
    runner: ExUnitRunner,
}

fn env() -> Env {
    let sup = Supervisor::new();
    std::fs::create_dir_all(scratch()).unwrap();
    let token = ide_mix::TrustStore::in_memory()
        .trust(scratch(), None)
        .expect("trust the scratch directory");
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    let runner = ExUnitRunner::new(
        sup,
        FormatterCache::new(scratch().join("exunit-formatter-cache")),
    );
    Env { tc, runner }
}

/// A fresh project directory `truth-<tag>-<pid>/<name>` with `files` (path, text).
fn project(tag: &str, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = scratch()
        .join(format!("truth-{tag}-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (p, text) in files {
        let p = root.join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn mix_exs(app: &str, extra: &str) -> String {
    let module: String = app
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| {
                f.to_uppercase().collect::<String>() + c.as_str()
            })
        })
        .collect();
    format!(
        "defmodule {module}.MixProject do\n  use Mix.Project\n  def project, do: [app: :{app}, version: \"0.1.0\", deps: []{extra}]\nend\n"
    )
}

struct Ran {
    outcome: Outcome,
    model: TestRun,
    console: String,
}

/// Runs `request`, folding events into `cat` when given.
fn run(e: &Env, cat: Option<&mut Catalog>, request: RunRequest) -> Ran {
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut cat = cat;
    let seq = cat
        .as_deref_mut()
        .map(|c| c.begin_run(id, &request, RunReason::User));
    let mut r = e
        .runner
        .start(&e.tc, request, &RunOptions::default())
        .expect("start");
    let mut console = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(180);
    let outcome = loop {
        assert!(Instant::now() < deadline, "run did not end");
        let Some(ev) = r.next_event(Duration::from_secs(5)) else {
            continue;
        };
        match ev {
            RunEvent::Test { event, .. } => {
                if let (Some(c), Some(s)) = (cat.as_deref_mut(), seq) {
                    c.apply(s, r.model(), &event);
                }
            }
            RunEvent::Output { bytes, .. } => console.extend_from_slice(&bytes),
            RunEvent::Lost(_) => {}
            RunEvent::Finished(o) => break o,
        }
    };
    let model = r.model().clone();
    if let (Some(c), Some(s)) = (cat, seq) {
        c.finish_run(s, &model);
    }
    Ran {
        outcome,
        model,
        console: String::from_utf8_lossy(&console).into_owned(),
    }
}

type TestSet = BTreeSet<(String, String)>;

/// `(module, name)` of the tests the run selected: those that ran (not excluded, not
/// announced-only).
fn selected(model: &TestRun) -> TestSet {
    model
        .tests()
        .iter()
        .filter(|t| !matches!(t.status, Status::Excluded(_) | Status::NotRun))
        .map(|t| (t.key.module.clone(), t.key.name.clone()))
        .collect()
}

fn tests_under(c: &Catalog, n: NodeId) -> TestSet {
    let mut out = BTreeSet::new();
    let mut stack = vec![n];
    while let Some(id) = stack.pop() {
        let node = c.node(id);
        if node.is_test() && node.alive && node.kind != NodeKind::Generated {
            out.insert((c.str(node.module).to_owned(), c.str(node.name).to_owned()));
        }
        stack.extend(c.children(id));
        stack.extend(
            c.nodes()
                .iter()
                .enumerate()
                .filter(|(_, m)| m.generator == Some(id))
                .map(|(j, _)| NodeId(j as u32)),
        );
    }
    out
}

fn single_app(root: &Path, name: &str) -> Catalog {
    Catalog::new(
        root,
        false,
        vec![AppEntry {
            name: name.into(),
            dir: root.to_owned(),
            test_dirs: vec![root.join("test")],
        }],
    )
}

fn status_of<'a>(m: &'a TestRun, module: &str, name: &str) -> &'a Status {
    &m.tests()
        .iter()
        .find(|t| t.key.module == module && t.key.name == name)
        .unwrap_or_else(|| panic!("no test {module} {name}"))
        .status
}

// ---- IEX-16, IEX-15 --------------------------------------------------------------------

const EXOTIC: &str = r#"defmodule Truth.ExoticTest do
  use ExUnit.Case, async: true

  defmodule Conn do
    defstruct [:method, :path, :assigns, :private, secret_key_base: "s3cret"]
  end

  defp nested(0), do: :leaf
  defp nested(n), do: %{level: n, list: [nested(n - 1)], tuple: {n, nested(n - 1)}}

  test "a huge binary" do
    assert :binary.copy("a", 1_000_000) == :binary.copy("b", 1_000_000)
  end

  test "a non-UTF-8 binary" do
    assert <<255, 254, 0, 1>> == "text"
  end

  test "a deeply nested term" do
    assert nested(12) == nested(11)
  end

  test "an improper list" do
    assert [1, 2 | 3] == [1, 2, 3]
  end

  test "a conn-like struct" do
    assert %Conn{method: "GET", path: "/", assigns: %{user: %{id: 1}}} == %Conn{method: "POST"}
  end

  test "an assertion inside a task" do
    Task.async(fn -> assert 1 == 2 end) |> Task.await()
  end

  test "a hand-built stacktrace" do
    # A binary file, as some libraries build them (the VM keeps what it is given).
    reraise RuntimeError.exception("rebuilt"), [
      {Truth.Exotic, :run, 0, [file: "lib/truth/exotic.ex", line: 4]},
      {Truth.Exotic, :odd, 1, []}
    ]
  end

  test "an exit of the test process" do
    Process.exit(self(), :kill)
  end

  test "a throw of a nested term" do
    throw(nested(14))
  end
end
"#;

/// IEX-16 and IEX-15: nothing ran, a halted VM, exotic failures, a broken `setup_all`,
/// a broken `CaseTemplate` and a compile error in `test/support`: never a pass, every
/// failure shown, no finish lost.
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn nothing_ran_halts_exotic_failures_and_broken_setup_are_never_a_pass() {
    if !enabled() {
        return;
    }
    let e = env();
    let template = "defmodule Truth.Case do\n  use ExUnit.CaseTemplate\n\n  setup tags do\n    if tags[:boom], do: raise(\"setup from the template\")\n    :ok\n  end\nend\n";
    let root = project(
        "never",
        "truth",
        &[
            (
                "mix.exs",
                &mix_exs(
                    "truth",
                    ", elixirc_paths: if(Mix.env() == :test, do: [\"lib\", \"test/support\"], else: [\"lib\"])",
                ),
            ),
            (
                "lib/truth.ex",
                "defmodule Truth do\n  def one, do: 1\nend\n",
            ),
            ("test/support/case.ex", template),
            ("test/test_helper.exs", "ExUnit.start()\n"),
            (
                "test/plain_test.exs",
                "defmodule Truth.PlainTest do\n  use ExUnit.Case\n\n  test \"one\" do\n    assert Truth.one() == 1\n  end\nend\n",
            ),
            ("test/exotic_test.exs", EXOTIC),
            (
                "test/setup_test.exs",
                "defmodule Truth.SetupAllTest do\n  use ExUnit.Case\n\n  setup_all do\n    raise \"setup_all broke\"\n  end\n\n  test \"never runs\", do: :ok\nend\n\ndefmodule Truth.TemplateTest do\n  use Truth.Case\n\n  @tag :boom\n  test \"template setup raises\", do: :ok\n\n  test \"template fine\", do: :ok\nend\n",
            ),
            (
                "test/halt_test.exs",
                "defmodule Truth.HaltTest do\n  use ExUnit.Case\n\n  @tag :halt\n  test \"halts the VM with status 0\" do\n    System.halt(0)\n  end\nend\n",
            ),
        ],
    );

    // A location before the first test (an edit moved it): every test excluded, exit 0.
    let r = run(
        &e,
        None,
        RunRequest::new(&root, ["test/plain_test.exs:1", "--seed", "0"]),
    );
    let c = r.model.counts();
    println!("stale location: {:?} {c:?}", r.outcome);
    assert_eq!((c.passed, c.excluded), (0, 1), "{}", r.console);
    assert_eq!(r.outcome, Outcome::NothingRan, "{}", r.console);

    // A test that halts the VM with status 0: the suite never finishes.
    let r = run(
        &e,
        None,
        RunRequest::new(&root, ["test/halt_test.exs", "--seed", "0"]),
    );
    println!("halt: {:?} {:?}", r.outcome, r.model.counts());
    assert_eq!(r.outcome, Outcome::Interrupted, "{}", r.console);

    // Exotic failures: every one a failure with its details, no formatter error.
    let t0 = Instant::now();
    let r = run(
        &e,
        None,
        RunRequest::new(&root, ["test/exotic_test.exs", "--seed", "0"]),
    );
    println!(
        "exotic: {:?} {:?} in {:?}",
        r.outcome,
        r.model.counts(),
        t0.elapsed()
    );
    assert!(
        r.model.formatter_errors.is_empty(),
        "{:?}",
        r.model.formatter_errors
    );
    assert_eq!(r.model.lost_events, 0);
    assert_eq!(r.outcome, Outcome::Failed);
    let exotic: Vec<_> = r.model.tests().iter().collect();
    assert_eq!(exotic.len(), 9);
    for t in exotic {
        assert_eq!(t.status, Status::Failed, "{}: {:?}", t.key.name, t.status);
        let f = t.failures();
        assert!(!f.is_empty(), "{}: no failure", t.key.name);
        let shown = f[0].message.is_some() || f[0].assertion.is_some();
        assert!(shown, "{}: nothing to show: {:?}", t.key.name, f[0]);
        println!(
            "  {:<32} kind {:<6} truncated {:?}",
            t.key.name,
            f[0].kind,
            t.result.as_ref().map(|r| r.truncated.clone())
        );
    }
    let rebuilt = r
        .model
        .tests()
        .iter()
        .find(|t| t.key.name == "test a hand-built stacktrace")
        .unwrap();
    let frames = &rebuilt.failures()[0].stacktrace;
    assert_eq!(
        frames[0].file.as_deref(),
        Some("lib/truth/exotic.ex"),
        "{frames:?}"
    );
    assert_eq!(frames[0].line, Some(4));

    // setup_all and a CaseTemplate's setup.
    let r = run(
        &e,
        None,
        RunRequest::new(&root, ["test/setup_test.exs", "--seed", "0"]),
    );
    println!("setup: {:?} {:?}", r.outcome, r.model.counts());
    assert_eq!(r.outcome, Outcome::Failed);
    assert!(matches!(
        status_of(&r.model, "Truth.SetupAllTest", "test never runs"),
        Status::Invalid(_)
    ));
    assert_eq!(
        status_of(&r.model, "Truth.TemplateTest", "test template setup raises"),
        &Status::Failed
    );
    assert_eq!(
        status_of(&r.model, "Truth.TemplateTest", "test template fine"),
        &Status::Passed
    );

    // A compile error in test/support (elixirc_paths): a startup failure, with the line.
    std::fs::write(
        root.join("test/support/case.ex"),
        template.replace("  setup tags do", "  setup tags do\n    %{"),
    )
    .unwrap();
    let r = run(
        &e,
        None,
        RunRequest::new(&root, ["test/plain_test.exs", "--seed", "0"]),
    );
    println!("support compile error: {:?}", r.outcome);
    assert_eq!(r.outcome, Outcome::StartupFailed, "{}", r.console);
    assert!(
        r.console.contains("test/support/case.ex:"),
        "the error names its file and line: {}",
        r.console
    );
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

// ---- IEX-08, ELS-08, JB-29 ---------------------------------------------------------------

const NAMES: &str = r#"defmodule Odd.NamesTest do
  use ExUnit.Case

  test "a: b", do: assert(true)
  test ~s(quotes "x" and 'y'), do: assert(true)
  test "trailing ", do: assert(true)
  test "line1\nline2", do: assert(true)
  test "é ✓ 日本", do: assert(true)
  test "  leading", do: assert(true)
  test "regex a.*b [x] (y)? $ ^ | \\d+ {2}", do: assert(true)
  test "interp #{1 + 1} computed", do: assert(true)
  test "--help", do: assert(true)
  test "fails #{:odd}", do: assert(1 == 2)

  describe "outer: d" do
    test "inner", do: assert(true)
    test "inner fails", do: assert(false)
  end

  for n <- 1..3 do
    test "gen #{n}" do
      assert unquote(n) != 2
    end
  end
end
"#;

const TWO: &str = r#"defmodule Odd.FirstTest do
  use ExUnit.Case

  test "same", do: assert(true)
  test "only first fails", do: assert(1 == 2)
end

defmodule Odd.SecondTest do
  use ExUnit.Case

  test "same", do: assert(false)
  test "only second", do: assert(true)
end
"#;

const LIB: &str = r#"defmodule Odd do
  @doc """
  Adds.

      iex> Odd.add(1, 2)
      3

      iex> Odd.add(1, 1)
      3
  """
  def add(a, b), do: a + b
end
"#;

/// IEX-08 and ELS-08: on odd names, doctests, a comprehension, a shared line and two
/// modules in one file, every tree node, every **Rerun test** and **Failed only** run
/// exactly their tests (or a superset with a note).
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn every_target_and_rerun_selects_exactly_on_odd_names_and_shapes() {
    if !enabled() {
        return;
    }
    let e = env();
    let root = project(
        "odd",
        "odd",
        &[
            ("mix.exs", &mix_exs("odd", "")),
            ("lib/odd.ex", LIB),
            ("test/test_helper.exs", "ExUnit.start()\n"),
            ("test/names_test.exs", NAMES),
            ("test/two_modules_test.exs", TWO),
            (
                "test/doc_test.exs",
                "defmodule Odd.DocTest do\n  use ExUnit.Case\n  doctest Odd\nend\n",
            ),
        ],
    );
    let mut c = single_app(&root, "odd");
    let mut d = Discoverer::new();
    c.discover_all(&mut d);
    let full = run(&e, Some(&mut c), RunRequest::new(&root, ["--seed", "0"]));
    println!("full: {:?} {:?}", full.outcome, full.model.counts());
    assert_eq!(full.outcome, Outcome::Failed, "{}", full.console);
    let all = selected(&full.model);
    assert!(all.len() >= 20, "{all:?}");

    let mut exact = 0;
    let mut wider = 0;
    let mut check = |label: &str, req: RunRequest, note: Option<&str>, want: &TestSet| {
        let shown = ide_exunit::RerunCommand {
            kind: ide_exunit::RerunKind::Selection,
            request: req.clone(),
            seed: 0,
            note: None,
            test: None,
            selection: 0,
        }
        .display();
        let ran = run(&e, None, req);
        let got = selected(&ran.model);
        assert_ne!(ran.outcome, Outcome::NothingRan, "{label}: `{shown}`");
        if &got == want {
            exact += 1;
        } else {
            assert!(
                note.is_some() && got.is_superset(want),
                "{label}: `{shown}` selected {got:?}, want {want:?}\n{}",
                ran.console
            );
            wider += 1;
        }
    };

    // Every node of the tree.
    let nodes: Vec<(String, NodeId)> = c
        .nodes()
        .iter()
        .enumerate()
        .filter(|(_, n)| n.alive)
        .map(|(i, n)| {
            (
                format!("{:?} {} {:?}", n.kind, c.str(n.module), c.str(n.label)),
                NodeId(i as u32),
            )
        })
        .collect();
    for (label, id) in &nodes {
        let cmd = c.command(Target::Node(*id)).expect("command");
        let want = tests_under(&c, *id);
        if want.is_empty() {
            continue;
        }
        check(label, cmd.request.clone(), cmd.note.as_deref(), &want);
    }
    // Failed only.
    let failed: TestSet = c
        .failures()
        .map(|n| {
            let n = c.node(n);
            (c.str(n.module).to_owned(), c.str(n.name).to_owned())
        })
        .collect();
    let model_failed: TestSet = full
        .model
        .failed()
        .map(|t| (t.key.module.clone(), t.key.name.clone()))
        .collect();
    assert_eq!(failed, model_failed, "the tree has the run's failures");
    let cmd = c.command(Target::FailedOnly).unwrap();
    check(
        "failed only",
        cmd.request.clone(),
        cmd.note.as_deref(),
        &failed,
    );
    // Every test's Rerun test (same seed), from the run's own model.
    for t in full.model.tests() {
        let cmd = full.model.rerun_test(&t.key).expect("rerun command");
        let want: TestSet = [(t.key.module.clone(), t.key.name.clone())].into();
        let label = format!("rerun {:?}", t.key.name);
        check(&label, cmd.request, cmd.note.as_deref(), &want);
    }

    // JB-29: an edit moves the failed tests; the earlier result's Rerun test follows.
    let fails = full
        .model
        .tests()
        .iter()
        .find(|t| t.key.name == "test only first fails")
        .unwrap();
    let old = full.model.rerun_test(&fails.key).unwrap();
    let moved = TWO.replace(
        "  use ExUnit.Case\n\n  test \"same\", do: assert(true)",
        "  use ExUnit.Case\n\n  test \"added 1\", do: assert(true)\n  test \"added 2\", do: assert(true)\n  test \"same\", do: assert(true)",
    );
    let file = root.join("test/two_modules_test.exs");
    std::fs::write(&file, &moved).unwrap();
    c.discover_file(&mut d, &file, moved.as_bytes());
    let stale = run(&e, None, old.request.clone());
    println!(
        "old command after the edit: `{}` ran {:?}",
        old.display(),
        selected(&stale.model)
    );
    let now = c.relocate(&old).expect("still there");
    let want: TestSet = [(fails.key.module.clone(), fails.key.name.clone())].into();
    check("rerun after the edit", now.request.clone(), None, &want);
    assert_ne!(now.request.args, old.request.args, "the line moved");
    assert_eq!(now.seed, old.seed);
    // Renamed: refused instead of running whatever is at the old line.
    let renamed = moved.replace("only first fails", "first fails renamed");
    std::fs::write(&file, &renamed).unwrap();
    c.discover_file(&mut d, &file, renamed.as_bytes());
    assert_eq!(c.relocate(&old), Err(ide_exunit::TargetError::Gone));
    let tests = full.model.tests().len();
    drop(check);
    println!(
        "odd: {} nodes, {tests} tests: {exact} exact, {wider} wider with a note",
        nodes.len()
    );
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

// ---- ELS-09 (test routing) ---------------------------------------------------------------

/// ELS-09: in an umbrella whose app names share a prefix (`core`, `core_web`), a file, a
/// test and Failed only run in the right app's directory and select exactly their tests.
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn umbrella_apps_with_a_shared_prefix_route_to_their_app() {
    if !enabled() {
        return;
    }
    let e = env();
    let umbrella = "defmodule Route.MixProject do\n  use Mix.Project\n  def project, do: [apps_path: \"apps\", version: \"0.1.0\", deps: []]\nend\n";
    let app = |name: &str, module: &str| {
        (
            format!("apps/{name}/test/{name}_test.exs"),
            format!(
                "defmodule {module}Test do\n  use ExUnit.Case\n\n  test \"passes\", do: assert(true)\n  test \"fails\", do: assert(1 == 2)\nend\n"
            ),
        )
    };
    let (core_test, core_src) = app("core", "Core");
    let (web_test, web_src) = app("core_web", "CoreWeb");
    let core_mix = mix_exs("core", "");
    let web_mix = mix_exs("core_web", "");
    let root = project(
        "route",
        "route",
        &[
            ("mix.exs", umbrella),
            ("apps/core/mix.exs", &core_mix),
            ("apps/core/test/test_helper.exs", "ExUnit.start()\n"),
            (&core_test, &core_src),
            ("apps/core_web/mix.exs", &web_mix),
            ("apps/core_web/test/test_helper.exs", "ExUnit.start()\n"),
            (&web_test, &web_src),
        ],
    );
    let apps = ["core", "core_web"]
        .iter()
        .map(|a| {
            let dir = root.join("apps").join(a);
            AppEntry {
                name: (*a).to_owned(),
                test_dirs: vec![dir.join("test")],
                dir,
            }
        })
        .collect();
    let mut c = Catalog::new(&root, true, apps);
    let mut d = Discoverer::new();
    c.discover_all(&mut d);
    let full = run(&e, Some(&mut c), RunRequest::new(&root, ["--seed", "0"]));
    assert_eq!(full.outcome, Outcome::Failed, "{}", full.console);
    assert_eq!(full.model.suites.len(), 2);
    let web = c.app_named("core_web").unwrap();
    let f = c.file_id(&root.join(&web_test)).unwrap();
    let cmd = c.command(Target::File(f)).unwrap();
    assert_eq!(cmd.request.cwd, root.join("apps/core_web"));
    assert_eq!(cmd.app, Some(web));
    let r = run(&e, None, cmd.request.clone());
    let got = selected(&r.model);
    assert_eq!(
        got,
        [
            ("CoreWebTest".to_owned(), "test fails".to_owned()),
            ("CoreWebTest".to_owned(), "test passes".to_owned())
        ]
        .into()
    );
    let failed = c.command(Target::FailedOnly).unwrap();
    assert_eq!(
        failed.request.cwd, root,
        "failures in both apps: from the root"
    );
    let r = run(&e, None, failed.request.clone());
    assert_eq!(
        selected(&r.model),
        [
            ("CoreTest".to_owned(), "test fails".to_owned()),
            ("CoreWebTest".to_owned(), "test fails".to_owned())
        ]
        .into(),
        "`{}`\n{}",
        failed.display(),
        r.console
    );
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

// ---- Hardening O: Run Without Saving ----------------------------------------------------

/// ADR 1160: with unsaved changes the catalog's lines are the editor's while Mix runs the
/// file on disk. A test picked at the editor's cursor runs exactly that test; main's
/// location (`file:line`) ran the neighbouring test on disk. A test that exists only in
/// the editor runs nothing, and the run says so (ADR 1140).
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn run_without_saving_runs_the_test_the_cursor_is_in() {
    if !enabled() {
        return;
    }
    let e = env();
    let disk = "defmodule Unsaved.DemoTest do\n  use ExUnit.Case\n\n  test \"a\", do: assert(true)\n  test \"b\", do: assert(true)\n  test \"c\", do: assert(true)\nend\n";
    let mix = mix_exs("unsaved", "");
    let root = project(
        "unsaved",
        "unsaved",
        &[
            ("mix.exs", &mix),
            ("test/test_helper.exs", "ExUnit.start()\n"),
            ("test/demo_test.exs", disk),
        ],
    );
    let file = root.join("test/demo_test.exs");
    let mut c = single_app(&root, "unsaved");
    let mut d = Discoverer::new();
    // The editor's text: two lines typed above the tests and not saved. "b" is at line 7.
    let editor = disk.replace("\n\n", "\n\n  # typed\n  # not saved\n");
    c.discover_file(&mut d, &file, editor.as_bytes());
    let f = c.file_id(&file).unwrap();
    let key = |n: &str| ("Unsaved.DemoTest".to_owned(), format!("test {n}"));

    // Main's command for Run Without Saving: the editor's line, run against the disk.
    let main_cmd = c.command(Target::Line(f, 7)).unwrap();
    let r = run(&e, None, main_cmd.request.clone());
    let on_main = selected(&r.model);
    eprintln!("main's `{}` ran {on_main:?}", main_cmd.display());
    assert_ne!(
        on_main,
        [key("b")].into(),
        "main ran the cursor's test after all"
    );

    let cmd = c.command_for(Target::Line(f, 7), &[f]).unwrap();
    let r = run(&e, None, cmd.request.clone());
    assert_eq!(
        selected(&r.model),
        [key("b")].into(),
        "`{}`\n{}",
        cmd.display(),
        r.console
    );
    assert!(cmd.note.is_some());

    // A test typed in the editor and not saved: nothing on disk matches its name.
    let added = editor.replace(
        "  test \"c\"",
        "  test \"new\", do: assert(true)\n  test \"c\"",
    );
    c.discover_file(&mut d, &file, added.as_bytes());
    let cmd = c.command_for(Target::Line(f, 8), &[f]).unwrap();
    assert_eq!(
        cmd.request.args,
        ["test/demo_test.exs", "--only", "test:test new"]
    );
    let r = run(&e, None, cmd.request.clone());
    // `--only` that matches nothing exits 1: still "nothing ran", not "failed".
    assert_eq!(r.outcome, Outcome::NothingRan, "{}", r.console);
}
