//! Unit tests: parsers against output captured from Credo 1.7.19 and Dialyxir 1.4.9 on
//! Elixir 1.20.5 / OTP 29 (`tests/data/lint_demo`), the save scheduler with a fake clock,
//! the comment style, spans and detection. The real tools run in `tests/lint.rs` (gated).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::credo::{Category, Priority};
use super::dialyzer::{Phase, PltLock, PltPart, Progress};
use super::disable::{CommentStyle, Placement, disable_fix};
use super::schedule::{Decision, SaveScheduler};
use super::*;
use crate::testutil::TempDir;

/// stdout of a first `mix credo --format json --mute-exit-status` (dependencies compile).
const CREDO_FIRST_RUN: &str = r#"==> file_system
Compiling 7 files (.ex)
Generated file_system app
==> credo
Compiling 257 files (.ex)
Generated credo app
{
  "issues": [
    {
      "category": "warning",
      "check": "Credo.Check.Warning.IoInspect",
      "column": 8,
      "column_end": 18,
      "filename": "lib/lint_demo.ex",
      "line_no": 14,
      "message": "There should be no calls to `IO.inspect/1`.",
      "priority": 12,
      "scope": "LintDemo.total",
      "trigger": "IO.inspect"
    },
    {
      "category": "readability",
      "check": "Credo.Check.Readability.ModuleDoc",
      "column": 11,
      "column_end": null,
      "filename": "lib/lint_demo/prices.ex",
      "line_no": 1,
      "message": "Modules should have a @moduledoc tag.",
      "priority": 1,
      "scope": null,
      "trigger": null
    }
  ]
}
"#;

/// stdout and stderr of a first `mix dialyzer --format dialyxir --ignore-exit-status`.
const DIALYZER_STDOUT: &str = "Compiling 2 files (.ex)
Generated lint_demo app
Finding suitable PLTs
Checking PLT...
[:compiler, :elixir, :kernel, :lint_demo, :logger, :stdlib]
Looking up modules in dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
Looking up modules in dialyxir_erlang-29.2_elixir-1.20.5.plt
Looking up modules in dialyxir_erlang-29.2.plt
Finding applications for dialyxir_erlang-29.2.plt
Finding modules for dialyxir_erlang-29.2.plt
Creating dialyxir_erlang-29.2.plt
Looking up modules in dialyxir_erlang-29.2.plt
Removing 3 modules from dialyxir_erlang-29.2.plt
Checking 19 modules in dialyxir_erlang-29.2.plt
Adding 204 modules to dialyxir_erlang-29.2.plt
done in 0m15.18s
Finding applications for dialyxir_erlang-29.2_elixir-1.20.5.plt
Finding modules for dialyxir_erlang-29.2_elixir-1.20.5.plt
Copying dialyxir_erlang-29.2.plt to dialyxir_erlang-29.2_elixir-1.20.5.plt
Looking up modules in dialyxir_erlang-29.2_elixir-1.20.5.plt
Checking 223 modules in dialyxir_erlang-29.2_elixir-1.20.5.plt
Adding 271 modules to dialyxir_erlang-29.2_elixir-1.20.5.plt
done in 0m19.37s
Finding applications for dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
Finding modules for dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
Copying dialyxir_erlang-29.2_elixir-1.20.5.plt to dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
Looking up modules in dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
Checking 494 modules in dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
Adding 72 modules to dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt
done in 1m36.28s
No :ignore_warnings opt specified in mix.exs and default does not exist.

Starting Dialyzer
[
  check_plt: false,
  init_plt: ~c\"priv/plts/dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt\",
  warnings: [:unknown]
]
Total errors: 2, Skipped: 0, Unnecessary Skips: 0
done in 0m1.57s
";

const DIALYZER_STDERR: &str = "lib/lint_demo/prices.ex:11:invalid_contract
The @spec for the function does not match the success typing of the function.

Function:
LintDemo.Prices.with_tax/1

Success typing:
(number()) :: integer()

But the spec is:
(non_neg_integer()) :: atom()

________________________________________________________________________________
lib/lint_demo.ex:20:7:no_return
Function boom/0 has no local return.
________________________________________________________________________________
done (warnings were emitted)
";

fn root() -> PathBuf {
    PathBuf::from(if cfg!(windows) {
        r"C:\p\demo"
    } else {
        "/p/demo"
    })
}

#[test]
fn credo_json_after_mix_output_is_read() {
    let issues = credo::parse(CREDO_FIRST_RUN.as_bytes(), &root()).unwrap();
    assert_eq!(issues.len(), 2);
    let a = &issues[0];
    assert_eq!(a.path, root().join("lib").join("lint_demo.ex"));
    assert_eq!((a.line, a.column, a.column_end), (14, Some(8), Some(18)));
    assert_eq!(a.level, Level::Warning);
    assert_eq!(
        a.kind,
        IssueKind::Credo {
            check: "Credo.Check.Warning.IoInspect".into(),
            category: Category::Warning,
            priority: 12
        }
    );
    assert_eq!(
        a.kind.doc_module().as_deref(),
        Some("Credo.Check.Warning.IoInspect")
    );
    let b = &issues[1];
    assert_eq!(b.level, Level::Info, "readability at normal priority");
    assert_eq!(b.column_end, None);
    assert_eq!(Priority::of(12), Priority::High);
    assert_eq!(Priority::of(1), Priority::Normal);
    assert_eq!(Priority::of(20), Priority::Higher);
    assert_eq!(Priority::of(-1), Priority::Low);
    assert_eq!(Priority::of(-11), Priority::Ignore);
}

#[test]
fn credo_without_issues_and_failures() {
    assert_eq!(
        credo::parse(b"{\n  \"issues\": []\n}\n", &root()).unwrap(),
        vec![]
    );
    assert_eq!(
        credo::parse(b"** (Mix) Could not load .credo.exs\n", &root()),
        Err(credo::CredoError::NoResult)
    );
    assert_eq!(
        credo::parse(b"{\n  \"issues\": [\n    {\"check\": \"X\"", &root()),
        Err(credo::CredoError::Truncated)
    );
    assert!(matches!(
        credo::parse(b"{\"issues\": 3}", &root()),
        Err(credo::CredoError::Decode(_))
    ));
}

#[test]
fn dialyzer_long_format_warnings() {
    let w = dialyzer::parse(DIALYZER_STDERR, &root());
    assert_eq!(w.len(), 2);
    assert_eq!(
        w[0].path,
        root().join("lib").join("lint_demo").join("prices.ex")
    );
    assert_eq!((w[0].line, w[0].column), (11, None));
    assert!(
        w[0].message
            .starts_with("The @spec for the function does not match")
    );
    assert!(w[0].message.contains("(non_neg_integer()) :: atom()"));
    assert!(!w[0].message.contains("____"));
    assert_eq!(w[0].kind.code(), "invalid_contract");
    assert_eq!(
        w[0].kind.doc_module().as_deref(),
        Some("Dialyxir.Warnings.InvalidContract")
    );
    assert_eq!((w[1].line, w[1].column), (20, Some(7)));
    assert_eq!(w[1].message, "Function boom/0 has no local return.");
    // The short format, and a header that is not one.
    let s = dialyzer::parse(
        "lib/a.ex:3:no_return Function f/0 has no local return.\nnot:a:header\n",
        &root(),
    );
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].message, "Function f/0 has no local return.");
    assert!(dialyzer::parse("done (passed successfully)\n", &root()).is_empty());
}

#[test]
fn dialyzer_doc_modules_follow_dialyxir_names() {
    assert_eq!(
        dialyzer::doc_module("no_return").as_deref(),
        Some("Dialyxir.Warnings.NoReturn")
    );
    assert_eq!(
        dialyzer::doc_module("call_to_missing").as_deref(),
        Some("Dialyxir.Warnings.CallToMissingFunction")
    );
    assert_eq!(dialyzer::doc_module("Bad"), None);
}

/// ELS-10: Dialyzer refused to write a PLT (stderr as Dialyxir 1.4 prints it on OTP 29).
/// The reason is Dialyzer's line with the way out, not Dialyxir's last line.
#[test]
fn an_unwritable_plt_folder_is_the_reason_given() {
    let stderr = ":dialyzer.run error:     The PLT file priv/plts/dialyxir_erlang-29.2.plt is not writable\n\
                  ** (Mix) Could not open priv/plts/dialyxir_erlang-29.2.plt: no such file or directory\n";
    let why = dialyzer::failure(stderr).unwrap();
    assert!(
        why.starts_with("The PLT file priv/plts/dialyxir_erlang-29.2.plt is not writable."),
        "{why}"
    );
    assert!(why.contains("plt_core_path"), "{why}");
    assert_eq!(
        dialyzer::failure(":dialyzer.run error: Old PLT file x.plt is not a valid PLT\n")
            .as_deref(),
        Some("Old PLT file x.plt is not a valid PLT")
    );
    assert_eq!(dialyzer::failure("** (Mix) something else\n"), None);
}

#[test]
fn dialyzer_progress_follows_plt_steps() {
    let mut p = Progress::default();
    let mut seen = Vec::new();
    for line in DIALYZER_STDOUT.lines() {
        p.feed(line);
        let t = p.text();
        if seen.last() != Some(&t) {
            seen.push(t);
        }
    }
    assert_eq!(
        seen,
        [
            "Compiling the project…",
            "Checking the PLT…",
            "Building PLT 1 of 3 · Erlang/OTP",
            "Building PLT 1 of 3 · Erlang/OTP · 204 modules",
            "Checking the PLT…",
            "Building PLT 2 of 3 · Elixir",
            "Building PLT 2 of 3 · Elixir · 271 modules",
            "Checking the PLT…",
            "Building PLT 3 of 3 · dependencies",
            "Building PLT 3 of 3 · dependencies · 72 modules",
            "Checking the PLT…",
            "Analysing…",
            "2 warnings",
        ]
    );
    assert_eq!(
        p.built.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
        [PltPart::Erlang, PltPart::Elixir, PltPart::Deps]
    );
    assert_eq!(p.built[2].1, Duration::from_secs_f64(96.28));
    assert_eq!(
        p.phase,
        Phase::Done {
            total: 2,
            skipped: 0
        }
    );
    let mut cached = Progress::default();
    for l in [
        "Finding suitable PLTs",
        "Checking PLT...",
        "PLT is up to date!",
    ] {
        cached.feed(l);
    }
    assert!(cached.plt_up_to_date && !cached.building_plt());
    assert_eq!(cached.text(), "PLT up to date (cached)");
}

/// ADR 1163: a run lets go of the shared-PLT lock only once Dialyxir has copied the
/// last shared PLT and works on the project's own: in a first run that is the first
/// `Checking … modules in …_deps-dev.plt`, after the Erlang and Elixir PLTs were built and
/// the copy made. With a project PLT already there, Dialyxir touches only it.
#[test]
fn the_shared_plts_are_done_once_the_project_plt_is_worked_on() {
    let mut p = Progress::default();
    let mut released_at = None;
    for line in DIALYZER_STDOUT.lines() {
        p.feed(line);
        if p.shared_plts_done && released_at.is_none() {
            released_at = Some(line);
        }
    }
    assert_eq!(
        released_at,
        Some("Checking 494 modules in dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt")
    );
    // The shared PLTs exist but the project's does not: Dialyxir checks (and can rewrite)
    // the Elixir PLT first, so the lock is kept through that.
    let mut p = Progress::default();
    for l in [
        "Finding suitable PLTs",
        "Checking PLT...",
        "Looking up modules in dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt",
        "Looking up modules in dialyxir_erlang-29.2_elixir-1.20.5.plt",
        "Finding applications for dialyxir_erlang-29.2_elixir-1.20.5.plt",
        "Checking 494 modules in dialyxir_erlang-29.2_elixir-1.20.5.plt",
        "Copying dialyxir_erlang-29.2_elixir-1.20.5.plt to dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt",
    ] {
        p.feed(l);
        assert!(!p.shared_plts_done, "{l}");
    }
    p.feed("Adding 72 modules to dialyxir_erlang-29.2_elixir-1.20.5_deps-dev.plt");
    assert!(p.shared_plts_done);
    // A project PLT under its own name (`plt_file`) counts as the project's.
    let mut p = Progress::default();
    p.feed("Removing 2 modules from priv/plts/project.plt");
    assert!(p.shared_plts_done);
    // Up to date, or analysing: nothing shared is written.
    for last in ["PLT is up to date!", "Starting Dialyzer"] {
        let mut p = Progress::default();
        p.feed("Checking PLT...");
        assert!(!p.shared_plts_done);
        p.feed(last);
        assert!(p.shared_plts_done, "{last}");
    }
}

/// ADR 1163: one holder at a time, in this process too (two windows), and dropping it
/// lets the next one in.
#[test]
fn the_plt_lock_has_one_holder_at_a_time() {
    let t = TempDir::new("plt-lock");
    let dir = t.path().join("locks");
    let first = PltLock::try_take(&dir).unwrap().expect("free");
    assert!(PltLock::try_take(&dir).unwrap().is_none(), "held");
    drop(first);
    let again = PltLock::try_take(&dir).unwrap();
    assert!(again.is_some(), "free again");
}

#[test]
fn spans_convert_characters_to_bytes() {
    // 1-based character columns; "€" is 3 bytes.
    let line = "    \"€#{x}\" |> IO.inspect()";
    let (s, e) = span_on(line, Some(16), Some(26));
    assert_eq!(&line[s as usize..e as usize], "IO.inspect");
    // No end: the name at the column.
    let (s, e) = span_on("defmodule LintDemo.Prices do", Some(11), None);
    assert_eq!((s, e), (10, 25));
    // No column: the line from its first non-blank character.
    assert_eq!(span_on("  def f, do: 1  ", None, None), (2, 14));
    // Past the end: the whole line.
    assert_eq!(span_on("x", Some(9), None), (0, 1));
}

#[test]
fn disable_comments_follow_the_project_style() {
    let line = "    |> IO.inspect()";
    let check = "Credo.Check.Warning.IoInspect";
    let fix = disable_fix(check, line, &CommentStyle::default(), "\n").unwrap();
    assert_eq!(fix.label, "Disable IoInspect for This Line");
    assert_eq!(
        fix.apply(line).unwrap(),
        "    # credo:disable-for-next-line Credo.Check.Warning.IoInspect\n    |> IO.inspect()"
    );
    let below = CommentStyle {
        placement: Placement::Below,
        names_check: false,
    };
    assert_eq!(
        disable_fix(check, line, &below, "\r\n")
            .unwrap()
            .apply(line)
            .unwrap(),
        "    |> IO.inspect()\r\n    # credo:disable-for-previous-line"
    );
    assert!(disable_fix(check, "   ", &below, "\n").is_none());
    // Detection: the majority wins, ties keep the default.
    let a = "x\n  # credo:disable-for-previous-line\n";
    let b = "  # credo:disable-for-previous-line\n# credo:disable-for-next-line Credo.Check.X\n";
    let c = "s = \"credo:disable-for-next-line\" # not a comment\n";
    assert_eq!(CommentStyle::detect([a, b, c]), below);
    assert_eq!(CommentStyle::detect([c]), CommentStyle::default());
    assert_eq!(
        CommentStyle::detect(["# credo:disable-for-this-file\n"]),
        CommentStyle::default()
    );
}

#[test]
fn resolve_places_issues_and_adds_the_disable_fix() {
    let t = TempDir::new("lint-resolve");
    let f = t.write(
        "lib/lint_demo.ex",
        "defmodule LintDemo do\r\n  def total(items) do\r\n    items\r\n    |> IO.inspect()\r\n  end\r\nend\r\n",
    );
    let mut issues = credo::parse(CREDO_FIRST_RUN.as_bytes(), t.path()).unwrap();
    issues[0].line = 4;
    issues[0].column = Some(8);
    let mut reads = 0;
    resolve(&mut issues, &CommentStyle::default(), |p| {
        reads += 1;
        std::fs::read_to_string(p).ok()
    });
    assert_eq!(reads, 2, "each file read once");
    assert_eq!(issues[0].path, f);
    assert_eq!(issues[0].span, Some((7, 17)));
    let text = std::fs::read_to_string(&f).unwrap();
    let (a, b) = issues[0].offsets.unwrap();
    assert_eq!(&text[a as usize..b as usize], "IO.inspect");
    let fix = &issues[0].fixes[0];
    assert!(fix.replace.contains("\r\n    |> IO.inspect()"), "{fix:?}");
    assert_eq!(issues[1].span, None, "an unreadable file is not placed");
    // Resolving again adds nothing twice.
    resolve(&mut issues, &CommentStyle::default(), |p| {
        std::fs::read_to_string(p).ok()
    });
    assert_eq!(issues[0].fixes.len(), 1);
}

#[test]
fn save_scheduler_debounces_coalesces_and_yields_to_tests() {
    let r = root();
    let mut s = SaveScheduler::new(&r);
    let t0 = Instant::now();
    let ms = |n| t0 + Duration::from_millis(n);
    let a = r.join("lib").join("a.ex");
    let b = r.join("test").join("b_test.exs");
    assert!(!s.note_save(&r.join("deps").join("x").join("y.ex"), true, t0));
    assert!(!s.note_save(&r.join("README.md"), true, t0));
    assert!(!s.note_save(&a, false, t0), "untrusted saves are dropped");
    assert!(s.note_save(&a, true, t0));
    assert!(s.note_save(&b, true, ms(100)));
    assert!(s.note_save(&a, true, ms(200)));
    assert_eq!(
        s.poll(ms(300), true, false),
        Decision::Waiting { until: ms(500) }
    );
    assert_eq!(s.poll(ms(500), true, true), Decision::Deferred);
    assert_eq!(
        s.poll(ms(600), true, false),
        Decision::Start(Scope::Files(vec![a.clone(), b.clone()]))
    );
    // Saves during the run make one follow-up.
    assert!(s.note_save(&a, true, ms(700)));
    assert_eq!(
        s.poll(ms(2000), true, false),
        Decision::Idle,
        "one at a time"
    );
    assert!(s.is_active());
    s.finished(ms(2100));
    assert_eq!(
        s.poll(ms(2100), true, false),
        Decision::Start(Scope::Files(vec![a.clone()]))
    );
    // A test run cancels the active run; its files come back.
    assert!(s.test_run_requested());
    assert!(!s.test_run_requested(), "once");
    s.finished(ms(2200));
    assert!(s.is_pending());
    assert_eq!(s.poll(ms(2600), true, true), Decision::Deferred);
    assert_eq!(
        s.poll(ms(9000), true, false),
        Decision::Start(Scope::Files(vec![a.clone()]))
    );
    s.finished(ms(9100));
    // Many files at once check the project.
    for i in 0..=MAX_SAVE_FILES {
        s.note_save(&r.join("lib").join(format!("m{i}.ex")), true, ms(10_000));
    }
    assert_eq!(
        s.poll(ms(11_000), true, false),
        Decision::Start(Scope::Project)
    );
    s.finished(ms(11_100));
    // Revoked trust drops what waits; disabling too.
    s.note_save(&a, true, ms(12_000));
    assert_eq!(s.poll(ms(13_000), false, false), Decision::Idle);
    assert!(!s.is_pending());
    s.note_save(&a, true, ms(14_000));
    assert!(!s.set_enabled(false));
    assert!(!s.is_pending() && !s.note_save(&a, true, ms(15_000)));
    assert_eq!(s.runs_started(), 4);
}

fn model(mix_exs: &str) -> (TempDir, crate::ProjectModel) {
    let t = TempDir::new("lint-detect");
    t.write("mix.exs", mix_exs);
    let m = crate::project::files::detect(t.path());
    (t, m)
}

#[test]
fn detection_reads_the_deps_and_their_environments() {
    let (_t, m) = model(
        r#"defmodule D.MixProject do
  use Mix.Project
  def project, do: [app: :d, version: "0.1.0", deps: deps()]
  defp deps do
    [
      {:credo, "~> 1.7", only: [:dev, :test], runtime: false},
      {:dialyxir, "~> 1.4", only: :test, runtime: false}
    ]
  end
end
"#,
    );
    let l = Linters::detect(&m);
    let credo = l.credo.clone().unwrap();
    assert_eq!(
        (credo.mix_env.as_str(), credo.app.as_deref()),
        ("dev", None)
    );
    assert_eq!(credo.cwd, m.root);
    assert_eq!(l.dialyzer.as_ref().unwrap().mix_env, "test");
    let req = credo_request(&credo, &Scope::Files(vec![m.root.join("lib").join("a.ex")]));
    let args: Vec<String> = req
        .args
        .iter()
        .map(|a| a.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(args, ["--format", "json", "--mute-exit-status", "lib/a.ex"]);
    assert_eq!(req.mix_env.as_deref(), Some("dev"));
    assert_eq!(req.separate_streams, Some(CREDO_STDOUT_CAP));
    let d = dialyzer_request(l.dialyzer.as_ref().unwrap());
    assert_eq!(d.kind, crate::jobs::JobKind::Task("dialyzer".into()));
    assert_eq!(d.mix_env.as_deref(), Some("test"));
    let (_t, none) = model(
        "defmodule E.MixProject do\n  use Mix.Project\n  def project, do: [app: :e, deps: []]\nend\n",
    );
    assert!(Linters::detect(&none).is_empty());
}

#[test]
fn absolute_paths_keep_native_separators() {
    let p = absolute(Path::new("/p"), "lib/a/b.ex");
    assert_eq!(p, Path::new("/p").join("lib").join("a").join("b.ex"));
}
