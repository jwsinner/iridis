//! The scripted journeys (F-03a scope, first bullet; ADR 0621).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::app::{App, active_text, tests_text};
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

/// F-03a's journeys, then the alpha features' (hardening batch B, [`super::alpha`]).
pub fn all_names() -> impl Iterator<Item = &'static str> {
    NAMES.iter().chain(super::alpha::NAMES).copied()
}

/// `cargo xtask journeys`.
pub fn run(opts: &Opts) -> Res<()> {
    let mut env = Env::new(opts, "journeys")?;
    let want = |n: &str| opts.only.is_empty() || opts.only.iter().any(|o| o == n);
    let mut outcomes: Vec<Outcome> = Vec::new();
    for name in all_names().filter(|n| want(n)) {
        let o = run_case(name, |steps, notes| match name {
            "failure-cockpit" => failure_cockpit(&mut env, steps, notes),
            "new-project" => new_project(&mut env, steps, notes),
            "big-project" => big_project(&mut env, steps, notes),
            "runtime-view" => runtime_view(&mut env, steps, notes),
            other => super::alpha::run_one(other, &mut env, steps, notes),
        });
        outcomes.push(o);
    }
    let redaction = run_case("redaction", |_, notes| redaction_check(&env, notes));
    outcomes.push(redaction);
    super::report(&env, "Journeys (F-03a, hardening batch B)", &outcomes, "")?;
    let failed = outcomes.iter().filter(|o| o.result.is_err()).count();
    if failed > 0 {
        return Err(format!("{failed} journey(s) failed"));
    }
    if !opts.keep {
        // Keep the report; drop the projects and data.
        for name in all_names() {
            let _ = super::remove_dir(&env.work.join(name));
        }
    }
    Ok(())
}

/// Files the IDE wrote anywhere under the work dir, except the projects themselves (the
/// canaries were seeded there) and the probe files (the harness's own).
pub(crate) fn redaction_check(env: &Env, notes: &mut Vec<String>) -> Res<()> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let rd = std::fs::read_dir(&env.work).map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let run = e.path();
        if !run.is_dir() {
            continue;
        }
        if run.join("data").is_dir() {
            dirs.push(run.join("data"));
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
pub(super) fn project_copy(env: &Env, run: &str, fixture: &str) -> Res<PathBuf> {
    let to = env.work.join(run).join("project");
    copy_tree(&util::root().join("fixtures").join(fixture), &to, false)?;
    env.canaries.seed_project(&to)?;
    git_init(&to)?;
    std::fs::canonicalize(&to).map_err(|e| e.to_string())
}

pub(super) fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Waits until the opened folder's first file is visible and the toolchain is resolved.
pub(super) fn wait_open(a: &mut App, root: &Path) -> Res<Value> {
    let root_s = s(root);
    a.wait_state("folder open, file visible", MIN, |st| {
        st["root"].as_str() == Some(root_s.as_str()) && st["ttw_s1"] == Value::Bool(true)
    })
}

pub(super) fn wait_trusted_ready(a: &mut App) -> Res<Value> {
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
pub(super) fn go_to_file(a: &mut App, query: &str, expect_suffix: &str) -> Res<Value> {
    a.step(&format!("go to file: {query}"));
    a.key("secondary-p")?;
    a.frames(2)?;
    a.ok(&format!("type {query}"))?;
    // The picker filters off the UI thread; let it settle.
    std::thread::sleep(Duration::from_millis(400));
    a.frames(2)?;
    a.key("enter")?;
    let suffix = expect_suffix.to_owned();
    // Open and focused: what is typed next goes into it.
    a.wait_state(
        &format!("{expect_suffix} active and focused"),
        MIN,
        move |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with(&suffix))
                && st["focus"] == "editor"
        },
    )
}

/// Saves the active file and waits until it is clean.
pub(super) fn save(a: &mut App) -> Res<Value> {
    a.step("save (Ctrl/Cmd+S)");
    a.key("secondary-s")?;
    a.wait_state("active file saved", MIN, |st| {
        st["active"]["dirty"] == Value::Bool(false)
    })
}

/// Puts the cursor at the start of line `line` (0-based) of the active editor.
pub(super) fn go_to_line(a: &mut App, line: u32) -> Res<()> {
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
pub(super) fn go_to_text(a: &mut App, needle: &str) -> Res<u32> {
    let st = a.state().ok_or("no probe state")?;
    let line = active_text(&st)
        .lines()
        .position(|l| l.contains(needle))
        .ok_or_else(|| format!("{needle:?} is not in the active file"))?;
    go_to_line(a, line as u32)?;
    Ok(line as u32)
}

/// The 0-based line of the active text containing `needle`.
pub(super) fn go_to_text_line(a: &App, needle: &str) -> Res<u32> {
    let st = a.state().ok_or("no probe state")?;
    active_text(&st)
        .lines()
        .position(|l| l.contains(needle))
        .map(|l| l as u32)
        .ok_or_else(|| format!("{needle:?} is not in the active file"))
}

/// Clicks the text input whose placeholder (label) or value satisfies `pred`, selects its
/// text and types `text` over it.
pub(super) fn fill_input(
    a: &mut App,
    what: &str,
    pred: impl Fn(&str, &str) -> bool,
    text: &str,
) -> Res<()> {
    a.step(&format!("fill {what}: {text}"));
    let inputs = a.find("role:textinput")?;
    let e = inputs
        .iter()
        .find(|e| {
            e["visible"] == Value::Bool(true)
                && pred(
                    e["label"].as_str().unwrap_or(""),
                    e["value"].as_str().unwrap_or(""),
                )
        })
        .ok_or_else(|| format!("no visible text input for {what}: {inputs:?}"))?
        .clone();
    let b = &e["bounds"];
    let (x, y) = (
        b["x"].as_f64().unwrap_or(0.0) + b["width"].as_f64().unwrap_or(0.0) / 2.0,
        b["y"].as_f64().unwrap_or(0.0) + b["height"].as_f64().unwrap_or(0.0) / 2.0,
    );
    a.ok(&format!("click {x:.0} {y:.0}"))?;
    a.key("secondary-a")?;
    a.ok(&format!("type {text}"))?;
    a.frames(2)
}

/// Types `text` on a new line after the first line containing `needle`.
pub(super) fn insert_after(a: &mut App, needle: &str, text: &str) -> Res<()> {
    go_to_text(a, needle)?;
    a.key("end")?;
    a.key("enter")?;
    a.type_text(text)?;
    a.key("escape")?;
    wait_typed(a, text)
}

/// Waits until every line of `text` (indentation aside) is in the active buffer. The
/// driver answers a key before the window has handled it; a slow frame (the debug build
/// drawing a busy terminal under Xvfb's software renderer) leaves keys queued, and a save
/// sent at once would save the text without them.
pub(super) fn wait_typed(a: &mut App, text: &str) -> Res<()> {
    let lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    a.wait_state("the typed text is in the buffer", MIN, move |st| {
        let t = active_text(st);
        lines.iter().all(|l| t.contains(l.as_str()))
    })
    .map(drop)
}

/// Types `text` on new lines just before the module's last `end` (the file's last line
/// that is exactly `end`).
pub(super) fn insert_before_last_end(a: &mut App, text: &str) -> Res<()> {
    let st = a.state().ok_or("no probe state")?;
    let lines: Vec<&str> = active_text(&st).lines().collect();
    let line = lines
        .iter()
        .rposition(|l| *l == "end")
        .ok_or("no closing `end` in the active file")?;
    go_to_line(a, line as u32)?;
    a.type_text(text)?;
    a.key("escape")?;
    wait_typed(a, text)
}

/// Waits for a finished test run whose status bar text satisfies `pred`, started after
/// `since` (a status text seen before the run).
pub(super) fn wait_tests(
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
pub(super) fn quit_clean(a: &mut App, notes: &mut Vec<String>) -> Res<()> {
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

pub(super) fn keep_steps(a: &App, steps: &mut Vec<String>) {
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
        // Run All Tests as soon as the folder is trusted and its tests are listed, while the
        // toolchain and the IDE's ExUnit formatter may still be getting ready: the run waits
        // for them instead of being dropped (ADR 1002).
        // The command is typed into the palette first and Enter is pressed as soon as the
        // tests are listed (~0.2 s), well before the formatter is compiled (~0.8 s).
        a.key("secondary-shift-p")?;
        a.frames(2)?;
        a.ok("type Run All Tests")?;
        a.frames(3)?;
        let st = a.wait_state("trusted, tests listed", 2 * MIN, |st| {
            st["trusted"] == Value::Bool(true) && st["tests_ready"] == Value::Bool(true)
        })?;
        let blocked = st["tests_blocked"].clone();
        a.key("enter")?;
        let st = a.wait_state("Run All Tests queued or started", MIN, |st| {
            !st["tests_queued"].is_null()
                || st["tests_running"] == Value::Bool(true)
                || tests_text(st).contains("passed")
                || tests_text(st).contains("failing")
        })?;
        let queued = st["tests_queued"].clone();
        notes.push(format!(
            "Run All Tests at once: runs were {}; queued: {queued}",
            if blocked.is_null() {
                "ready (the formatter won the race)".to_owned()
            } else {
                format!("blocked ({blocked})")
            },
        ));
        wait_tests(&mut a, "the early Run All Tests ran", 3 * MIN, |t| {
            t.contains("passed") || t.contains("failing")
        })?;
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
        // Show Test Results gives the panel the keyboard (ADR 1044); Escape gives it back.
        a.key("escape")?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        // TEST RESULTS shows the failure (the first failing test, with nothing selected):
        // its location opens the test, "Open assertion" the failing line. Lines are 1-based.
        let assert_line = go_to_text_line(&a, "f03a_double(21) == 42")? + 1;
        let test_line = go_to_text_line(&a, "test \"f03a doubles\" do")? + 1;
        a.wait_find("id:fail-loc", MIN)?;
        for (id, want, what) in [
            ("fail-loc", test_line, "the failure's location"),
            ("fail-open-assertion", assert_line, "Open assertion"),
        ] {
            // Away from the target first, so a click that does nothing cannot pass.
            a.key("secondary-home")?;
            a.wait_state("the cursor on line 1", MIN, |st| {
                st["active"]["cursor_line"].as_u64() == Some(1)
            })?;
            a.step(&format!("click {what}"));
            a.click_id(id)?;
            let st = a.wait_state(&format!("{what} shows line {want}"), MIN, |st| {
                st["active"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("test/sample_bank/money_test.exs"))
                    && st["active"]["cursor_line"].as_u64() != Some(1)
            });
            let at = st
                .as_ref()
                .ok()
                .and_then(|st| st["active"]["cursor_line"].as_u64());
            notes.push(format!("{what}: line {at:?} (want {want})"));
            if at != Some(u64::from(want)) {
                return Err(format!("{what} opened line {at:?}, want line {want}"));
            }
        }
        // Fix the bug in money.ex and rerun the failed tests.
        go_to_file(&mut a, "money.ex", "lib/sample_bank/money.ex")?;
        a.step("fix the bug: * 3 -> * 2");
        go_to_text(&mut a, "def f03a_double")?;
        a.key("end")?;
        a.key("backspace")?;
        a.type_text("2")?;
        wait_typed(&mut a, "x * 2")?;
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
        // A cancelled run is never shown as passed (G5). A slow test keeps the run going
        // until Stop arrives (the suite alone takes about a second).
        go_to_file(&mut a, "money_test", "test/sample_bank/money_test.exs")?;
        insert_before_last_end(
            &mut a,
            "test \"f03a slow\" do\nProcess.sleep(30_000)\nend\n",
        )?;
        save(&mut a)?;
        a.palette("Run All Tests")?;
        a.wait_state("the run started", MIN, |st| {
            st["tests_running"] == Value::Bool(true)
        })?;
        std::thread::sleep(Duration::from_secs(2));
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

/// New project → add a dependency → test → run → reload → commit (W12, C-10, C-16).
fn new_project(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    env.hex()?;
    let home = env.work.join("new-project").join("home");
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let home = std::fs::canonicalize(&home).map_err(|e| e.to_string())?;
    let app_dir = home.join("f03a_app");
    let mut spec = env.spec("new-project", vec![s(&home)], &home);
    // Go to File over the fetch panel: the focus check after the panel closes runs once
    // the file is active and before it is drawn, the order a loaded host gave it (ADR 1231).
    spec.env
        .push(("IRIDIS_JOURNEY_LATE_FOCUS_CHECK".into(), "1".into()));
    // Every file opened in a tab is read 300 ms late, as on a loaded host: mix.exs, opened
    // behind the fetch panel, takes the keyboard after the frames that follow (ADR 1264).
    spec.env
        .push(("IRIDIS_JOURNEY_SLOW_OPEN_MS".into(), "300".into()));
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        // An untrusted folder: the trust dialog, answered "Open in Restricted Mode".
        a.wait_state("the trust dialog for the empty folder", MIN, |st| {
            st["trust_dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:trust-keep-restricted", MIN)?;
        a.click_id("trust-keep-restricted")?;
        a.wait_state("restricted mode", MIN, |st| {
            st["trust_dialog"] == Value::Bool(false) && st["trusted"] == Value::Bool(false)
        })?;
        // New Project: Elixir (`mix new`), name f03a_app, in the open folder.
        a.palette("New Project…")?;
        a.wait_state("the New Project page", MIN, |st| st["aux"] == "new_project")?;
        a.wait_find("id:np-kind-mix", MIN)?;
        a.click_id("np-kind-mix")?;
        a.frames(2)?;
        fill_input(&mut a, "the project name", |_, v| v == "my_app", "f03a_app")?;
        let loc = s(&home);
        let found = a
            .find("role:textinput")?
            .iter()
            .any(|e| e["value"].as_str() == Some(loc.as_str()));
        if !found {
            fill_input(
                &mut a,
                "the location",
                |_, v| v.starts_with('/') || v.contains('\\'),
                &loc,
            )?;
        }
        a.wait_find("id:np-create", MIN)?;
        a.click_id("np-create")?;
        let app_s = s(&app_dir);
        a.wait_state("the new project open and trusted", 3 * MIN, move |st| {
            st["root"].as_str() == Some(app_s.as_str()) && st["trusted"] == Value::Bool(true)
        })?;
        wait_trusted_ready(&mut a)?;
        if !app_dir.join("mix.exs").is_file() {
            return Err("mix new wrote no mix.exs".into());
        }
        // Add jason from the PACKAGES search (local Hex repository), fetched by Mix.
        a.palette("Search Hex Packages")?;
        fill_input(
            &mut a,
            "the hex.pm search",
            |l, _| l == "Search hex.pm",
            "jason",
        )?;
        a.wait_find("id:hex-row-0", MIN)?;
        a.click_id("hex-row-0")?;
        a.wait_state("the package view", MIN, |st| st["aux"] == "package")?;
        a.wait_find("id:hex-preview", MIN)?;
        a.click_id("hex-preview")?;
        a.wait_find("id:hex-apply", MIN)?;
        a.click_id("hex-apply")?;
        a.wait_state("the fetch panel", MIN, |st| st["aux"] == "fetch")?;
        a.wait_find("id:fetch-compile", 3 * MIN)?;
        let mix_exs =
            std::fs::read_to_string(app_dir.join("mix.exs")).map_err(|e| e.to_string())?;
        let lock = std::fs::read_to_string(app_dir.join("mix.lock")).unwrap_or_default();
        if !mix_exs.contains("{:jason, \"~> 1.4\"}") || !lock.contains("\"jason\"") {
            return Err(format!(
                "jason not added and locked: mix.exs {mix_exs:?}, mix.lock {lock:?}"
            ));
        }
        notes.push("jason 1.4.5 added from the local Hex repository and locked".into());
        // A test that uses the new dependency.
        go_to_file(&mut a, "f03a_app_test", "test/f03a_app_test.exs")?;
        insert_after(
            &mut a,
            "use ExUnit.Case",
            "test \"f03a jason is there\" do\nassert Jason.version() == \"1.4.5\"\nend",
        )?;
        save(&mut a)?;
        a.palette("Run All Tests")?;
        wait_tests(&mut a, "all tests pass", 3 * MIN, |t| {
            t.contains("all passed")
        })?;
        // Run in IEx, edit, save, Recompile: the running VM loads the change (C-10).
        a.palette("Run in IEx")?;
        a.wait_state("the IEx run attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        go_to_file(&mut a, "lib/f03a_app.ex", "lib/f03a_app.ex")?;
        // `hello/0`'s body (the first `:world` is the doctest's).
        go_to_text(&mut a, "def hello do")?;
        a.key("down")?;
        a.key("end")?;
        a.type_text("d")?;
        wait_typed(&mut a, ":worldd")?;
        save(&mut a)?;
        let text = a
            .state()
            .map(|s| active_text(&s).to_owned())
            .unwrap_or_default();
        if !text.contains(":worldd") {
            return Err(format!("the edit is not in the buffer: {text:?}"));
        }
        // Starting is not reloading: the boot compile must not count (it did, F-03a).
        let boots = a.log_count("loaded the change");
        if boots > 0 {
            return Err(format!(
                "the IEx boot compile was reported as {boots} reload(s) before any change"
            ));
        }
        // IEx needs its prompt idle before `recompile` is typed.
        std::thread::sleep(Duration::from_secs(2));
        a.palette("Recompile in IEx")?;
        a.wait_log_after("loaded the change", boots, 2 * MIN)?;
        let st = a.wait_state("the console shows the reload", MIN, |st| {
            st["runtime"]["run"]["reload"]
                .as_str()
                .is_some_and(|b| b.starts_with("reloaded"))
        });
        if let Ok(st) = st {
            notes.push(format!("reload badge: {}", st["runtime"]["run"]["reload"]));
        }
        a.palette("Stop App")?;
        let st = a.wait_state("the run stopped", MIN, |st| {
            st["runtime"]["run"]["alive"] != Value::Bool(true)
        })?;
        let left = st["runtime"]["run"]["remaining"].clone();
        if left.as_array().is_some_and(|l| !l.is_empty()) {
            return Err(format!("owned processes left after Stop: {left}"));
        }
        // Commit from the TERMINAL, as a user would; the status bar follows the new repository.
        a.palette("Show Terminal")?;
        std::thread::sleep(Duration::from_secs(2));
        a.ok("type git init -q -b main && git add -A && git -c user.name=journey -c user.email=journey@example.invalid commit -qm first && echo F03A-COMMITTED")?;
        a.key("enter")?;
        let deadline = std::time::Instant::now() + MIN;
        while git(&app_dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
            if std::time::Instant::now() > deadline {
                return Err("the commit typed in the terminal did not happen".into());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let files = git(&app_dir, &["show", "--name-only", "--format=", "HEAD"])?;
        for f in [
            "mix.exs",
            "mix.lock",
            "lib/f03a_app.ex",
            "test/f03a_app_test.exs",
        ] {
            if !files.lines().any(|l| l == f) {
                return Err(format!("{f} is not in the commit: {files}"));
            }
        }
        let st = a.wait_state(
            "the status bar shows the new repository, clean",
            MIN,
            |st| st["status"]["git"]["changed"] == 0,
        );
        match st {
            Ok(st) => notes.push(format!("git item: {}", st["status"]["git"])),
            Err(e) => return Err(format!("after the commit: {e}")),
        }
        refresh_asks_first(&mut a, &app_dir, notes)?;
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut a, notes));
    if r.is_err() {
        a.screenshot(env.display.as_deref(), &spec.dir.join("failure.png"));
    }
    keep_steps(&a, steps);
    r
}

/// How many terminal tabs there are.
fn terminal_tabs(st: &Value) -> usize {
    st["terminal"]["tabs"].as_array().map_or(0, Vec::len)
}

/// Refresh Project while the terminal runs a command asks first, naming what ends (ADR
/// 1230): Cancel keeps the shell and its command, Refresh ends them, and with nothing
/// running it refreshes without asking.
fn refresh_asks_first(a: &mut App, app_dir: &Path, notes: &mut Vec<String>) -> Res<()> {
    a.step("refresh project while the terminal runs a command");
    a.wait_state("one terminal tab", MIN, |st| terminal_tabs(st) == 1)?;
    a.ok("type sleep 600")?;
    a.key("enter")?;
    std::thread::sleep(Duration::from_secs(1));
    let opens = a.log_count("opening folder");
    a.palette("Refresh Project")?;
    let st = a.wait_state("Refresh Project asks first", MIN, |st| {
        st["shown"]["refresh_answer"] == ""
            && st["shown"]["refresh_question"].is_string()
            && st["dialog"] == Value::Bool(true)
    })?;
    let q = st["shown"]["refresh_question"].as_str().unwrap_or_default();
    if q != "Refresh Project ends 1 terminal." {
        return Err(format!("the question: {q:?}"));
    }
    notes.push(format!("refresh asked: {q}"));
    a.wait_find("id:refresh-cancel", MIN)?;
    a.click_id("refresh-cancel")?;
    a.wait_state("Cancel answered", MIN, |st| {
        st["shown"]["refresh_answer"] == "Cancel" && st["dialog"] == Value::Bool(false)
    })?;
    std::thread::sleep(Duration::from_secs(1));
    let st = a.state().unwrap_or_default();
    if a.log_count("opening folder") != opens || terminal_tabs(&st) != 1 {
        return Err(format!(
            "Cancel refreshed anyway: terminal {}",
            st["terminal"]
        ));
    }
    a.palette("Refresh Project")?;
    a.wait_state("Refresh Project asks again", MIN, |st| {
        st["shown"]["refresh_answer"] == ""
    })?;
    a.wait_find("id:refresh-confirm", MIN)?;
    a.click_id("refresh-confirm")?;
    let root = s(app_dir);
    a.wait_state(
        "the project refreshed, its terminal ended",
        MIN,
        move |st| {
            st["shown"]["refresh_answer"] == "Refresh"
                && st["root"].as_str() == Some(root.as_str())
                && terminal_tabs(st) == 0
        },
    )?;
    if a.log_count("opening folder") != opens + 1 {
        return Err("Refresh did not reopen the folder once".into());
    }
    // Nothing running now: no question.
    a.palette("Refresh Project")?;
    let deadline = std::time::Instant::now() + MIN;
    while a.log_count("opening folder") < opens + 2 {
        if std::time::Instant::now() > deadline {
            return Err("an idle Refresh Project did not refresh".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let st = a.state().unwrap_or_default();
    if st["shown"]["refresh_answer"] != "Refresh" {
        return Err(format!(
            "an idle Refresh Project asked: {}",
            st["shown"]["refresh_question"]
        ));
    }
    Ok(())
}

/// phoenix-with-deps (hex.pm's own app, 1,488 source files and 156 deps): trust from the
/// dialog, project search, a module rename across the project, format, undo.
fn big_project(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let src = match crate::fixtures::fixture_paths::project("phoenix-with-deps") {
        Ok(p) => p,
        Err(e) => {
            return Err(format!(
                "phoenix-with-deps is not fetched ({e}): `cargo xtask fixtures fetch phoenix-with-deps`"
            ));
        }
    };
    let project = env.work.join("big-project").join("project");
    copy_tree(&src, &project, false)?;
    let _ = std::fs::remove_dir_all(project.join(".git"));
    crate::perf::e2e::link_dir(&src.join("deps"), &project.join("deps"))?;
    env.canaries.seed_project(&project)?;
    git(&project, &["init", "-q", "-b", "main"])?;
    std::fs::write(
        project.join(".git/info/exclude"),
        "deps/\n_build/\n.expert/\n",
    )
    .map_err(|e| e.to_string())?;
    git(&project, &["add", "-A"])?;
    git(&project, &["commit", "-q", "-m", "fixture"])?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let file = project.join("lib/hexpm/accounts/organizations.ex");
    let spec = env.spec("big-project", vec![s(&project), s(&file)], &project);
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        // G1: editable before trust; the dialog; Trust Folder.
        wait_open(&mut a, &project)?;
        a.wait_state("the trust dialog", MIN, |st| {
            st["trust_dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:trust-folder", MIN)?;
        a.click_id("trust-folder")?;
        a.wait_state("trusted", MIN, |st| st["trusted"] == Value::Bool(true))?;
        // Search the project.
        a.palette("Find in Project")?;
        fill_input(
            &mut a,
            "the project search",
            |l, _| l == "Search",
            "Hexpm.Accounts.Organizations",
        )?;
        a.key("enter")?;
        let st = a.wait_state("search results", MIN, |st| {
            st["search"]["lines"].as_u64().unwrap_or(0) > 0
        })?;
        notes.push(format!(
            "search: {} lines in {} files",
            st["search"]["lines"], st["search"]["files"]
        ));
        let before = count_in(&project.join("lib"), "Hexpm.Accounts.Organizations")
            + count_in(&project.join("test"), "Hexpm.Accounts.Organizations");
        notes.push(format!(
            "{before} occurrences of Hexpm.Accounts.Organizations in lib/ and test/"
        ));
        // Rename the module from its defmodule line (Shift+F6), type the new last part.
        go_to_file(
            &mut a,
            "accounts/organizations.ex",
            "lib/hexpm/accounts/organizations.ex",
        )?;
        go_to_text(&mut a, "defmodule Hexpm.Accounts.Organizations")?;
        a.key("end")?;
        for _ in 0..6 {
            a.key("left")?;
        }
        a.step("Rename Symbol (Shift+F6)");
        a.key("shift-f6")?;
        a.wait_state("the rename page", MIN, |st| st["aux"] == "refactor")?;
        a.frames(3)?;
        a.key("secondary-a")?;
        a.ok("type Hexpm.Accounts.Teams")?;
        a.click_when_enabled("rf-apply", 2 * MIN)?;
        a.wait_find("id:rf-undo", 2 * MIN)?;
        let teams = project.join("lib/hexpm/accounts/teams.ex");
        let deadline = std::time::Instant::now() + 2 * MIN;
        while !teams.is_file() || file.exists() {
            if std::time::Instant::now() > deadline {
                return Err("the rename did not move organizations.ex to teams.ex".into());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let left = count_in(&project.join("lib"), "Hexpm.Accounts.Organizations")
            + count_in(&project.join("test"), "Hexpm.Accounts.Organizations");
        let now = count_in(&project.join("lib"), "Hexpm.Accounts.Teams")
            + count_in(&project.join("test"), "Hexpm.Accounts.Teams");
        notes.push(format!(
            "after the rename: {left} old, {now} new references"
        ));
        if left > 0 || now == 0 {
            return Err(format!(
                "the rename left {left} references to the old name ({now} new)"
            ));
        }
        a.wait_state("the tab follows the move", MIN, |st| {
            st["tabs"].as_array().is_some_and(|t| {
                t.iter().any(|t| {
                    t["path"]
                        .as_str()
                        .is_some_and(|p| p.ends_with("accounts/teams.ex"))
                })
            })
        })?;
        // Undo puts every file back.
        a.palette("Undo Last Refactoring")?;
        let deadline = std::time::Instant::now() + MIN;
        loop {
            let status = git(&project, &["status", "--porcelain"])?;
            if status.trim().is_empty() {
                break;
            }
            if std::time::Instant::now() > deadline {
                return Err(format!("Undo Last Refactoring left changes: {status}"));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        // The tab follows the file back, and keeps the keyboard.
        // The rename page stays open after Undo; Done closes it.
        a.click_when_enabled("rf-done", MIN)?;
        a.wait_state("the tab follows the file back, focused", MIN, |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("lib/hexpm/accounts/organizations.ex"))
                && st["focus"] == "editor"
        })?;
        // Go to File lists the moved-back file at once: Undo re-reads the folders it
        // changed instead of waiting for the watcher's rescan (ADR 1004). Another file
        // first, so a stale list cannot pass by leaving the tab as it was.
        go_to_file(&mut a, "mix.exs", "/mix.exs")?;
        go_to_file(
            &mut a,
            "accounts/organizations.ex",
            "lib/hexpm/accounts/organizations.ex",
        )?;
        // Format a badly laid out function with the project's formatter.
        insert_after(
            &mut a,
            "defmodule Hexpm.Accounts.Organizations",
            "def   f03a_fmt( a ),do:   a",
        )?;
        // Expert formats with the project's plugins (Phoenix.LiveView.HTMLFormatter). The
        // `mix format` fallback refuses a plugin that is not compiled (it never compiles,
        // ADR 0360), and this copy has no `_build`.
        a.wait_state("Expert ready", 10 * MIN, |st| {
            st["status"]["expert"]
                .as_str()
                .is_some_and(|e| e.contains("ready"))
        })?;
        // "Expert: ready" comes before its engine has built the project; until then
        // Format Document says why it did not format. Retry as a user would.
        let t0 = std::time::Instant::now();
        let mut tries = 0;
        loop {
            tries += 1;
            a.palette("Format Document")?;
            let done = a.wait_state("the formatted text", Duration::from_secs(20), |st| {
                active_text(st).contains("def f03a_fmt(a), do: a")
            });
            if done.is_ok() {
                break;
            }
            if t0.elapsed() > 10 * MIN {
                return done.map(drop);
            }
        }
        notes.push(format!(
            "formatted after {tries} Format Document command(s), {:.0} s after Expert was ready",
            t0.elapsed().as_secs_f64()
        ));
        save(&mut a)?;
        let disk = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        if !disk.contains("def f03a_fmt(a), do: a") {
            return Err("the formatted function is not on disk".into());
        }
        let changed = git(&project, &["status", "--porcelain"])?;
        if changed.trim() != "M lib/hexpm/accounts/organizations.ex" {
            return Err(format!("format touched other files: {changed}"));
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

/// Occurrences of `needle` in the `.ex`/`.exs`/`.heex` files under `dir`.
fn count_in(dir: &Path, needle: &str) -> usize {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            n += count_in(&p, needle);
        } else if p
            .extension()
            .is_some_and(|x| x == "ex" || x == "exs" || x == "heex")
            && let Ok(t) = std::fs::read_to_string(&p)
        {
            // Whole names only: `Organizations` in `OrganizationsTest` is another module.
            n += t
                .match_indices(needle)
                .filter(|(i, _)| {
                    t[i + needle.len()..]
                        .chars()
                        .next()
                        .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
                })
                .count();
        }
    }
    n
}

/// The runtime view (W1, G6) on the OTP fixture: Run, the supervision tree and process
/// table, a process's state, Stop with nothing left behind.
fn runtime_view(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "runtime-view", "otp")?;
    let mut spec = env.spec("runtime-view", vec![s(&project)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        let root = s(&project);
        a.wait_state("folder open", MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
        })?;
        wait_trusted_ready(&mut a)?;
        a.palette("Run")?;
        a.wait_state("the run attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        a.palette("Show Runtime")?;
        let st = a.wait_state("the supervision tree", MIN, |st| {
            st["aux"] == "runtime" && st["runtime"]["tree_rows"].as_u64().unwrap_or(0) > 1
        })?;
        notes.push(format!("tree rows: {}", st["runtime"]["tree_rows"]));
        // Nothing was changed: the console must not say "reloaded" (it did, F-03a).
        let badge = st["runtime"]["run"]["reload"].as_str().unwrap_or("");
        if badge.starts_with("reloaded") {
            return Err(format!("a fresh run shows {badge:?} with no change made"));
        }
        a.step("open the PROCESSES tab");
        a.click_id("rt-tab-procs")?;
        a.wait_find("id:rt-proc-0", MIN)?;
        // The app's own processes (gen_servers: their state can be inspected).
        fill_input(
            &mut a,
            "the process search",
            |l, _| l == "Search name, PID or function",
            "OtpLab.Vault",
        )?;
        std::thread::sleep(Duration::from_millis(500));
        a.frames(3)?;
        a.step("select the first process in the table");
        // Its name, not its centre: the centre is the current function's source link.
        a.click_left("rt-proc-0")?;
        a.wait_find("id:rt-inspect", MIN)?;
        a.step("Inspect State");
        a.click_id("rt-inspect")?;
        a.wait_find("id:rt-ins-0", MIN)?;
        notes.push("the inspector shows the process's state".into());
        a.palette("Runtime: Refresh")?;
        a.frames(5)?;
        a.palette("Stop App")?;
        let st = a.wait_state("the run stopped", MIN, |st| {
            st["runtime"]["run"]["alive"] != Value::Bool(true)
        })?;
        let left = st["runtime"]["run"]["remaining"].clone();
        if left.as_array().is_some_and(|l| !l.is_empty()) {
            return Err(format!("owned processes left after Stop: {left}"));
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
