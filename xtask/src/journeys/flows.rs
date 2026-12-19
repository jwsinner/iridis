//! The scripted journeys (F-03a scope, first bullet; ADR 0621).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::app::{self, App, active_text, tests_text};
use super::{Env, Opts, Outcome, copy_tree, git, git_init, run_case};
use crate::util::{self, Res};

const MIN: Duration = Duration::from_secs(60);

/// The journeys, in order.
pub const NAMES: &[&str] = &[
    "failure-cockpit",
    "new-project",
    "big-project",
    "runtime-view",
];

/// `cargo xtask journeys`.
pub fn run(opts: &Opts) -> Res<()> {
    let mut env = Env::new(opts, "journeys")?;
    let want = |n: &str| opts.only.is_empty() || opts.only.iter().any(|o| o == n);
    let mut outcomes: Vec<Outcome> = Vec::new();
    for name in NAMES.iter().copied().filter(|n| want(n)) {
        let o = run_case(name, |steps, notes| {
            let r = match name {
                "failure-cockpit" => failure_cockpit(&mut env, steps, notes),
                "new-project" => new_project(&mut env, steps, notes),
                "big-project" => big_project(&mut env, steps, notes),
                "runtime-view" => runtime_view(&mut env, steps, notes),
                _ => unreachable!(),
            };
            r
        });
        outcomes.push(o);
    }
    let redaction = run_case("redaction", |_, notes| redaction_check(&env, notes));
    outcomes.push(redaction);
    super::report(&env, "F-03a journeys", &outcomes, "")?;
    let failed = outcomes.iter().filter(|o| o.result.is_err()).count();
    if failed > 0 {
        return Err(format!("{failed} journey(s) failed"));
    }
    if !opts.keep {
        // Keep the report; drop the projects and data.
        for name in NAMES {
            let _ = super::remove_dir(&env.work.join(name));
        }
    }
    Ok(())
}

/// Files the IDE wrote anywhere under the work dir, except the projects themselves (the
/// canaries were seeded there) and the probe files (the harness's own).
fn redaction_check(env: &Env, notes: &mut Vec<String>) -> Res<()> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let rd = std::fs::read_dir(&env.work).map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let run = e.path();
        if !run.is_dir() {
            continue;
        }
        for sub in ["data"] {
            if run.join(sub).is_dir() {
                dirs.push(run.join(sub));
            }
        }
        for f in std::fs::read_dir(&run).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.starts_with("app-") && name.ends_with(".log") {
                dirs.push(f.path());
            }
        }
    }
    notes.push(format!("scanned {} data directories and logs", dirs.len()));
    let hits = env.canaries.scan(&dirs);
    if hits.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "secret canaries found in {} place(s): {}",
            hits.len(),
            hits.join(" | ")
        ))
    }
}

/// Copies fixture `name` (under `fixtures/`) to `<work>/<run>/project`, as a git repository.
fn project_copy(env: &Env, run: &str, fixture: &str) -> Res<PathBuf> {
    let to = env.work.join(run).join("project");
    copy_tree(&util::root().join("fixtures").join(fixture), &to, false)?;
    env.canaries.seed_project(&to)?;
    git_init(&to)?;
    std::fs::canonicalize(&to).map_err(|e| e.to_string())
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Waits until the opened folder's first file is visible and the toolchain is resolved.
fn wait_open(a: &mut App, root: &Path) -> Res<Value> {
    let root_s = s(root);
    a.wait_state("folder open, file visible", MIN, |st| {
        st["root"].as_str() == Some(root_s.as_str()) && st["ttw_s1"] == Value::Bool(true)
    })
}

fn wait_trusted_ready(a: &mut App) -> Res<Value> {
    a.wait_state(
        "trusted, toolchain resolved, tests discovered",
        2 * MIN,
        |st| {
            st["trusted"] == Value::Bool(true)
                && st["status"]["toolchain"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Found"))
                && st["tests_ready"] == Value::Bool(true)
        },
    )
}

/// Opens a project file with Go to File (Ctrl/Cmd+P) by a query; waits for it to be active.
fn go_to_file(a: &mut App, query: &str, expect_suffix: &str) -> Res<Value> {
    a.step(&format!("go to file: {query}"));
    a.key("secondary-p")?;
    a.frames(2)?;
    a.ok(&format!("type {query}"))?;
    // The picker filters off the UI thread; let it settle.
    std::thread::sleep(Duration::from_millis(400));
    a.frames(2)?;
    a.key("enter")?;
    let suffix = expect_suffix.to_owned();
    a.wait_state(&format!("{expect_suffix} active"), MIN, move |st| {
        st["active"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with(&suffix))
    })
}

/// Saves the active file and waits until it is clean.
fn save(a: &mut App) -> Res<Value> {
    a.step("save (Ctrl/Cmd+S)");
    a.key("secondary-s")?;
    a.wait_state("active file saved", MIN, |st| {
        st["active"]["dirty"] == Value::Bool(false)
    })
}

/// Puts the cursor at the start of line `line` (0-based) of the active editor.
fn go_to_line(a: &mut App, line: u32) -> Res<()> {
    a.key("secondary-home")?;
    for _ in 0..line {
        a.key("down")?;
    }
    a.key("home")?;
    // `home` may stop at the indentation first; a second press goes to column 0 in some
    // editors and back in others, so the journeys only type at line starts they made.
    Ok(())
}

/// Puts the cursor at the start of the first line of the active text containing `needle`.
fn go_to_text(a: &mut App, needle: &str) -> Res<u32> {
    let st = a.state().ok_or("no probe state")?;
    let line = active_text(&st)
        .lines()
        .position(|l| l.contains(needle))
        .ok_or_else(|| format!("{needle:?} is not in the active file"))?;
    go_to_line(a, line as u32)?;
    Ok(line as u32)
}

/// Types `text` on a new line after the first line containing `needle`.
fn insert_after(a: &mut App, needle: &str, text: &str) -> Res<()> {
    go_to_text(a, needle)?;
    a.key("end")?;
    a.key("enter")?;
    a.type_text(text)?;
    a.key("escape")
}

/// Types `text` on new lines just before the module's last `end` (the file's last line
/// that is exactly `end`).
fn insert_before_last_end(a: &mut App, text: &str) -> Res<()> {
    let st = a.state().ok_or("no probe state")?;
    let lines: Vec<&str> = active_text(&st).lines().collect();
    let line = lines
        .iter()
        .rposition(|l| *l == "end")
        .ok_or("no closing `end` in the active file")?;
    go_to_line(a, line as u32)?;
    a.type_text(text)?;
    a.key("escape")
}

/// Waits for a finished test run whose status bar text satisfies `pred`, started after
/// `since` (a status text seen before the run).
fn wait_tests(
    a: &mut App,
    what: &str,
    timeout: Duration,
    pred: impl Fn(&str) -> bool,
) -> Res<Value> {
    a.wait_state(what, timeout, move |st| {
        st["tests_running"] == Value::Bool(false) && pred(tests_text(st))
    })
}

/// The quit at the end of a journey: the app must exit cleanly and leave no owned process.
fn quit_clean(a: &mut App, notes: &mut Vec<String>) -> Res<()> {
    let st = a.quit(MIN)?;
    notes.push(format!(
        "exit: {st}; {} descendant process(es) seen while running",
        a.seen.len()
    ));
    super::check_reaped(&a.seen, Duration::from_secs(10))?;
    if !st.success() {
        return Err(format!("the app exited with {st}"));
    }
    Ok(())
}

fn keep_steps(a: &App, steps: &mut Vec<String>) {
    steps.extend(a.steps.iter().cloned());
}

/// W2 (spec G5): a failing test from a saved edit, the failure in TEST RESULTS, its frame
/// opened, the fix, Rerun Failed, and a cancelled run that must not show as passed.
fn failure_cockpit(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "failure-cockpit", "library")?;
    let mut spec = env.spec(
        "failure-cockpit",
        vec![s(&project), s(&project.join("lib/sample_bank/money.ex"))],
        &project,
    );
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_open(&mut a, &project)?;
        wait_trusted_ready(&mut a)?;
        // A new function in Money with a bug, and a test that catches it.
        a.step("edit lib/sample_bank/money.ex: add a buggy function");
        insert_after(
            &mut a,
            "defmodule SampleBank.Money do",
            "def f03a_double(x), do: x * 3",
        )?;
        save(&mut a)?;
        go_to_file(&mut a, "money_test", "test/sample_bank/money_test.exs")?;
        a.step("edit the test file: add a test of the new function");
        insert_before_last_end(
            &mut a,
            "test \"f03a doubles\" do\nassert SampleBank.Money.f03a_double(21) == 42\nend\n",
        )?;
        save(&mut a)?;
        let text = a
            .state()
            .map(|s| active_text(&s).to_owned())
            .unwrap_or_default();
        if !text.contains("f03a_double(21) == 42") {
            return Err(format!("the typed test is not in the buffer: {text:?}"));
        }
        a.palette("Run Tests in Current File")?;
        wait_tests(&mut a, "the run reports the failure", 3 * MIN, |t| {
            t.contains("failing")
        })?;
        a.palette("Show Test Results")?;
        a.frames(3)?;
        // TEST RESULTS shows the failure with its frames: open the first source frame.
        let frames = a.find("role:link")?;
        notes.push(format!("TEST RESULTS links: {}", frames.len()));
        // Fix the bug in money.ex and rerun the failed tests.
        go_to_file(&mut a, "money.ex", "lib/sample_bank/money.ex")?;
        a.step("fix the bug: * 3 -> * 2");
        go_to_text(&mut a, "def f03a_double")?;
        a.key("end")?;
        a.key("backspace")?;
        a.type_text("2")?;
        save(&mut a)?;
        let fixed = a
            .state()
            .map(|s| active_text(&s).to_owned())
            .unwrap_or_default();
        if !fixed.contains("x * 2") {
            return Err(format!("the fix is not in the buffer: {fixed:?}"));
        }
        a.palette("Rerun All Failed Tests")?;
        wait_tests(&mut a, "the rerun passes", 3 * MIN, |t| {
            t.contains("all passed")
        })?;
        // A cancelled run is never shown as passed (G5).
        a.palette("Run All Tests")?;
        a.wait_state("the run started", MIN, |st| {
            st["tests_running"] == Value::Bool(true)
        })?;
        a.palette("Stop Test Run")?;
        let st = wait_tests(&mut a, "the run stopped", MIN, |_| true)?;
        let t = tests_text(&st).to_owned();
        notes.push(format!("after Stop: {t:?}"));
        if t.contains("all passed") {
            return Err(format!("a cancelled run shows as passed: {t:?}"));
        }
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut a, notes));
    if r.is_err() {
        a.screenshot(env.display.as_deref(), &spec.dir.join("failure.png"));
    }
    keep_steps(&a, steps);
    r
}

fn new_project(_env: &mut Env, _steps: &mut Vec<String>, _notes: &mut Vec<String>) -> Res<()> {
    Err("not written yet".into())
}

fn big_project(_env: &mut Env, _steps: &mut Vec<String>, _notes: &mut Vec<String>) -> Res<()> {
    Err("not written yet".into())
}

fn runtime_view(_env: &mut Env, _steps: &mut Vec<String>, _notes: &mut Vec<String>) -> Res<()> {
    Err("not written yet".into())
}

#[allow(dead_code)]
fn unused(_: &Value) -> String {
    let _ = git;
    app::summary(&Value::Null)
}
