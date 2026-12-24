//! Hardening batch X: leaving a folder while work runs, and a rename reported while a
//! reread is in flight.
//!
//! - `leave-asks-first` (ADR 1250): with `sleep 600` in the terminal, the window's ×
//!   (`WM_DELETE_WINDOW`, Linux under Xvfb), Open Folder onto another folder (the folder
//!   picker's answer through a driver command) and Quit each ask first, naming what ends;
//!   with unsaved files too it is one question, never two in a row; Cancel keeps
//!   everything, the answer that goes ahead ends the work and leaves no process. With
//!   nothing running nothing is asked. On main each ended the `sleep` without asking.
//!   While the quit question is open, the × and Open Folder ask nothing more (ADR 1283).
//! - `rename-during-read` (ADR 1252): a clean file another program changes is being
//!   reread (held by the reload gate) when it is renamed: the tab follows the rename, and
//!   a save writes the new name. On main the rename was dropped while the read was in
//!   flight: the tab said the file was deleted, and a save recreated the old name. Then two
//!   renames in a row during a held reread (ADR 1282): the tab follows the last name.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::Env;
use super::app::App;
use super::flows::{
    go_to_file, insert_after, keep_steps, project_copy, s, save, wait_open, wait_typed,
};
use super::procs;
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);

/// How many terminal tabs there are.
fn terminal_tabs(st: &Value) -> usize {
    st["terminal"]["tabs"].as_array().map_or(0, Vec::len)
}

/// The app's `sleep 600`, if it runs.
pub(super) fn sleeper(a: &App) -> Option<procs::Proc> {
    procs::descendants(a.pid)
        .into_iter()
        .find(|p| p.args == "sleep 600")
}

/// Show Terminal, `sleep 600` in it, and wait until it runs.
pub(super) fn sleep_in_terminal(a: &mut App) -> Res<procs::Proc> {
    a.palette("Show Terminal")?;
    a.wait_state("one terminal tab", MIN, |st| terminal_tabs(st) == 1)?;
    std::thread::sleep(Duration::from_secs(2));
    a.ok("type sleep 600")?;
    a.key("enter")?;
    let until = std::time::Instant::now() + MIN;
    loop {
        if let Some(p) = sleeper(a) {
            // The shell has handed the terminal to it.
            std::thread::sleep(Duration::from_millis(500));
            return Ok(p);
        }
        if std::time::Instant::now() > until {
            return Err("sleep 600 did not start in the terminal".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The window's × (X11 only: the harness's Xvfb).
#[cfg(unix)]
fn close_button(a: &mut App, display: Option<&str>) -> Res<()> {
    a.step("the window's close button (WM_DELETE_WINDOW)");
    let d = display.ok_or("no X display to send the close to")?;
    super::x11::close_windows_of(d, a.pid).map(drop)
}

#[cfg(not(unix))]
fn close_button(_: &mut App, _: Option<&str>) -> Res<()> {
    Err("the window's close button is sent through X11".into())
}

/// Waits for the quit question; checks what it names.
fn quit_asked(a: &mut App, question: &str, unsaved: &str) -> Res<()> {
    let st = a.wait_state("the quit question", MIN, |st| {
        st["shown"]["quit_answer"] == ""
            && st["shown"]["quit_question"].is_string()
            && st["dialog"] == Value::Bool(true)
    })?;
    let (q, u) = (
        st["shown"]["quit_question"].as_str().unwrap_or_default(),
        st["shown"]["quit_unsaved"].as_str().unwrap_or_default(),
    );
    if q != question || u != unsaved {
        return Err(format!("the question: {q:?}, unsaved: {u:?}"));
    }
    Ok(())
}

/// Cancel kept the app, its terminal and its `sleep`.
fn kept(a: &mut App, answer_key: &str, sleep: &procs::Proc) -> Res<()> {
    let key = answer_key.to_owned();
    a.wait_state("Cancel answered", MIN, move |st| {
        st["shown"][&key] == "Cancel" && st["dialog"] == Value::Bool(false)
    })?;
    std::thread::sleep(Duration::from_secs(1));
    let st = a.state().unwrap_or_default();
    if !a.running() || terminal_tabs(&st) != 1 || !procs::alive(sleep) {
        return Err(format!(
            "Cancel ended the work: app running {}, terminal {}, sleep alive {}",
            a.running(),
            st["terminal"],
            procs::alive(sleep)
        ));
    }
    Ok(())
}

/// The app exited cleanly after an answer, leaving no process.
fn exited_clean(a: &mut App, notes: &mut Vec<String>) -> Res<()> {
    super::track_descendants(a.pid, &mut a.seen);
    let st = a.wait_exit(MIN)?;
    notes.push(format!("exit: {st}"));
    if !st.success() {
        return Err(format!("the app exited with {st}"));
    }
    super::check_reaped(&a.seen, Duration::from_secs(10))
}

fn finish(
    env: &Env,
    a: &mut App,
    dir: &Path,
    n: u32,
    r: Res<()>,
    steps: &mut Vec<String>,
) -> Res<()> {
    if r.is_err() && a.running() {
        a.screenshot(
            env.display.as_deref(),
            &dir.join(format!("failure-{n}.png")),
        );
        let _ = a.kill();
    }
    keep_steps(a, steps);
    r
}

/// `leave-asks-first`.
pub fn leave_asks_first(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    if !cfg!(target_os = "linux") || env.display.is_none() {
        notes.push("skipped: the window's close button is sent through X11 (Linux)".into());
        return Ok(());
    }
    let first = project_copy(env, "leave-asks-first", "library")?;
    let second = env.work.join("leave-asks-first").join("second");
    std::fs::create_dir_all(&second).map_err(|e| e.to_string())?;
    let second = std::fs::canonicalize(&second).map_err(|e| e.to_string())?;
    let money = first.join("lib/sample_bank/money.ex");
    let mut spec = env.spec("leave-asks-first", vec![s(&first), s(&money)], &first);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let display = env.display.clone();

    // 1. The close button and Open Folder while the terminal runs a command.
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_open(&mut a, &first)?;
        let sleep = sleep_in_terminal(&mut a)?;
        close_button(&mut a, display.as_deref())?;
        quit_asked(&mut a, "Closing Iridis ends 1 terminal.", "")?;
        notes.push("the close button asked: Closing Iridis ends 1 terminal.".into());
        a.wait_find("id:quit-cancel", MIN)?;
        a.click_id("quit-cancel")?;
        kept(&mut a, "quit_answer", &sleep)?;

        let opens = a.log_count("opening folder");
        a.driver(&format!("open-folder {}", s(&second)))?;
        let st = a.wait_state("Open Folder asks first", MIN, |st| {
            st["shown"]["leave_answer"] == ""
                && st["shown"]["leave_question"].is_string()
                && st["dialog"] == Value::Bool(true)
        })?;
        let q = st["shown"]["leave_question"].as_str().unwrap_or_default();
        if q != "Opening another folder ends 1 terminal." {
            return Err(format!("the question: {q:?}"));
        }
        notes.push(format!("Open Folder asked: {q}"));
        a.wait_find("id:leave-cancel", MIN)?;
        a.click_id("leave-cancel")?;
        kept(&mut a, "leave_answer", &sleep)?;
        let first_s = s(&first);
        let st = a.state().unwrap_or_default();
        if a.log_count("opening folder") != opens || st["root"].as_str() != Some(&first_s) {
            return Err(format!(
                "Cancel opened the folder anyway: root {}",
                st["root"]
            ));
        }

        a.driver(&format!("open-folder {}", s(&second)))?;
        a.wait_state("Open Folder asks again", MIN, |st| {
            st["shown"]["leave_answer"] == "" && st["dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:leave-confirm", MIN)?;
        a.click_id("leave-confirm")?;
        let second_s = s(&second);
        a.wait_state(
            "the other folder open, the terminal ended",
            MIN,
            move |st| {
                st["shown"]["leave_answer"] == "Open"
                    && st["root"].as_str() == Some(second_s.as_str())
                    && terminal_tabs(st) == 0
            },
        )?;
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while procs::alive(&sleep) {
            if std::time::Instant::now() > until {
                return Err("the sleep outlived the folder it ran in".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        // The other folder is not trusted: Restricted Mode.
        a.wait_state("the trust question", MIN, |st| {
            st["trust_dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:trust-keep-restricted", MIN)?;
        a.click_id("trust-keep-restricted")?;
        a.wait_state("restricted mode", MIN, |st| {
            st["trust_dialog"] == Value::Bool(false)
        })?;
        // Nothing running, nothing unsaved: the close button closes at once.
        close_button(&mut a, display.as_deref())?;
        exited_clean(&mut a, notes)
    })();
    finish(env, &mut a, &spec.dir, 0, r, steps)?;

    // 2. Quit and the close button with unsaved text and a running command: one question.
    let marker = "# batch X: saved by the quit question";
    let mut a = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        wait_open(&mut a, &first)?;
        let sleep = sleep_in_terminal(&mut a)?;
        go_to_file(&mut a, "money.ex", "lib/sample_bank/money.ex")?;
        insert_after(&mut a, "defmodule", marker)?;
        a.step("Quit (Ctrl/Cmd+Q)");
        a.key("secondary-q")?;
        quit_asked(
            &mut a,
            "Quitting ends 1 terminal.",
            "You have 1 unsaved file.",
        )?;
        a.wait_find("id:quit-cancel", MIN)?;
        a.click_id("quit-cancel")?;
        kept(&mut a, "quit_answer", &sleep)?;
        let st = a.state().unwrap_or_default();
        if st["active"]["dirty"] != Value::Bool(true) {
            return Err("Cancel lost the unsaved text".into());
        }
        close_button(&mut a, display.as_deref())?;
        quit_asked(
            &mut a,
            "Closing Iridis ends 1 terminal.",
            "You have 1 unsaved file.",
        )?;
        a.wait_find("id:quit-save", MIN)?;
        a.click_to_exit("quit-save");
        // No second question (GPUI's unsaved-files prompt): the app exits.
        exited_clean(&mut a, notes)
    })();
    finish(env, &mut a, &spec.dir, 1, r, steps)?;
    let disk = std::fs::read_to_string(&money).map_err(|e| e.to_string())?;
    if !disk.contains(marker) {
        return Err("Save All in the quit question did not save the file".into());
    }
    notes.push(
        "unsaved text and a running command: one question; Save All saved, then closed".into(),
    );

    // 3. Quit while the terminal runs a command, nothing unsaved: Cancel or Quit.
    let mut a = App::start(&spec, 2)?;
    let r = (|| -> Res<()> {
        wait_open(&mut a, &first)?;
        sleep_in_terminal(&mut a)?;
        a.step("Quit (Ctrl/Cmd+Q)");
        a.key("secondary-q")?;
        quit_asked(&mut a, "Quitting ends 1 terminal.", "")?;
        // While the question is open, the window's × and Open Folder ask nothing more
        // (ADR 1283). On main each stacked a question of its own.
        let asked = a.log_count("asking first");
        close_button(&mut a, display.as_deref())?;
        a.driver(&format!("open-folder {}", s(&second)))?;
        std::thread::sleep(Duration::from_secs(2));
        let more = a.log_count("asking first") - asked;
        if more != 0 {
            return Err(format!(
                "{more} more question(s) while the quit question was open"
            ));
        }
        notes.push("the × and Open Folder while the quit question was open: no second".into());
        a.wait_find("id:quit-confirm", MIN)?;
        a.click_to_exit("quit-confirm");
        exited_clean(&mut a, notes)
    })();
    finish(env, &mut a, &spec.dir, 2, r, steps)
}

/// `rename-during-read`.
pub fn rename_during_read(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = project_copy(env, "rename-during-read", "library")?;
    let from = project.join("lib/sample_bank/account.ex");
    let to = project.join("lib/sample_bank/account_moved.ex");
    let mut spec = env.spec("rename-during-read", vec![s(&project), s(&from)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let gate = spec.dir.join("reload-gate");
    spec.env
        .push(("IRIDIS_JOURNEY_RELOAD_GATE".into(), s(&gate)));
    let held = spec.dir.join("reload-gate.held");
    let marker = "# batch X: saved after the rename";
    super::alpha::drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        go_to_file(a, "account.ex", "lib/sample_bank/account.ex")?;
        let text = std::fs::read_to_string(&from).map_err(|e| e.to_string())?;
        // Another program changes the clean file: its reread is held after reading.
        std::fs::write(&gate, "").map_err(|e| e.to_string())?;
        a.step("another program changes account.ex; the reread is held");
        let theirs = format!("# changed by another program\n{text}");
        std::fs::write(&from, &theirs).map_err(|e| e.to_string())?;
        let until = std::time::Instant::now() + MIN;
        while !held.exists() {
            if std::time::Instant::now() > until {
                let _ = std::fs::remove_file(&gate);
                return Err("no reread of account.ex started".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        a.step("rename account.ex to account_moved.ex while the reread is held");
        std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
        // The watcher reports the rename while the read is in flight.
        std::thread::sleep(Duration::from_secs(2));
        let _ = std::fs::remove_file(&gate);
        let to_s = s(&to);
        let st = a.wait_state("the tab follows the rename", MIN, move |st| {
            st["active"]["path"].as_str() == Some(to_s.as_str())
        });
        if let Err(e) = st {
            let now = a.state().unwrap_or_default();
            return Err(format!(
                "{e}; tab {} deleted on disk {}",
                now["active"]["path"], now["active"]["deleted_on_disk"]
            ));
        }
        insert_after(a, "defmodule", marker)?;
        wait_typed(a, marker)?;
        save(a)?;
        if from.exists() {
            return Err("saving recreated account.ex beside account_moved.ex".into());
        }
        let disk = std::fs::read_to_string(&to).map_err(|e| e.to_string())?;
        if !disk.contains(marker) || !disk.contains("# changed by another program") {
            return Err("account_moved.ex does not hold the reloaded and saved text".into());
        }
        notes.push(
            "a rename during a held reread: the tab followed it, the save went to the new name"
                .into(),
        );
        // Two renames in a row during a held reread, each in its own batch (ADR 1282): the
        // tab follows the last name. On main the second batch (b → c) did not touch the
        // tab's path, so the tab followed b, a name that no longer existed, and a save
        // created it beside c.
        let b = project.join("lib/sample_bank/account_b.ex");
        let c = project.join("lib/sample_bank/account_c.ex");
        let text = std::fs::read_to_string(&to).map_err(|e| e.to_string())?;
        std::fs::write(&gate, "").map_err(|e| e.to_string())?;
        a.step("another program changes account_moved.ex; the reread is held");
        let theirs = format!("# changed again by another program\n{text}");
        std::fs::write(&to, &theirs).map_err(|e| e.to_string())?;
        let until = std::time::Instant::now() + MIN;
        while !held.exists() {
            if std::time::Instant::now() > until {
                let _ = std::fs::remove_file(&gate);
                return Err("no reread of account_moved.ex started".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        a.step("rename account_moved.ex to account_b.ex, then account_b.ex to account_c.ex");
        std::fs::rename(&to, &b).map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_secs(2));
        std::fs::rename(&b, &c).map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_secs(2));
        let _ = std::fs::remove_file(&gate);
        let c_s = s(&c);
        let st = a.wait_state("the tab follows both renames", MIN, move |st| {
            st["active"]["path"].as_str() == Some(c_s.as_str())
        });
        if let Err(e) = st {
            let now = a.state().unwrap_or_default();
            return Err(format!(
                "{e}; tab {} deleted on disk {}",
                now["active"]["path"], now["active"]["deleted_on_disk"]
            ));
        }
        let second = "# batch AA: saved after two renames";
        insert_after(a, "defmodule", second)?;
        wait_typed(a, second)?;
        save(a)?;
        if b.exists() || to.exists() {
            return Err("saving recreated a name the file no longer has".into());
        }
        let disk = std::fs::read_to_string(&c).map_err(|e| e.to_string())?;
        if !disk.contains(second) || !disk.contains("# changed again by another program") {
            return Err("account_c.ex does not hold the reloaded and saved text".into());
        }
        notes.push("two renames during a held reread: the tab followed the last name".into());
        Ok(())
    })
}
