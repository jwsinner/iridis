//! C-19 refactorings against real Mix (ADRs 0540–0547). On copies of the fixtures:
//!
//! - **phoenix-with-deps** (hexpm): rename the context module `Hexpm.Accounts.Organizations`
//!   (file and test file move) and its widely called `get_role/2`; what apply writes is
//!   what the preview showed, `mix compile --warnings-as-errors` passes, `mix test` passes
//!   when a database is there (`IRIDIS_REFACTOR_DB=1`), and undoing both restores the tree
//!   byte for byte.
//! - **umbrella**: the same across apps (`Ledger.Entry`, `Ledger.format_amount/1`); `mix
//!   test` gives the same result as before.
//! - **library**: pipe to calls and back is the identity, extract function stays `mix
//!   format`-clean and compiles, and undo restores it.
//!
//! Prints the request-to-preview timings the perf report quotes. Ignored by default; needs
//! Elixir on `PATH` and, for hexpm, the fetched fixture and a `MIX_HOME` with Hex (the
//! test sets `HEX_OFFLINE=1`: nothing talks to hex.pm). `mix test` on hexpm needs
//! PostgreSQL on localhost (user and password `postgres`) and `psql`.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-refactor --test mix -- --ignored --nocapture
//! ```

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use ide_mix::generators::changes::Applied;
use ide_refactor::{
    CallToPipe, ExtractFunction, FunctionRename, ModuleRename, PipeToCall, Plan, Project, Request,
    plan,
};

/// `mix test`, with fewer concurrent cases than cores: the hexpm suite shares a database
/// pool, and a loaded machine times its checkouts out.
const TEST: &[&str] = &["test", "--max-cases", "4"];

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir on PATH");
    }
    on
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A copy of `from` (its own `.git` and `_build` left out; `deps/*/.git` kept: Mix checks
/// git dependencies by them).
fn copy_project(from: &Path, tag: &str) -> Dir {
    fn copy(from: &Path, to: &Path, top: bool) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let name = e.file_name();
            if top && matches!(name.to_str(), Some(".git" | "_build")) {
                continue;
            }
            let ty = e.file_type().unwrap();
            let dst = to.join(&name);
            if ty.is_dir() {
                copy(&e.path(), &dst, false);
            } else if ty.is_symlink() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(std::fs::read_link(e.path()).unwrap(), &dst).unwrap();
            } else {
                std::fs::copy(e.path(), &dst).unwrap();
            }
        }
    }
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("refactor-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy(from, &dir, true);
    Dir(dir)
}

/// Every source file (relative path → bytes) and folder, build output and deps aside.
type Snapshot = (BTreeMap<String, Vec<u8>>, BTreeSet<String>);

fn snapshot(root: &Path) -> Snapshot {
    let (mut files, mut dirs) = (BTreeMap::new(), BTreeSet::new());
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let top = rel.split('/').next().unwrap_or("");
            if matches!(
                top,
                "_build" | "deps" | ".git" | ".elixir_ls" | "cover" | "tmp"
            ) || rel.ends_with("/_build")
            {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                dirs.insert(rel);
                stack.push(p);
            } else {
                files.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    (files, dirs)
}

/// `mix <args>` in `dir` (MIX_ENV=test, offline): exit status and output.
fn mix(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("mix")
        .args(args)
        .current_dir(dir)
        .env("MIX_ENV", "test")
        .env("HEX_OFFLINE", "1")
        .env("MIX_DEPS_PATH", dir.join("deps"))
        .output()
        .expect("mix on PATH");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

fn mix_ok(dir: &Path, args: &[&str]) -> String {
    let (ok, out) = mix(dir, args);
    assert!(ok, "mix {args:?} failed:\n{out}");
    out
}

/// The `mix test` result lines (`N tests, M failures`, or Elixir 1.20's `Result:` line),
/// without timings and seeds.
fn test_summary(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| {
            l.contains(" tests, ")
                || l.contains(" test, ")
                || l.starts_with("Result:")
                || l.contains(" passed")
        })
        .map(|l| l.trim().to_owned())
        .collect()
}

/// Plans `req` the way the editor does: scan, then plan (timed).
fn timed_plan(root: &Path, req: &Request) -> (Plan, f64, f64) {
    let t0 = Instant::now();
    let project = Project::scan(root).unwrap();
    let scan = t0.elapsed().as_secs_f64() * 1e3;
    let t1 = Instant::now();
    let p = plan(req, &project, None);
    let planned = t1.elapsed().as_secs_f64() * 1e3;
    (p, scan, planned)
}

fn apply(root: &Path, p: &Plan) -> Applied {
    assert!(!p.is_blocked(), "{}: {:#?}", p.title, p.conflicts);
    let none = BTreeSet::new();
    let applied = p.change_set(root, &none).apply(&none).unwrap();
    // What apply wrote is what the preview showed.
    for f in &p.files {
        let on_disk = std::fs::read(root.join(f.final_rel())).unwrap();
        assert_eq!(
            on_disk,
            f.after_bytes(),
            "{} differs from its preview",
            f.final_rel()
        );
        if f.moved_to.is_some() {
            assert!(!root.join(&f.rel).exists(), "{} was not moved", f.rel);
        }
    }
    applied
}

fn report(p: &Plan, scan: f64, planned: f64) {
    let moved = p.files.iter().filter(|f| f.moved_to.is_some()).count();
    eprintln!(
        "{}: {} files ({moved} moved), {} edits, {} notes, {} warnings; \
         scan {scan:.1} ms ({} files, {} read, {} matched), plan {planned:.1} ms",
        p.title,
        p.files.len(),
        p.edit_count(),
        p.notes.len(),
        p.conflicts.len(),
        p.stats.scan.files,
        p.stats.scan.read,
        p.stats.scan.matched,
    );
}

fn module(from: &str, to: &str) -> Request {
    Request::RenameModule(ModuleRename::new(from, to))
}

fn function(m: &str, name: &str, arity: usize, to: &str) -> Request {
    Request::RenameFunction(FunctionRename {
        module: m.into(),
        name: name.into(),
        arity,
        to: to.into(),
        text: true,
    })
}

/// Renames a module and then a function in `root`, checks the project still compiles
/// cleanly (and tests the same, with `run_tests`), then undoes both.
fn rename_round(root: &Path, renames: &[Request], run_tests: bool, must_pass: bool) {
    mix_ok(root, &["compile", "--warnings-as-errors"]);
    let baseline = run_tests.then(|| {
        let (ok, out) = mix(root, TEST);
        assert!(ok || !must_pass, "baseline mix test failed:\n{out}");
        test_summary(&out)
    });
    let before = snapshot(root);
    let mut done = Vec::new();
    for req in renames {
        let (p, scan, planned) = timed_plan(root, req);
        report(&p, scan, planned);
        for n in p.notes.iter().take(5) {
            eprintln!("  may also be affected: {}:{} {}", n.rel, n.line, n.reason);
        }
        done.push(apply(root, &p));
    }
    let out = mix_ok(root, &["compile", "--force", "--warnings-as-errors"]);
    assert!(!out.contains("warning:"), "{out}");
    if let Some(baseline) = baseline {
        let (ok, out) = mix(root, TEST);
        assert!(ok || !must_pass, "mix test failed after renaming:\n{out}");
        assert_eq!(test_summary(&out), baseline, "{out}");
        eprintln!("mix test after renaming: {:?}", test_summary(&out));
    }
    for a in done.iter().rev() {
        a.undo(false).unwrap();
    }
    assert!(snapshot(root) == before, "undo did not restore the tree");
}

#[test]
#[ignore = "needs Elixir, Hex and the fetched phoenix-with-deps fixture"]
fn hexpm_renames_compile_test_and_undo() {
    if !enabled() {
        return;
    }
    let Some(src) = fixture_paths::project_or_skip("phoenix-with-deps") else {
        return;
    };
    let dir = copy_project(&src, "hexpm");
    let db = std::env::var("IRIDIS_REFACTOR_DB").is_ok_and(|v| v == "1");
    if !db {
        eprintln!("mix test skipped: set IRIDIS_REFACTOR_DB=1 with PostgreSQL on localhost");
    }
    rename_round(
        &dir.0,
        &[
            module("Hexpm.Accounts.Organizations", "Hexpm.Accounts.Teams"),
            function("Hexpm.Accounts.Teams", "get_role", 2, "role_of"),
        ],
        db,
        true,
    );
    // The moves happened (and were undone).
    assert!(dir.0.join("lib/hexpm/accounts/organizations.ex").is_file());
    assert!(!dir.0.join("lib/hexpm/accounts/teams.ex").exists());
}

#[test]
#[ignore = "needs Elixir"]
fn umbrella_renames_across_apps() {
    if !enabled() {
        return;
    }
    let src = fixture_paths::workspace_root().join("fixtures/umbrella");
    let dir = copy_project(&src, "umbrella");
    rename_round(
        &dir.0,
        &[
            module("Ledger.Entry", "Ledger.Posting"),
            function("Ledger", "format_amount", 1, "format_cents"),
        ],
        true,
        true,
    );
}

/// The file after `req`, written; and its undo.
fn restructure(root: &Path, req: Request, rel: &str) -> (String, Applied) {
    let (p, scan, planned) = timed_plan(root, &req);
    report(&p, scan, planned);
    let a = apply(root, &p);
    (std::fs::read_to_string(root.join(rel)).unwrap(), a)
}

#[test]
#[ignore = "needs Elixir"]
fn library_pipes_and_extract_function_stay_formatted() {
    if !enabled() {
        return;
    }
    let src = fixture_paths::workspace_root().join("fixtures/library");
    let dir = copy_project(&src, "library");
    let root = &dir.0;
    // The fixture's own `defconst` macro is called without parentheses; tell the copy's
    // formatter, so the baseline is formatted and any difference is ours.
    std::fs::write(
        root.join(".formatter.exs"),
        "[\n  inputs: [\"{mix,.formatter}.exs\", \"{config,lib,test}/**/*.{ex,exs}\"],\n  \
         locals_without_parens: [defconst: 2]\n]\n",
    )
    .unwrap();
    mix_ok(root, &["format", "--check-formatted"]);
    mix_ok(root, &["compile", "--warnings-as-errors"]);
    let before = snapshot(root);

    // Pipe to calls and back.
    let rel = "lib/sample_bank/interest_scheduler.ex";
    let text = std::fs::read_to_string(root.join(rel)).unwrap();
    let at = text.find("|> Enum.count").unwrap();
    let (calls, _) = restructure(
        root,
        Request::PipeToCall(PipeToCall {
            rel: rel.into(),
            offset: at,
        }),
        rel,
    );
    assert!(
        calls.contains("Enum.count(Enum.map(AccountSupervisor.holders(), &Account.apply_interest(&1, rate_bps)), &(&1 == :ok))")
            || calls.contains("Enum.count(\n"),
        "{calls}"
    );
    mix_ok(root, &["format", "--check-formatted"]);
    let at = calls.find("Enum.count(").unwrap();
    let (back, _) = restructure(
        root,
        Request::CallToPipe(CallToPipe {
            rel: rel.into(),
            offset: at,
        }),
        rel,
    );
    assert_eq!(back, text);
    assert!(snapshot(root) == before);

    // Extract function, then undo.
    let rel = "lib/sample_bank/statement.ex";
    let text = std::fs::read_to_string(root.join(rel)).unwrap();
    let line = "    body = map_join(entries, \"\\n\", &Formattable.format/1)\n";
    let start = text.find(line).unwrap();
    let (extracted, undo) = restructure(
        root,
        Request::ExtractFunction(ExtractFunction {
            rel: rel.into(),
            range: start..start + line.len(),
            name: "render_body".into(),
        }),
        rel,
    );
    assert!(
        extracted.contains("body = render_body(entries)"),
        "{extracted}"
    );
    assert!(
        extracted.contains("defp render_body(entries) do"),
        "{extracted}"
    );
    mix_ok(root, &["format", "--check-formatted"]);
    let out = mix_ok(root, &["compile", "--force", "--warnings-as-errors"]);
    assert!(!out.contains("warning:"), "{out}");
    mix_ok(root, &["test"]);
    undo.undo(false).unwrap();
    assert!(snapshot(root) == before);
}

/// Request to preview on hexpm, as the editor does it on its worker: list the project,
/// plan, diff every changed file. Prints the median of 7 runs of each part (the perf
/// report's numbers; `refactor.preview` budgets the total). Needs only the fixture.
#[test]
#[ignore = "needs the fetched phoenix-with-deps fixture; timings"]
fn hexpm_request_to_preview_timings() {
    let Some(root) = fixture_paths::project_or_skip("phoenix-with-deps") else {
        return;
    };
    let big = "lib/hexpm/accounts/organizations.ex";
    let text = std::fs::read_to_string(root.join(big)).unwrap();
    let pipe = text.find("|>").unwrap();
    // A parameter used in its body (`def all_members(organization, preload \\ [])`).
    let var = text.find("all_members(organization").unwrap() + "all_members(".len();
    let cases = [
        module("Hexpm.Accounts.Organizations", "Hexpm.Accounts.Teams"),
        function("Hexpm.Accounts.Organizations", "get_role", 2, "role_of"),
        function("Hexpm.Repo", "transaction", 1, "in_transaction"),
        Request::RenameVariable(ide_refactor::VariableRename {
            rel: big.into(),
            offset: var,
            to: "org".into(),
        }),
        Request::PipeToCall(PipeToCall {
            rel: big.into(),
            offset: pipe,
        }),
    ];
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    for req in &cases {
        let (mut scan, mut planned, mut diff, mut total) = (vec![], vec![], vec![], vec![]);
        let mut last = None;
        for _ in 0..7 {
            let t0 = Instant::now();
            let project = Project::scan(&root).unwrap();
            let t1 = Instant::now();
            let p = plan(req, &project, None);
            let t2 = Instant::now();
            for f in &p.files {
                let d = ide_git::FileDiff::compute(
                    f.before.as_bytes(),
                    f.after.as_bytes(),
                    ide_git::DiffOptions::default(),
                );
                std::hint::black_box(d.to_unified("a", "b"));
            }
            let t3 = Instant::now();
            scan.push((t1 - t0).as_secs_f64() * 1e3);
            planned.push((t2 - t1).as_secs_f64() * 1e3);
            diff.push((t3 - t2).as_secs_f64() * 1e3);
            total.push((t3 - t0).as_secs_f64() * 1e3);
            last = Some(p);
        }
        // Typing re-plans on the project as first read (the view keeps it): reads cached.
        let project = Project::scan(&root).unwrap();
        let mut warm = vec![];
        for _ in 0..8 {
            let t0 = Instant::now();
            std::hint::black_box(plan(req, &project, None));
            warm.push(t0.elapsed().as_secs_f64() * 1e3);
        }
        warm.remove(0);
        let p = last.unwrap();
        eprintln!(
            "{}: {} files, {} edits (read {}, parsed {}): list {:.1} ms, plan {:.1} ms, \
             diff {:.1} ms, total {:.1} ms (median of 7); re-plan on the read project \
             {:.1} ms; last plan's phases {:?}; conflicts {:?}",
            p.title,
            p.files.len(),
            p.edit_count(),
            p.stats.scan.read,
            p.stats.scan.matched,
            median(scan),
            median(planned),
            median(diff),
            median(total),
            median(warm),
            p.stats
                .phases
                .iter()
                .map(|(k, d)| format!("{k} {:.1} ms", d.as_secs_f64() * 1e3))
                .collect::<Vec<_>>(),
            p.conflicts.iter().map(|c| &c.message).collect::<Vec<_>>(),
        );
    }
}
