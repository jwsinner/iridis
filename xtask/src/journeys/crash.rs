//! Crash recovery (F-03a scope, third bullet; spec §9.2 "user work survives UI, host,
//! Expert and probe crashes", G7; ADR 0626): the IDE is killed (SIGKILL, by the pid this
//! harness started) mid-edit, mid-fetch and mid-generate, and Expert and the runtime VM
//! (which hosts the runtime helper) are killed under it. After each:
//!
//! - every process the IDE owned is gone (the crash reaper, ADR 0211), `epmd` excepted;
//! - no file is half-written (the project is byte-for-byte what it was, or exactly what an
//!   atomic step wrote);
//! - unsaved text is offered on the next start and Restore puts it back;
//! - the IDE keeps working (Expert restarts, the run can start again, a fetch can be redone,
//!   a generator can preview again).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use super::app::{App, active_text};
use super::{Env, Opts, Outcome, check_reaped, copy_tree, git, git_init, procs, run_case};
use crate::util::{self, Res};

const MIN: Duration = Duration::from_secs(60);

/// The cases, in order (the local Hex repository is built for `mid-fetch`, last, so the
/// others run with the user's own Hex configuration).
pub const NAMES: &[&str] = &[
    "mid-edit",
    "mid-edit-changed-on-disk",
    "kill-expert",
    "kill-runtime-vm",
    "mid-generate",
    "mid-fetch",
    "mid-commit",
    "mid-credo",
    "mid-credo-deps",
    "mid-save",
    "phoenix-orphans",
    "sigterm-mid-edit",
    "sighup-mid-edit",
    "display-gone-mid-edit",
    "sighup-twice-mid-edit",
    "sigterm-then-sighup-mid-edit",
    "terminal-closed-mid-edit",
    "sigterm-many-dirty",
    "rename-mid-edit",
    "sigterm-mid-save",
    "rename-mid-save",
    "move-mid-save",
    "sigint-again-mid-end",
    "sigterm-hung-keep",
    "display-gone-hung-save",
];

/// `cargo xtask crash`.
pub fn run(opts: &Opts) -> Res<()> {
    if !cfg!(unix) {
        return Err("cargo xtask crash needs Unix signals (Linux, macOS)".into());
    }
    let mut env = Env::new(opts, "crash")?;
    let want = |n: &str| opts.only.is_empty() || opts.only.iter().any(|o| o == n);
    let mut outcomes: Vec<Outcome> = Vec::new();
    for name in NAMES.iter().copied().filter(|n| want(n)) {
        outcomes.push(run_case(name, |steps, notes| match name {
            "mid-edit" => mid_edit(&mut env, steps, notes),
            "mid-edit-changed-on-disk" => mid_edit_changed_on_disk(&mut env, steps, notes),
            "kill-expert" => kill_expert(&mut env, steps, notes),
            "kill-runtime-vm" => kill_runtime_vm(&mut env, steps, notes),
            "mid-generate" => mid_generate(&mut env, steps, notes),
            "mid-fetch" => mid_fetch(&mut env, steps, notes),
            "mid-commit" => mid_commit(&mut env, steps, notes),
            "mid-credo" => mid_credo(&mut env, steps, notes),
            "mid-credo-deps" => mid_credo_deps(&mut env, steps, notes),
            "mid-save" => mid_save(&mut env, steps, notes),
            "phoenix-orphans" => phoenix_orphans(&mut env, steps, notes),
            "sigterm-mid-edit" => super::ending::sigterm_mid_edit(&mut env, steps, notes),
            "sighup-mid-edit" => super::ending::sighup_mid_edit(&mut env, steps, notes),
            "display-gone-mid-edit" => super::ending::display_gone_mid_edit(&mut env, steps, notes),
            "sighup-twice-mid-edit" => super::ending::sighup_twice_mid_edit(&mut env, steps, notes),
            "sigterm-then-sighup-mid-edit" => {
                super::ending::sigterm_then_sighup_mid_edit(&mut env, steps, notes)
            }
            "terminal-closed-mid-edit" => {
                super::ending::terminal_closed_mid_edit(&mut env, steps, notes)
            }
            "sigterm-many-dirty" => super::ending::sigterm_many_dirty(&mut env, steps, notes),
            "rename-mid-edit" => super::ending::rename_mid_edit(&mut env, steps, notes),
            "sigterm-mid-save" => super::ending::sigterm_mid_save(&mut env, steps, notes),
            "rename-mid-save" => super::ending::rename_mid_save(&mut env, steps, notes),
            "move-mid-save" => super::ending::move_mid_save(&mut env, steps, notes),
            "sigint-again-mid-end" => super::ending::sigint_again_mid_end(&mut env, steps, notes),
            "sigterm-hung-keep" => super::ending::sigterm_hung_keep(&mut env, steps, notes),
            "display-gone-hung-save" => {
                super::ending::display_gone_hung_save(&mut env, steps, notes)
            }
            _ => unreachable!(),
        }));
    }
    outcomes.push(run_case("redaction", |_, notes| {
        super::flows::redaction_check(&env, notes)
    }));
    super::report(
        &env,
        "Crash recovery (F-03a, hardening batch B)",
        &outcomes,
        "",
    )?;
    let failed = outcomes.iter().filter(|o| o.result.is_err()).count();
    if failed > 0 {
        return Err(format!("{failed} crash case(s) failed"));
    }
    if !opts.keep {
        for name in NAMES {
            let _ = super::remove_dir(&env.work.join(name));
        }
    }
    Ok(())
}

pub(super) fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub(super) fn copy_fixture(env: &Env, run: &str, fixture: &str) -> Res<PathBuf> {
    let to = env.work.join(run).join("project");
    copy_tree(&util::root().join("fixtures").join(fixture), &to, false)?;
    env.canaries.seed_project(&to)?;
    git_init(&to)?;
    std::fs::canonicalize(&to).map_err(|e| e.to_string())
}

/// Every file under `dir` (but `.git`, `_build`, `deps`, `.expert`) with its bytes.
pub(super) fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name();
            if matches!(
                name.to_str(),
                Some(".git" | "_build" | "deps" | ".expert" | ".elixir_ls")
            ) {
                continue;
            }
            if p.is_dir() {
                walk(base, &p, out);
            } else if let Ok(b) = std::fs::read(&p) {
                out.push((p.strip_prefix(base).unwrap_or(&p).to_owned(), b));
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The differences between two snapshots, as `+path`, `-path`, `~path`.
pub(super) fn diff(before: &[(PathBuf, Vec<u8>)], after: &[(PathBuf, Vec<u8>)]) -> Vec<String> {
    let mut d = Vec::new();
    for (p, b) in before {
        match after.iter().find(|(q, _)| q == p) {
            None => d.push(format!("-{}", p.display())),
            Some((_, a)) if a != b => d.push(format!("~{}", p.display())),
            _ => {}
        }
    }
    for (p, _) in after {
        if !before.iter().any(|(q, _)| q == p) {
            d.push(format!("+{}", p.display()));
        }
    }
    d
}

fn wait_ready(a: &mut App, root: &Path) -> Res<Value> {
    let root = s(root);
    a.wait_state(
        "open, trusted, toolchain and tests ready",
        2 * MIN,
        move |st| {
            st["root"].as_str() == Some(root.as_str())
                && st["ttw_s1"] == Value::Bool(true)
                && st["trusted"] == Value::Bool(true)
                && st["status"]["toolchain"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Found"))
                && st["tests_ready"] == Value::Bool(true)
        },
    )
}

pub(super) fn go_to_line(a: &mut App, needle: &str) -> Res<()> {
    let st = a.state().ok_or("no probe state")?;
    let line = active_text(&st)
        .lines()
        .position(|l| l.contains(needle))
        .ok_or_else(|| format!("{needle:?} not in the active file"))?;
    a.key("secondary-home")?;
    for _ in 0..line {
        a.key("down")?;
    }
    a.key("end")
}

/// Types an unsaved line after the line containing `needle` and waits until the buffer is
/// dirty and holds it.
pub(super) fn type_unsaved(a: &mut App, needle: &str, text: &str) -> Res<()> {
    a.step(&format!("type unsaved text: {text}"));
    go_to_line(a, needle)?;
    a.key("enter")?;
    a.ok(&format!("type {text}"))?;
    a.key("escape")?;
    let t = text.to_owned();
    a.wait_state("the buffer is dirty with the text", MIN, move |st| {
        st["active"]["dirty"] == Value::Bool(true) && active_text(st).contains(&t)
    })?;
    Ok(())
}

/// After a kill: everything the IDE owned is gone within the reaper's grace.
fn reaped(a: &App, notes: &mut Vec<String>) -> Res<()> {
    let n = a.seen.iter().filter(|p| !procs::is_epmd(&p.args)).count();
    notes.push(format!("{n} owned process(es) were running at the kill"));
    check_reaped(&a.seen, Duration::from_secs(15))
}

pub(super) fn quit_clean(a: &mut App, notes: &mut Vec<String>) -> Res<()> {
    let st = a.quit(MIN)?;
    notes.push(format!("final exit: {st}"));
    check_reaped(&a.seen, Duration::from_secs(10))?;
    if !st.success() {
        return Err(format!("the app exited with {st}"));
    }
    Ok(())
}

/// The step log for the report; a screenshot when the app is still up (a failed case:
/// passing ones end with a kill or a quit).
pub(super) fn keep(env: &Env, a: &mut App, steps: &mut Vec<String>, tag: &str) {
    if a.running()
        && let Some(dir) = a.log.parent().map(Path::to_path_buf)
    {
        let shot = dir.join(format!("failure-{}.png", tag.replace(' ', "-")));
        a.screenshot(env.display.as_deref(), &shot);
    }
    steps.push(format!("-- {tag}"));
    steps.extend(a.steps.iter().cloned());
}

/// Kill mid-edit: unsaved text survives through the recovery dialog (G7, ADR 0152).
fn mid_edit(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "mid-edit", "library")?;
    // Expert fetches missing dependencies by itself (`autoFetchDependencies`, ADR 0082) and
    // writes `mix.lock` a few seconds after the open, sometimes before the kill: fetched
    // first, from the Hex cache, the project holds nothing for it to write (ADR 0959).
    super::alpha::mix_deps_offline(&project)?;
    let file = project.join("lib/sample_bank/account.ex");
    let mut spec = env.spec("mid-edit", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let before = snapshot(&project);
    let marker = "# f03a unsaved line survives a crash";
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_ready(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Account do", marker)?;
        // ide-doc snapshots dirty documents about once a second (ADR 0123).
        std::thread::sleep(Duration::from_millis(2500));
        a.kill()?;
        reaped(&a, notes)?;
        let d = diff(&before, &snapshot(&project));
        if !d.is_empty() {
            return Err(format!(
                "the project changed under a crash with unsaved text: {d:?}"
            ));
        }
        Ok(())
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        b.wait_find("id:recovery-restore", MIN)?;
        notes.push("the recovery dialog offered the unsaved text".into());
        b.click_id("recovery-restore")?;
        let m = marker.to_owned();
        b.wait_state("the text is restored, unsaved", MIN, move |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("account.ex"))
                && st["active"]["dirty"] == Value::Bool(true)
                && active_text(st).contains(&m)
        })?;
        b.key("secondary-s")?;
        b.wait_state("saved", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        let disk = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        if !disk.contains(marker) {
            return Err("the restored text did not reach the disk on save".into());
        }
        let held = spec.data_dir().join("recovery/held");
        let left = std::fs::read_dir(&held).map(|d| d.count()).unwrap_or(0);
        if left > 0 {
            return Err(format!(
                "{left} held snapshot(s) left after Restore and save"
            ));
        }
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

/// Kill mid-edit, then another program changes the file before the next start (VSC-17,
/// ADR 1115): Restore puts the unsaved text back but never over the change unseen. The tab
/// shows the changed-on-disk banner (Compare, Reload, Keep mine) and the notice says so;
/// nothing is written until the user picks Keep mine and saves.
fn mid_edit_changed_on_disk(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, "mid-edit-changed-on-disk", "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec(
        "mid-edit-changed-on-disk",
        vec![s(&project), s(&file)],
        &project,
    );
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let marker = "# k1 unsaved line, file changed while closed";
    let root = s(&project);
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        let root = root.clone();
        a.wait_state("open, file visible", MIN, move |st| {
            st["root"].as_str() == Some(root.as_str()) && st["ttw_s1"] == Value::Bool(true)
        })?;
        type_unsaved(&mut a, "defmodule SampleBank.Money do", marker)?;
        // ide-doc snapshots dirty documents about once a second (ADR 0123).
        std::thread::sleep(Duration::from_millis(2500));
        a.kill()?;
        reaped(&a, notes)
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    // Another program (a `git pull`, a teammate's sync) changes the file meanwhile.
    let saved = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let theirs = format!("# changed while Iridis was closed\n{saved}");
    std::fs::write(&file, &theirs).map_err(|e| e.to_string())?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        b.wait_find("id:recovery-restore", MIN)?;
        b.click_id("recovery-restore")?;
        let m = marker.to_owned();
        let st = b.wait_state(
            "restored, with the changed-on-disk banner",
            MIN,
            move |st| {
                st["active"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("money.ex"))
                    && st["active"]["dirty"] == Value::Bool(true)
                    && active_text(st).contains(&m)
                    && st["active"]["conflict"] == Value::Bool(true)
            },
        )?;
        notes.push(format!("notice: {:?}", st["status"]["notice"]));
        if !st["status"]["notice"]
            .as_str()
            .is_some_and(|n| n.contains("changed on disk since"))
        {
            return Err(format!(
                "the restore did not say the file changed: {:?}",
                st["status"]["notice"]
            ));
        }
        b.wait_find("id:conflict-compare", MIN)?;
        std::thread::sleep(Duration::from_millis(1500));
        if std::fs::read_to_string(&file).map_err(|e| e.to_string())? != theirs {
            return Err("the restore wrote over the file changed on disk".into());
        }
        // The user's choice: keep the restored text, and save it.
        b.click_id("conflict-keep")?;
        b.wait_state("Keep mine", MIN, |st| {
            st["active"]["conflict"] == Value::Bool(false)
        })?;
        b.key("secondary-s")?;
        b.wait_state("saved", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        let disk = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        if !disk.contains(marker) {
            return Err("Keep mine and save did not write the restored text".into());
        }
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

fn pid_of(st: &Value, pred: impl Fn(&str) -> bool) -> Option<u32> {
    st["procs"].as_array()?.iter().find_map(|p| {
        let argv: Vec<&str> = p["argv"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        pred(&argv.join(" "))
            .then(|| p["pid"].as_u64().map(|v| v as u32))
            .flatten()
    })
}

/// Kill Expert during an edit: unsaved text intact, Expert restarts (G7).
fn kill_expert(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "kill-expert", "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec("kill-expert", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_ready(&mut a, &project)?;
        let st = a.wait_state("Expert ready", 3 * MIN, |st| {
            st["status"]["expert"] == "Expert: ready"
        })?;
        let pid = pid_of(&st, |a| a.contains("expert")).ok_or("no Expert process in the probe")?;
        let marker = "# f03a typed while Expert dies";
        type_unsaved(&mut a, "defmodule SampleBank.Money do", marker)?;
        a.step(&format!("kill -9 Expert ({pid})"));
        procs::kill9(pid)?;
        let st = a.wait_state("Expert noticed the crash", MIN, |st| {
            st["status"]["expert_state"]
                .as_str()
                .is_some_and(|s| s.starts_with("Crashed") || s.starts_with("Starting"))
                || super::app::noticed(st, "Expert")
        })?;
        notes.push(format!("after the kill: {}", st["status"]["expert_state"]));
        let st = a.wait_state("Expert ready again", 3 * MIN, move |st| {
            st["status"]["expert"] == "Expert: ready"
                && pid_of(st, |a| a.contains("expert")).is_some_and(|p| p != pid)
        })?;
        if !active_text(&st).contains(marker) || st["active"]["dirty"] != Value::Bool(true) {
            return Err("the unsaved text did not survive Expert's crash".into());
        }
        a.key("secondary-s")?;
        a.wait_state("saved", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut a, notes));
    keep(env, &mut a, steps, "run");
    r
}

/// Kill the app's VM (it hosts the runtime helper) under the runtime view: the run shows
/// it exited, the editor is untouched, a new Run attaches.
fn kill_runtime_vm(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "kill-runtime-vm", "otp")?;
    let mut spec = env.spec("kill-runtime-vm", vec![s(&project)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        let root = s(&project);
        a.wait_state("open and trusted", 2 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
                && st["trusted"] == Value::Bool(true)
                && st["status"]["toolchain"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Found"))
        })?;
        a.palette("Run")?;
        a.wait_state("attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        a.palette("Show Runtime")?;
        a.wait_state("the tree", MIN, |st| {
            st["runtime"]["tree_rows"].as_u64().unwrap_or(0) > 1
        })?;
        super::track_descendants(a.pid, &mut a.seen);
        let vm = procs::descendants(a.pid)
            .into_iter()
            .find(|p| p.args.contains("beam.smp") && p.args.contains("--no-halt"))
            .ok_or("no beam.smp of `mix run --no-halt` among the IDE's descendants")?;
        a.step(&format!("kill -9 the app's VM ({})", vm.pid));
        procs::kill9(vm.pid)?;
        let st = a.wait_state("the run shows it ended", MIN, |st| {
            st["runtime"]["run"]["alive"] == Value::Bool(false)
        })?;
        notes.push(format!(
            "run state after the kill: {}",
            st["runtime"]["run"]["state"]
        ));
        a.palette("Run")?;
        a.wait_state("a new run attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
                && st["runtime"]["run"]["serial"].as_u64() > Some(1)
        })?;
        a.palette("Stop App")?;
        a.wait_state("stopped", MIN, |st| {
            st["runtime"]["run"]["alive"] != Value::Bool(true)
        })?;
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut a, notes));
    keep(env, &mut a, steps, "run");
    r
}

/// Kill the IDE while a generator previews in its scratch copy (C-17): the project is
/// untouched; after a restart the generator previews again (its scratch lock is not
/// left held).
fn mid_generate(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "mid-generate", "phoenix")?;
    // The fixture's deps from the user's Hex cache, offline (as perf-e2e's phoenix runs).
    let mix = if cfg!(windows) { "mix.bat" } else { "mix" };
    let out = Command::new(mix)
        .current_dir(&project)
        .args(["deps.get"])
        .env("HEX_OFFLINE", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "mix deps.get (HEX_OFFLINE=1) for the phoenix fixture failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    git(&project, &["add", "-A"])?;
    let _ = git(&project, &["commit", "-q", "-m", "deps"]);
    let mut spec = env.spec("mid-generate", vec![s(&project)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push(("HEX_OFFLINE".into(), "1".into()));
    let before = snapshot(&project);
    // The fixture has Phoenix but no ecto_sql (so no `ecto.gen.migration`): a LiveView
    // resource, which runs long enough in the scratch copy to be killed mid-run.
    let start_preview = |a: &mut App| -> Res<()> {
        a.palette("Generate LiveView Resource…")?;
        a.wait_state("the Generate page", MIN, |st| st["aux"] == "generate")?;
        // phx.gen.live needs at least one field: Preview stays disabled until there is one.
        for (ph, value) in [
            ("Catalog", "F03aShop"),
            ("Product", "Widget"),
            ("products", "widgets"),
            ("name", "title"),
        ] {
            let inputs = a.find("role:textinput")?;
            let e = inputs
                .iter()
                .find(|e| e["visible"] == Value::Bool(true) && e["label"] == ph)
                .ok_or_else(|| format!("no {ph:?} input on the LiveView form"))?
                .clone();
            let b = &e["bounds"];
            let (x, y) = (
                b["x"].as_f64().unwrap_or(0.0) + b["width"].as_f64().unwrap_or(0.0) / 2.0,
                b["y"].as_f64().unwrap_or(0.0) + b["height"].as_f64().unwrap_or(0.0) / 2.0,
            );
            a.ok(&format!("click {x:.0} {y:.0}"))?;
            a.key("secondary-a")?;
            a.ok(&format!("type {value}"))?;
            let deadline = std::time::Instant::now() + MIN;
            while !a
                .find("role:textinput")?
                .iter()
                .any(|e| e["value"] == value)
            {
                if std::time::Instant::now() > deadline {
                    return Err(format!("{value:?} never reached its input"));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        a.click_when_enabled("gen-preview", 2 * MIN)?;
        Ok(())
    };
    // The generator's own process among the IDE's descendants (it compiles in the scratch
    // copy first, so it runs for seconds).
    let wait_generator = |a: &mut App| -> Res<()> {
        a.step("wait: mix phx.gen.live running in the scratch copy");
        let deadline = std::time::Instant::now() + 2 * MIN;
        loop {
            super::track_descendants(a.pid, &mut a.seen);
            if procs::descendants(a.pid)
                .iter()
                .any(|p| p.args.contains("phx.gen.live"))
            {
                return Ok(());
            }
            if std::time::Instant::now() > deadline {
                return Err("mix phx.gen.live never started".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_ready(&mut a, &project)?;
        start_preview(&mut a)?;
        wait_generator(&mut a)?;
        std::thread::sleep(Duration::from_millis(500));
        a.kill()?;
        reaped(&a, notes)?;
        let d = diff(&before, &snapshot(&project));
        if !d.is_empty() {
            return Err(format!(
                "the project changed under a generator killed mid-run: {d:?}"
            ));
        }
        Ok(())
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        wait_ready(&mut b, &project)?;
        start_preview(&mut b)?;
        b.wait_find("id:gen-apply", 6 * MIN)?;
        notes.push("after the restart the generator previewed".into());
        b.click_id("gen-apply")?;
        let deadline = std::time::Instant::now() + MIN;
        loop {
            let d = diff(&before, &snapshot(&project));
            if d.iter().any(|p| p.contains("widget")) {
                notes.push(format!("applied: {d:?}"));
                break;
            }
            if std::time::Instant::now() > deadline {
                return Err(format!("Apply wrote no migration: {d:?}"));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

/// Kill the IDE while Mix downloads a dependency it added (C-13): `mix.exs` is whole (the
/// edit is one atomic write), `mix.lock` untouched; after a restart the dependency is
/// declared and Mix: Get Dependencies fetches it.
fn mid_fetch(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    env.hex()?;
    let project = env.work.join("mid-fetch").join("project");
    // A small project with no dependencies (what `mix new` writes, trimmed).
    std::fs::create_dir_all(project.join("lib")).map_err(|e| e.to_string())?;
    std::fs::write(
        project.join("mix.exs"),
        "defmodule F03aFetch.MixProject do\n  use Mix.Project\n\n  def project do\n    [app: :f03a_fetch, version: \"0.1.0\", elixir: \"~> 1.18\", deps: deps()]\n  end\n\n  def application, do: [extra_applications: [:logger]]\n\n  defp deps do\n    []\n  end\nend\n",
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        project.join("lib/f03a_fetch.ex"),
        "defmodule F03aFetch do\n  def hello, do: :world\nend\n",
    )
    .map_err(|e| e.to_string())?;
    env.canaries.seed_project(&project)?;
    git_init(&project)?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let mut spec = env.spec(
        "mid-fetch",
        vec![s(&project), s(&project.join("mix.exs"))],
        &project,
    );
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let mix_exs = project.join("mix.exs");
    let lock = project.join("mix.lock");
    let lock_before = std::fs::read(&lock).ok();
    let exs_before = std::fs::read_to_string(&mix_exs).map_err(|e| e.to_string())?;
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        let root = s(&project);
        a.wait_state("open and trusted", 2 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
                && st["trusted"] == Value::Bool(true)
                && st["status"]["toolchain"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Found"))
        })?;
        env.hex()?.stall("/tarballs/jason");
        a.palette("Search Hex Packages")?;
        let inputs = a.find("role:textinput")?;
        let e = inputs
            .iter()
            .find(|e| e["visible"] == Value::Bool(true) && e["label"] == "Search hex.pm")
            .ok_or("no hex.pm search input")?
            .clone();
        let b = &e["bounds"];
        a.ok(&format!(
            "click {:.0} {:.0}",
            b["x"].as_f64().unwrap_or(0.0) + 20.0,
            b["y"].as_f64().unwrap_or(0.0) + 10.0
        ))?;
        a.ok("type jason")?;
        a.wait_find("id:hex-row-0", MIN)?;
        a.click_id("hex-row-0")?;
        a.wait_find("id:hex-preview", MIN)?;
        a.click_id("hex-preview")?;
        a.wait_find("id:hex-apply", MIN)?;
        a.click_id("hex-apply")?;
        if !env.hex()?.wait_stalled("/tarballs/jason", 2 * MIN) {
            return Err("Mix never requested the jason tarball".into());
        }
        a.step("Mix is downloading jason (stalled by the server)");
        std::thread::sleep(Duration::from_millis(500));
        a.kill()?;
        env.hex()?.release();
        reaped(&a, notes)?;
        let exs = std::fs::read_to_string(&mix_exs).map_err(|e| e.to_string())?;
        if !exs.contains("{:jason, \"~> 1.4\"}") {
            return Err(format!(
                "mix.exs after the kill is not the whole edit: {exs:?}"
            ));
        }
        if exs.len() <= exs_before.len() {
            return Err("mix.exs lost text".into());
        }
        if std::fs::read(&lock).ok() != lock_before {
            return Err("mix.lock changed although Mix was killed before it wrote".into());
        }
        notes.push("mix.exs holds the whole edit; mix.lock untouched".into());
        Ok(())
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        let root = s(&project);
        b.wait_state("open and trusted", 2 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
                && st["trusted"] == Value::Bool(true)
                && st["status"]["toolchain"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Found"))
        })?;
        b.palette("Mix: Get Dependencies")?;
        let deadline = std::time::Instant::now() + 2 * MIN;
        loop {
            let l = std::fs::read_to_string(&lock).unwrap_or_default();
            if l.contains("\"jason\"") && project.join("deps/jason/mix.exs").is_file() {
                break;
            }
            if std::time::Instant::now() > deadline {
                return Err("Mix: Get Dependencies did not fetch jason after the restart".into());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        notes.push("after the restart, Mix: Get Dependencies fetched jason".into());
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

/// Waits until a descendant of the app whose command line satisfies `pred` runs; returns it.
fn wait_descendant(
    a: &mut App,
    what: &str,
    timeout: Duration,
    pred: impl Fn(&str) -> bool,
) -> Res<procs::Proc> {
    a.step(&format!("wait for a descendant: {what}"));
    let deadline = std::time::Instant::now() + timeout;
    loop {
        super::track_descendants(a.pid, &mut a.seen);
        if let Some(p) = procs::descendants(a.pid)
            .into_iter()
            .find(|p| pred(&p.args))
        {
            return Ok(p);
        }
        if !a.running() {
            return Err(format!("{what}: the app exited"));
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("{what}: not seen within {} s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Kill the IDE while a commit's pre-commit hook runs (C-09b; ADR 0955): the hook and git
/// are reaped, HEAD is where it was, the staged change is still staged, and after a restart
/// the commit can be made.
fn mid_commit(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "mid-commit", "library")?;
    let hook = project.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(project.join(".git/hooks")).map_err(|e| e.to_string())?;
    std::fs::write(
        &hook,
        "#!/bin/sh\n# hb: a slow hook, so the kill lands mid-commit\nsleep 45\n",
    )
    .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    let gitconfig = env.work.join("mid-commit").join("gitconfig");
    std::fs::write(
        &gitconfig,
        "[user]\n\tname = Iridis Journey\n\temail = journey@example.invalid\n[commit]\n\tgpgsign = false\n",
    )
    .map_err(|e| e.to_string())?;
    let file = project.join("lib/sample_bank/account.ex");
    let mut spec = env.spec("mid-commit", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push(("GIT_CONFIG_GLOBAL".into(), s(&gitconfig)));
    spec.env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    let base = git(&project, &["rev-parse", "HEAD"])?.trim().to_owned();
    let marker = "# hb committed after a crash";
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_ready(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Account do", marker)?;
        a.key("secondary-s")?;
        a.wait_state("saved", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        a.palette("Git: Stage All Changes")?;
        a.wait_state("account.ex staged", MIN, |st| {
            st["changes"]["staged"].as_array().is_some_and(|l| {
                l.iter()
                    .any(|p| p.as_str().is_some_and(|p| p.ends_with("account.ex")))
            })
        })?;
        a.palette("Git: Commit")?;
        std::thread::sleep(Duration::from_millis(300));
        a.ok("type hb: commit interrupted")?;
        a.wait_state("the message typed", MIN, |st| {
            st["changes"]["message"] == "hb: commit interrupted"
        })?;
        a.key("secondary-enter")?;
        let p = wait_descendant(&mut a, "the pre-commit hook", MIN, |args| {
            args.contains("sleep 45")
        })?;
        notes.push(format!("the hook ran as {} under the commit", p.pid));
        a.kill()?;
        reaped(&a, notes)?;
        let head = git(&project, &["rev-parse", "HEAD"])?.trim().to_owned();
        if head != base {
            return Err(format!("HEAD moved under a killed commit: {head}"));
        }
        let lock = project.join(".git/index.lock").exists();
        notes.push(format!(".git/index.lock after the kill: {lock}"));
        let staged = git(&project, &["diff", "--cached", "--name-only"])?;
        if !staged.lines().any(|l| l == "lib/sample_bank/account.ex") {
            return Err(format!("the staged change was lost: {staged:?}"));
        }
        Ok(())
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    // The hook is quick now; the commit is made after the restart.
    std::fs::write(&hook, "#!/bin/sh\nexit 0\n").map_err(|e| e.to_string())?;
    // JB-18: what a git killed with SIGKILL elsewhere (a crashed terminal, the OOM killer)
    // leaves: an old `.git/index.lock`. The commit says the repository is locked and keeps
    // the message; Git: Remove Stale Index Lock removes it (no git runs); then it commits.
    let lock = project.join(".git/index.lock");
    if !lock.exists() {
        let f = std::fs::File::create(&lock).map_err(|e| e.to_string())?;
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
            .map_err(|e| e.to_string())?;
    }
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        wait_ready(&mut b, &project)?;
        b.palette("Show Changes")?;
        b.wait_state("CHANGES shows the staged file", MIN, |st| {
            st["changes"]["staged"].as_array().is_some_and(|l| {
                l.iter()
                    .any(|p| p.as_str().is_some_and(|p| p.ends_with("account.ex")))
            })
        })?;
        b.palette("Git: Commit")?;
        std::thread::sleep(Duration::from_millis(300));
        b.ok("type hb: commit after the crash")?;
        b.wait_state("the message typed", MIN, |st| {
            st["changes"]["message"] == "hb: commit after the crash"
        })?;
        b.key("secondary-enter")?;
        let st = b.wait_state("the locked commit's outcome", MIN, |st| {
            !st["changes"]["outcome"].is_null() && st["changes"]["busy"].is_null()
        })?;
        let text = st["changes"]["outcome"]["text"]
            .as_str()
            .unwrap_or_default();
        notes.push(format!("with a stale lock: {text}"));
        if st["changes"]["outcome"]["ok"] != Value::Bool(false) || !text.contains("locked") {
            return Err(format!(
                "the commit under a stale lock: {}",
                st["changes"]["outcome"]
            ));
        }
        if st["changes"]["message"] != "hb: commit after the crash" {
            return Err(format!(
                "the failed commit lost the message: {}",
                st["changes"]["message"]
            ));
        }
        b.palette("Git: Remove Stale Index Lock")?;
        let st = b.wait_state("the lock is handled", MIN, |st| {
            st["changes"]["busy"].is_null()
        })?;
        std::thread::sleep(Duration::from_millis(300));
        // In a container (the Linux run container), a git outside it would be invisible to
        // Iridis's process scan: the lock is kept, and the message says why (ADR 1185).
        let sandboxed =
            Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists();
        // The first line is the outcome's text; the reason is in its detail.
        let said = st["changes"]["outcome"]["detail"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if sandboxed && !lock.exists() {
            return Err(
                "Git: Remove Stale Index Lock removed the lock from inside a container, where a \
                 git outside it cannot be seen"
                    .into(),
            );
        }
        if sandboxed {
            if !said.contains("container") || !said.contains("delete the file yourself") {
                return Err(format!("the kept lock's message: {said:?}"));
            }
            notes.push(format!("in a container the lock was kept: {said}"));
            std::fs::remove_file(&lock).map_err(|e| e.to_string())?;
        } else if lock.exists() {
            // Only where another git runs on the machine: Iridis keeps the lock then, by
            // design.
            notes.push(format!(
                "the lock was kept (another git runs here): {}",
                st["changes"]["outcome"]
            ));
            std::fs::remove_file(&lock).map_err(|e| e.to_string())?;
        } else {
            notes.push("Git: Remove Stale Index Lock removed it".into());
        }
        b.palette("Git: Commit")?;
        let st = b.wait_state("the commit's outcome", MIN, |st| {
            st["changes"]["outcome"]["ok"] == Value::Bool(true) && st["changes"]["busy"].is_null()
        })?;
        // ZED-33: the committed message does not stay in the box.
        let st = if st["changes"]["message"] == "" {
            st
        } else {
            b.wait_state("the message box is empty after the commit", MIN, |st| {
                st["changes"]["message"] == ""
            })?
        };
        notes.push(format!("after the restart: {}", st["changes"]["outcome"]));
        if st["changes"]["outcome"]["ok"] != Value::Bool(true) {
            return Err(format!(
                "the commit after the crash failed: {}",
                st["changes"]["outcome"]
            ));
        }
        let shown = git(&project, &["show", "--name-only", "--format=%s", "HEAD"])?;
        if !shown.starts_with("hb: commit after the crash")
            || !shown.lines().any(|l| l == "lib/sample_bank/account.ex")
        {
            return Err(format!("the commit is not the staged change: {shown}"));
        }
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

/// Kill the IDE mid Run Credo (C-22; ADR 0955): Mix and Credo reaped, the project
/// untouched, and Run Credo works after a restart.
fn mid_credo(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = super::alpha::lint_demo_copy(env, "mid-credo")?;
    // The dependencies compiled first, as in a project used before: the kill lands in
    // Credo's own check. (A kill during the first run's dependency compile can leave a
    // truncated yecc output in deps/erlex/src, and every later run then fails until
    // `mix deps.compile erlex --force`: Mix's behaviour, recorded as an open finding.)
    super::alpha::mix_offline(&project, &["deps.compile"])?;
    let file = project.join("lib/lint_demo.ex");
    let mut spec = env.spec("mid-credo", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let before = snapshot(&project);
    let trusted = |st: &Value| {
        st["trusted"] == Value::Bool(true)
            && st["status"]["toolchain"]
                .as_str()
                .is_some_and(|t| t.starts_with("Found"))
    };
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        a.wait_state("open and trusted", 2 * MIN, trusted)?;
        a.palette("Run Credo")?;
        // The Mix task itself (`…/mix credo …`): Expert's BEAM also names deps/credo in its
        // code path, and the toolchain's path holds "iridis".
        let p = wait_descendant(&mut a, "mix credo", MIN, |args| {
            let words: Vec<&str> = args.split_whitespace().collect();
            words
                .windows(2)
                .any(|w| w[0].ends_with("mix") && w[1] == "credo")
        })?;
        notes.push(format!(
            "Credo's Mix ran as {}: {}",
            p.pid,
            procs::short(&p.args)
        ));
        // Let it get going (loading the checks, then checking).
        std::thread::sleep(Duration::from_millis(1500));
        a.kill()?;
        reaped(&a, notes)?;
        let d = diff(&before, &snapshot(&project));
        if !d.is_empty() {
            return Err(format!("a killed Credo run changed the project: {d:?}"));
        }
        Ok(())
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        b.wait_state("open and trusted", 2 * MIN, trusted)?;
        b.palette("Run Credo")?;
        let st = b.wait_state(
            "Run Credo finds the issue after the restart (or fails)",
            5 * MIN,
            |st| {
                st["problems"]["credo"]["failed"] == Value::Bool(true)
                    || st["problems"]["items"].as_array().is_some_and(|i| {
                        i.iter().any(|p| {
                            p["producer"] == "Credo"
                                && p["check"]
                                    .as_str()
                                    .is_some_and(|c| c.ends_with("IoInspect"))
                        })
                    })
            },
        )?;
        if st["problems"]["credo"]["failed"] == Value::Bool(true) {
            return Err(format!(
                "Run Credo failed after the restart: {}",
                st["problems"]["credo"]["last"]
            ));
        }
        notes.push(format!(
            "after the restart: {}",
            st["problems"]["credo"]["last"]
        ));
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

/// Kill during the first Run Credo's dependency compile, as yecc writes erlex's parser
/// (ADR 1001): the reaper's SIGTERM stops the VM mid-write. After the restart Run Credo
/// either works, or fails naming erlex with Rebuild offered; Rebuild repairs it and Credo
/// then finds the issue.
fn mid_credo_deps(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = super::alpha::lint_demo_copy(env, "mid-credo-deps")?;
    let parser = project.join("deps/erlex/src/erlex_parser.erl");
    if parser.exists() {
        return Err("erlex is already generated: the case needs uncompiled dependencies".into());
    }
    let file = project.join("lib/lint_demo.ex");
    let mut spec = env.spec("mid-credo-deps", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let trusted = |st: &Value| {
        st["trusted"] == Value::Bool(true)
            && st["status"]["toolchain"]
                .as_str()
                .is_some_and(|t| t.starts_with("Found"))
    };
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<bool> {
        a.wait_state("open and trusted", 2 * MIN, trusted)?;
        a.palette("Run Credo")?;
        // The kill as yecc starts writing the parser (polled from here, every millisecond).
        let deadline = std::time::Instant::now() + 3 * MIN;
        while !parser.exists() {
            if std::time::Instant::now() > deadline {
                return Err("erlex's parser was never generated".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        a.kill()?;
        reaped(&a, notes)?;
        let meta = std::fs::metadata(&parser).map_err(|e| e.to_string())?;
        notes.push(format!(
            "erlex_parser.erl after the kill: {} bytes",
            meta.len()
        ));
        // Mix stamps a finished parser with a whole second. When the kill missed the
        // write (the VM can finish it before it dies), leave what a kill that lands
        // leaves, so the restart always goes through the repair: the first 36 KB, a
        // sub-second mtime, and erlex's build gone (ADR 1001).
        let finished = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|d| d.subsec_nanos() == 0);
        if finished {
            let text = std::fs::read(&parser).map_err(|e| e.to_string())?;
            std::fs::write(&parser, &text[..text.len().min(36_317)]).map_err(|e| e.to_string())?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?;
            std::fs::File::options()
                .write(true)
                .open(&parser)
                .and_then(|f| {
                    f.set_modified(
                        std::time::UNIX_EPOCH + Duration::new(now.as_secs(), 123_456_789),
                    )
                })
                .map_err(|e| e.to_string())?;
            for b in std::fs::read_dir(project.join("_build"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let _ = std::fs::remove_dir_all(b.path().join("lib/erlex"));
            }
            notes.push("the kill missed the parser's write: left it half written".into());
        }
        Ok(finished)
    })();
    keep(env, &mut a, steps, "first start");
    let simulated = r?;
    let mut b = App::start(&spec, 1)?;
    let issue_found = |st: &Value| {
        st["problems"]["items"].as_array().is_some_and(|i| {
            i.iter().any(|p| {
                p["producer"] == "Credo"
                    && p["check"]
                        .as_str()
                        .is_some_and(|c| c.ends_with("IoInspect"))
            })
        })
    };
    let r = (|| -> Res<()> {
        b.wait_state("open and trusted", 2 * MIN, trusted)?;
        b.palette("Run Credo")?;
        let st = b.wait_state(
            "Run Credo after the restart finds the issue or fails",
            5 * MIN,
            |st| {
                st["problems"]["credo"]["running"].is_null()
                    && (st["problems"]["credo"]["failed"] == Value::Bool(true) || issue_found(st))
            },
        )?;
        let credo = &st["problems"]["credo"];
        if credo["failed"] == Value::Bool(true) {
            if credo["rebuild"] != "erlex" {
                return Err(format!(
                    "Run Credo failed with no Rebuild of erlex: {credo}"
                ));
            }
            notes.push(format!(
                "after the restart: {} (Rebuild erlex offered)",
                credo["last"]
            ));
            // Problems shows the button (Run Credo put RUN in front).
            b.palette("Toggle Problems")?;
            if b.wait_find("id:problems-rebuild-0", Duration::from_secs(5))
                .is_err()
            {
                b.palette("Toggle Problems")?;
            }
            b.click_when_enabled("problems-rebuild-0", MIN)?;
            b.wait_state("Rebuild erlex started", MIN, |st| {
                !st["problems"]["credo"]["running"].is_null() || issue_found(st)
            })?;
            let st = b.wait_state("Rebuild erlex, then Credo finds the issue", 5 * MIN, |st| {
                (st["problems"]["credo"]["running"].is_null()
                    && st["problems"]["credo"]["failed"] == Value::Bool(true))
                    || issue_found(st)
            })?;
            if !issue_found(&st) {
                return Err(format!("after Rebuild erlex: {}", st["problems"]["credo"]));
            }
            notes.push(format!(
                "after Rebuild: {}",
                st["problems"]["credo"]["last"]
            ));
        } else if simulated {
            return Err(format!(
                "Run Credo passed over a half-written parser: {}",
                credo["last"]
            ));
        } else {
            // Only when the kill landed between the parser's last byte and Mix's stamp.
            notes.push(format!(
                "the parser was whole but not stamped; after the restart: {}",
                credo["last"]
            ));
        }
        Ok(())
    })();
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r
}

/// Whether a file named `name` is anywhere under `dir`.
fn in_tree(dir: &std::path::Path, name: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            let p = e.path();
            e.file_name().to_str() == Some(name) || (p.is_dir() && in_tree(&p, name))
        })
    })
}

/// Kill mid-save (hardening batch H, ADR 1070): SIGKILL right after Ctrl+S on a large file.
/// Wherever the kill lands (the temporary file half-written, synced, renamed), the file is
/// the old text or the new text, whole, never a prefix of either; and the next start opens
/// it.
fn mid_save(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "mid-save", "library")?;
    let big = project.join("priv/big.txt");
    std::fs::create_dir_all(project.join("priv")).map_err(|e| e.to_string())?;
    let mut old = String::with_capacity(16 << 20);
    for i in 0..400_000u32 {
        old.push_str(&format!("line {i:07} of a large text file being saved\n"));
    }
    std::fs::write(&big, &old).map_err(|e| e.to_string())?;
    let mut spec = env.spec("mid-save", vec![s(&project), s(&big)], &project);
    // Trusted, as in mid-edit: the trust question would take the focus from the editor.
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let marker = "typed before the save ";
    let root = s(&project);
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        a.wait_state("the large file is open and focused", 2 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
                && st["ttw_s1"] == Value::Bool(true)
                && st["active"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("big.txt"))
                && st["focus"] == "editor"
        })?;
        a.key("secondary-home")?;
        a.ok(&format!("type {marker}"))?;
        a.wait_state("the buffer is dirty", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(true)
        })?;
        // Let the typed keys land (the probe answers before the window handles them).
        a.frames(4)?;
        a.key("secondary-s")?;
        a.kill()?;
        reaped(&a, notes)
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let disk = std::fs::read(&big).map_err(|e| e.to_string())?;
    let new = format!("{marker}{old}");
    // The save takes the buffer as it is at Ctrl+S: the last typed keys may not have landed
    // yet, so "new" is the old text after any start of the marker.
    let typed = disk.len().checked_sub(old.len());
    let which = if disk == old.as_bytes() {
        "the old text"
    } else if let Some(n) = typed
        && n <= marker.len()
        && disk[..n] == marker.as_bytes()[..n]
        && disk[n..] == *old.as_bytes()
    {
        "the new text"
    } else {
        return Err(format!(
            "the file is neither the old nor the new text after a kill mid-save: {} bytes (old {}, new {})",
            disk.len(),
            old.len(),
            new.len()
        ));
    };
    notes.push(format!("after the kill the file holds {which}, whole"));
    // JB-17 (ADR 1151): stale temporary files as a crash leaves them, aged past the
    // sweep's 10 minutes, under a pid that has exited: one identical to the file (removed),
    // one cut short (to the run's scratch trash, never the user's), with whatever the kill
    // itself left. A user's file with a similar name stays.
    let temps = |dir: &std::path::Path| -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                            n.starts_with(".big.txt.iridis-save-") && !n.ends_with("-notes")
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let dead = std::process::Command::new("true")
        .spawn()
        .and_then(|mut c| {
            let id = c.id();
            c.wait().map(|_| id)
        })
        .map_err(|e| format!("true: {e}"))?;
    let priv_dir = project.join("priv");
    let cut_name = format!(".big.txt.iridis-save-{dead}-1");
    let decoy = priv_dir.join(".big.txt.iridis-save-notes");
    let write = |p: std::path::PathBuf, b: &[u8]| {
        std::fs::write(&p, b).map_err(|e| format!("{}: {e}", p.display()))
    };
    write(
        priv_dir.join(format!(".big.txt.iridis-save-{dead}-0")),
        &disk,
    )?;
    write(priv_dir.join(&cut_name), &disk[..disk.len() / 2])?;
    write(decoy.clone(), b"my notes")?;
    let left = temps(&priv_dir);
    let aged = std::time::SystemTime::now() - Duration::from_secs(11 * 60);
    for t in left.iter().chain(std::iter::once(&decoy)) {
        std::fs::File::options()
            .write(true)
            .open(t)
            .and_then(|f| f.set_modified(aged))
            .map_err(|e| format!("{}: {e}", t.display()))?;
    }
    notes.push(format!(
        "stale temporary files before the restart: {} (2 planted)",
        left.len()
    ));
    let xdg = env.work.join("mid-save-xdg");
    std::fs::create_dir_all(&xdg).map_err(|e| e.to_string())?;
    spec.env.push(("XDG_DATA_HOME".into(), s(&xdg)));
    let mut b = App::start(&spec, 1)?;
    let root = s(&project);
    let r = b
        .wait_state("the file opens again", 2 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str()) && st["ttw_s1"] == Value::Bool(true)
        })
        .map(drop)
        .and_then(|()| {
            let end = std::time::Instant::now() + MIN;
            while !temps(&priv_dir).is_empty() {
                if std::time::Instant::now() > end {
                    return Err(format!(
                        "the stale temporary files are still there after the restart: {:?}",
                        temps(&priv_dir)
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            if !decoy.exists() {
                return Err("the sweep removed a file that is not Iridis's".into());
            }
            let trash = spec.dir.join("trash");
            if !in_tree(&trash, &cut_name) {
                return Err(format!(
                    "the cut-short copy {cut_name} is not in the trash {}",
                    trash.display()
                ));
            }
            notes.push(
                "the restart swept them: the identical copy removed, the cut-short one in the trash, the user's file kept"
                    .into(),
            );
            // The unsaved text may be offered: decide later, so the quit is clean.
            if b.wait_find("id:recovery-later", Duration::from_secs(5))
                .is_ok()
            {
                notes.push("the unsaved text was offered (snapshot before the kill)".into());
                b.click_id("recovery-later")?;
            }
            quit_clean(&mut b, notes)
        });
    keep(env, &mut b, steps, "restart");
    r
}

/// A stand-in for esbuild's and tailwind's watchers (hardening L: ZED-43, ELS-07, JB-27,
/// ZED-09): answers the version checks, then ignores SIGTERM, SIGHUP, SIGINT and its
/// closed stdin, as a Node watcher stuck in a busy loop does. Only SIGKILL ends it.
const STUBBORN_WATCHER: &str = "#!/bin/sh\n\
    case \"$1\" in --version) echo 0.25.4; exit 0;; --help) echo 'tailwindcss v4.1.7'; exit 0;; esac\n\
    trap '' TERM HUP INT\n\
    while :; do sleep 1; done\n";

fn port_open(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(300),
    )
    .is_ok()
}

/// A port nothing listens on: 4000 (Phoenix's) when free, else the next free one.
fn free_port() -> u16 {
    (4000..4100).find(|p| !port_open(*p)).unwrap_or(4000)
}

/// Phoenix with its watchers, then the IDE killed with SIGKILL, then (second start) quit:
/// - after the kill, no process the IDE started outlives it (`mix phx.server`'s BEAM, the
///   watchers that ignore SIGTERM and EOF, the ports), and the HTTP port is free again;
/// - the quit (asked first while the app runs, ADR 1250, and answered Quit) finishes in
///   bounded time with the same stubborn watchers running, and leaves nothing behind either.
fn phoenix_orphans(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = copy_fixture(env, "phoenix-orphans", "phoenix")?;
    super::alpha::mix_offline(&project, &["deps.get"])?;
    super::alpha::mix_offline(&project, &["compile"])?;
    // Where esbuild's and tailwind's packages look for their binaries.
    let out = Command::new("mix")
        .args([
            "run",
            "--no-start",
            "--no-compile",
            "-e",
            "IO.puts(Esbuild.bin_path()); IO.puts(Tailwind.bin_path())",
        ])
        .current_dir(&project)
        .env("HEX_OFFLINE", "1")
        .env("MIX_ENV", "dev")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let bins: Vec<PathBuf> = text
        .lines()
        .filter(|l| l.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    if bins.len() != 2 {
        return Err(format!("no esbuild/tailwind paths from mix: {text}"));
    }
    for b in &bins {
        if let Some(d) = b.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(b, STUBBORN_WATCHER).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(b, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
    }
    let names: Vec<String> = bins
        .iter()
        .filter_map(|b| b.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    let port = free_port();
    notes.push(format!("HTTP port {port}; watchers {names:?}"));
    let mut spec = env.spec("phoenix-orphans", vec![s(&project)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push(("HEX_OFFLINE".into(), "1".into()));
    spec.env.push(("PORT".into(), port.to_string()));

    // Starts the app with Run and waits for the server and both watchers.
    let serve = |a: &mut App| -> Res<()> {
        let root = s(&project);
        a.wait_state("open and trusted", 2 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
                && st["trusted"] == Value::Bool(true)
                && st["status"]["toolchain"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Found"))
        })?;
        a.palette("Run")?;
        a.step(&format!("wait for 127.0.0.1:{port} and the watchers"));
        let deadline = std::time::Instant::now() + 3 * MIN;
        loop {
            super::track_descendants(a.pid, &mut a.seen);
            let watchers = names
                .iter()
                .filter(|n| {
                    a.seen
                        .iter()
                        .any(|p| p.args.contains(n.as_str()) && procs::alive(p))
                })
                .count();
            if port_open(port) && watchers == names.len() {
                return Ok(());
            }
            if std::time::Instant::now() > deadline {
                return Err(format!(
                    "the server or its watchers did not start (port open: {}, watchers: {watchers})",
                    port_open(port)
                ));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    };

    // 1. SIGKILL.
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        serve(&mut a)?;
        a.kill()?;
        reaped(&a, notes)?;
        let t0 = std::time::Instant::now();
        while port_open(port) {
            if t0.elapsed() > Duration::from_secs(15) {
                return Err(format!("port {port} is still held after the kill"));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        notes.push(format!("after the kill: nothing left, port {port} free"));
        Ok(())
    })();
    keep(env, &mut a, steps, "kill");
    r?;

    // 2. Quit with the same stubborn watchers: bounded, and nothing left.
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        serve(&mut b)?;
        let n = b.seen.iter().filter(|p| !procs::is_epmd(&p.args)).count();
        // The app runs: Quit asks first (ADR 1250), and Quit is the answer.
        b.step("quit (Ctrl/Cmd+Q) while the app runs");
        b.key("secondary-q")?;
        let st = b.wait_state("the quit question", MIN, |st| {
            st["shown"]["quit_answer"] == "" && st["dialog"] == Value::Bool(true)
        })?;
        let q = st["shown"]["quit_question"].as_str().unwrap_or_default();
        if !q.starts_with("Quitting ") || !q.contains("stops the running app") {
            return Err(format!("the quit question: {q:?}"));
        }
        b.wait_find("id:quit-confirm", MIN)?;
        let t0 = std::time::Instant::now();
        b.click_to_exit("quit-confirm");
        let st = b.wait_exit(MIN)?;
        let took = t0.elapsed();
        notes.push(format!(
            "quit with {n} owned process(es) took {:.1} s ({st})",
            took.as_secs_f64()
        ));
        check_reaped(&b.seen, Duration::from_secs(10))?;
        if took > Duration::from_secs(20) {
            return Err(format!("the quit took {:.1} s", took.as_secs_f64()));
        }
        if port_open(port) {
            return Err(format!("port {port} is still held after the quit"));
        }
        Ok(())
    })();
    keep(env, &mut b, steps, "quit");
    r
}
