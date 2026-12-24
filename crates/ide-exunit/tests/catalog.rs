//! D-01: static discovery of the fixtures, reconciliation with run events, identity across
//! edits, result merging (no Elixir needed: events are built as the formatter sends them).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ide_exunit::event::{
    DeclaredTest, Event, ModuleInfo, SuiteInfo, SuiteTimes, TestId, TestResult, TestState,
};
use ide_exunit::{
    AppEntry, Catalog, Discoverer, Location, NodeKind, Origin, ResultStatus, Row, RunReason,
    RunRequest, StaticKind, TestRun,
};
use ide_proc::ExitInfo;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn umbrella() -> Catalog {
    let root = repo().join("fixtures/umbrella");
    let apps = ["ledger", "notify"]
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
    Catalog::new(root, true, apps)
}

fn library() -> Catalog {
    let root = repo().join("fixtures/library");
    let app = AppEntry {
        name: "sample_bank".into(),
        dir: root.clone(),
        test_dirs: vec![root.join("test")],
    };
    Catalog::new(root, false, vec![app])
}

fn labels(c: &Catalog) -> Vec<String> {
    let mut rows = Vec::new();
    c.tree(&mut rows);
    rows.iter()
        .map(|r| match *r {
            Row::App(a) => format!("app {}", c.app(a).name),
            Row::File(f) => format!(" file {}", c.file(f).rel),
            Row::Unmapped(a) => format!(" unmapped {}", c.app(a).name),
            Row::Node(n, d) => {
                let node = c.node(n);
                format!(
                    "{}{:?} {}{}{}",
                    "  ".repeat(d as usize + 1),
                    node.kind,
                    c.str(node.label),
                    node.line().map_or(String::new(), |l| format!(" :{l}")),
                    match node.origin {
                        Origin::Static => "",
                        Origin::Both => " [ran]",
                        Origin::Runtime => " [runtime]",
                    }
                )
            }
        })
        .collect()
}

#[test]
fn library_fixture_static_tree() {
    let mut c = library();
    let mut d = Discoverer::new();
    assert_eq!(c.discover_all(&mut d), 4);
    let l = labels(&c);
    let text = l.join("\n");
    assert!(text.contains("file test/sample_bank_test.exs"), "{text}");
    assert!(text.contains("Module SampleBankTest :1"), "{text}");
    assert!(text.contains("Doctest SampleBank :5"), "{text}");
    assert!(
        text.contains("Describe deposit/2 and withdraw/2 :13"),
        "{text}"
    );
    assert!(
        text.contains("Test deposit increases the balance :14"),
        "{text}"
    );
    assert!(
        text.contains("Test interest is paid to every open account :52"),
        "{text}"
    );
    let app = c.app_named("sample_bank").unwrap();
    let id = c
        .find_test(
            app,
            "SampleBankTest",
            "test transfer/3 refuses the same account",
        )
        .expect("ExUnit name of a describe test");
    assert_eq!(c.str(c.node(id).label), "refuses the same account");
}

#[test]
fn umbrella_tags_generated_and_runtime_reconciliation() {
    let mut c = umbrella();
    let mut d = Discoverer::new();
    assert!(c.discover_all(&mut d) >= 7);
    let ledger = c.app_named("ledger").unwrap();
    let notify = c.app_named("notify").unwrap();
    let failing = c
        .find_test(
            ledger,
            "Ledger.FailingTest",
            "test fails with captured logs",
        )
        .unwrap();
    let tags: Vec<(&str, &str)> = c.tags(failing).collect();
    assert_eq!(
        tags,
        vec![("capture_log", "true"), ("iridis_failing", "true")]
    );

    // The comprehension is one Generated placeholder at the `test(` line.
    let gen_file = c
        .file_id(&repo().join("fixtures/umbrella/apps/notify/test/notify/generated_test.exs"))
        .unwrap();
    let placeholder: Vec<_> = c
        .nodes()
        .iter()
        .filter(|n| n.alive && n.kind == NodeKind::Generated && n.file() == Some(gen_file))
        .collect();
    assert_eq!(placeholder.len(), 1);
    assert_eq!(placeholder[0].line(), Some(7));
    assert_eq!(placeholder[0].static_kind, Some(StaticKind::Generated));

    // A run of the notify app reports the three generated tests and the existing ones.
    let app_dir = repo().join("fixtures/umbrella/apps/notify");
    let file = app_dir.join("test/notify/generated_test.exs");
    let req = RunRequest::new(&app_dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let seq = c.begin_run(1, &req, RunReason::User);
    let feed = |run: &mut TestRun, c: &mut Catalog, e: Event| {
        run.apply(&e);
        c.apply(seq, run, &e)
    };
    feed(&mut run, &mut c, suite(&app_dir, Some("notify"), 4242));
    let names = ["test generated 1", "test generated 2", "test generated 3"];
    feed(
        &mut run,
        &mut c,
        Event::ModuleStarted(ModuleInfo {
            module: "Notify.GeneratedTest".into(),
            file: Some(file.clone()),
            setup_all: false,
            test_count: 3,
            tests: names
                .iter()
                .map(|n| DeclaredTest {
                    name: (*n).into(),
                    line: Some(7),
                    describe: None,
                })
                .collect(),
            truncated: false,
            at_us: 0,
        }),
    );
    for (i, n) in names.iter().enumerate() {
        let state = if i == 1 {
            TestState::Failed
        } else {
            TestState::Passed
        };
        let id = feed(
            &mut run,
            &mut c,
            finished("Notify.GeneratedTest", n, &file, Some(7), state),
        )
        .unwrap();
        let node = c.node(id);
        assert_eq!(node.origin, Origin::Runtime);
        assert_eq!(node.location, Location::Line(gen_file, 7));
        assert!(node.generator.is_some(), "linked to the placeholder");
    }
    // A test the formatter reports without file or line: unmapped, not dropped.
    let id = feed(
        &mut run,
        &mut c,
        Event::TestFinished(Arc::new(TestResult {
            id: TestId {
                file: None,
                line: None,
                ..id_of("Notify.Macro", "test from a macro")
            },
            ..result(TestState::Passed)
        })),
    )
    .unwrap();
    assert_eq!(c.node(id).location, Location::Unmapped);
    feed(
        &mut run,
        &mut c,
        Event::SuiteFinished(SuiteTimes::default()),
    );
    run.finish(ExitInfo::Code(1), false);
    c.finish_run(seq, &run);
    let failures: Vec<_> = c.failures().collect();
    assert_eq!(failures.len(), 1);
    assert_eq!(c.str(c.node(failures[0]).name), "test generated 2");

    let text = labels(&c).join("\n");
    assert!(
        text.contains("Generated generated #{n} :7\n    Test generated 1 :7 [runtime]"),
        "{text}"
    );
    assert!(text.contains("unmapped notify"), "{text}");
    // Same name in two apps' modules would be two identities; one test is not listed twice.
    assert_eq!(text.matches("Test generated 2").count(), 1);
    let _ = notify;
}

#[test]
fn identity_and_results_survive_edits_and_cancelled_reruns() {
    let dir = std::env::temp_dir().join(format!("iridis-catalog-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("test")).unwrap();
    let app = AppEntry {
        name: "demo".into(),
        dir: dir.clone(),
        test_dirs: vec![dir.join("test")],
    };
    let mut c = Catalog::new(&dir, false, vec![app]);
    let mut d = Discoverer::new();
    let file = dir.join("test/demo_test.exs");
    let v1 = "defmodule DemoTest do\n  use ExUnit.Case\n  test \"a\", do: :ok\n  test \"b\", do: :ok\n  test \"c\", do: :ok\nend\n";
    let fid = c.discover_file(&mut d, &file, v1.as_bytes());
    let a0 = c
        .find_test(c.app_named("demo").unwrap(), "DemoTest", "test a")
        .unwrap();
    let b0 = c
        .find_test(c.app_named("demo").unwrap(), "DemoTest", "test b")
        .unwrap();

    // Run 1: a fails, b passes.
    let req = RunRequest::new(&dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let s1 = c.begin_run(1, &req, RunReason::User);
    for e in [
        suite(&dir, Some("demo"), 1),
        finished("DemoTest", "test a", &file, Some(3), TestState::Failed),
        finished("DemoTest", "test b", &file, Some(4), TestState::Passed),
    ] {
        run.apply(&e);
        c.apply(s1, &run, &e);
    }
    run.finish(ExitInfo::Code(1), false);
    c.finish_run(s1, &run);
    assert_eq!(
        c.node(a0).result.as_ref().unwrap().status,
        ResultStatus::Failed
    );

    // Edit: two lines inserted above, "c" renamed to "c2", "d" added.
    let v2 = "defmodule DemoTest do\n  use ExUnit.Case\n  # one\n  # two\n  test \"a\", do: :ok\n  test \"b\", do: :ok\n  test \"c2\", do: :ok\n  test \"d\", do: :ok\nend\n";
    c.discover_file(&mut d, &file, v2.as_bytes());
    let app = c.app_named("demo").unwrap();
    assert_eq!(c.find_test(app, "DemoTest", "test a"), Some(a0));
    assert_eq!(c.find_test(app, "DemoTest", "test b"), Some(b0));
    assert_eq!(c.node(a0).line(), Some(5));
    assert!(c.find_test(app, "DemoTest", "test c").is_none());
    assert!(c.find_test(app, "DemoTest", "test c2").is_some());
    assert_eq!(
        c.node(a0).result.as_ref().unwrap().status,
        ResultStatus::Failed
    );
    assert!(c.result_outdated(a0), "the file changed since the run");

    // Run 2 is cancelled: a is interrupted, b never runs. Neither result is replaced.
    let mut run2 = TestRun::new(2, req.clone());
    let s2 = c.begin_run(2, &req, RunReason::User);
    let e = suite(&dir, Some("demo"), 2);
    run2.apply(&e);
    c.apply(s2, &run2, &e);
    let e = Event::TestStarted(id_of_at("DemoTest", "test a", &file, 5));
    run2.apply(&e);
    c.apply(s2, &run2, &e);
    let e = finished(
        "DemoTest",
        "test b",
        &file,
        Some(6),
        TestState::Excluded("x".into()),
    );
    run2.apply(&e);
    c.apply(s2, &run2, &e);
    run2.finish(ExitInfo::Signal(15), true);
    c.finish_run(s2, &run2);
    let ra = c.node(a0).result.as_ref().unwrap();
    assert_eq!(
        (ra.status, ra.run),
        (ResultStatus::Failed, s1),
        "prior failure kept"
    );
    let rb = c.node(b0).result.as_ref().unwrap();
    assert_eq!((rb.status, rb.run), (ResultStatus::Passed, s1));
    assert!(c.node(a0).live.is_none());
    // The new test "d" was never run: interrupted/not-run results are only placeholders.
    let _ = fid;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inexact_static_names_adopt_the_runtime_name() {
    let dir = PathBuf::from("/nonexistent/iridis-inexact");
    let app = AppEntry {
        name: "x".into(),
        dir: dir.clone(),
        test_dirs: vec![],
    };
    let mut c = Catalog::new(&dir, false, vec![app]);
    let mut d = Discoverer::new();
    let file = dir.join("test/x_test.exs");
    let src = "defmodule XTest do\n  use ExUnit.Case\n  test \"caf\\u00e9\", do: :ok\nend\n";
    c.discover_file(&mut d, &file, src.as_bytes());
    let static_id = c
        .nodes()
        .iter()
        .position(|n| n.kind == NodeKind::Test)
        .unwrap();
    let req = RunRequest::new(&dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let seq = c.begin_run(1, &req, RunReason::User);
    for e in [
        suite(&dir, Some("x"), 1),
        finished("XTest", "test café", &file, Some(3), TestState::Passed),
    ] {
        run.apply(&e);
        let touched = c.apply(seq, &run, &e);
        if let Some(t) = touched {
            assert_eq!(
                t.0 as usize, static_id,
                "same node, now with the runtime name"
            );
        }
    }
    let app = c.app_named("x").unwrap();
    assert!(c.find_test(app, "XTest", "test café").is_some());
    assert_eq!(
        c.node(c.find_test(app, "XTest", "test café").unwrap())
            .origin,
        Origin::Both
    );
}

// ---- event builders ----------------------------------------------------------------------

fn suite(cwd: &Path, app: Option<&str>, seed: u64) -> Event {
    Event::SuiteStarted(SuiteInfo {
        seed,
        max_cases: Some(16),
        max_failures: None,
        include: vec![],
        exclude: vec![],
        only_test_ids: None,
        trace: false,
        timeout: None,
        cwd: Some(cwd.to_owned()),
        app: app.map(str::to_owned),
        test_location_relative_path: None,
        at_us: 0,
    })
}

fn id_of(module: &str, name: &str) -> TestId {
    TestId {
        module: module.into(),
        name: name.into(),
        description: None,
        describe: None,
        file: None,
        line: None,
        test_type: Some("test".into()),
        async_: false,
        at_us: 0,
    }
}

fn id_of_at(module: &str, name: &str, file: &Path, line: u32) -> TestId {
    TestId {
        file: Some(file.to_owned()),
        line: Some(line),
        ..id_of(module, name)
    }
}

fn result(state: TestState) -> TestResult {
    TestResult {
        id: id_of("M", "test x"),
        state,
        time_us: 12,
        tags: vec![],
        logs: String::new(),
        failures: vec![],
        formatted: None,
        truncated: vec![],
    }
}

fn finished(module: &str, name: &str, file: &Path, line: Option<u32>, state: TestState) -> Event {
    Event::TestFinished(Arc::new(TestResult {
        id: TestId {
            file: Some(file.to_owned()),
            line,
            ..id_of(module, name)
        },
        ..result(state)
    }))
}

// ---- D-02 targets ------------------------------------------------------------------------

#[test]
fn target_commands_on_the_fixtures() {
    use ide_exunit::{Target, TargetError};
    let mut c = umbrella();
    let mut d = Discoverer::new();
    c.discover_all(&mut d);
    let root = repo().join("fixtures/umbrella");
    let ledger = c.app_named("ledger").unwrap();
    let notify = c.app_named("notify").unwrap();
    let suite = c.command(Target::Suite).unwrap();
    assert_eq!(
        (suite.request.cwd.clone(), suite.display()),
        (root.clone(), "mix test".into())
    );
    let app = c.command(Target::App(ledger)).unwrap();
    assert_eq!(app.request.cwd, root.join("apps/ledger"));
    let t = c
        .find_test(ledger, "Ledger.FailingTest", "test raises")
        .unwrap();
    let cmd = c.command(Target::Node(t)).unwrap();
    assert_eq!(cmd.request.cwd, root.join("apps/ledger"));
    assert_eq!(cmd.display(), "mix test test/ledger/failing_test.exs:16");
    let f = c.node(t).file().unwrap();
    assert_eq!(
        c.command(Target::File(f)).unwrap().display(),
        "mix test test/ledger/failing_test.exs"
    );
    assert_eq!(
        c.command(Target::Line(f, 18)).unwrap().display(),
        "mix test test/ledger/failing_test.exs:18"
    );
    // The generated placeholder runs every test generated at its line.
    let g = c
        .nodes()
        .iter()
        .position(|n| n.alive && n.kind == NodeKind::Generated)
        .unwrap();
    let cmd = c
        .command(Target::Node(ide_exunit::NodeId(g as u32)))
        .unwrap();
    assert_eq!(cmd.request.cwd, root.join("apps/notify"));
    assert_eq!(cmd.display(), "mix test test/notify/generated_test.exs:7");
    assert_eq!(
        c.command(Target::FailedOnly),
        Err(TargetError::NothingFailed)
    );

    // Failures in two apps: one command from the root with root-relative paths.
    let a = root.join("apps/ledger");
    let n = root.join("apps/notify");
    let fa = a.join("test/ledger/failing_test.exs");
    let fnn = n.join("test/notify/failing_test.exs");
    let req = RunRequest::new(&root, ["--include", "iridis_failing"]);
    let mut run = TestRun::new(3, req.clone());
    let seq = c.begin_run(3, &req, RunReason::User);
    for e in [
        suite_ev(&a, "ledger"),
        finished(
            "Ledger.FailingTest",
            "test raises",
            &fa,
            Some(16),
            TestState::Failed,
        ),
        suite_ev(&n, "notify"),
        finished(
            "Notify.FailingTest",
            "test formats amount",
            &fnn,
            Some(14),
            TestState::Failed,
        ),
        finished(
            "Notify.GeneratedTest",
            "test generated 2",
            &n.join("test/notify/generated_test.exs"),
            Some(7),
            TestState::Failed,
        ),
    ] {
        run.apply(&e);
        c.apply(seq, &run, &e);
    }
    let cmd = c.command(Target::FailedOnly).unwrap();
    assert_eq!(cmd.request.cwd, root);
    assert_eq!(
        cmd.display(),
        "mix test apps/ledger/test/ledger/failing_test.exs:16 apps/notify/test/notify/failing_test.exs:14 apps/notify/test/notify/generated_test.exs:7"
    );
    assert!(
        cmd.note.is_some(),
        "the shared generated line runs its siblings too"
    );
    let gen2 = c
        .find_test(notify, "Notify.GeneratedTest", "test generated 2")
        .unwrap();
    assert_eq!(
        c.command(Target::Node(gen2)).unwrap().display(),
        "mix test test/notify/generated_test.exs --only 'test:test generated 2'"
    );
}

#[test]
fn library_targets_describe_and_doctest() {
    use ide_exunit::Target;
    let mut c = library();
    let mut d = Discoverer::new();
    c.discover_all(&mut d);
    let describe = c
        .nodes()
        .iter()
        .position(|n| n.alive && n.kind == NodeKind::Describe && c.str(n.name) == "transfer/3")
        .unwrap();
    assert_eq!(
        c.command(Target::Node(ide_exunit::NodeId(describe as u32)))
            .unwrap()
            .display(),
        "mix test test/sample_bank_test.exs:30"
    );
    let doctest = c
        .nodes()
        .iter()
        .position(|n| n.alive && n.kind == NodeKind::Doctest)
        .unwrap();
    assert_eq!(
        c.command(Target::Node(ide_exunit::NodeId(doctest as u32)))
            .unwrap()
            .display(),
        "mix test test/sample_bank_test.exs --only doctest:SampleBank"
    );
}

fn suite_ev(cwd: &Path, app: &str) -> Event {
    suite(cwd, Some(app), 77)
}

// ---- Hardening M: reruns after edits, several modules per file ----------------------------

fn demo(tag: &str) -> (PathBuf, Catalog) {
    let dir = std::env::temp_dir().join(format!("iridis-catalog-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("test")).unwrap();
    let app = AppEntry {
        name: "demo".into(),
        dir: dir.clone(),
        test_dirs: vec![dir.join("test")],
    };
    let c = Catalog::new(&dir, false, vec![app]);
    (dir, c)
}

/// JB-29: **Rerun test** from the result of an earlier run, after an edit moved the test,
/// runs that test at its new line (not whatever is now at the old one); after a rename
/// or removal it is refused, and the seed and flags are kept (ADR 1141).
#[test]
fn rerun_test_follows_edits_and_refuses_a_renamed_test() {
    let (dir, mut c) = demo("relocate");
    let mut d = Discoverer::new();
    let file = dir.join("test/demo_test.exs");
    let v1 = "defmodule DemoTest do\n  use ExUnit.Case\n  test \"a\", do: :ok\n  test \"b\", do: assert false\nend\n";
    c.discover_file(&mut d, &file, v1.as_bytes());
    let req = RunRequest::new(&dir, ["--trace"]);
    let mut run = TestRun::new(1, req.clone());
    for e in [
        suite(&dir, Some("demo"), 7),
        finished("DemoTest", "test a", &file, Some(3), TestState::Passed),
        finished("DemoTest", "test b", &file, Some(4), TestState::Failed),
        Event::SuiteFinished(SuiteTimes::default()),
    ] {
        run.apply(&e);
    }
    run.finish(ExitInfo::Code(2), false);
    let b = run.tests().iter().find(|t| t.key.name == "test b").unwrap();
    let cmd = run.rerun_test(&b.key).unwrap();
    assert_eq!(
        cmd.request.args,
        ["test/demo_test.exs:4", "--trace", "--seed", "7"]
    );

    // Three lines inserted above: line 4 is now "test a"'s neighbour, "b" is at 7.
    let v2 = "defmodule DemoTest do\n  use ExUnit.Case\n  # one\n  # two\n  # three\n  test \"a\", do: :ok\n  test \"b\", do: assert false\nend\n";
    c.discover_file(&mut d, &file, v2.as_bytes());
    let now = c.relocate(&cmd).unwrap();
    assert_eq!(
        now.request.args,
        ["test/demo_test.exs:7", "--trace", "--seed", "7"]
    );
    assert_eq!(now.request.cwd, cmd.request.cwd);
    assert_eq!(now.selection, 1);

    // Renamed: the failed test is gone; the old location would run "a".
    let v3 = v2.replace("test \"b\"", "test \"b renamed\"");
    c.discover_file(&mut d, &file, v3.as_bytes());
    assert_eq!(c.relocate(&cmd), Err(ide_exunit::TargetError::Gone));

    // Other commands are kept as they are.
    let sel = run.rerun_selection().unwrap();
    assert_eq!(c.relocate(&sel).unwrap(), sel);
    let _ = std::fs::remove_dir_all(&dir);
}

/// ELS-08: several test modules in one file. A test is selected by name when its name is
/// unique in the file; with a same-named test in another module, by its location when no
/// other module has a test at or before it, and otherwise by name with a note.
#[test]
fn several_modules_in_one_file_select_exactly_or_say_so() {
    let (dir, mut c) = demo("modules");
    let mut d = Discoverer::new();
    let file = dir.join("test/two_test.exs");
    let src = "defmodule FirstTest do\n  use ExUnit.Case\n  test \"same\", do: :ok\n  test \"only first\", do: :ok\nend\n\ndefmodule SecondTest do\n  use ExUnit.Case\n  test \"same\", do: :ok\n  test \"only second\", do: :ok\nend\n";
    c.discover_file(&mut d, &file, src.as_bytes());
    let app = c.app_named("demo").unwrap();
    let cmd = |name: &str, module: &str| {
        let n = c.find_test(app, module, name).unwrap();
        c.command(ide_exunit::Target::Node(n)).unwrap()
    };
    let first_same = cmd("test same", "FirstTest");
    assert_eq!(first_same.request.args, ["test/two_test.exs:3"]);
    assert!(first_same.note.is_none());
    let second_same = cmd("test same", "SecondTest");
    assert_eq!(
        second_same.request.args,
        ["test/two_test.exs", "--only", "test:test same"]
    );
    assert!(second_same.note.unwrap().contains("same name"));
    let only_second = cmd("test only second", "SecondTest");
    assert_eq!(
        only_second.request.args,
        ["test/two_test.exs", "--only", "test:test only second"]
    );
    assert!(only_second.note.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The test Mix's location filter selects at `file:line` in `src` (one test module): the
/// closest test at or before the line (ExUnit's rule; ADR 0253).
fn mix_selects_at(src: &str, line: u32) -> Option<String> {
    let mut best = None;
    for (i, l) in src.lines().enumerate() {
        let n = i as u32 + 1;
        if n > line {
            break;
        }
        if let Some(rest) = l.trim_start().strip_prefix("test \"") {
            best = rest.split('"').next().map(|s| format!("test {s}"));
        }
    }
    best
}

/// Hardening O (ADR 1160): Run Without Saving runs the file on disk while the catalog's
/// lines are the editor's. After an unsaved edit above a test, `file:line` from the
/// editor's cursor selected the neighbouring test on disk. Tests in an unsaved file are
/// selected by name, with a note; a cursor in no test is refused.
#[test]
fn run_without_saving_selects_the_test_the_cursor_is_in() {
    let (dir, mut c) = demo("unsaved");
    let mut d = Discoverer::new();
    let file = dir.join("test/demo_test.exs");
    let disk = "defmodule DemoTest do\n  use ExUnit.Case\n  test \"a\", do: :ok\n  test \"b\", do: :ok\n  test \"c\", do: :ok\nend\n";
    // The editor: a comment typed above the tests, not saved; the cursor is in "b" (line 5).
    let editor = disk.replace("  use ExUnit.Case\n", "  use ExUnit.Case\n  # unsaved\n");
    c.discover_file(&mut d, &file, editor.as_bytes());
    let f = c.file_id(&file).unwrap();
    let target = ide_exunit::Target::Line(f, 5);

    // Saved files keep the location (the disk is the editor's text then).
    let saved = c.command(target).unwrap();
    assert_eq!(saved.request.args, ["test/demo_test.exs:5"]);
    // That location is what main used for Run Without Saving too: on disk it is "c".
    assert_eq!(mix_selects_at(disk, 5).as_deref(), Some("test c"));

    let cmd = c.command_for(target, &[f]).unwrap();
    assert_eq!(
        cmd.request.args,
        ["test/demo_test.exs", "--only", "test:test b"],
        "the test the cursor is in, by name"
    );
    assert_eq!(cmd.target, target);
    assert!(
        cmd.note.as_deref().unwrap().contains("unsaved"),
        "{:?}",
        cmd.note
    );

    // A tree node or gutter click in the unsaved file: by name too.
    let b = c
        .find_test(c.app_named("demo").unwrap(), "DemoTest", "test b")
        .unwrap();
    assert_eq!(
        c.command_for(ide_exunit::Target::Node(b), &[f])
            .unwrap()
            .request
            .args,
        ["test/demo_test.exs", "--only", "test:test b"]
    );
    // Between tests: the closest test before the line in its module, as Mix picks.
    assert_eq!(
        c.command_for(ide_exunit::Target::Line(f, 2), &[f]),
        Err(ide_exunit::TargetError::NotInATest),
        "above the first test there is nothing to pick"
    );
    let below = c.command_for(ide_exunit::Target::Line(f, 7), &[f]).unwrap();
    assert_eq!(
        below.request.args,
        ["test/demo_test.exs", "--only", "test:test c"]
    );
    // Another file's changes do not change this one's selection.
    let other = c.command_for(target, &[]).unwrap();
    assert_eq!(other.request.args, ["test/demo_test.exs:5"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hardening AD (ADR 1311, amending 0252): test X passed; it is edited to halt the VM and
/// run again. The run was not cancelled and its VM died while X ran: X is Interrupted, from
/// this run, not its earlier pass. A test the run never started keeps its earlier result,
/// and a cancelled run still replaces nothing (`identity_and_results_survive_edits_…`).
#[test]
fn a_test_that_killed_the_vm_loses_its_earlier_pass() {
    let dir = std::env::temp_dir().join(format!("iridis-catalog-vm-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("test")).unwrap();
    let app = AppEntry {
        name: "demo".into(),
        dir: dir.clone(),
        test_dirs: vec![dir.join("test")],
    };
    let mut c = Catalog::new(&dir, false, vec![app]);
    let mut d = Discoverer::new();
    let file = dir.join("test/demo_test.exs");
    let v1 = "defmodule DemoTest do\n  use ExUnit.Case\n  test \"x\", do: :ok\n  test \"y\", do: :ok\nend\n";
    c.discover_file(&mut d, &file, v1.as_bytes());
    let app = c.app_named("demo").unwrap();
    let x = c.find_test(app, "DemoTest", "test x").unwrap();
    let y = c.find_test(app, "DemoTest", "test y").unwrap();

    let req = RunRequest::new(&dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let s1 = c.begin_run(1, &req, RunReason::User);
    for e in [
        suite(&dir, Some("demo"), 1),
        finished("DemoTest", "test x", &file, Some(3), TestState::Passed),
        finished("DemoTest", "test y", &file, Some(4), TestState::Passed),
    ] {
        run.apply(&e);
        c.apply(s1, &run, &e);
    }
    run.finish(ExitInfo::Code(0), false);
    c.finish_run(s1, &run);

    // Run 2: x starts and the VM halts (System.halt, a crash) before x finishes; y was
    // announced but never started.
    let mut run2 = TestRun::new(2, req.clone());
    let s2 = c.begin_run(2, &req, RunReason::User);
    let module = ModuleInfo {
        module: "DemoTest".into(),
        file: Some(file.clone()),
        setup_all: false,
        test_count: 2,
        tests: [("test x", 3), ("test y", 4)]
            .iter()
            .map(|(n, l)| DeclaredTest {
                name: (*n).into(),
                line: Some(*l),
                describe: None,
            })
            .collect(),
        truncated: false,
        at_us: 0,
    };
    for e in [
        suite(&dir, Some("demo"), 2),
        Event::ModuleStarted(module),
        Event::TestStarted(id_of_at("DemoTest", "test x", &file, 3)),
    ] {
        run2.apply(&e);
        c.apply(s2, &run2, &e);
    }
    let outcome = run2.finish(ExitInfo::Code(0), false);
    assert_eq!(outcome, ide_exunit::Outcome::Interrupted);
    c.finish_run(s2, &run2);
    let rx = c.node(x).result.as_ref().unwrap();
    assert_eq!(
        (rx.status, rx.run),
        (ResultStatus::Interrupted, s2),
        "the test the VM died in is Interrupted, not its earlier pass"
    );
    let ry = c.node(y).result.as_ref().unwrap();
    assert_eq!(
        (ry.status, ry.run),
        (ResultStatus::Passed, s1),
        "a test that never started keeps its earlier result"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hardening AG, finding 6 (ADR 1345, amending 1311): test X passed; in run 2 X is running
/// (an async test) when another test file fails to compile, and Mix shuts the suite down.
/// The run ends `StartupFailed`: X's VM did not die because of X, so X keeps its earlier
/// pass. Only a run whose VM died (`Interrupted`) or that lost a finish (`Incomplete`)
/// replaces an earlier result with Interrupted.
#[test]
fn a_compile_failure_elsewhere_keeps_a_running_tests_earlier_result() {
    let dir = std::env::temp_dir().join(format!("iridis-catalog-cf-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("test")).unwrap();
    let app = AppEntry {
        name: "demo".into(),
        dir: dir.clone(),
        test_dirs: vec![dir.join("test")],
    };
    let mut c = Catalog::new(&dir, false, vec![app]);
    let mut d = Discoverer::new();
    let file = dir.join("test/demo_test.exs");
    let v1 = "defmodule DemoTest do\n  use ExUnit.Case, async: true\n  test \"x\", do: :ok\nend\n";
    c.discover_file(&mut d, &file, v1.as_bytes());
    let app = c.app_named("demo").unwrap();
    let x = c.find_test(app, "DemoTest", "test x").unwrap();

    let req = RunRequest::new(&dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let s1 = c.begin_run(1, &req, RunReason::User);
    for e in [
        suite(&dir, Some("demo"), 1),
        finished("DemoTest", "test x", &file, Some(3), TestState::Passed),
    ] {
        run.apply(&e);
        c.apply(s1, &run, &e);
    }
    run.finish(ExitInfo::Code(0), false);
    c.finish_run(s1, &run);

    let mut run2 = TestRun::new(2, req.clone());
    let s2 = c.begin_run(2, &req, RunReason::User);
    let module = ModuleInfo {
        module: "DemoTest".into(),
        file: Some(file.clone()),
        setup_all: false,
        test_count: 1,
        tests: vec![DeclaredTest {
            name: "test x".into(),
            line: Some(3),
            describe: None,
        }],
        truncated: false,
        at_us: 0,
    };
    for e in [
        suite(&dir, Some("demo"), 2),
        Event::ModuleStarted(module),
        Event::TestStarted(id_of_at("DemoTest", "test x", &file, 3)),
        Event::SuiteAborted(":shutdown".into()),
    ] {
        run2.apply(&e);
        c.apply(s2, &run2, &e);
    }
    let outcome = run2.finish(ExitInfo::Code(1), false);
    assert_eq!(outcome, ide_exunit::Outcome::StartupFailed);
    c.finish_run(s2, &run2);
    let rx = c.node(x).result.as_ref().unwrap();
    assert_eq!(
        (rx.status, rx.run),
        (ResultStatus::Passed, s1),
        "a test running when another file failed to compile keeps its earlier pass"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
