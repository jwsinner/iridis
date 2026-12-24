//! IEX-06, ELS-03: a project whose path has spaces, non-ASCII, quotes and `$` (hardening
//! batch L, ADR 1129). Fetching, compiling, testing, formatting and Credo all run through
//! the same spawns the IDE uses (argument vectors, never a shell line), so nothing in the
//! path is split, expanded or re-encoded.
//!
//! Gated: `IRIDIS_ELIXIR_TESTS=1` with a toolchain on `PATH`, `HEX_OFFLINE=1` and the
//! Hex cache holding Credo (as for `tests/lint.rs`). Unix only: `"` is not allowed in a
//! Windows file name (the founder's Windows steps cover spaces and non-ASCII there).

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_mix::TrustStore;
use ide_mix::format::{TIMEOUT, mix_format};
use ide_mix::jobs::{JobHandle, JobKind, JobQueue, JobRequest, PriorityPolicy, Stream};
use ide_mix::lint::{Linters, Scope, credo, credo_request};
use ide_mix::project::files;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_proc::Supervisor;

const T: Duration = Duration::from_secs(900);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
    }
    on
}

fn copy_sources(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if matches!(e.file_name().to_str(), Some("_build" | "deps" | "priv")) {
            continue;
        }
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_sources(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

fn text(h: &JobHandle, s: Option<Stream>) -> String {
    let o = match s {
        Some(s) => h.stream_output(s, 0),
        None => h.output(0),
    };
    String::from_utf8_lossy(&o.map(|o| o.bytes).unwrap_or_default()).into_owned()
}

const TEST_HELPER: &str = "ExUnit.start()\n";
const TEST: &str = r#"defmodule LintDemoTest do
  use ExUnit.Case

  test "the project's own path reaches the VM intact" do
    assert File.cwd!() =~ "my proj é '$x' \"q\""
    assert File.exists?(Path.join(File.cwd!(), "mix.exs"))
  end
end
"#;

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn compile_test_format_and_credo_in_a_path_with_spaces_unicode_quotes_and_dollar() {
    if !enabled() {
        return;
    }
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("odd paths");
    let root = base.join("my proj é '$x' \"q\"");
    let _ = std::fs::remove_dir_all(root.join("lib"));
    copy_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/lint_demo"),
        &root,
    );
    std::fs::create_dir_all(root.join("test")).unwrap();
    std::fs::write(root.join("test/test_helper.exs"), TEST_HELPER).unwrap();
    std::fs::write(root.join("test/lint_demo_test.exs"), TEST).unwrap();
    let root = root.canonicalize().unwrap();
    eprintln!("project {}", root.display());

    let sup = Supervisor::new();
    let mut store = TrustStore::in_memory();
    let token = store.trust(&root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    let q = JobQueue::with_policy(sup.clone(), PriorityPolicy::Off);
    let run = |kind: JobKind| {
        let h = q
            .submit(
                &token,
                &tc,
                JobRequest::new(kind.clone(), &root).env("HEX_OFFLINE", "1"),
            )
            .unwrap();
        let rec = h.wait(T).unwrap();
        assert!(rec.outcome.success(), "{kind:?}: {}", text(&h, None));
        text(&h, None)
    };
    run(JobKind::DepsGet);
    let compiled = run(JobKind::Compile);
    assert!(!compiled.contains("** ("), "{compiled}");
    let tested = run(JobKind::Test);
    // Elixir 1.20 says "Result: 1 passed"; earlier versions "1 test, 0 failures".
    assert!(
        tested.contains("1 passed") || tested.contains("1 test, 0 failures"),
        "{tested}"
    );

    // The formatter runner (a script and a JSON file in the cache, the file's path as data).
    let file = root.join("lib").join("lint_demo.ex");
    let messy = "defmodule   Messy do\n  def a(  x  ), do: x\nend\n";
    let out = mix_format(&sup, &token, &tc, &file, messy.into(), TIMEOUT).unwrap();
    assert_eq!(out.text, "defmodule Messy do\n  def a(x), do: x\nend\n");

    // Credo, on the project and on one file: the issue comes back at the file's own path.
    let linters = Linters::detect(&files::detect(&root));
    let dep = linters.credo.as_ref().expect("Credo detected");
    for scope in [Scope::Project, Scope::Files(vec![file.clone()])] {
        let h = q.submit(&token, &tc, credo_request(dep, &scope)).unwrap();
        let rec = h.wait(T).unwrap();
        assert!(rec.outcome.success(), "credo: {}", text(&h, None));
        let out = h.stream_output(Stream::Stdout, 0).unwrap();
        let issues = credo::parse(&out.bytes, &dep.cwd).unwrap();
        assert_eq!(issues.len(), 1, "{scope:?}: {issues:#?}");
        assert_eq!(issues[0].path, file, "{scope:?}");
    }
}
