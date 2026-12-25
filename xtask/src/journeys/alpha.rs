//! The alpha features' journeys (hardening batch B; ADRs 0950–0957): one real GUI journey
//! per feature that landed after F-03a, each checking what a user sees through the probe's
//! views (ADR 0950) and the driver's elements, plus the disk, git and the process table.
//!
//! - `vim-mode` (V-01, V-02): Toggle Vim Mode; `dd`, `u`, `A`, `.`, `/`, `:w`; Import from
//!   Neovim by reading a scratch `init.lua`; the imported `jk` works at once. A long macro
//!   runs in slices: the window answers while it runs and Esc stops it (hardening U, ADR
//!   1228). Backspace after a move in Replace mode only moves (hardening AE, ADR 1320).
//!   Insert mode's `<C-o>` at a line's end, with `:`, and with `o` (hardening AH, ADRs
//!   1350, 1351, 1353). `<C-o>` then a long counted macro, and `.` of an `R` on a shorter
//!   line (hardening AL, ADRs 1390, 1393).
//! - `learn-elixir` (N-01): New Project → Learn Elixir; the progress strip; Run All Tests;
//!   solve exercise 1; Keys for This View.
//! - `editor-groups` (B-08): Split Right and Down, a mirror following every keystroke, one
//!   undo, Pin Tab and Close Other Tabs, Move Tab, a group closing with its last tab, the
//!   layout coming back after a restart.
//! - `supervision-graph` (E-06): the Graph switch, `/` search, Enter selects, Escape keeps
//!   the selection, a kind filter, arrow keys. Behaviour only (batch A owns the details pane
//!   and the links overlay).
//! - `readable-output` (O-01): a 3,000-line log flood, a crash card whose state is masked,
//!   a folded trace, Raw and back, Errors Only, Pause.
//! - `git-workflow` (C-09b): stage one hunk, commit, amend, blame (behaviour only), create
//!   and switch branches, push and pull with a local bare remote, Git Log.
//! - `credo` (C-22): Credo on save in Problems, Apply Suggested Fix and undo, the entry
//!   going when the line goes, Run Credo's result in Problems. Dialyzer is left out (ADR
//!   0951).
//! - `phoenix-view` (C-23): routes untrusted, the filter, a route to its action, HEEx F12, a
//!   component-call warning in Problems, schemas, a rollback confirmation cancelled.
//! - `go-to-suspect` (O-02): F4 on a failed test (the clause comparison), on a failed
//!   recompile (the banner), preview, Apply, one undo.
//!
//! - `save-then-quit` (hardening batch H, ADRs 1070, 1073): a file reached through a
//!   symbolic link (a dotfile manager's), typed in, Ctrl+S and quit at once. The app waits
//!   for the save in flight, asks nothing, exits; the link's target has the last text, the
//!   link is still a link and no temporary file is left.
//!
//! - `reload-keeps-undo` and `crlf-line-endings` (hardening batch K1, ADRs 1110–1112): see
//!   [`super::text_model`].
//!
//! Crash cases for the same features are in [`crash_cases`]: a commit killed while its
//! pre-commit hook runs, and a Credo run killed mid-run.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::app::{App, active_text};
use super::flows::{
    fill_input, go_to_file, go_to_line, go_to_text, go_to_text_line, insert_after, keep_steps,
    project_copy, quit_clean, s, save, wait_open, wait_tests, wait_trusted_ready, wait_typed,
};
use super::{Env, copy_tree, git, git_init};
use crate::util::{self, Res};

const MIN: Duration = Duration::from_secs(60);

/// The journeys, in the order `cargo xtask journeys` runs them.
pub const NAMES: &[&str] = &[
    "vim-mode",
    "editor-groups",
    "learn-elixir",
    "supervision-graph",
    "readable-output",
    "git-workflow",
    "credo",
    "phoenix-view",
    "go-to-suspect",
    "trash-undo",
    "save-then-quit",
    "reload-keeps-undo",
    "crlf-line-endings",
    "leave-asks-first",
    "rename-during-read",
];

/// Runs journey `name` (one of [`NAMES`]).
pub fn run_one(
    name: &str,
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    match name {
        "vim-mode" => vim_mode(env, steps, notes),
        "editor-groups" => editor_groups(env, steps, notes),
        "learn-elixir" => learn_elixir(env, steps, notes),
        "supervision-graph" => supervision_graph(env, steps, notes),
        "readable-output" => readable_output(env, steps, notes),
        "git-workflow" => git_workflow(env, steps, notes),
        "credo" => credo(env, steps, notes),
        "phoenix-view" => phoenix_view(env, steps, notes),
        "go-to-suspect" => go_to_suspect(env, steps, notes),
        "trash-undo" => super::trash::trash_undo(env, steps, notes),
        "save-then-quit" => save_then_quit(env, steps, notes),
        "reload-keeps-undo" => super::text_model::reload_keeps_undo(env, steps, notes),
        "crlf-line-endings" => super::text_model::crlf_line_endings(env, steps, notes),
        "leave-asks-first" => super::leaving::leave_asks_first(env, steps, notes),
        "rename-during-read" => super::leaving::rename_during_read(env, steps, notes),
        _ => Err(format!("no journey {name}")),
    }
}

// ---- Shared ------------------------------------------------------------------------------

/// Runs `body` on a started app, then the clean quit; a failure leaves a screenshot.
pub(super) fn drive(
    env: &Env,
    spec: &super::app::AppSpec,
    n: u32,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
    body: impl FnOnce(&mut App, &mut Vec<String>) -> Res<()>,
) -> Res<()> {
    let mut a = App::start(spec, n)?;
    let r = body(&mut a, notes);
    let r = r.and_then(|()| quit_clean(&mut a, notes));
    if r.is_err() {
        a.screenshot(
            env.display.as_deref(),
            &spec.dir.join(format!("failure-{n}.png")),
        );
    }
    keep_steps(&a, steps);
    r
}

/// Types `keys` one driver `type` per character (Vim's normal mode reads each keystroke).
pub(super) fn vim_keys(a: &mut App, keys: &str) -> Res<()> {
    a.step(&format!("vim keys: {keys}"));
    for c in keys.chars() {
        a.ok(&format!("type {c}"))?;
    }
    Ok(())
}

/// Types `text` as one quoted driver argument (the driver trims an unquoted argument, so a
/// leading space would be lost).
pub(super) fn type_q(a: &mut App, text: &str) -> Res<()> {
    let q = text.replace('\\', "\\\\").replace('"', "\\\"");
    a.ok(&format!("type \"{q}\"")).map(drop)
}

/// Replaces the text of the visible multi-line input showing `now` (the commit message box)
/// with `text`, as a user would: click it, select all, type.
fn fill_message(a: &mut App, now: &str, text: &str) -> Res<()> {
    a.step(&format!("fill the commit message: {text}"));
    let inputs = a.find("role:multilinetextinput")?;
    let e = inputs
        .iter()
        .find(|e| e["visible"] == Value::Bool(true) && e["value"] == now)
        .ok_or_else(|| format!("no visible message box showing {now:?}: {inputs:?}"))?
        .clone();
    let b = &e["bounds"];
    let (x, y) = (
        b["x"].as_f64().unwrap_or(0.0) + b["width"].as_f64().unwrap_or(0.0) / 2.0,
        b["y"].as_f64().unwrap_or(0.0) + b["height"].as_f64().unwrap_or(0.0) / 2.0,
    );
    a.ok(&format!("click {x:.0} {y:.0}"))?;
    a.key("secondary-a")?;
    type_q(a, text)?;
    a.frames(2)
}

/// The cursor's 1-based line and 0-based column in the last snapshot.
fn cursor(a: &App) -> (u64, u64) {
    a.state().map_or((0, 0), |s| {
        (
            s["active"]["cursor_line"].as_u64().unwrap_or(0),
            s["active"]["cursor_col"].as_u64().unwrap_or(0),
        )
    })
}

/// Types an Ex or search command line (`:5`, `/defmodule`), waits until the command line
/// shows it, then presses Enter.
pub(super) fn vim_cmd(a: &mut App, line: &str) -> Res<()> {
    vim_keys(a, line)?;
    let want = line.to_owned();
    a.wait_state(&format!("the command line shows {line}"), MIN, move |st| {
        st["status"]["vim_cmdline"] == want.as_str()
    })?;
    a.key("enter")
}

/// Waits for Vim's status bar badge to read `mode`.
pub(super) fn wait_vim(a: &mut App, mode: &'static str) -> Res<Value> {
    a.wait_state(&format!("Vim mode {mode}"), MIN, move |st| {
        st["status"]["vim"] == mode
    })
}

/// The active editor's text from the last snapshot.
fn text_now(a: &App) -> String {
    a.state()
        .map(|s| active_text(&s).to_owned())
        .unwrap_or_default()
}

/// Waits until the active text equals `want`.
fn wait_text(a: &mut App, what: &str, want: &str) -> Res<Value> {
    let want = want.to_owned();
    a.wait_state(what, MIN, move |st| active_text(st) == want)
}

/// The groups in reading order: (focused, active, tab paths, pinned flags).
fn groups(st: &Value) -> Vec<(bool, u64, Vec<String>, Vec<bool>)> {
    st["groups"]["list"]
        .as_array()
        .map(|l| {
            l.iter()
                .map(|g| {
                    let tabs = g["tabs"].as_array().cloned().unwrap_or_default();
                    (
                        g["focused"] == Value::Bool(true),
                        g["active"].as_u64().unwrap_or(0),
                        tabs.iter()
                            .map(|t| t["path"].as_str().unwrap_or("").to_owned())
                            .collect(),
                        tabs.iter()
                            .map(|t| t["pinned"] == Value::Bool(true))
                            .collect(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// Each group's tab file names, for notes and errors.
fn groups_text(st: &Value) -> String {
    groups(st)
        .iter()
        .map(|(f, _, tabs, pins)| {
            let t: Vec<String> = tabs
                .iter()
                .zip(pins)
                .map(|(t, p)| format!("{}{}", file_name(t), if *p { "*" } else { "" }))
                .collect();
            format!("{}[{}]", if *f { ">" } else { "" }, t.join(" "))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Problems rows from `producer`.
fn problems_of<'a>(st: &'a Value, producer: &str) -> Vec<&'a Value> {
    st["problems"]["items"]
        .as_array()
        .map(|i| i.iter().filter(|p| p["producer"] == producer).collect())
        .unwrap_or_default()
}

/// The texts the redaction check reads in the probe's views (ADR 0954): Problems'
/// messages, the suspect card, CHANGES' outcome and git's output, the readable views' rows,
/// the dialogs the probe recorded.
pub(crate) fn shown_texts(st: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |v: &Value| {
        if !v.is_null() {
            out.push(v.to_string());
        }
    };
    push(&st["problems"]);
    push(&st["suspect"]);
    push(&st["test_results"]);
    push(&st["changes"]);
    push(&st["console_readable"]);
    push(&st["run_dock"]);
    push(&st["view"]);
    push(&st["shown"]);
    push(&st["recompile_banner"]);
    out
}

/// Fails if an environment canary is in any of the views the probe shows now (ADR 0954).
/// The project's own seeded files may show (they are the user's text); the environment's
/// secrets never should.
fn check_views_clean(env: &Env, a: &App, notes: &mut Vec<String>, at: &str) -> Res<()> {
    check_hidden(env, a, notes, at, &[])
}

/// [`check_views_clean`], and also no runtime `values` (a secret-keyed field's value the
/// app computed, ADR 1000) in those views.
fn check_hidden(
    env: &Env,
    a: &App,
    notes: &mut Vec<String>,
    at: &str,
    values: &[String],
) -> Res<()> {
    let Some(st) = a.state() else { return Ok(()) };
    let texts = shown_texts(&st);
    let mut secrets: Vec<String> = env.canaries.env().into_iter().map(|(_, v)| v).collect();
    secrets.extend(values.iter().cloned());
    let hits: Vec<&String> = secrets
        .iter()
        .flat_map(|v| texts.iter().filter(move |t| t.contains(v.as_str())))
        .collect();
    notes.push(format!(
        "views checked for environment canaries {at}: {} hit(s)",
        hits.len()
    ));
    if hits.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "an environment secret is shown {at}: {}",
            hits[0].chars().take(300).collect::<String>()
        ))
    }
}

/// Waits until test runs can start: the IDE's ExUnit formatter is compiled for the
/// project's toolchain (until then a run only says "Preparing the IDE's ExUnit formatter").
fn wait_runnable(a: &mut App) -> Res<Value> {
    a.wait_state(
        "test runs ready (the ExUnit formatter prepared)",
        2 * MIN,
        |st| st["tests_blocked"].is_null(),
    )
}

/// Waits until `f` holds, polling `f` (outside checks: git, the disk).
fn wait_until(what: &str, timeout: Duration, mut f: impl FnMut() -> Res<bool>) -> Res<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if f()? {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "{what}: not reached within {} s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// `mix deps.get` with the local Hex cache only (`HEX_OFFLINE=1`; hex.pm is never asked).
pub(crate) fn mix_deps_offline(dir: &Path) -> Res<()> {
    mix_offline(dir, &["deps.get"])
}

/// `mix <args>` in `dir`, offline (`HEX_OFFLINE=1`, the Hex cache), `MIX_ENV=dev`.
pub(crate) fn mix_offline(dir: &Path, args: &[&str]) -> Res<()> {
    let out = std::process::Command::new("mix")
        .args(args)
        .current_dir(dir)
        .env("HEX_OFFLINE", "1")
        .env("MIX_ENV", "dev")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("mix {}: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "mix {} (offline, from the Hex cache) failed in {}: {}{}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// A copy of a project tree under `<work>/<run>/project`, seeded and committed, with
/// `deps/` and `_build/` ignored by git.
fn tree_copy(env: &Env, run: &str, from: &Path) -> Res<PathBuf> {
    let to = env.work.join(run).join("project");
    copy_tree(from, &to, false)?;
    env.canaries.seed_project(&to)?;
    std::fs::write(to.join(".gitignore"), "/_build/\n/deps/\n/.expert/\n")
        .map_err(|e| e.to_string())?;
    git_init(&to)?;
    std::fs::canonicalize(&to).map_err(|e| e.to_string())
}

/// A generic git identity for the commits the IDE makes (never the user's): a global config
/// file for the app's environment.
fn journey_gitconfig(dir: &Path) -> Res<PathBuf> {
    let p = dir.join("gitconfig");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(
        &p,
        "[user]\n\tname = Iridis Journey\n\temail = journey@example.invalid\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(p)
}

// ---- V-01, V-02 --------------------------------------------------------------------------

/// The scratch Neovim config the import reads (no Neovim runs: none is installed in the run
/// image, and the journey uses Read init.lua).
const INIT_LUA: &str = r#"vim.g.mapleader = " "
vim.opt.number = true
vim.keymap.set("i", "jk", "<Esc>", { desc = "Leave insert mode" })
vim.keymap.set("n", "<leader>ff", "<cmd>Telescope find_files<cr>", { desc = "Find files" })
"#;

fn vim_mode(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "vim-mode", "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let xdg = env.work.join("vim-mode").join("xdg");
    std::fs::create_dir_all(xdg.join("nvim")).map_err(|e| e.to_string())?;
    std::fs::write(xdg.join("nvim/init.lua"), INIT_LUA).map_err(|e| e.to_string())?;
    let mut spec = env.spec("vim-mode", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push(("XDG_CONFIG_HOME".into(), s(&xdg)));
    let data = spec.data_dir();
    // `Q` is an IDE action that moves the caret, as `]d` (Next Problem) is, without needing a
    // problem in the file: the editor's own Move Down (hardening AB, ADR 1290).
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    std::fs::write(
        data.join("keymap.txt"),
        "iridis-keymap 1\nnmap Q input::MoveDown\n",
    )
    .map_err(|e| e.to_string())?;
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        let original = text_now(a);
        a.palette("Toggle Vim Mode")?;
        wait_vim(a, "NORMAL")?;
        // `:5` puts the cursor on line 5; `dd` deletes it and `u` brings it back in one step.
        let lines: Vec<String> = original.lines().map(str::to_owned).collect();
        vim_cmd(a, ":5")?;
        a.wait_state("the cursor on line 5", MIN, |st| {
            st["active"]["cursor_line"].as_u64() == Some(5)
        })?;
        vim_keys(a, "dd")?;
        let mut without = lines.clone();
        without.remove(4);
        let want = without.join("\n") + if original.ends_with('\n') { "\n" } else { "" };
        wait_text(a, "dd deleted line 5", &want)?;
        vim_keys(a, "u")?;
        wait_text(a, "u restored it", &original)?;
        notes.push(format!("cursor after u: {:?}", cursor(a)));
        // Back on line 5 for the next change.
        vim_cmd(a, ":5")?;
        a.wait_state("the cursor on line 5 again", MIN, |st| {
            st["active"]["cursor_line"].as_u64() == Some(5)
        })?;
        // `A` appends, Esc, `j.` repeats the change on the next line, two `u` undo both.
        vim_keys(a, "A")?;
        wait_vim(a, "INSERT")?;
        notes.push(format!("cursor after A on line 5: {:?}", cursor(a)));
        type_q(a, " # hb")?;
        a.key("escape")?;
        wait_vim(a, "NORMAL")?;
        vim_keys(a, "j.")?;
        let (l5, l6) = (lines[4].clone(), lines[5].clone());
        a.wait_state("the change repeated on line 6", MIN, move |st| {
            let t: Vec<&str> = active_text(st).lines().collect();
            t.get(4) == Some(&format!("{l5} # hb").as_str())
                && t.get(5) == Some(&format!("{l6} # hb").as_str())
        })?;
        // `:w` saves what is in the buffer.
        vim_cmd(a, ":w")?;
        a.wait_state("saved by :w", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        let disk = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        if disk != text_now(a) {
            return Err(":w left the disk different from the buffer".into());
        }
        vim_keys(a, "uu")?;
        wait_text(a, "uu undid both changes", &original)?;
        vim_cmd(a, ":w")?;
        a.wait_state("saved again", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        // `/defmodule` finds the module line.
        let target = go_to_text_line(a, "defmodule SampleBank.Money")? + 1;
        vim_cmd(a, ":8")?;
        vim_cmd(a, "/defmodule")?;
        a.wait_state("the search found defmodule", MIN, move |st| {
            st["active"]["cursor_line"].as_u64() == Some(u64::from(target))
        })?;
        notes.push("Vim: dd, u, A, ., :w, / behave; one undo step per change".into());
        // V-02: Import from Neovim, reading the scratch init.lua.
        a.palette("Import from Neovim…")?;
        a.wait_find("id:nvim-read", MIN)?;
        a.step("click Read init.lua");
        a.click_id("nvim-read")?;
        a.click_when_enabled("nvim-save", MIN)?;
        let km = data.join("keymap.txt");
        wait_until("keymap.txt has the import block", MIN, || {
            Ok(std::fs::read_to_string(&km).is_ok_and(|t| {
                t.contains("# >>> Imported from Neovim")
                    && t.contains("# <<< End of the Neovim import")
            }))
        })?;
        let kt = std::fs::read_to_string(&km).unwrap_or_default();
        if !kt.contains("jk") {
            return Err(format!("the import did not write the jk mapping: {kt}"));
        }
        notes.push(format!(
            "keymap.txt import block: {} line(s)",
            kt.lines()
                .skip_while(|l| !l.starts_with("# >>>"))
                .take_while(|l| !l.starts_with("# <<<"))
                .count()
        ));
        a.wait_state("the import dialog closed", MIN, |st| {
            st["dialog"] == Value::Bool(false)
        })?;
        a.wait_state("the editor has focus again", MIN, |st| {
            st["focus"] == "editor"
        })?;
        // The imported `jk` leaves insert mode at once, without a restart, and types nothing.
        vim_keys(a, "o")?;
        wait_vim(a, "INSERT")?;
        vim_keys(a, "jk")?;
        wait_vim(a, "NORMAL")?;
        let t = text_now(a);
        if t.contains("jk") {
            return Err("the imported jk mapping typed jk instead of leaving insert mode".into());
        }
        vim_keys(a, "u")?;
        wait_text(a, "u removed the opened line", &original)?;
        macro_slices(a, notes, &original)?;
        replace_after_a_move(a, notes, &original)?;
        ctrl_o_line_end(a, notes, &original)?;
        ctrl_o_macro_and_dot_of_r(a, notes, &original)?;
        undo_steps(a, notes, &original)?;
        Ok(())
    })
}

/// Hardening AO (ADR 1420): `u` takes back one change and no more, with the editor's own
/// typing. gpui-base joins a run of Backspaces into one undo step; on main a change whose
/// Backspaces went past its start (`Aa<BS><BS>y<Esc>` after `AQ<Esc>x`) folded the changes
/// before it into its step, so the second `u` did not bring `Q` back; and a macro run that
/// came back to its starting text (`xPx`) was undone only to there, so the second `u` took
/// back part of the run, not the recording's last change.
fn undo_steps(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("u after Backspaces the editor joined, and after a macro that came back to its start");
    let lines: Vec<&str> = original.lines().collect();
    let with6 = |l6: &str| {
        let mut l: Vec<&str> = lines.clone();
        l[5] = l6;
        l.join("\n") + if original.ends_with('\n') { "\n" } else { "" }
    };
    let l6 = lines[5];
    let last = l6.char_indices().last().map_or(0, |(i, _)| i);
    let skip = |n: usize| l6.char_indices().nth(n).map_or("", |(i, _)| &l6[i..]);
    // `u`, then the text it left: waits for the text to change, then compares.
    let undo = |a: &mut App, what: &str, want: String| -> Res<()> {
        let before = text_now(a);
        vim_keys(a, "u")?;
        let st = a.wait_state(&format!("u changed the text ({what})"), MIN, move |st| {
            active_text(st) != before
        })?;
        let now = active_text(&st).lines().nth(5).unwrap_or("").to_owned();
        if active_text(&st) != want {
            let want6 = want.lines().nth(5).unwrap_or("").to_owned();
            return Err(format!("{what}: line 6 {now:?}, not {want6:?}"));
        }
        Ok(())
    };
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for the undo steps", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    vim_keys(a, "A")?;
    wait_vim(a, "INSERT")?;
    vim_keys(a, "Q")?;
    a.key("escape")?;
    wait_vim(a, "NORMAL")?;
    wait_text(a, "AQ appended Q", &with6(&format!("{l6}Q")))?;
    vim_keys(a, "x")?;
    wait_text(a, "x deleted the Q", original)?;
    vim_keys(a, "A")?;
    wait_vim(a, "INSERT")?;
    vim_keys(a, "a")?;
    a.key("backspace")?;
    a.key("backspace")?;
    vim_keys(a, "y")?;
    a.key("escape")?;
    wait_vim(a, "NORMAL")?;
    wait_text(
        a,
        "Aa<BS><BS>y replaced the last character",
        &with6(&format!("{}y", &l6[..last])),
    )?;
    undo(a, "the first u", original.to_owned())?;
    undo(
        a,
        "the second u brings the Q back",
        with6(&format!("{l6}Q")),
    )?;
    undo(a, "the third u", original.to_owned())?;
    notes.push("u after Aa<BS><BS>y<Esc>: one step each, the changes before it kept".into());
    // A macro whose keys come back to the text they began on: one undo step.
    vim_keys(a, "0qaxPxq")?;
    wait_text(a, "the recorded xPx", &with6(skip(1)))?;
    vim_keys(a, "@a")?;
    wait_text(a, "@a ran xPx", &with6(skip(2)))?;
    undo(a, "u after @a", with6(skip(1)))?;
    undo(
        a,
        "the second u takes back the recording's x",
        original.to_owned(),
    )?;
    notes.push("u after @a of xPx: the run was one step".into());
    Ok(())
}

/// Hardening AH (ADRs 1350, 1351, 1353): insert mode's `<C-o>` with a command that ends at
/// the line's end, with `:`, and with a command that starts its own insert (`:help
/// i_CTRL-O`). On main `0iq<C-o>Dz` put `z` before `q`; after `<C-o>:s…<CR>` the engine stayed
/// in normal mode under an `(INSERT)` badge; after `<C-o>o…<Esc>` the badge still said
/// `(INSERT)` in normal mode.
fn ctrl_o_line_end(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("<C-o> at the line's end, <C-o>: and <C-o>o");
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for <C-o>", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    let line6 = |st: &Value| active_text(st).lines().nth(5).unwrap_or("").to_owned();
    vim_keys(a, "0iq")?;
    wait_vim(a, "INSERT")?;
    a.key("ctrl-o")?;
    wait_vim(a, "(INSERT)")?;
    vim_keys(a, "D")?;
    wait_vim(a, "INSERT")?;
    vim_keys(a, "z")?;
    a.key("escape")?;
    let st = wait_vim(a, "NORMAL")?;
    let after_d = line6(&st);
    if after_d != "qz" {
        return Err(format!(
            "0iq<C-o>Dz<Esc> left line 6 {after_d:?}, not \"qz\" (the insert starts after \
             the last character when <C-o>'s command ends at the line's end)"
        ));
    }
    // `<C-o>:` comes back to insert mode once the command has run.
    vim_keys(a, "A")?;
    wait_vim(a, "INSERT")?;
    a.key("ctrl-o")?;
    vim_keys(a, ":s/z/Z/")?;
    a.wait_state("the command line shows :s/z/Z/", MIN, |st| {
        st["status"]["vim_cmdline"] == ":s/z/Z/"
    })?;
    a.key("enter")?;
    wait_vim(a, "INSERT")?;
    vim_keys(a, "w")?;
    a.key("escape")?;
    let st = wait_vim(a, "NORMAL")?;
    let after_s = line6(&st);
    if after_s != "wqZ" {
        return Err(format!(
            "A<C-o>:s/z/Z/<CR>w<Esc> left line 6 {after_s:?}, not \"wqZ\""
        ));
    }
    // `<C-o>o` starts an insert of its own; its Esc ends it, and the badge says NORMAL.
    vim_keys(a, "A")?;
    wait_vim(a, "INSERT")?;
    a.key("ctrl-o")?;
    vim_keys(a, "o")?;
    wait_vim(a, "INSERT")?;
    vim_keys(a, "x")?;
    a.key("escape")?;
    wait_vim(a, "NORMAL")?;
    notes.push(format!(
        "<C-o>: line 6 {after_d:?} after 0iq<C-o>Dz, {after_s:?} after A<C-o>:s/z/Z/<CR>w; \
         NORMAL after <C-o>o x<Esc>"
    ));
    for _ in 0..10 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the <C-o> changes back", original)?;
    Ok(())
}

/// Hardening AL (ADRs 1390, 1393): `<C-o>` then `20000@a` of `jk` (40,000 keys) comes back
/// to insert mode in about the time the macro takes alone (on main each key looked through
/// the rest of the queue for `<C-o>`'s end, so the time grew with the square of the keys);
/// `.` of an `R` typed on a longer line replaces only the shorter line (on main it took the
/// line break and the next line too).
fn ctrl_o_macro_and_dot_of_r(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("<C-o> then a long macro, and . of R on a shorter line");
    let lines: Vec<&str> = original.lines().collect();
    let with = |l: &[String]| l.join("\n") + if original.ends_with('\n') { "\n" } else { "" };
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for <C-o>@a", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    // The macro alone first, in normal mode, with an `x` after it, for the time beside.
    let reps = 20_000u32;
    vim_keys(a, &format!("0{reps}@"))?;
    let t0 = Instant::now();
    a.ok("type a")?;
    a.ok("type x")?;
    let mut cut: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    cut[5] = lines[5].get(1..).unwrap_or("").to_owned();
    let cut = with(&cut);
    a.wait_state(
        &format!("{reps}@a then x"),
        Duration::from_secs(600),
        move |st| active_text(st) == cut,
    )?;
    let alone = t0.elapsed();
    vim_keys(a, "u")?;
    wait_text(a, "u put the character back", original)?;
    vim_keys(a, "0iq")?;
    wait_vim(a, "INSERT")?;
    a.key("ctrl-o")?;
    wait_vim(a, "(INSERT)")?;
    vim_keys(a, &format!("{reps}@"))?;
    let t0 = Instant::now();
    a.ok("type a")?;
    a.wait_state(
        &format!("<C-o>{reps}@a came back to insert mode"),
        Duration::from_secs(600),
        |st| st["status"]["vim"] == "INSERT",
    )?;
    let back = t0.elapsed();
    vim_keys(a, "z")?;
    a.key("escape")?;
    let st = wait_vim(a, "NORMAL")?;
    let line6 = active_text(&st).lines().nth(5).unwrap_or("").to_owned();
    let want6 = format!("qz{}", lines[5]);
    notes.push(format!(
        "<C-o>{reps}@a of jk (~{} keys): insert mode again after {back:.2?}; {reps}@a then \
         x alone: the x landed after {alone:.2?}",
        reps * 2
    ));
    if line6 != want6 {
        return Err(format!(
            "0iq<C-o>{reps}@az<Esc> left line 6 {line6:?}, not {want6:?}"
        ));
    }
    for _ in 0..4 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the <C-o>@a insert back", original)?;
    // Line 3 is longer than line 4 (`  """`): `R` of eight characters on 3, then `j0.`.
    vim_cmd(a, ":3")?;
    a.wait_state("the cursor on line 3 for R", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(3)
    })?;
    vim_keys(a, "0Rabcdefgh")?;
    a.key("escape")?;
    let after_r = active_text(&wait_vim(a, "NORMAL")?).to_owned();
    vim_keys(a, "j0.")?;
    let mut want: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    want[2] = format!("abcdefgh{}", lines[2].get(8..).unwrap_or(""));
    want[3] = "abcdefgh".into();
    let want = with(&want);
    let w = want.clone();
    let st = a.wait_state("the repeated R changed the text", MIN, move |st| {
        active_text(st) == w || active_text(st) != after_r
    })?;
    let now = active_text(&st).to_owned();
    if now != want {
        let l = |t: &str, i: usize| t.lines().nth(i).unwrap_or("").to_owned();
        return Err(format!(
            ". of R on a shorter line: lines 4-6 {:?} {:?} {:?}, not {:?} {:?} {:?}",
            l(&now, 3),
            l(&now, 4),
            l(&now, 5),
            l(&want, 3),
            l(&want, 4),
            l(&want, 5)
        ));
    }
    notes.push(". of R on a shorter line kept its line break and the next line".into());
    for _ in 0..4 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took both R changes back", original)?;
    Ok(())
}

/// Hardening AE (ADR 1320): in Replace mode an arrow key or a click starts a new insert
/// point, and Backspace before it only moves (`:help Replace-mode`, `:help
/// ins-special-special`). On main Backspace put a replaced character back over whatever
/// stood before the caret after the move: `RXY`, Right, Backspace wrote line 6's second
/// character over the third.
fn replace_after_a_move(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("Backspace after a move in Replace mode only moves");
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for Replace mode", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    vim_keys(a, "0RXY")?;
    wait_vim(a, "REPLACE")?;
    let typed = a.wait_state("XY replaced the start of line 6", MIN, |st| {
        active_text(st)
            .lines()
            .nth(5)
            .is_some_and(|l| l.starts_with("XY"))
    })?;
    let typed = active_text(&typed).to_owned();
    a.key("right")?;
    a.key("backspace")?;
    a.frames(2)?;
    let after_arrow = text_now(a);
    // A click on another line, then Backspace there.
    let (x, y) = editor_point(a)?;
    a.ok(&format!("click {x:.0} {y:.0}"))?;
    a.wait_state("the click moved the caret off line 6", MIN, |st| {
        st["active"]["cursor_line"]
            .as_u64()
            .is_some_and(|l| l != 6 && l > 0)
    })?;
    a.key("backspace")?;
    a.frames(2)?;
    let after_click = text_now(a);
    let kept = |t: &str| {
        if t == typed {
            "kept the text"
        } else {
            "changed the text"
        }
    };
    notes.push(format!(
        "Replace mode: Backspace after Right {}, after a click {}",
        kept(&after_arrow),
        kept(&after_click)
    ));
    if after_arrow != typed || after_click != typed {
        let line = |t: &str| t.lines().nth(5).unwrap_or("").to_owned();
        return Err(format!(
            "Backspace after a move in Replace mode changed the text: line 6 {:?} became {:?} \
             after Right, {:?} after a click",
            line(&typed),
            line(&after_arrow),
            line(&after_click)
        ));
    }
    a.key("escape")?;
    wait_vim(a, "NORMAL")?;
    for _ in 0..4 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the Replace typing back", original)?;
    Ok(())
}

/// Hardening U (ADR 1228): a macro of thousands of steps runs in slices. Timed: `N@a` of
/// `jk` with an `x` typed after it (it runs when the replay is done), for about 1,000 and
/// 100,000 steps: when the key that starts it is answered, when a frame request sent next
/// is, and when the `x` lands. Then `20000@a` of `A!<Esc>` with Esc typed at once: Esc must
/// stop it (on main the run finished before Esc was read).
fn macro_slices(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("a long macro: timings, and Esc stops it");
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    vim_keys(a, "0qajkq")?;
    a.frames(2)?;
    for reps in [500u32, 50_000] {
        vim_keys(a, &format!("{reps}@"))?;
        let t0 = Instant::now();
        a.ok("type a")?;
        let answered = t0.elapsed();
        a.frames(1)?;
        let framed = t0.elapsed();
        a.ok("type x")?;
        let want: String = {
            let mut lines: Vec<&str> = original.lines().collect();
            lines[5] = lines[5].get(1..).unwrap_or("");
            lines.join("\n") + if original.ends_with('\n') { "\n" } else { "" }
        };
        let w = want.clone();
        a.wait_state(
            &format!("{reps}@a then x"),
            Duration::from_secs(600),
            move |st| active_text(st) == w,
        )?;
        let done = t0.elapsed();
        notes.push(format!(
            "{reps}@a of jk (~{} steps): the key answered after {answered:.2?}, a frame after \
             {framed:.2?}, the x typed after it landed after {done:.2?}",
            reps * 2
        ));
        vim_keys(a, "u")?;
        wait_text(a, "u put the character back", original)?;
    }
    // Esc typed while a long macro runs stops it.
    vim_keys(a, "qbA!")?;
    a.key("escape")?;
    vim_keys(a, "q")?;
    wait_vim(a, "NORMAL")?;
    vim_keys(a, "u")?;
    wait_text(a, "u took the recorded change back", original)?;
    let reps = 20_000usize;
    vim_keys(a, &format!("{reps}@"))?;
    let t0 = Instant::now();
    a.ok("type b")?;
    a.key("escape")?;
    let esc = t0.elapsed();
    a.frames(2)?;
    let st = wait_vim(a, "NORMAL")?;
    let line6 = active_text(&st).lines().nth(5).unwrap_or("").to_owned();
    let bangs = line6.len() - line6.trim_end_matches('!').len();
    notes.push(format!(
        "{reps}@a of A! then Esc: Esc answered after {esc:.2?}; {bangs} of {reps} appended"
    ));
    if bangs >= reps {
        return Err(format!(
            "Esc did not stop a running macro: all {reps} runs were made before it was read"
        ));
    }
    for _ in 0..8 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the interrupted run back", original)?;
    macro_click(a, notes, original)
}

/// Hardening Z (ADR 1273): a click while a long macro runs stops it where it was. On main
/// the rest of the run went on at the clicked line (`A!` appended there).
fn macro_click(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("a click while a long macro runs stops it");
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for the click", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    let (x, y) = editor_point(a)?;
    let reps = 20_000usize;
    vim_keys(a, &format!("{reps}@"))?;
    a.ok("type b")?;
    a.frames(2)?;
    a.ok(&format!("click {x:.0} {y:.0}"))?;
    let t0 = Instant::now();
    let st = a.wait_state("the click moved the caret off line 6", MIN, |st| {
        st["active"]["cursor_line"]
            .as_u64()
            .is_some_and(|l| l != 6 && l > 0)
    })?;
    let clicked = t0.elapsed();
    let at = st["active"]["cursor_line"].as_u64().unwrap_or(1) as usize - 1;
    let first = active_text(&st).lines().nth(at).unwrap_or("").to_owned();
    // A run going on would append to the clicked line within a few slices.
    std::thread::sleep(Duration::from_millis(1500));
    a.frames(2)?;
    let now = text_now(a);
    let first_now = now.lines().nth(at).unwrap_or("").to_owned();
    let line6 = now.lines().nth(5).unwrap_or("").to_owned();
    let bangs = line6.len() - line6.trim_end_matches('!').len();
    let first_orig = original.lines().nth(at).unwrap_or("");
    notes.push(format!(
        "{reps}@a of A! then a click on line {}: the caret moved after {clicked:.2?}; \
         {bangs} of {reps} appended on line 6; the clicked line {}",
        at + 1,
        if first_now == first_orig {
            "unchanged"
        } else {
            "changed"
        }
    ));
    if first != first_orig || first_now != first_orig {
        return Err(format!(
            "the macro went on at the clicked line {}: it is {first_now:?}, was {first_orig:?}",
            at + 1
        ));
    }
    if bangs >= reps {
        return Err(format!(
            "the click did not stop a running macro: all {reps} runs were made"
        ));
    }
    let later = text_now(a);
    std::thread::sleep(Duration::from_millis(500));
    a.frames(2)?;
    if text_now(a) != later {
        return Err("the macro still ran after the click".into());
    }
    wait_vim(a, "NORMAL")?;
    for _ in 0..8 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the clicked-off run back", original)?;
    macro_action(a, notes, original)?;
    macro_click_outside(a, notes, original)
}

/// Hardening AB (ADR 1290): a long macro whose IDE action moves the caret runs to its end.
/// The action is dispatched at the end of the update, after the slice paused; on main the
/// caret it moved was taken for a click, and the run stopped ("Macro interrupted") after its
/// first slice. `Q` (keymap.txt) moves the caret down; `6G` brings it back, so every run
/// appends to line 6 however the slices fall.
fn macro_action(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("a long macro with an IDE action that moves the caret runs to its end");
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for the action macro", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    vim_keys(a, "qcQ6GA!")?;
    a.key("escape")?;
    vim_keys(a, "q")?;
    wait_vim(a, "NORMAL")?;
    vim_keys(a, "u")?;
    wait_text(
        a,
        "u took the recorded action macro's change back",
        original,
    )?;
    let reps = 300usize;
    // The action lands at the end of an update, so where a slice pauses (between `6G` and
    // `A`, say) decides the line a run appends to: count every `!` in the file.
    let base = original.matches('!').count();
    vim_keys(a, &format!("{reps}@"))?;
    let t0 = Instant::now();
    a.ok("type c")?;
    let mut last = (0usize, Instant::now());
    let got = loop {
        std::thread::sleep(Duration::from_millis(300));
        a.frames(1)?;
        let n = text_now(a).matches('!').count().saturating_sub(base);
        if n >= reps || t0.elapsed() > Duration::from_secs(300) {
            break n;
        }
        if n != last.0 {
            last = (n, Instant::now());
        } else if last.1.elapsed() > Duration::from_secs(5) {
            // Nothing appended for 5 s: the run stopped.
            break n;
        }
    };
    let done = t0.elapsed();
    let notice = a
        .state()
        .and_then(|st| st["status"]["notice"].as_str().map(str::to_owned))
        .unwrap_or_default();
    notes.push(format!(
        "{reps}@c of Q (Move Down) 6G A!: {got} of {reps} appended after {done:.2?}; notice {notice:?}"
    ));
    if got != reps {
        return Err(format!(
            "the macro's own IDE action stopped it: {got} of {reps} runs, notice {notice:?}"
        ));
    }
    for _ in 0..12 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the action macro's runs back", original)?;
    Ok(())
}

/// Hardening AB (ADR 1290): a click outside the editor (here the empty part of the file
/// tree, below its entries) stops a long macro too, as a click in a panel that jumps would.
/// On main only a click in the editor or a caret it moved stopped it, and the run went on.
fn macro_click_outside(a: &mut App, notes: &mut Vec<String>, original: &str) -> Res<()> {
    a.step("a click outside the editor while a long macro runs stops it");
    vim_cmd(a, ":6")?;
    a.wait_state("the cursor on line 6 for the outside click", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(6)
    })?;
    let (x, y) = tree_point(a)?;
    let reps = 20_000usize;
    vim_keys(a, &format!("{reps}@"))?;
    a.ok("type b")?;
    a.frames(2)?;
    a.ok(&format!("click {x:.0} {y:.0}"))?;
    let t0 = Instant::now();
    let bangs = |t: &str| {
        let l = t.lines().nth(5).unwrap_or("");
        l.len() - l.trim_end_matches('!').len()
    };
    // A run going on appends within a few slices; one stopped stays as it is.
    std::thread::sleep(Duration::from_millis(1500));
    a.frames(2)?;
    let first = text_now(a);
    std::thread::sleep(Duration::from_millis(1000));
    a.frames(2)?;
    let later = text_now(a);
    let got = bangs(&later);
    notes.push(format!(
        "{reps}@b of A! then a click in the file tree at {x:.0},{y:.0}: {got} of {reps} appended; \
         the text {} in the second after ({:.2?} after the click)",
        if first == later {
            "stayed"
        } else {
            "still changed"
        },
        t0.elapsed()
    ));
    if got >= reps || first != later {
        return Err(format!(
            "a click outside the editor did not stop a running macro: {got} of {reps} runs, \
             still running: {}",
            first != later
        ));
    }
    // The click may have taken the focus: back to the editor, then undo the runs.
    let (ex, ey) = editor_point(a)?;
    a.ok(&format!("click {ex:.0} {ey:.0}"))?;
    a.wait_state("the editor has focus after the outside click", MIN, |st| {
        st["focus"] == "editor"
    })?;
    wait_vim(a, "NORMAL")?;
    for _ in 0..8 {
        if text_now(a) == original {
            break;
        }
        vim_keys(a, "u")?;
        a.frames(2)?;
    }
    wait_text(a, "u took the run stopped from outside back", original)?;
    Ok(())
}

/// A point in the panel left of the largest editor showing (the file tree), low enough to be
/// below the tree's entries for the journey's small project.
fn tree_point(a: &mut App) -> Res<(f64, f64)> {
    let (ex, ey) = editor_point(a)?;
    let e = a
        .find("role:multilinetextinput")?
        .into_iter()
        .filter(|e| e["visible"] == Value::Bool(true))
        .max_by(|p, q| {
            let w = |e: &Value| e["bounds"]["width"].as_f64().unwrap_or(0.0);
            w(p).total_cmp(&w(q))
        })
        .ok_or("no visible editor element")?;
    let b = &e["bounds"];
    let left = b["x"].as_f64().unwrap_or(0.0);
    let (y0, h) = (
        b["y"].as_f64().unwrap_or(0.0),
        b["height"].as_f64().unwrap_or(0.0),
    );
    if left < 120.0 {
        return Err(format!(
            "no panel left of the editor to click (editor at x {left:.0}, point {ex:.0},{ey:.0})"
        ));
    }
    Ok((left / 2.0, y0 + h * 0.85))
}

/// A point in the text of the largest editor showing, right of the gutter, about two fifths
/// down (a line other than the cursor's line 6 in money.ex).
fn editor_point(a: &mut App) -> Res<(f64, f64)> {
    let mut found = Vec::new();
    for role in ["multilinetextinput", "textinput"] {
        found = a
            .find(&format!("role:{role}"))?
            .into_iter()
            .filter(|e| e["visible"] == Value::Bool(true))
            .collect();
        if !found.is_empty() {
            break;
        }
    }
    let area = |e: &Value| {
        e["bounds"]["width"].as_f64().unwrap_or(0.0) * e["bounds"]["height"].as_f64().unwrap_or(0.0)
    };
    let e = found
        .iter()
        .max_by(|a, b| area(a).total_cmp(&area(b)))
        .ok_or("no visible editor element to click")?;
    let b = &e["bounds"];
    let (x, y, w, h) = (
        b["x"].as_f64().unwrap_or(0.0),
        b["y"].as_f64().unwrap_or(0.0),
        b["width"].as_f64().unwrap_or(0.0),
        b["height"].as_f64().unwrap_or(0.0),
    );
    Ok((x + w * 0.6, y + h * 0.4))
}

// ---- B-08 --------------------------------------------------------------------------------

fn editor_groups(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "editor-groups", "library")?;
    let money = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec("editor-groups", vec![s(&project), s(&money)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        a.palette("Split Editor Right")?;
        let st = a.wait_state("two groups showing money.ex", MIN, |st| {
            let g = groups(st);
            g.len() == 2
                && g.iter()
                    .all(|(_, _, t, _)| t.iter().any(|p| p.ends_with("money.ex")))
        })?;
        notes.push(format!("after Split Right: {}", groups_text(&st)));
        a.wait_state("the new group is focused", MIN, |st| {
            groups(st).get(1).is_some_and(|g| g.0) && st["focus"] == "editor"
        })?;
        // Typing in one view shows in the other; one undo takes it back in both.
        let original = text_now(a);
        go_to_text(a, "defmodule SampleBank.Money do")?;
        a.key("end")?;
        type_q(a, " # b08")?;
        a.wait_state("both views show the keystrokes", MIN, |st| {
            active_text(st).contains("defmodule SampleBank.Money do # b08")
                && st["groups"]["active_views"]["same"] == Value::Bool(true)
                && st["groups"]["active_views"]["views"].as_u64() == Some(2)
        })?;
        a.key("secondary-z")?;
        a.wait_state("one undo restores both views", MIN, |st| {
            active_text(st) == original && st["groups"]["active_views"]["same"] == Value::Bool(true)
        })?;
        // A second file in the right group, then Split Down: three groups.
        go_to_file(a, "money_test", "test/sample_bank/money_test.exs")?;
        a.palette("Split Editor Down")?;
        let st = a.wait_state("three groups", MIN, |st| groups(st).len() == 3)?;
        notes.push(format!("after Split Down: {}", groups_text(&st)));
        // Pin money.ex in the first group; Close Other Tabs keeps it.
        a.palette("Focus First Group")?;
        a.wait_state("the first group focused", MIN, |st| {
            groups(st).first().is_some_and(|g| g.0) && st["focus"] == "editor"
        })?;
        a.palette("Pin Tab")?;
        a.wait_state("money.ex pinned", MIN, |st| {
            groups(st).first().is_some_and(|g| {
                g.2.first().is_some_and(|p| p.ends_with("money.ex")) && g.3.first() == Some(&true)
            })
        })?;
        go_to_file(a, "lib/sample_bank.ex", "lib/sample_bank.ex")?;
        go_to_file(a, "account.ex", "lib/sample_bank/account.ex")?;
        a.wait_state("three tabs in the first group", MIN, |st| {
            groups(st).first().is_some_and(|g| g.0 && g.2.len() == 3)
        })?;
        a.palette("Close Other Tabs")?;
        let st = a.wait_state("Close Other Tabs kept the pinned tab", MIN, |st| {
            groups(st).first().is_some_and(|g| {
                g.2.len() == 2
                    && g.2[0].ends_with("money.ex")
                    && g.3[0]
                    && g.2[1].ends_with("account.ex")
            })
        })?;
        notes.push(format!(
            "after Pin and Close Other Tabs: {}",
            groups_text(&st)
        ));
        // Move account.ex's tab to the group on the right.
        a.palette("Move Tab to Group Right")?;
        let st = a.wait_state("the tab moved right", MIN, |st| {
            let g = groups(st);
            g.first()
                .is_some_and(|g| !g.2.iter().any(|p| p.ends_with("account.ex")))
                && g.iter()
                    .skip(1)
                    .any(|g| g.0 && g.2.iter().any(|p| p.ends_with("account.ex")))
        })?;
        notes.push(format!(
            "after Move Tab to Group Right: {}",
            groups_text(&st)
        ));
        // The bottom group's last tab closes the group.
        let n = groups(&st).len();
        a.palette("Focus Third Group")?;
        let st = a.wait_state("the third group focused", MIN, |st| {
            groups(st).get(2).is_some_and(|g| g.0)
        })?;
        let tabs = groups(&st)[2].2.len();
        for _ in 0..tabs {
            a.palette("Close Tab")?;
        }
        let st = a.wait_state("the empty group closed", MIN, move |st| {
            groups(st).len() == n - 1
        })?;
        notes.push(format!(
            "after closing the group's tabs: {}",
            groups_text(&st)
        ));
        Ok(())
    })?;
    // The layout comes back after a restart with the folder alone (a file named on the
    // command line replaces the saved tabs, and then the saved groups do not apply: ADR 0953).
    let before = std::fs::read_to_string(spec.state_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|st| groups(&st))
        .unwrap_or_default();
    spec.args = vec![s(&project)];
    drive(env, &spec, 1, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        let want = before.clone();
        let st = a.wait_state("the groups restored", 2 * MIN, move |st| {
            let g = groups(st);
            g.len() == want.len() && g.iter().zip(&want).all(|(x, y)| x.2 == y.2 && x.3 == y.3)
        });
        match st {
            Ok(st) => notes.push(format!("after the restart: {}", groups_text(&st))),
            Err(e) => {
                let now = a.state().map(|s| groups_text(&s)).unwrap_or_default();
                return Err(format!("{e}; groups now: {now}"));
            }
        }
        Ok(())
    })
}

// ---- N-01 --------------------------------------------------------------------------------

fn learn_elixir(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let home = env.work.join("learn-elixir").join("home");
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let home = std::fs::canonicalize(&home).map_err(|e| e.to_string())?;
    // The wizard's default location: next to the open folder.
    let app_dir = home.parent().unwrap_or(&home).join("learn_elixir");
    let spec = env.spec("learn-elixir", vec![s(&home)], &home);
    drive(env, &spec, 0, steps, notes, |a, notes| {
        a.wait_state("the trust dialog for the empty folder", MIN, |st| {
            st["trust_dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:trust-keep-restricted", MIN)?;
        a.click_id("trust-keep-restricted")?;
        a.wait_state("restricted mode", MIN, |st| {
            st["trust_dialog"] == Value::Bool(false)
        })?;
        a.palette("New Project…")?;
        a.wait_state("the New Project page", MIN, |st| st["aux"] == "new_project")?;
        a.wait_find("id:np-kind-learn", MIN)?;
        a.click_id("np-kind-learn")?;
        a.wait_find("role:textinput", MIN)?;
        let named = a
            .find("role:textinput")?
            .iter()
            .any(|e| e["value"] == "learn_elixir");
        if !named {
            return Err("Learn Elixir did not name the project learn_elixir".into());
        }
        // The Phoenix route exercise needs Phoenix compiled; this journey keeps to the eight
        // plain exercises (ADR 0951). Its default turns on when the toolchain check finds
        // Hex and Rebar3, and Create waits for that check: read the box only after it
        // (ADR 0959).
        a.wait_enabled("np-create", 2 * MIN)?;
        let phx = a.find("role:checkbox")?;
        if let Some(c) = phx.iter().find(|c| {
            c["visible"] == Value::Bool(true)
                && c["label"].as_str().is_some_and(|l| l.contains("Phoenix"))
                && c["checked"] == Value::Bool(true)
                && c["disabled"] != Value::Bool(true)
        }) {
            let b = &c["bounds"];
            let (x, y) = (
                b["x"].as_f64().unwrap_or(0.0) + 8.0,
                b["y"].as_f64().unwrap_or(0.0) + b["height"].as_f64().unwrap_or(0.0) / 2.0,
            );
            a.step("untick the Phoenix route exercise");
            a.ok(&format!("click {x:.0} {y:.0}"))?;
            wait_until("the Phoenix exercise unticked", MIN, || {
                Ok(!a.find("role:checkbox")?.iter().any(|c| {
                    c["label"].as_str().is_some_and(|l| l.contains("Phoenix"))
                        && c["checked"] == Value::Bool(true)
                }))
            })?;
        }
        a.click_when_enabled("np-create", 2 * MIN)?;
        let app_s = s(&app_dir);
        a.wait_state(
            "the Learn Elixir project open and trusted",
            3 * MIN,
            move |st| {
                st["root"].as_str() == Some(app_s.as_str()) && st["trusted"] == Value::Bool(true)
            },
        )?;
        let st = a.wait_state("README.md and patterns.ex in tabs", MIN, |st| {
            let tabs: Vec<&str> = st["tabs"]
                .as_array()
                .map(|t| t.iter().filter_map(|t| t["path"].as_str()).collect())
                .unwrap_or_default();
            tabs.iter().any(|p| p.ends_with("README.md"))
                && tabs
                    .iter()
                    .any(|p| p.ends_with("lib/learn_elixir/patterns.ex"))
        })?;
        notes.push(format!(
            "tabs: {}",
            st["tabs"].as_array().map_or(0, |t| t.len())
        ));
        wait_trusted_ready(a)?;
        a.palette("Show Tests")?;
        let strip = a.wait_find("id:learn-progress", MIN)?;
        let label = strip["label"].as_str().unwrap_or("").to_owned();
        notes.push(format!("progress strip: {label:?}"));
        if !label.contains("0 of") {
            return Err(format!(
                "the progress strip does not start at 0 solved: {label:?}"
            ));
        }
        let total: String = label
            .split(" of ")
            .nth(1)
            .unwrap_or("")
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        // `?` in the Tests view: Show Tests gives it the keyboard (ADR 1044), so `?` opens
        // Keys for This View there and names the view it is for.
        a.wait_state("the Tests view has the keyboard", MIN, |st| {
            st["focus"] == "in-workspace"
        })?;
        type_q(a, "?")?;
        let st = a.wait_state("the keys sheet", MIN, |st| {
            st["shown"]["keys_sheet"]
                .as_str()
                .is_some_and(|t| t.starts_with("Keys for") || t == "Keyboard Shortcuts")
                && st["dialog"] == Value::Bool(true)
        })?;
        let sheet = st["shown"]["keys_sheet"].as_str().unwrap_or("").to_owned();
        notes.push(format!("? opened {sheet:?}"));
        if sheet.contains("Editor") {
            return Err(format!("? in the TESTS view opened {sheet:?}"));
        }
        a.click_when_enabled("keys-close", MIN)?;
        a.wait_state("the sheet closed", MIN, |st| {
            st["dialog"] == Value::Bool(false)
        })?;
        wait_runnable(a)?;
        a.palette("Run All Tests")?;
        wait_tests(a, "every exercise fails", 4 * MIN, |t| {
            t.contains("failing")
        })?;
        // Exercise 1, as the hints say.
        go_to_file(a, "patterns.ex", "lib/learn_elixir/patterns.ex")?;
        for (needle, text) in [
            (
                "def greet(_person)",
                "def greet(%{name: name}), do: \"Hello, #{name}!\"",
            ),
            ("def swap(_pair)", "def swap({a, b}), do: {b, a}"),
            (
                "def first(_list)",
                "def first([]), do: nil\ndef first([first | _rest]), do: first",
            ),
        ] {
            go_to_text(a, needle)?;
            a.key("shift-end")?;
            a.type_text(text)?;
            a.key("escape")?;
            wait_typed(a, text)?;
        }
        save(a)?;
        let disk = std::fs::read_to_string(app_dir.join("lib/learn_elixir/patterns.ex"))
            .map_err(|e| e.to_string())?;
        for want in [
            "def greet(%{name: name}), do: \"Hello, #{name}!\"",
            "def swap({a, b}), do: {b, a}",
        ] {
            if !disk.contains(want) {
                return Err(format!("patterns.ex on disk lacks {want:?}: {disk}"));
            }
        }
        a.palette("Run All Tests")?;
        wait_tests(a, "the run after the fix", 4 * MIN, |t| {
            t.contains("failing") || t.contains("passed")
        })?;
        a.palette("Show Tests")?;
        let want = format!("1 of {total}");
        let deadline = Instant::now() + MIN;
        loop {
            let l = a.wait_find("id:learn-progress", MIN)?["label"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            if l.contains(&want) {
                notes.push(format!("after solving exercise 1: {l:?}"));
                break;
            }
            if Instant::now() > deadline {
                return Err(format!("the strip says {l:?}, want {want:?}"));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        // Ctrl/Cmd+K Ctrl/Cmd+S in the editor: Keys for Editor.
        go_to_file(a, "patterns.ex", "lib/learn_elixir/patterns.ex")?;
        a.key("secondary-k secondary-s")?;
        let st = a.wait_state("Keys for Editor", MIN, |st| {
            st["shown"]["keys_sheet"] == "Keys for Editor" && st["dialog"] == Value::Bool(true)
        })?;
        notes.push(format!(
            "Ctrl+K Ctrl+S opened {}",
            st["shown"]["keys_sheet"]
        ));
        a.click_when_enabled("keys-close", MIN)?;
        a.wait_state("the sheet closed", MIN, |st| {
            st["dialog"] == Value::Bool(false)
        })?;
        Ok(())
    })
}

// ---- E-06 --------------------------------------------------------------------------------

fn graph(st: &Value) -> &Value {
    &st["view"]["graph"]
}

fn supervision_graph(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "supervision-graph", "otp")?;
    let mut spec = env.spec("supervision-graph", vec![s(&project)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    drive(env, &spec, 0, steps, notes, |a, notes| {
        let root = s(&project);
        a.wait_state("folder open", MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
        })?;
        wait_trusted_ready(a)?;
        a.palette("Run")?;
        a.wait_state("the run attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        a.palette("Show Runtime")?;
        a.wait_state("the supervision tree", MIN, |st| {
            st["aux"] == "runtime" && st["runtime"]["tree_rows"].as_u64().unwrap_or(0) > 1
        })?;
        a.wait_find("id:rt-mode-graph", MIN)?;
        a.step("click Graph");
        a.click_id("rt-mode-graph")?;
        let st = a.wait_state("the graph with the app's processes", MIN, |st| {
            st["view"]["on"] == Value::Bool(true) && graph(st)["nodes"].as_u64().unwrap_or(0) > 3
        })?;
        notes.push(format!("graph nodes: {}", graph(&st)["nodes"]));
        // The graph's search field and a name: the match lit, the rest dimmed; Enter selects
        // it and gives the graph the keys; Escape there clears the search and keeps the
        // selection.
        fill_input(
            a,
            "the graph search",
            |label, _| label == "Search the graph",
            "vault",
        )?;
        let st = a.wait_state("vault matched", MIN, |st| {
            let g = graph(st);
            g["query"] == "vault"
                && g["lit_count"].as_u64().unwrap_or(0) >= 1
                && g["dimmed"] == Value::Bool(true)
                && g["lit"]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|n| n == "OtpLab.Vault"))
        })?;
        notes.push(format!("search vault: {} lit", graph(&st)["lit_count"]));
        a.key("enter")?;
        a.wait_state("Enter selects OtpLab.Vault", MIN, |st| {
            graph(st)["selected"] == "OtpLab.Vault"
        })?;
        a.key("escape")?;
        a.wait_state("Escape clears the search, the selection stays", MIN, |st| {
            let g = graph(st);
            g["query"] == "" && g["selected"] == "OtpLab.Vault"
        })?;
        // The arrow keys move the selection along the tree.
        a.key("up")?;
        let st = a.wait_state("Up selects another node", MIN, |st| {
            let sel = &graph(st)["selected"];
            !sel.is_null() && sel != "OtpLab.Vault"
        })?;
        notes.push(format!("Up from OtpLab.Vault: {}", graph(&st)["selected"]));
        // Filter: workers only.
        a.wait_find("id:graph-filter", MIN)?;
        a.click_id("graph-filter")?;
        a.wait_find("role:menuitem label:\"Workers only\"", MIN)?;
        a.ok("click role:menuitem label:\"Workers only\"")?;
        let st = a.wait_state("the Workers only filter", MIN, |st| {
            let g = graph(st);
            g["kind_filter"] == "Workers"
                && g["filters"].as_u64() == Some(1)
                && g["dimmed"] == Value::Bool(true)
        })?;
        notes.push(format!("Workers only: {} lit", graph(&st)["lit_count"]));
        a.wait_find("id:graph-filter", MIN)?;
        a.click_id("graph-filter")?;
        a.wait_find("role:menuitem label:\"Supervisors and workers\"", MIN)?;
        a.ok("click role:menuitem label:\"Supervisors and workers\"")?;
        a.wait_state("the filter cleared", MIN, |st| {
            graph(st)["filters"].as_u64() == Some(0)
        })?;
        // Tree and back keeps the selection.
        let sel = a
            .state()
            .map(|s| graph(&s)["selected"].clone())
            .unwrap_or_default();
        a.click_id("rt-mode-tree")?;
        a.wait_state("the tree", MIN, |st| st["view"]["on"] == Value::Bool(false))?;
        a.click_id("rt-mode-graph")?;
        a.wait_state("the graph again, same selection", MIN, move |st| {
            st["view"]["on"] == Value::Bool(true) && graph(st)["selected"] == sel
        })?;
        a.palette("Stop App")?;
        let st = a.wait_state("the run stopped", MIN, |st| {
            st["runtime"]["run"]["alive"] != Value::Bool(true)
        })?;
        let left = st["runtime"]["run"]["remaining"].clone();
        if left.as_array().is_some_and(|l| !l.is_empty()) {
            return Err(format!("owned processes left after Stop: {left}"));
        }
        Ok(())
    })
}

// ---- O-01 --------------------------------------------------------------------------------

/// Log lines the flood writes.
const FLOOD: u32 = 3000;

/// A small app that floods Logger, crashes a named GenServer whose state holds a secret, and
/// raises deep in `Enum` (a trace with frames to fold).
fn write_readable_app(dir: &Path, secret: &str) -> Res<()> {
    let files: [(&str, String); 5] = [
        (
            "mix.exs",
            "defmodule HbReadable.MixProject do\n  use Mix.Project\n\n  def project do\n    [app: :hb_readable, version: \"0.1.0\", elixir: \"~> 1.18\", deps: []]\n  end\n\n  def application do\n    [mod: {HbReadable.Application, []}, extra_applications: [:logger]]\n  end\nend\n".into(),
        ),
        (
            "config/config.exs",
            "import Config\n\n# Every line reaches the console: no burst limit (500 a second by default) and no\n# overload dropping in the flood.\nconfig :logger, :default_handler,\n  config: [sync_mode_qlen: 0, burst_limit_enable: false, drop_mode_qlen: 100_000, flush_qlen: 100_000]\n".into(),
        ),
        (
            "lib/hb_readable/application.ex",
            "defmodule HbReadable.Application do\n  @moduledoc false\n  use Application\n\n  @impl true\n  def start(_type, _args) do\n    children = [HbReadable.Vault, {Task, &HbReadable.Noise.run/0}]\n    Supervisor.start_link(children, strategy: :one_for_one, name: HbReadable.Supervisor, max_restarts: 10)\n  end\nend\n".into(),
        ),
        (
            "lib/hb_readable/vault.ex",
            format!("defmodule HbReadable.Vault do\n  @moduledoc false\n  use GenServer\n\n  def start_link(_), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)\n\n  @impl true\n  def init(:ok), do: {{:ok, %{{api_key: \"{secret}\", items: [1, 2, 3]}}}}\n\n  @impl true\n  def handle_cast(:crash, _state), do: raise(\"hb vault crash\")\nend\n"),
        ),
        (
            "lib/hb_readable/noise.ex",
            format!("defmodule HbReadable.Noise do\n  @moduledoc false\n  require Logger\n\n  def run do\n    Process.sleep(2000)\n    for i <- 1..{FLOOD}, do: Logger.info(\"hb flood line #{{i}}\")\n    Process.sleep(500)\n    GenServer.cast(HbReadable.Vault, :crash)\n    Process.sleep(500)\n    spawn(fn -> deep(3) end)\n    Process.sleep(500)\n    Logger.info(\"hb noise done\")\n  end\n\n  def deep(0), do: raise(ArgumentError, \"hb deep failure\")\n  def deep(n), do: Enum.map([n], fn x -> deep(x - 1) end)\nend\n"),
        ),
    ];
    for (rel, text) in files {
        let p = dir.join(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

fn readable(st: &Value) -> &Value {
    &st["console_readable"]
}

fn readable_output(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = env.work.join("readable-output").join("project");
    let secret = env.canaries.value("vaultpassword");
    write_readable_app(&project, &secret)?;
    env.canaries.seed_project(&project)?;
    git_init(&project)?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let mut spec = env.spec("readable-output", vec![s(&project)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let canaries_env: Vec<String> = env.canaries.env().into_iter().map(|(_, v)| v).collect();
    drive(env, &spec, 0, steps, notes, |a, notes| {
        let root = s(&project);
        a.wait_state("folder open", MIN, move |st| {
            st["root"].as_str() == Some(root.as_str())
        })?;
        wait_trusted_ready(a)?;
        let t0 = Instant::now();
        a.palette("Run")?;
        a.wait_state("the run attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        a.palette("Show Console")?;
        let st = a.wait_state(
            "the flood, the crash and the trace in the console",
            3 * MIN,
            |st| {
                let r = readable(st);
                r["kinds"]["Log"].as_u64().unwrap_or(0) >= u64::from(FLOOD)
                    && r["kinds"]["Crash"].as_u64().unwrap_or(0) >= 1
                    && r["shown"].as_array().is_some_and(|rows| {
                        rows.iter().any(|r| {
                            r["text"]
                                .as_str()
                                .is_some_and(|t| t.contains("hb noise done"))
                        })
                    })
            },
        )?;
        let r = readable(&st);
        notes.push(format!(
            "{} entries ({} rows, {} folded-frame rows) {:.1} s after Run; kinds {}",
            r["entries"],
            r["rows"],
            r["folded"],
            t0.elapsed().as_secs_f64(),
            r["kinds"]
        ));
        // The UI answers while the console holds the flood.
        let t1 = Instant::now();
        a.frames(3)?;
        notes.push(format!(
            "3 frames with the flood shown: {:.0} ms",
            t1.elapsed().as_secs_f64() * 1e3
        ));
        // The crash card: its state folded to one masked line.
        a.palette("Output: Errors Only")?;
        let st = a.wait_state("errors only: the crash card's state row", MIN, |st| {
            readable(st)["shown"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["kind"] == "term"
                        && r["text"].as_str().is_some_and(|t| t.starts_with("State"))
                })
            })
        })?;
        let rows = readable(&st)["shown"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let state_row = rows
            .iter()
            .find(|r| {
                r["kind"] == "term" && r["text"].as_str().is_some_and(|t| t.starts_with("State"))
            })
            .and_then(|r| r["text"].as_str())
            .unwrap_or("")
            .to_owned();
        notes.push(format!(
            "crash card state row: {:?}",
            state_row.chars().take(120).collect::<String>()
        ));
        if state_row.contains(&secret) || !state_row.contains("**masked**") {
            return Err(format!(
                "the crash card's state is not masked: {state_row:?}"
            ));
        }
        if rows
            .iter()
            .any(|r| r["text"].as_str().is_some_and(|t| t.contains(&secret)))
        {
            return Err("a readable row shows the vault's password".into());
        }
        if !rows.iter().any(|r| r["kind"] == "folded") {
            return Err(format!("no folded frames among the error rows: {rows:?}"));
        }
        if rows.iter().any(|r| {
            r["text"]
                .as_str()
                .is_some_and(|t| t.contains("hb flood line"))
        }) {
            return Err("Errors Only still shows the flood's info lines".into());
        }
        a.palette("Output: Errors Only")?;
        a.wait_state("all entries again", MIN, |st| {
            readable(st)["shown"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("hb noise done"))
                })
            })
        })?;
        // Raw shows the text as it came; Readable comes back.
        a.palette("Output: Readable or Raw")?;
        a.wait_state("Raw", MIN, |st| st["console_raw"] == Value::Bool(true))?;
        a.palette("Output: Readable or Raw")?;
        a.wait_state("Readable", MIN, |st| {
            st["console_raw"] == Value::Bool(false)
        })?;
        a.palette("Output: Pause or Resume")?;
        a.wait_state("paused", MIN, |st| {
            readable(st)["paused"] == Value::Bool(true)
        })?;
        a.palette("Output: Pause or Resume")?;
        a.wait_state("resumed", MIN, |st| {
            readable(st)["paused"] == Value::Bool(false)
        })?;
        if let Some(st) = a.state() {
            let all = shown_texts(&st).join("\n");
            if let Some(c) = canaries_env.iter().find(|c| all.contains(c.as_str())) {
                return Err(format!("an environment secret is shown in the output: {c}"));
            }
        }
        a.palette("Stop App")?;
        let st = a.wait_state("the run stopped", MIN, |st| {
            st["runtime"]["run"]["alive"] != Value::Bool(true)
        })?;
        let left = st["runtime"]["run"]["remaining"].clone();
        if left.as_array().is_some_and(|l| !l.is_empty()) {
            return Err(format!("owned processes left after Stop: {left}"));
        }
        Ok(())
    })
}

// ---- C-09b -------------------------------------------------------------------------------

fn changes(st: &Value) -> &Value {
    &st["changes"]
}

fn list_has(v: &Value, suffix: &str) -> bool {
    v.as_array().is_some_and(|l| {
        l.iter()
            .any(|p| p.as_str().is_some_and(|p| p.ends_with(suffix)))
    })
}

fn git_workflow(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "git-workflow", "library")?;
    let run = env.work.join("git-workflow");
    let origin = run.join("origin.git");
    git(&run, &["init", "-q", "--bare", "-b", "main", &s(&origin)])?;
    git(&project, &["remote", "add", "origin", &s(&origin)])?;
    git(&project, &["push", "-q", "-u", "origin", "main"])?;
    let gitconfig = journey_gitconfig(&run.join("gitconfig.d"))?;
    let money = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec("git-workflow", vec![s(&project), s(&money)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push(("GIT_CONFIG_GLOBAL".into(), s(&gitconfig)));
    spec.env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    let base = git(&project, &["rev-parse", "HEAD"])?.trim().to_owned();
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        // Two hunks in money.ex (its first and last lines), one line in sample_bank.ex.
        insert_after(a, "defmodule SampleBank.Money do", "# hb first hunk")?;
        let st = a.state().ok_or("no state")?;
        let last = active_text(&st).lines().count() as u32;
        go_to_line(a, last.saturating_sub(1))?;
        a.key("end")?;
        a.key("enter")?;
        a.ok("type # hb second hunk")?;
        wait_typed(a, "# hb second hunk")?;
        save(a)?;
        go_to_file(a, "lib/sample_bank.ex", "lib/sample_bank.ex")?;
        insert_after(a, "defmodule SampleBank", "# hb other file")?;
        save(a)?;
        a.palette("Show Changes")?;
        a.wait_state("both files under Changes", MIN, |st| {
            let c = changes(st);
            list_has(&c["unstaged"], "money.ex") && list_has(&c["unstaged"], "lib/sample_bank.ex")
        })?;
        // Stage the first hunk only, from the editor (Git: Stage Hunk at the cursor).
        go_to_file(a, "money.ex", "lib/sample_bank/money.ex")?;
        go_to_text(a, "# hb first hunk")?;
        a.palette("Git: Stage Hunk")?;
        let st = a.wait_state("money.ex staged and still changed", MIN, |st| {
            let c = changes(st);
            list_has(&c["staged"], "money.ex") && list_has(&c["unstaged"], "money.ex")
        })?;
        notes.push(format!("after Stage Hunk: {}", changes(&st)));
        let cached = git(&project, &["diff", "--cached"])?;
        if !cached.contains("# hb first hunk") || cached.contains("# hb second hunk") {
            return Err(format!("Stage Hunk staged the wrong lines: {cached}"));
        }
        // Commit with Git: Commit (focuses the message), the message, Ctrl/Cmd+Enter.
        a.palette("Git: Commit")?;
        std::thread::sleep(Duration::from_millis(300));
        a.ok("type hb: first hunk")?;
        a.wait_state("the message typed", MIN, |st| {
            changes(st)["message"] == "hb: first hunk"
        })?;
        a.key("secondary-enter")?;
        let st = a.wait_state("committed", MIN, |st| {
            let c = changes(st);
            c["outcome"]["ok"] == Value::Bool(true)
                && c["outcome"]["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Committed"))
                && c["staged"].as_array().is_some_and(|l| l.is_empty())
        })?;
        notes.push(format!(
            "commit outcome: {}",
            changes(&st)["outcome"]["text"]
        ));
        check_views_clean(env, a, notes, "in CHANGES after the commit")?;
        let files = git(
            &project,
            &["show", "--name-only", "--format=%an <%ae>|%s", "HEAD"],
        )?;
        if !files.contains("Iridis Journey <journey@example.invalid>|hb: first hunk")
            || !files.lines().any(|l| l == "lib/sample_bank/money.ex")
            || files.lines().any(|l| l == "lib/sample_bank.ex")
        {
            return Err(format!("the commit is not what was staged: {files}"));
        }
        let diff = git(&project, &["diff"])?;
        if !diff.contains("# hb second hunk") || !diff.contains("# hb other file") {
            return Err(format!("the unstaged lines did not stay: {diff}"));
        }
        // Amend: the box fills with the last message; a new message replaces it.
        let count = git(&project, &["rev-list", "--count", "HEAD"])?;
        a.wait_find("id:commit-amend", MIN)?;
        a.click_id("commit-amend")?;
        a.wait_state("Amend fills the last message", MIN, |st| {
            let c = changes(st);
            c["amend"] == Value::Bool(true) && c["message"] == "hb: first hunk"
        })?;
        fill_message(a, "hb: first hunk", "hb: amended")?;
        a.wait_state("the new message", MIN, |st| {
            changes(st)["message"] == "hb: amended"
        })?;
        a.click_when_enabled("commit-go", MIN)?;
        a.wait_state("amended", MIN, |st| {
            changes(st)["outcome"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("hb: amended"))
        })?;
        let subject = git(&project, &["log", "-1", "--format=%s"])?;
        if subject.trim() != "hb: amended"
            || git(&project, &["rev-list", "--count", "HEAD"])? != count
        {
            return Err(format!(
                "Amend made {subject:?} and changed the commit count"
            ));
        }
        // Blame: behaviour only (lines carry their commits; an edit is not committed yet).
        go_to_file(a, "money.ex", "lib/sample_bank/money.ex")?;
        a.palette("Git: Toggle Blame")?;
        let st = a.wait_state("blame shown with the commits", MIN, |st| {
            let b = &st["blame"];
            b["shown"] == Value::Bool(true)
                && b["committed"].as_u64().unwrap_or(0) > 0
                && b["summaries"]
                    .as_array()
                    .is_some_and(|s| s.iter().any(|x| x == "hb: amended"))
        })?;
        notes.push(format!("blame: {}", st["blame"]));
        let uncommitted = st["blame"]["uncommitted"].as_u64().unwrap_or(0);
        go_to_text(a, "defmodule SampleBank.Money do")?;
        a.key("end")?;
        type_q(a, " ")?;
        a.wait_state("the edited line is not committed yet", MIN, move |st| {
            st["blame"]["uncommitted"].as_u64().unwrap_or(0) > uncommitted
        })?;
        a.key("secondary-z")?;
        save(a)?;
        a.palette("Git: Toggle Blame")?;
        a.wait_state("blame hidden", MIN, |st| {
            st["blame"]["shown"] == Value::Bool(false)
        })?;
        // Branches: create one, then switch back.
        a.palette("Git: Create Branch…")?;
        a.wait_state("the Create Branch dialog", MIN, |st| {
            st["dialog"] == Value::Bool(true)
        })?;
        std::thread::sleep(Duration::from_millis(300));
        a.ok("type hb-test")?;
        a.key("enter")?;
        a.wait_state("on hb-test", MIN, |st| {
            changes(st)["branch"] == "hb-test" && st["dialog"] == Value::Bool(false)
        })?;
        if git(&project, &["branch", "--show-current"])?.trim() != "hb-test" {
            return Err("the repository is not on hb-test".into());
        }
        a.palette("Git: Switch Branch…")?;
        std::thread::sleep(Duration::from_millis(400));
        a.ok("type main")?;
        std::thread::sleep(Duration::from_millis(400));
        a.frames(2)?;
        a.key("enter")?;
        // The label carries the ahead count ("main ↑1": the amend is not pushed yet).
        a.wait_state("back on main", MIN, |st| {
            changes(st)["branch"]
                .as_str()
                .is_some_and(|b| b == "main" || b.starts_with("main "))
        })?;
        // Push to the local bare remote (git's own output in a TERMINAL tab).
        let head = git(&project, &["rev-parse", "HEAD"])?.trim().to_owned();
        a.palette("Git: Push")?;
        let o = origin.clone();
        wait_until("the push reached the bare remote", 2 * MIN, || {
            Ok(git(&o, &["rev-parse", "main"]).is_ok_and(|r| r.trim() == head))
        })?;
        notes.push("Push: the bare remote's main is the amended commit".into());
        check_views_clean(env, a, notes, "after the push")?;
        // A commit lands on the remote from elsewhere; Pull brings it.
        let other = run.join("other");
        git(&run, &["clone", "-q", &s(&origin), &s(&other)])?;
        std::fs::write(other.join("REMOTE.md"), "from elsewhere\n").map_err(|e| e.to_string())?;
        git(&other, &["add", "REMOTE.md"])?;
        git(&other, &["commit", "-q", "-m", "hb: remote change"])?;
        git(&other, &["push", "-q", "origin", "main"])?;
        a.palette("Git: Pull")?;
        let p = project.clone();
        wait_until("the pull brought the remote commit", 2 * MIN, || {
            Ok(p.join("REMOTE.md").is_file()
                && git(&p, &["log", "-1", "--format=%s"])
                    .is_ok_and(|s| s.trim() == "hb: remote change"))
        })?;
        let diff = git(&project, &["diff"])?;
        if !diff.contains("# hb second hunk") {
            return Err("the pull lost the unstaged change".into());
        }
        // Git Log lists the commits; picking one opens it.
        a.palette("Git: Log")?;
        std::thread::sleep(Duration::from_millis(600));
        a.frames(2)?;
        a.key("enter")?;
        a.wait_state("a commit's diff open", MIN, |st| st["aux"] == "diff")?;
        if base == head {
            return Err("nothing was committed".into());
        }
        Ok(())
    })
}

// ---- C-22 --------------------------------------------------------------------------------

/// `lint_demo` (ide-mix's test project: one Credo issue, one Dialyzer warning) with its
/// dependencies fetched from the Hex cache.
pub(crate) fn lint_demo_copy(env: &Env, run: &str) -> Res<PathBuf> {
    let from = util::root().join("crates/ide-mix/tests/data/lint_demo");
    let p = tree_copy(env, run, &from)?;
    mix_deps_offline(&p)?;
    Ok(p)
}

fn credo(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = lint_demo_copy(env, "credo")?;
    let file = project.join("lib/lint_demo.ex");
    let mut spec = env.spec("credo", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        wait_trusted_ready(a)?;
        let inspect_line = go_to_text_line(a, "IO.inspect")? + 1;
        // A save runs Credo on the saved file.
        let st = a.state().ok_or("no state")?;
        let last = active_text(&st).lines().count() as u32;
        go_to_line(a, last.saturating_sub(1))?;
        a.key("end")?;
        a.key("enter")?;
        a.ok("type # hb")?;
        wait_typed(a, "# hb")?;
        save(a)?;
        let st = a.wait_state("Credo's IoInspect in Problems", 5 * MIN, move |st| {
            problems_of(st, "Credo").iter().any(|p| {
                p["check"]
                    .as_str()
                    .is_some_and(|c| c.ends_with("IoInspect"))
                    && p["line"].as_u64() == Some(u64::from(inspect_line))
            })
        })?;
        notes.push(format!(
            "Credo after the save: {} issue(s); status {:?}",
            problems_of(&st, "Credo").len(),
            st["status"]["lint"]
        ));
        a.palette("Toggle Problems")?;
        a.wait_state("the status bar names Credo's result", MIN, |st| {
            st["status"]["lint"]
                .as_str()
                .is_some_and(|t| t.contains("Credo"))
                || st["problems"]["credo"]["last"].as_str().is_some()
        })?;
        // Toggle Problems gives Problems the keyboard (ADR 1044); Escape gives it back.
        a.key("escape")?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        check_views_clean(env, a, notes, "in Problems")?;
        // Apply Suggested Fix on the line: Credo's disable comment above it; one undo.
        go_to_line(a, inspect_line - 1)?;
        let before = text_now(a);
        a.palette("Apply Suggested Fix")?;
        a.wait_state("the disable comment inserted", MIN, |st| {
            active_text(st).contains("# credo:disable-for-next-line")
        })?;
        a.key("secondary-z")?;
        wait_text(a, "one undo removes it", &before)?;
        // Deleting the line and saving clears the entry.
        go_to_line(a, inspect_line - 1)?;
        a.key("shift-down")?;
        a.key("backspace")?;
        a.wait_state("the IO.inspect line deleted", MIN, |st| {
            !active_text(st).contains("IO.inspect")
        })?;
        save(a)?;
        a.wait_state("Credo's entry gone", 3 * MIN, |st| {
            !problems_of(st, "Credo").iter().any(|p| {
                p["check"]
                    .as_str()
                    .is_some_and(|c| c.ends_with("IoInspect"))
            })
        })?;
        // Run Credo: the whole project; Problems names the run's result.
        let before = a
            .state()
            .map(|st| st["problems"]["credo"]["last"].clone())
            .unwrap_or_default();
        a.palette("Run Credo")?;
        a.wait_state("Run Credo started", MIN, move |st| {
            !st["problems"]["credo"]["running"].is_null()
                || st["problems"]["credo"]["last"] != before
        })?;
        let st = a.wait_state("Run Credo finished with no issues left", 3 * MIN, |st| {
            let c = &st["problems"]["credo"];
            c["running"].is_null()
                && c["failed"] == Value::Bool(false)
                && c["last"]
                    .as_str()
                    .is_some_and(|l| l.starts_with("no issues"))
                && problems_of(st, "Credo").is_empty()
        })?;
        notes.push(format!("Run Credo: {}", st["problems"]["credo"]["last"]));
        check_views_clean(env, a, notes, "after Run Credo")?;
        Ok(())
    })
}

// ---- C-23 --------------------------------------------------------------------------------

const MIGRATION: &str = "defmodule Shop.Repo.Migrations.CreateHbItems do\n  use Ecto.Migration\n\n  def change do\n    create table(:hb_items) do\n      add :name, :string\n      timestamps()\n    end\n  end\nend\n";

fn phx(st: &Value) -> &Value {
    &st["view"]
}

fn phoenix_view(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = env.work.join("phoenix-view").join("project");
    copy_tree(&util::root().join("fixtures/phoenix"), &project, false)?;
    let migr = project.join("priv/repo/migrations");
    std::fs::create_dir_all(&migr).map_err(|e| e.to_string())?;
    std::fs::write(migr.join("20261201000000_create_hb_items.exs"), MIGRATION)
        .map_err(|e| e.to_string())?;
    env.canaries.seed_project(&project)?;
    std::fs::write(project.join(".gitignore"), "/_build/\n/deps/\n/.expert/\n")
        .map_err(|e| e.to_string())?;
    git_init(&project)?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let router = project.join("lib/shop_web/router.ex");
    let spec = env.spec("phoenix-view", vec![s(&project), s(&router)], &project);
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the trust dialog", MIN, |st| {
            st["trust_dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:trust-keep-restricted", MIN)?;
        a.click_id("trust-keep-restricted")?;
        a.wait_state("restricted mode", MIN, |st| {
            st["trust_dialog"] == Value::Bool(false) && st["trusted"] == Value::Bool(false)
        })?;
        a.palette("Phoenix: Show Routes")?;
        let st = a.wait_state("the routes, read from the source", MIN, |st| {
            st["aux"] == "phoenix" && phx(st)["routes_total"].as_u64().unwrap_or(0) >= 4
        })?;
        let v = phx(&st);
        notes.push(format!(
            "routes: {} (blocked: {})",
            v["routes_total"], v["blocked"]
        ));
        if v["blocked"].is_null() {
            return Err("an untrusted folder does not say why Mix cannot run".into());
        }
        let products = v["routes"].as_array().map_or(0, |r| {
            r.iter()
                .filter(|r| {
                    r["path"]
                        .as_str()
                        .is_some_and(|p| p.starts_with("/products"))
                })
                .count()
        });
        if products < 4 {
            return Err(format!("resources \"/products\" gave {products} rows"));
        }
        // The filter keeps the LiveView rows.
        fill_input(a, "the routes filter", |l, _| l == "Filter", "live")?;
        let st = a.wait_state("filtered to live", MIN, |st| {
            phx(st)["query"] == "live"
                && phx(st)["routes"]
                    .as_array()
                    .is_some_and(|r| !r.is_empty() && r.len() < 8)
        })?;
        notes.push(format!(
            "filter live: {} row(s)",
            phx(&st)["routes"].as_array().map_or(0, |r| r.len())
        ));
        // A controller route opens its action.
        fill_input(
            a,
            "the routes filter",
            |l, v| l == "Filter" || v == "live",
            "ProductController",
        )?;
        a.wait_state("filtered to the controller", MIN, |st| {
            phx(st)["routes"].as_array().is_some_and(|r| {
                !r.is_empty() && r.iter().all(|r| r["handler"] == "ProductController")
            })
        })?;
        let action = a
            .state()
            .and_then(|s| {
                phx(&s)["routes"][0]["action"]
                    .as_str()
                    .map(|x| x.trim_start_matches(':').to_owned())
            })
            .unwrap_or_default();
        // A click on the row opens its action.
        a.click_left("phx-route-0")?;
        let want = format!("def {action}(");
        let st = a.wait_state("the action opened", MIN, move |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("product_controller.ex"))
                && st["active"]["cursor_line"].as_u64().is_some_and(|l| {
                    active_text(st)
                        .lines()
                        .nth(l as usize - 1)
                        .is_some_and(|t| t.contains(&want))
                })
        })?;
        notes.push(format!("route opened line {}", st["active"]["cursor_line"]));
        // HEEx: F12 on `<.header>` opens `def header`.
        go_to_file(
            a,
            "product_html/index.html.heex",
            "product_html/index.html.heex",
        )?;
        let line = go_to_text(a, "<.header")?;
        let st = a.state().ok_or("no state")?;
        let col = active_text(&st)
            .lines()
            .nth(line as usize)
            .and_then(|l| l.find("<.header"))
            .unwrap_or(0);
        a.key("home")?;
        let st = a.state().ok_or("no state")?;
        let _ = st;
        for _ in 0..col + 4 {
            a.key("right")?;
        }
        a.key("f12")?;
        let st = a.wait_state("F12 opened def header", MIN, |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("core_components.ex"))
                && st["active"]["cursor_line"].as_u64().is_some_and(|l| {
                    active_text(st)
                        .lines()
                        .nth(l as usize - 1)
                        .is_some_and(|t| t.contains("def header"))
                })
        })?;
        notes.push(format!(
            "F12 on <.header>: core_components.ex line {}",
            st["active"]["cursor_line"]
        ));
        // A component call with an attribute the component lacks: a Phoenix problem; undo
        // clears it.
        go_to_file(
            a,
            "product_html/index.html.heex",
            "product_html/index.html.heex",
        )?;
        let before = text_now(a);
        go_to_line(a, 0)?;
        a.ok("type <.input fild={@f} />")?;
        a.key("enter")?;
        wait_typed(a, "<.input fild={@f} />")?;
        let st = a.wait_state(
            "Problems lists the undefined attribute under Phoenix",
            MIN,
            |st| {
                problems_of(st, "Phoenix").iter().any(|p| {
                    p["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("undefined attribute \"fild\""))
                })
            },
        )?;
        notes.push(format!(
            "Phoenix problems: {}",
            problems_of(&st, "Phoenix").len()
        ));
        check_views_clean(env, a, notes, "in Problems (Phoenix)")?;
        a.key("secondary-z")?;
        a.key("secondary-z")?;
        let b = before.clone();
        a.wait_state("the template back as it was", MIN, move |st| {
            active_text(st) == b
        })?;
        a.wait_state("the Phoenix problem gone", MIN, |st| {
            !problems_of(st, "Phoenix").iter().any(|p| {
                p["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("\"fild\""))
            })
        })?;
        // Schemas, read from the source. The view's one filter box keeps its text across
        // tabs (it says "1 schema · 0 shown"), so filter for the schema.
        a.palette("Ecto: Show Schemas")?;
        a.wait_state("the Schemas tab", MIN, |st| phx(st)["tab"] == "Schemas")?;
        fill_input(
            a,
            "the schemas filter",
            |_, v| v == "ProductController",
            "Product",
        )?;
        let st = a.wait_state("the schemas", MIN, |st| {
            st["aux"] == "phoenix"
                && phx(st)["tab"] == "Schemas"
                && phx(st)["schemas"]
                    .as_array()
                    .is_some_and(|s| s.iter().any(|m| m == "Shop.Catalog.Product"))
        })?;
        notes.push(format!("schemas: {}", phx(&st)["schemas"]));
        // Trusted: a rollback asks first, with the exact command; Cancel runs nothing.
        a.palette("Trust This Folder")?;
        a.wait_state("trusted", 2 * MIN, |st| st["trusted"] == Value::Bool(true))?;
        a.wait_state("the toolchain resolved", 2 * MIN, |st| {
            st["status"]["toolchain"]
                .as_str()
                .is_some_and(|t| t.starts_with("Found"))
        })?;
        a.palette("Ecto: Show Migrations")?;
        a.wait_state("the migration listed", MIN, |st| {
            phx(st)["tab"] == "Migrations"
                && phx(st)["migrations"]
                    .as_array()
                    .is_some_and(|m| !m.is_empty())
        })?;
        let queued = a.log_count("mix ecto.rollback");
        a.palette("Ecto: Roll Back One Migration (dev)…")?;
        let st = a.wait_state("the rollback confirmation", MIN, |st| {
            st["dialog"] == Value::Bool(true)
                && st["shown"]["confirm"].as_str().is_some_and(|t| {
                    t.starts_with("Roll Back One Migration?")
                        && t.contains("mix ecto.rollback --step 1")
                })
        })?;
        notes.push(format!("confirmation: {}", st["shown"]["confirm"]));
        a.click_when_enabled("phx-confirm-cancel", MIN)?;
        a.wait_state("the confirmation closed", MIN, |st| {
            st["dialog"] == Value::Bool(false)
        })?;
        a.frames(10)?;
        let after = a.log_count("mix ecto.rollback");
        // "confirm …" is logged when the dialog opens; a queued job logs "… queued as".
        if a.log_count("ecto.rollback --step 1 queued") > 0 || after > queued + 1 {
            return Err("Cancel still ran the rollback".into());
        }
        let st = a.state().ok_or("no state")?;
        if st["procs"].as_array().is_some_and(|p| {
            p.iter()
                .any(|p| p["argv"].to_string().contains("ecto.rollback"))
        }) {
            return Err("an ecto.rollback process runs after Cancel".into());
        }
        Ok(())
    })
}

// ---- O-02 --------------------------------------------------------------------------------

fn card(st: &Value) -> &Value {
    &st["suspect"]["card"]
}

fn go_to_suspect(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = env.work.join("go-to-suspect").join("project");
    copy_tree(&util::root().join("fixtures/library"), &project, false)?;
    let cases = util::root().join("crates/ide-suspect/tests/corpus/cases");
    copy_tree(&cases.join("function_clause_test/files"), &project, true)?;
    copy_tree(&cases.join("function_clause_secret/files"), &project, true)?;
    copy_tree(&cases.join("missing_end_def/files"), &project, true)?;
    // The password the test passes, made at run time (the source holds it reversed): a
    // canary, so the views and the redaction scan catch it if it is ever shown or written
    // (ADR 1000).
    let password = env.canaries.value("clausepassword");
    let secret_test = project.join("test/o02/secret_clause_test.exs");
    let t = std::fs::read_to_string(&secret_test).map_err(|e| e.to_string())?;
    let reversed: String = password.chars().rev().collect();
    let t2 = t.replace("TERCES20O-2retnuh", &reversed);
    if t2 == t {
        return Err("the secret clause test has no password to replace".into());
    }
    std::fs::write(&secret_test, t2).map_err(|e| e.to_string())?;
    // The greeter as it was before its `end` went missing: the journey deletes it.
    let greeter = project.join("lib/sample_bank/o02/greeter.ex");
    let g = std::fs::read_to_string(&greeter).map_err(|e| e.to_string())?;
    let mut lines: Vec<&str> = g.lines().collect();
    lines.insert(6, "  end");
    std::fs::write(&greeter, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    // The fixture's dev-only tools (Credo, Dialyxir, ExDoc) from the Hex cache: without
    // them `iex -S mix` stops at "Can't continue due to errors on dependencies".
    mix_deps_offline(&project)?;
    env.canaries.seed_project(&project)?;
    git_init(&project)?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let greeter = project.join("lib/sample_bank/o02/greeter.ex");
    let test = project.join("test/o02/secret_clause_test.exs");
    let mut spec = env.spec("go-to-suspect", vec![s(&project), s(&test)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    drive(env, &spec, 0, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        wait_trusted_ready(a)?;
        a.wait_state("the test file active", MIN, |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("test/o02/secret_clause_test.exs"))
        })?;
        wait_runnable(a)?;
        a.palette("Run Tests in Current File")?;
        wait_tests(a, "the test fails", 3 * MIN, |t| t.contains("failing"))?;
        a.palette("Show Test Results")?;
        a.frames(3)?;
        a.step("F4 (Go to Suspect)");
        a.key("f4")?;
        let st = a.wait_state("the card for the FunctionClauseError", MIN, |st| {
            let c = card(st);
            c["message"]
                .as_str()
                .is_some_and(|t| t.starts_with("no function clause matching"))
                && c["at"]["line"].as_u64() == Some(5)
                && c["at"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("secret_clause_test.exs"))
                && c["clauses"]["count"].as_u64() == Some(2)
        })?;
        let c = card(&st);
        notes.push(format!(
            "card: {} at {} ({}), clauses of {}: {}, offers: {}",
            c["title"],
            c["at"]["text"],
            c["at"]["label"],
            c["clauses"]["function"],
            c["clauses"]["count"],
            c["offers"].as_array().map_or(0, |o| o.len())
        ));
        if c["at"]["label"] != "certain" {
            return Err(format!("the clause comparison is not certain: {}", c["at"]));
        }
        if !c["offers"].as_array().is_some_and(|o| {
            o.iter().any(|o| {
                o["title"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Add a clause of"))
            })
        }) {
            return Err(format!("no Add a clause fix: {}", c["offers"]));
        }
        // The password is masked where the card and TEST RESULTS show the arguments.
        let masked = |v: &Value| v.to_string().contains("**masked**");
        if !masked(&c["clauses"]["args"]) {
            return Err(format!(
                "the card's arguments are not masked: {}",
                c["clauses"]
            ));
        }
        // ExUnit lists the arguments in the failure's report ("The following arguments
        // were given"), not in its one-line message.
        let r = &st["test_results"];
        if !r["formatted"]
            .as_str()
            .is_some_and(|f| f.contains("password: **masked**"))
        {
            return Err(format!("TEST RESULTS' failure is not masked: {r}"));
        }
        notes.push(format!("card arguments: {}", c["clauses"]["args"]));
        check_hidden(
            env,
            a,
            notes,
            "on the suspect card and TEST RESULTS",
            std::slice::from_ref(&password),
        )?;
        a.key("escape")?;
        a.wait_state("Escape closes the card", MIN, |st| card(st).is_null())?;
        // A failed recompile in an IEx run: the banner, F4, the fix previewed and applied,
        // then one undo.
        a.palette("Run in IEx")?;
        a.wait_state("the IEx run attached", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        go_to_file(a, "o02/greeter.ex", "lib/sample_bank/o02/greeter.ex")?;
        let before = text_now(a);
        go_to_line(a, 6)?;
        a.key("shift-down")?;
        a.key("backspace")?;
        let removed: String = before
            .lines()
            .enumerate()
            .filter(|(i, _)| *i != 6)
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        wait_text(a, "the end deleted", &removed)?;
        save(a)?;
        std::thread::sleep(Duration::from_secs(2));
        a.palette("Recompile in IEx")?;
        let st = a.wait_state("the failed-recompile banner", 2 * MIN, |st| {
            st["recompile_banner"]
                .as_str()
                .is_some_and(|t| t.starts_with("Recompile failed"))
                && !st["suspect"]["recompile_failed"].is_null()
        })?;
        notes.push(format!("banner: {}", st["recompile_banner"]));
        go_to_file(a, "o02/greeter.ex", "lib/sample_bank/o02/greeter.ex")?;
        a.key("f4")?;
        let st = a.wait_state("the card for the missing end", MIN, |st| {
            let c = card(st);
            c["at"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("greeter.ex"))
                && c["offers"].as_array().is_some_and(|o| {
                    o.first().is_some_and(|o| {
                        o["title"]
                            .as_str()
                            .is_some_and(|t| t.starts_with("Insert `end`"))
                    })
                })
        })?;
        notes.push(format!(
            "card: {} ({}), first fix {}",
            card(&st)["at"]["text"],
            card(&st)["at"]["label"],
            card(&st)["offers"][0]["title"]
        ));
        a.key("enter")?;
        a.wait_state("the fix's preview", MIN, |st| {
            st["aux"] == "fix_preview" && st["view"]["ready"].as_u64().unwrap_or(0) > 0
        })?;
        if text_now(a) != removed {
            return Err("the preview changed the file before Apply".into());
        }
        a.click_when_enabled("fx-apply", MIN)?;
        let st = a.wait_state("Apply inserted the end", MIN, |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("greeter.ex"))
                && active_text(st).lines().count() == before.lines().count()
        })?;
        let fixed = active_text(&st).to_owned();
        notes.push(format!(
            "after Apply: {} lines (was {})",
            fixed.lines().count(),
            removed.lines().count()
        ));
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        a.key("secondary-z")?;
        wait_text(a, "one undo takes the fix back", &removed)?;
        // Redo: ⇧⌘Z on macOS, Ctrl+Y elsewhere (gpui-kit's editor).
        a.key(if cfg!(target_os = "macos") {
            "cmd-shift-z"
        } else {
            "ctrl-y"
        })?;
        let f2 = fixed.clone();
        a.wait_state("redo", MIN, move |st| active_text(st) == f2)?;
        save(a)?;
        let disk = std::fs::read_to_string(&greeter).map_err(|e| e.to_string())?;
        if disk != fixed {
            return Err("the fixed greeter is not on disk".into());
        }
        a.palette("Stop App")?;
        a.wait_state("the run stopped", MIN, |st| {
            st["runtime"]["run"]["alive"] != Value::Bool(true)
        })?;
        Ok(())
    })
}

// ---- save-then-quit (hardening batch H) ----------------------------------------------------

fn save_then_quit(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    let project = project_copy(env, "save-then-quit", "library")?;
    // money.ex lives in a "dotfiles" folder outside the project; the project has a link.
    let dots = env.work.join("save-then-quit").join("dotfiles");
    std::fs::create_dir_all(&dots).map_err(|e| e.to_string())?;
    let link = project.join("lib/sample_bank/money.ex");
    let real = dots.join("money.ex");
    std::fs::rename(&link, &real).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &link).map_err(|e| e.to_string())?;
    #[cfg(not(unix))]
    std::fs::copy(&real, &link).map_err(|e| e.to_string())?;
    let first = project.join("lib/sample_bank/account.ex");
    let spec = env.spec("save-then-quit", vec![s(&project), s(&first)], &project);
    // ZED-18: fonts that are not installed fall back; the app starts, edits and saves.
    std::fs::create_dir_all(spec.data_dir()).map_err(|e| e.to_string())?;
    std::fs::write(
        spec.data_dir().join("settings.txt"),
        "iridis-settings 1\nui.font_family No Such Font\neditor.font_family No Such Mono\n",
    )
    .map_err(|e| e.to_string())?;
    let marker = "# batch H: saved, then quit at once";
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        wait_open(&mut a, &project)?;
        // Through the tree's path (the link), not the command line's (canonical) one.
        // Restricted Mode: nothing runs, so the quit has only the save to wait for.
        a.wait_state("the trust question", MIN, |st| {
            st["trust_dialog"] == Value::Bool(true)
        })?;
        a.wait_find("id:trust-keep-restricted", MIN)?;
        a.click_id("trust-keep-restricted")?;
        a.wait_state("restricted mode", MIN, |st| {
            st["trust_dialog"] == Value::Bool(false)
        })?;
        go_to_file(&mut a, "money.ex", "lib/sample_bank/money.ex")?;
        insert_after(&mut a, "defmodule", marker)?;
        a.step("Ctrl+S, then quit without waiting for the save");
        a.key("secondary-s")?;
        // An "unsaved changes" question would keep the app open: the quit would time out.
        let st = a.quit(MIN)?;
        notes.push(format!("exit: {st}"));
        if !st.success() {
            return Err(format!("the app exited with {st}"));
        }
        super::check_reaped(&a.seen, Duration::from_secs(10))
    })();
    if r.is_err() && a.running() {
        a.screenshot(env.display.as_deref(), &spec.dir.join("failure-0.png"));
        let _ = a.kill();
    }
    keep_steps(&a, steps);
    r?;
    let log = a.log_text();
    for f in ["No Such Font", "No Such Mono"] {
        if !log.contains(&format!(
            "font family {f:?} is not installed; using the default"
        )) {
            return Err(format!("no fallback was logged for the font {f:?}"));
        }
    }
    notes.push("fonts that are not installed fell back to the default".into());
    let disk = std::fs::read_to_string(&real).map_err(|e| e.to_string())?;
    if !disk.contains(marker) {
        return Err("the link's target does not have the text saved just before quitting".into());
    }
    #[cfg(unix)]
    {
        let m = std::fs::symlink_metadata(&link).map_err(|e| e.to_string())?;
        if !m.file_type().is_symlink() {
            return Err("saving replaced the symbolic link with a regular file".into());
        }
        notes.push("the link is still a link; its target has the saved text".into());
    }
    for dir in [&dots, &project.join("lib/sample_bank")] {
        let stray: Vec<String> = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".iridis-"))
            .collect();
        if !stray.is_empty() {
            return Err(format!(
                "temporary files left in {}: {stray:?}",
                dir.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn journey_and_crash_names_are_unique() {
        let all: Vec<&str> = super::super::flows::all_names().collect();
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len(), "a journey name repeats: {all:?}");
        assert!(all.len() >= super::NAMES.len() + super::super::flows::NAMES.len());
        let crash = super::super::crash::NAMES;
        let mut c = crash.to_vec();
        c.sort_unstable();
        c.dedup();
        assert_eq!(c.len(), crash.len(), "a crash case name repeats: {crash:?}");
    }
}
