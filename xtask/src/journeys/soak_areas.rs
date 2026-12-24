//! The soak's areas (ADR 1170): what one cycle does, area by area, each selectable with
//! `--only` and `--skip` so a regression can be bisected by area.
//!
//! The main IDE has `phoenix-with-deps` (hex.pm's app) open: the editor, terminals, Vim,
//! editor groups, generators and refactorings, git and bulk external changes. hex.pm's tests
//! and app need PostgreSQL, and its dev server installs esbuild and Tailwind from the
//! network, so the debugger, the runtime views and IEx run in a second IDE on a scratch copy
//! of the `library` fixture (the "lab"), which runs offline with no database.
//!
//! Every project is a scratch copy under the soak's work directory; the fixtures and the
//! user's files are never touched.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::alpha::{type_q, vim_cmd, vim_keys, wait_vim};
use super::app::{App, active_text};
use super::git;
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);

/// One area of the soak's cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    /// Edit, save, undo, save; a test run (every third cancelled); search; a reload every
    /// fifth cycle (the soak of ADR 0625).
    Editor,
    /// A long-lived shell; three more tabs, one printing ~2.7 MB, one ringing 200,000 bells;
    /// closed again.
    Terminal,
    /// Vim mode on; motions, a macro, `:s`, undo; off.
    Vim,
    /// Split, 30 files open, tabs moved and closed, groups joined.
    Groups,
    /// A migration generated and undone; a module renamed and undone; the diff view; blame.
    Generate,
    /// Stage, commit, a branch switch that rewrites the open files, and back.
    Git,
    /// 40 files rewritten from outside while 10 are open, then restored by `git checkout`.
    Bulk,
    /// (lab) A breakpoint, Debug on a test, step, continue, stop.
    Debugger,
    /// (lab) Run, the runtime view, the supervision graph, refresh, close, stop.
    Runtime,
    /// (lab) Run in IEx, an expression evaluated, stop.
    Iex,
}

impl Area {
    pub const ALL: [Area; 10] = [
        Area::Editor,
        Area::Terminal,
        Area::Vim,
        Area::Groups,
        Area::Generate,
        Area::Git,
        Area::Bulk,
        Area::Debugger,
        Area::Runtime,
        Area::Iex,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Area::Editor => "editor",
            Area::Terminal => "terminal",
            Area::Vim => "vim",
            Area::Groups => "groups",
            Area::Generate => "generate",
            Area::Git => "git",
            Area::Bulk => "bulk",
            Area::Debugger => "debugger",
            Area::Runtime => "runtime",
            Area::Iex => "iex",
        }
    }

    /// Runs in the lab IDE (the `library` copy) rather than the main one.
    pub fn lab(self) -> bool {
        matches!(self, Area::Debugger | Area::Runtime | Area::Iex)
    }
}

/// The areas `--only` and `--skip` leave (all by default), in cycle order.
pub fn select(only: &[String], skip: &[String]) -> Res<Vec<Area>> {
    let parse = |names: &[String]| -> Res<Vec<Area>> {
        names
            .iter()
            .map(|n| {
                Area::ALL
                    .iter()
                    .copied()
                    .find(|a| a.name() == n.as_str())
                    .ok_or_else(|| {
                        format!(
                            "unknown soak area {n:?}; the areas: {}",
                            Area::ALL.map(Area::name).join(", ")
                        )
                    })
            })
            .collect()
    };
    let only = parse(only)?;
    let skip = parse(skip)?;
    let out: Vec<Area> = Area::ALL
        .iter()
        .copied()
        .filter(|a| only.is_empty() || only.contains(a))
        .filter(|a| !skip.contains(a))
        .collect();
    if out.is_empty() {
        return Err("--only and --skip leave no soak area".into());
    }
    Ok(out)
}

/// Source files edited in turn by the editor area, with the test file run after each.
pub const ROTATION: &[(&str, &str, &str)] = &[
    (
        "lib/hexpm/accounts/users.ex",
        "defmodule Hexpm.Accounts.Users",
        "test/hexpm/accounts/users_test.exs",
    ),
    (
        "lib/hexpm/accounts/organizations.ex",
        "defmodule Hexpm.Accounts.Organizations",
        "test/hexpm/accounts/organizations_test.exs",
    ),
    (
        "lib/hexpm/repository/packages.ex",
        "defmodule Hexpm.Repository.Packages",
        "test/hexpm/repository/packages_test.exs",
    ),
    (
        "lib/hexpm_web/controllers/package_controller.ex",
        "defmodule HexpmWeb.PackageController",
        "test/hexpm_web/controllers/package_controller_test.exs",
    ),
];

/// The Vim area's file in the main project.
pub const VIM_FILE: &str = "lib/soak/vim_lab.ex";
const VIM_TEXT: &str = "defmodule Soak.VimLab do\n  @moduledoc false\n\n  def one, do: :one\n  def two, do: :two\n  def three, do: :three\n  def four, do: :four\n  def five, do: :five\nend\n";
/// The git area's journal (one line committed per cycle).
pub const JOURNAL: &str = "SOAK.md";
/// The branch whose commit rewrites [`Plan::branch_files`].
pub const ALT_BRANCH: &str = "soak-alt";
const ALT_MARK: &str = "# soak-alt: rewritten on the other branch";
/// The lab's debugged test.
pub const DEBUG_TEST: &str = "test/soak_debug_test.exs";
const DEBUG_TEST_TEXT: &str = "defmodule SoakDebugTest do\n  use ExUnit.Case\n\n  test \"steps through a sum\" do\n    a = 1\n    b = a + 1\n    c = b + 1\n    assert c == 3\n  end\nend\n";

/// The files each area works on, chosen once from the project.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// 30 files the groups area opens.
    pub group_files: Vec<String>,
    /// 40 files the bulk area rewrites from outside (its first 10 open).
    pub bulk_files: Vec<String>,
    /// 40 files [`ALT_BRANCH`] rewrites (its first 10 open before the switch).
    pub branch_files: Vec<String>,
}

/// The project's `.ex` files under `dir`, sorted, relative to `root`.
fn ex_files(root: &Path, dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.join(dir)];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "ex")
                && let Ok(rel) = p.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// Seeds the main project (`phoenix-with-deps`'s copy, before its first commit): the Vim
/// file and the journal; picks the files of [`Plan`].
pub fn seed_main(project: &Path) -> Res<Plan> {
    let w = |rel: &str, text: &str| -> Res<()> {
        let p = project.join(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
    };
    w(VIM_FILE, VIM_TEXT)?;
    w(
        JOURNAL,
        "# Soak journal\n\nOne line per cycle, committed by the git area.\n",
    )?;
    let rotation: Vec<&str> = ROTATION.iter().map(|r| r.0).collect();
    let pick = |dir: &str, n: usize, skip: &[String]| -> Vec<String> {
        ex_files(project, dir)
            .into_iter()
            .filter(|f| !rotation.contains(&f.as_str()) && !skip.contains(f))
            .take(n)
            .collect()
    };
    let group_files = pick("lib/hexpm/repository", 30, &[]);
    let bulk_files = pick("lib/hexpm/accounts", 40, &group_files);
    let mut taken = group_files.clone();
    taken.extend(bulk_files.iter().cloned());
    let branch_files = pick("lib/hexpm_web", 40, &taken);
    for (what, f, n) in [
        ("groups", &group_files, 30),
        ("bulk", &bulk_files, 20),
        ("branch", &branch_files, 20),
    ] {
        if f.len() < n {
            return Err(format!(
                "phoenix-with-deps has only {} files for the {what} area",
                f.len()
            ));
        }
    }
    Ok(Plan {
        group_files,
        bulk_files,
        branch_files,
    })
}

/// After the first commit: [`ALT_BRANCH`], one commit that appends a line to every file of
/// `plan.branch_files`; the repository is left on `main`.
pub fn make_alt_branch(project: &Path, plan: &Plan) -> Res<()> {
    git(project, &["checkout", "-q", "-b", ALT_BRANCH])?;
    for f in &plan.branch_files {
        let p = project.join(f);
        let mut t = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        t.push_str(ALT_MARK);
        t.push('\n');
        std::fs::write(&p, t).map_err(|e| e.to_string())?;
    }
    git(project, &["commit", "-q", "-am", "soak: the other branch"])?;
    git(project, &["checkout", "-q", "main"])?;
    Ok(())
}

/// Seeds the lab project (`library`'s copy, before its first commit): the debugged test,
/// and no dependencies (its dev-only tools would need `mix deps.get` before `mix run` and
/// `iex -S mix` start in dev).
pub fn seed_lab(project: &Path) -> Res<()> {
    let p = project.join(DEBUG_TEST);
    std::fs::write(&p, DEBUG_TEST_TEXT).map_err(|e| format!("{}: {e}", p.display()))?;
    let mix = project.join("mix.exs");
    let text = std::fs::read_to_string(&mix).map_err(|e| format!("{}: {e}", mix.display()))?;
    let start = text
        .find("defp deps do")
        .ok_or("the library's mix.exs has no deps/0")?;
    let end = start
        + text[start..]
            .find("\n  end\n")
            .ok_or("the library's deps/0 has no end")?;
    let text = format!("{}defp deps, do: []{}", &text[..start], &text[end + 6..]);
    std::fs::write(&mix, text).map_err(|e| e.to_string())
}

/// What the areas share across cycles.
pub struct Ctx<'a> {
    pub project: &'a Path,
    /// Where markers written by typed commands go (outside the project).
    pub marks: &'a Path,
    pub cycle: u32,
    pub plan: &'a Plan,
    /// Test runs cancelled so far (the editor area).
    pub cancelled: u32,
    /// The terminal area's long-lived shell (its tab id).
    pub long_shell: Option<u64>,
}

/// Runs one area once.
pub fn run(area: Area, a: &mut App, c: &mut Ctx) -> Res<()> {
    match area {
        Area::Editor => editor(a, c),
        Area::Terminal => terminal(a, c),
        Area::Vim => vim(a, c),
        Area::Groups => groups(a, c),
        Area::Generate => generate(a, c),
        Area::Git => git_area(a, c),
        Area::Bulk => bulk(a, c),
        Area::Debugger => debugger(a, c),
        Area::Runtime => runtime(a, c),
        Area::Iex => iex(a, c),
    }
}

// ---- helpers -----------------------------------------------------------------------------

pub fn go_to_file(a: &mut App, rel: &str) -> Res<()> {
    leave_terminal(a)?;
    a.key("secondary-p")?;
    a.frames(2)?;
    a.ok(&format!("type {rel}"))?;
    std::thread::sleep(Duration::from_millis(500));
    a.frames(2)?;
    a.key("enter")?;
    let rel = rel.to_owned();
    a.wait_state(&format!("{rel} active and focused"), MIN, move |st| {
        st["active"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with(&rel))
            && st["focus"] == "editor"
    })
    .map(drop)
}

/// Puts the cursor at the start of the first line holding `needle`.
pub fn go_to_text(a: &mut App, needle: &str) -> Res<()> {
    let st = a.state().ok_or("no probe state")?;
    let line = active_text(&st)
        .lines()
        .position(|l| l.contains(needle))
        .ok_or_else(|| format!("{needle:?} not in the active file"))?;
    a.key("secondary-home")?;
    for _ in 0..line {
        a.key("down")?;
    }
    let want = line as u64 + 1;
    a.wait_state(&format!("the cursor on line {want}"), MIN, move |st| {
        st["active"]["cursor_line"].as_u64() == Some(want)
    })
    .map(drop)
}

/// Saves and checks the bytes on disk equal the buffer (and hold `expect` when given; with
/// `None`, that they no longer hold `gone`).
pub fn save_checked(a: &mut App, path: &Path, expect: Option<&str>, gone: &str) -> Res<()> {
    // The keys before it are handled (the driver answers before the window handles a
    // key; a slow frame leaves them queued).
    let want = expect.map(str::to_owned);
    let gone_s = gone.to_owned();
    a.wait_state("the buffer holds the edit", MIN, move |st| {
        let t = active_text(st);
        match &want {
            Some(e) => t.contains(e.as_str()),
            None => !t.contains(gone_s.as_str()),
        }
    })?;
    a.key("secondary-s")?;
    let st = a.wait_state("saved", MIN, |st| {
        st["active"]["dirty"] == Value::Bool(false)
    })?;
    let buf = active_text(&st).to_owned();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let disk = std::fs::read_to_string(path).unwrap_or_default();
        let ok = disk == buf
            && expect.is_none_or(|e| disk.contains(e))
            && (expect.is_some() || !disk.contains(gone));
        if ok {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "lost edit: {} on disk differs from the saved buffer",
                path.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Waits until `f` holds (outside checks: files, git).
fn wait_until(a: &mut App, what: &str, timeout: Duration, mut f: impl FnMut() -> bool) -> Res<()> {
    a.step(&format!("wait: {what}"));
    let deadline = Instant::now() + timeout;
    loop {
        if f() {
            return Ok(());
        }
        if !a.running() {
            return Err(format!("{what}: the app exited"));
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

fn clean(project: &Path) -> bool {
    git(project, &["status", "--porcelain"]).is_ok_and(|s| s.trim().is_empty())
}

fn tab_ids(st: &Value) -> Vec<u64> {
    st["terminal"]["tabs"]
        .as_array()
        .map(|t| t.iter().filter_map(|t| t["id"].as_u64()).collect())
        .unwrap_or_default()
}

/// Gives the active terminal tab the keyboard (Show Terminal, unless it has it).
fn focus_terminal(a: &mut App) -> Res<()> {
    let focused = a
        .state()
        .is_some_and(|s| s["terminal"]["focused"] == Value::Bool(true));
    if !focused {
        a.palette("Show Terminal")?;
    }
    a.wait_state("the terminal has the keyboard", MIN, |st| {
        st["terminal"]["focused"] == Value::Bool(true)
    })
    .map(drop)
}

/// Gives the keyboard back to the editor when a terminal (the TERMINAL panel's or the
/// console's IEx) has it, so Go to File's Ctrl+P reaches the workspace rather than a shell.
fn leave_terminal(a: &mut App) -> Res<()> {
    let held = a.state().is_some_and(|s| {
        s["terminal"]["focused"] == Value::Bool(true)
            || s["console_term_focused"] == Value::Bool(true)
    });
    if held {
        a.palette("Focus First Group")?;
        a.wait_state("the editor has the keyboard again", MIN, |st| {
            st["focus"] == "editor"
        })?;
    }
    Ok(())
}

fn groups_of(st: &Value) -> Vec<Vec<String>> {
    st["groups"]["list"]
        .as_array()
        .map(|l| {
            l.iter()
                .map(|g| {
                    g["tabs"]
                        .as_array()
                        .map(|t| {
                            t.iter()
                                .map(|t| t["path"].as_str().unwrap_or("").to_owned())
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tab_count(st: &Value) -> usize {
    st["tabs"].as_array().map_or(0, Vec::len)
}

/// Closes every tab but the active one, and every other group.
fn close_others(a: &mut App) -> Res<()> {
    a.palette("Close Other Groups")?;
    a.palette("Close Other Tabs")?;
    a.wait_state("one tab left", MIN, |st| {
        tab_count(st) == 1 && groups_of(st).len() == 1
    })
    .map(drop)
}

fn no_tab_dirty(st: &Value) -> bool {
    st["tabs"]
        .as_array()
        .is_some_and(|t| t.iter().all(|t| t["dirty"] != Value::Bool(true)))
        && st["active"]["conflict"] != Value::Bool(true)
}

// ---- main IDE ----------------------------------------------------------------------------

/// The soak of ADR 0625: edit, save, undo, save; a test run; search; a reload.
fn editor(a: &mut App, c: &mut Ctx) -> Res<()> {
    let n = c.cycle;
    let (file, needle, test) = ROTATION[n as usize % ROTATION.len()];
    let mark = format!("# soak cycle {n}");
    go_to_file(a, file)?;
    go_to_text(a, needle)?;
    a.key("end")?;
    a.key("enter")?;
    a.ok(&format!("type {mark}"))?;
    a.key("escape")?;
    save_checked(a, &c.project.join(file), Some(&mark), "# soak cycle")?;
    a.key("secondary-z")?;
    a.key("secondary-z")?;
    a.frames(2)?;
    save_checked(a, &c.project.join(file), None, "# soak cycle")?;
    go_to_file(a, test)?;
    a.palette("Run Tests in Current File")?;
    if n.is_multiple_of(3) {
        let _ = a.wait_state("the run started", MIN, |st| {
            st["tests_running"] == Value::Bool(true)
        });
        a.palette("Stop Test Run")?;
        c.cancelled += 1;
    }
    a.wait_state("the test run ended", 5 * MIN, |st| {
        st["tests_running"] == Value::Bool(false)
    })?;
    a.palette("Find in Project")?;
    a.key("secondary-a")?;
    a.ok(&format!(
        "type Hexpm.Repo{}",
        if n.is_multiple_of(2) { "" } else { ".all" }
    ))?;
    a.key("enter")?;
    std::thread::sleep(Duration::from_secs(2));
    a.key("escape")?;
    if n.is_multiple_of(5) {
        a.palette("Refresh Project")?;
        let root = c.project.to_string_lossy().into_owned();
        a.wait_state("the project reloaded", 3 * MIN, move |st| {
            st["root"].as_str() == Some(root.as_str()) && st["tests_ready"] == Value::Bool(true)
        })?;
        // Refresh Project reopens the folder, which ends its terminals (ADRs 0192, 1084;
        // recorded in ADR 1171): the next terminal pass starts a new long-lived shell.
        // Nothing runs here (the shells are idle, the test run is over), so it does not
        // ask first (ADR 1230); a question would show as `dialog=true` in the timeout.
        a.wait_state("the reopened folder's terminals ended", MIN, |st| {
            tab_ids(st).is_empty()
        })?;
        c.long_shell = None;
    }
    Ok(())
}

/// Lines `seq` prints in the flood tab: ~2.7 MB.
const FLOOD_LINES: u32 = 400_000;
/// Bells the second tab rings: 200,000 in one burst.
const BELLS: u32 = 200_000;

fn terminal(a: &mut App, c: &mut Ctx) -> Res<()> {
    let n = c.cycle;
    focus_terminal(a)?;
    let st = a.wait_state("a shell tab", MIN, |st| !tab_ids(st).is_empty())?;
    let long = match c.long_shell {
        Some(id) => {
            if !tab_ids(&st).contains(&id) {
                return Err(format!("the long-lived shell (tab {id}) is gone"));
            }
            id
        }
        None => {
            let id = st["terminal"]["active"].as_u64().ok_or("no active tab")?;
            c.long_shell = Some(id);
            id
        }
    };
    // The long-lived shell answers.
    if st["terminal"]["active"].as_u64() != Some(long) {
        return Err(format!(
            "the long-lived shell (tab {long}) is not the active tab: {}",
            st["terminal"]
        ));
    }
    let mark = c.marks.join("term-long");
    type_q(a, &format!("echo soak-{n} > '{}'", mark.display()))?;
    a.key("enter")?;
    let want = format!("soak-{n}");
    wait_until(a, "the long-lived shell ran the command", MIN, || {
        std::fs::read_to_string(&mark).is_ok_and(|t| t.trim() == want)
    })?;
    // Three more tabs: one floods with lines, one with bells, one prints a line; then all
    // three close.
    let mut opened = Vec::new();
    for i in 0..3u32 {
        let before = tab_ids(&a.state().ok_or("no probe state")?);
        a.palette("New Terminal")?;
        let st = a.wait_state("a new terminal tab", MIN, move |st| {
            let ids = tab_ids(st);
            ids.len() == before.len() + 1
                && st["terminal"]["active"].as_u64() == ids.last().copied()
        })?;
        let id = st["terminal"]["active"].as_u64().ok_or("no active tab")?;
        opened.push(id);
        focus_terminal(a)?;
        let mark = c.marks.join(format!("term-tab-{i}"));
        let _ = std::fs::remove_file(&mark);
        let cmd = if i == 0 {
            format!("seq 1 {FLOOD_LINES}; echo done-{n} > '{}'", mark.display())
        } else if i == 1 {
            // A flood of bells (ZED-15: a terminal flooded with bells leaked in Zed).
            format!(
                "head -c {BELLS} /dev/zero | tr '\\0' '\\a'; echo done-{n} > '{}'",
                mark.display()
            )
        } else {
            format!("echo done-{n} > '{}'", mark.display())
        };
        type_q(a, &cmd)?;
        a.key("enter")?;
        let want = format!("done-{n}");
        wait_until(a, &format!("tab {id} ran its command"), 3 * MIN, || {
            std::fs::read_to_string(&mark).is_ok_and(|t| t.trim() == want)
        })?;
    }
    for id in &opened {
        a.driver(&format!("close-terminal {id}"))?;
    }
    let open = opened.clone();
    a.wait_state("the new tabs closed", MIN, move |st| {
        let ids = tab_ids(st);
        ids.contains(&long) && !ids.iter().any(|i| open.contains(i))
    })?;
    leave_terminal(a)
}

fn vim(a: &mut App, c: &mut Ctx) -> Res<()> {
    go_to_file(a, VIM_FILE)?;
    let original = VIM_TEXT.to_owned();
    a.wait_state("the Vim file as seeded", MIN, |st| {
        active_text(st) == VIM_TEXT
    })?;
    a.palette("Toggle Vim Mode")?;
    wait_vim(a, "NORMAL")?;
    // Motions (no change).
    vim_keys(a, "gg3jwebe$0Gggj")?;
    a.wait_state("the motions ended on line 2", MIN, |st| {
        st["active"]["cursor_line"].as_u64() == Some(2)
    })?;
    // A macro: record `A # m<Esc>j` on line 4, replay it twice (lines 5 and 6).
    vim_cmd(a, ":4")?;
    vim_keys(a, "qaA")?;
    wait_vim(a, "INSERT")?;
    type_q(a, " # m")?;
    a.key("escape")?;
    wait_vim(a, "NORMAL")?;
    vim_keys(a, "jq2@a")?;
    a.wait_state("the macro changed lines 4 to 6", MIN, |st| {
        let t: Vec<&str> = active_text(st).lines().collect();
        t.len() > 6 && (3..6).all(|i| t[i].ends_with(" # m")) && !t[6].ends_with(" # m")
    })?;
    // `:s` on line 7.
    vim_cmd(a, ":7")?;
    vim_cmd(a, ":s/four/quatre/g")?;
    a.wait_state(":s replaced on line 7", MIN, |st| {
        active_text(st).contains("def quatre, do: :quatre")
    })?;
    // Undo every change.
    // One `u` at a time, each waited for, so none undoes past the file as it opened.
    for _ in 0..8 {
        let now = a
            .state()
            .map(|s| active_text(&s).to_owned())
            .unwrap_or_default();
        if now == original {
            break;
        }
        vim_keys(a, "u")?;
        let _ = a.wait_state("u took a change back", Duration::from_secs(5), move |st| {
            active_text(st) != now
        });
    }
    let o = original.clone();
    a.wait_state("undo restored the file", MIN, move |st| {
        active_text(st) == o
    })?;
    a.palette("Toggle Vim Mode")?;
    a.wait_state("Vim mode off", MIN, |st| st["status"]["vim"].is_null())?;
    if a.state()
        .is_some_and(|s| s["active"]["dirty"] == Value::Bool(true))
    {
        a.key("secondary-s")?;
    }
    let disk = std::fs::read_to_string(c.project.join(VIM_FILE)).unwrap_or_default();
    if disk != original {
        return Err("the Vim file on disk changed".into());
    }
    Ok(())
}

fn groups(a: &mut App, c: &mut Ctx) -> Res<()> {
    let files = c.plan.group_files.clone();
    let (right, down) = files.split_at(files.len() / 2);
    a.palette("Split Editor Right")?;
    a.wait_state("two groups", MIN, |st| groups_of(st).len() == 2)?;
    for f in right {
        go_to_file(a, f)?;
    }
    a.palette("Split Editor Down")?;
    a.wait_state("three groups", MIN, |st| groups_of(st).len() == 3)?;
    for f in down {
        go_to_file(a, f)?;
    }
    let want = files.len();
    let st = a.wait_state(&format!("{want} files open"), MIN, move |st| {
        let mut paths: Vec<String> = groups_of(st).into_iter().flatten().collect();
        paths.sort();
        paths.dedup();
        paths.len() > want
    })?;
    let before = groups_of(&st).iter().map(Vec::len).sum::<usize>();
    // Join: three tabs move up into the group above; the rest close with their groups.
    for _ in 0..3 {
        a.palette("Move Tab to Group Above")?;
    }
    a.wait_state("tabs moved up", MIN, move |st| {
        groups_of(st).iter().map(Vec::len).sum::<usize>() <= before
    })?;
    a.palette("Close Tab")?;
    close_others(a)
}

fn generate(a: &mut App, c: &mut Ctx) -> Res<()> {
    let n = c.cycle;
    // A migration, previewed in the generator's scratch copy, applied, undone.
    let name = format!("soak_cycle_{n}");
    a.palette("Generate Migration…")?;
    a.wait_state("the Generate page", MIN, |st| st["aux"] == "generate")?;
    // A page showing the last result: New Preview brings the form back.
    if a.find("id:gen-new")?
        .iter()
        .any(|e| e["visible"] == Value::Bool(true))
    {
        a.click_id("gen-new")?;
        a.wait_find("id:gen-preview", MIN)?;
    }
    let inputs = a.find("role:textinput")?;
    let e = inputs
        .iter()
        .find(|e| e["visible"] == Value::Bool(true) && e["label"] == "add_sku_to_products")
        .ok_or("no migration name input")?
        .clone();
    let b = &e["bounds"];
    let (x, y) = (
        b["x"].as_f64().unwrap_or(0.0) + b["width"].as_f64().unwrap_or(0.0) / 2.0,
        b["y"].as_f64().unwrap_or(0.0) + b["height"].as_f64().unwrap_or(0.0) / 2.0,
    );
    a.ok(&format!("click {x:.0} {y:.0}"))?;
    a.key("secondary-a")?;
    a.ok(&format!("type {name}"))?;
    a.click_when_enabled("gen-preview", 2 * MIN)?;
    // The first preview builds the project in the scratch copy.
    a.wait_find("id:gen-apply", 15 * MIN)?;
    a.click_id("gen-apply")?;
    let migrations = c.project.join("priv/repo/migrations");
    let suffix = format!("_{name}.exs");
    let made = || {
        std::fs::read_dir(&migrations).is_ok_and(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(&suffix))
        })
    };
    wait_until(a, "the migration written", 2 * MIN, made)?;
    a.palette("Undo Last Generator")?;
    let project = c.project.to_owned();
    wait_until(a, "Undo Last Generator removed it", 2 * MIN, || {
        !made() && clean(&project)
    })?;
    // Done, as a user ends it (the page keeps its last result for the next open).
    a.click_when_enabled("gen-done", MIN)?;
    a.wait_state("the Generate page closed", MIN, |st| {
        st["aux"] != "generate"
    })?;
    // A module renamed across the project, then undone.
    go_to_file(a, "lib/hexpm/accounts/organizations.ex")?;
    go_to_text(a, "defmodule Hexpm.Accounts.Organizations")?;
    a.key("end")?;
    for _ in 0..6 {
        a.key("left")?;
    }
    a.step("Rename Symbol (Shift+F6)");
    a.key("shift-f6")?;
    a.wait_state("the rename page", MIN, |st| st["aux"] == "refactor")?;
    a.frames(3)?;
    a.key("secondary-a")?;
    a.ok("type Hexpm.Accounts.SoakTeams")?;
    a.click_when_enabled("rf-apply", 2 * MIN)?;
    a.wait_find("id:rf-undo", 2 * MIN)?;
    let moved = c.project.join("lib/hexpm/accounts/soak_teams.ex");
    wait_until(a, "the rename moved the file", 2 * MIN, || moved.is_file())?;
    a.palette("Undo Last Refactoring")?;
    let project = c.project.to_owned();
    wait_until(
        a,
        "Undo Last Refactoring restored the project",
        2 * MIN,
        || clean(&project),
    )?;
    a.click_when_enabled("rf-done", MIN)?;
    a.wait_state("the rename page closed", MIN, |st| st["aux"] != "refactor")?;
    // The diff view of an unsaved-then-saved change, then blame.
    go_to_file(a, VIM_FILE)?;
    go_to_text(a, "def five")?;
    a.key("end")?;
    type_q(a, " # soak diff")?;
    save_checked(a, &c.project.join(VIM_FILE), Some(" # soak diff"), "")?;
    a.palette("Git: Open Changes")?;
    a.wait_state("the diff view", MIN, |st| st["aux"] == "diff")?;
    a.frames(3)?;
    a.driver("close-view")?;
    a.wait_state("the diff view closed", MIN, |st| st["aux"].is_null())?;
    go_to_file(a, VIM_FILE)?;
    a.key("secondary-z")?;
    save_checked(a, &c.project.join(VIM_FILE), None, "# soak diff")?;
    a.palette("Git: Toggle Blame")?;
    a.wait_state("blame shown", MIN, |st| {
        st["blame"]["shown"] == Value::Bool(true)
    })?;
    a.palette("Git: Toggle Blame")?;
    a.wait_state("blame hidden", MIN, |st| {
        st["blame"]["shown"] == Value::Bool(false)
    })?;
    if !clean(c.project) {
        return Err("the generate area left changes".into());
    }
    Ok(())
}

fn branch_of(st: &Value) -> String {
    st["changes"]["branch"].as_str().unwrap_or("").to_owned()
}

fn switch_branch(a: &mut App, to: &str) -> Res<()> {
    a.palette("Git: Switch Branch…")?;
    std::thread::sleep(Duration::from_millis(400));
    a.ok(&format!("type {to}"))?;
    std::thread::sleep(Duration::from_millis(400));
    a.frames(2)?;
    a.key("enter")?;
    let want = to.to_owned();
    a.wait_state(&format!("on {to}"), 2 * MIN, move |st| {
        let b = branch_of(st);
        b == want || b.starts_with(&format!("{want} "))
    })
    .map(drop)
}

fn git_area(a: &mut App, c: &mut Ctx) -> Res<()> {
    let n = c.cycle;
    let project = c.project.to_owned();
    // Stage and commit one line of the journal.
    go_to_file(a, JOURNAL)?;
    a.key("secondary-end")?;
    let line = format!("cycle {n}");
    a.ok(&format!("type {line}"))?;
    a.key("enter")?;
    save_checked(a, &project.join(JOURNAL), Some(&line), "")?;
    a.palette("Show Changes")?;
    a.palette("Git: Stage All Changes")?;
    a.wait_state("the journal staged", MIN, |st| {
        st["changes"]["staged"].as_array().is_some_and(|l| {
            l.iter()
                .any(|p| p.as_str().is_some_and(|p| p.ends_with(JOURNAL)))
        })
    })?;
    a.palette("Git: Commit")?;
    std::thread::sleep(Duration::from_millis(300));
    let msg = format!("soak: cycle {n}");
    a.ok(&format!("type {msg}"))?;
    let m = msg.clone();
    a.wait_state("the message typed", MIN, move |st| {
        st["changes"]["message"] == m.as_str()
    })?;
    a.key("secondary-enter")?;
    let m = msg.clone();
    wait_until(a, "committed", MIN, || {
        git(&project, &["log", "-1", "--format=%s"]).is_ok_and(|s| s.trim() == m)
    })?;
    a.wait_state("CHANGES shows the commit", MIN, |st| {
        st["changes"]["staged"]
            .as_array()
            .is_some_and(Vec::is_empty)
    })?;
    // Open some of the files the other branch rewrites, switch, and back.
    let open: Vec<String> = c.plan.branch_files.iter().take(10).cloned().collect();
    for f in &open {
        go_to_file(a, f)?;
    }
    switch_branch(a, ALT_BRANCH)?;
    a.wait_state(
        "the open files reloaded from the other branch",
        2 * MIN,
        |st| active_text(st).contains(ALT_MARK) && no_tab_dirty(st),
    )?;
    switch_branch(a, "main")?;
    a.wait_state("the open files reloaded from main", 2 * MIN, |st| {
        !active_text(st).contains(ALT_MARK) && no_tab_dirty(st)
    })?;
    if git(&project, &["branch", "--show-current"])?.trim() != "main" {
        return Err("the repository is not back on main".into());
    }
    close_others(a)?;
    if !clean(&project) {
        return Err("the git area left changes".into());
    }
    Ok(())
}

fn bulk(a: &mut App, c: &mut Ctx) -> Res<()> {
    let n = c.cycle;
    let files = c.plan.bulk_files.clone();
    for f in files.iter().take(10) {
        go_to_file(a, f)?;
    }
    // Rewritten from outside: half by rename (as formatters and `git checkout` write), half
    // in place.
    let mark = format!("# soak bulk {n}");
    for (i, f) in files.iter().enumerate() {
        let p = c.project.join(f);
        let mut t = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        t.push_str(&mark);
        t.push('\n');
        if i % 2 == 0 {
            let tmp = p.with_extension("ex.soak-tmp");
            std::fs::write(&tmp, &t)
                .and_then(|()| std::fs::rename(&tmp, &p))
                .map_err(|e| e.to_string())?;
        } else {
            std::fs::write(&p, &t).map_err(|e| e.to_string())?;
        }
    }
    let m = mark.clone();
    a.wait_state(
        "the open files show the outside change",
        2 * MIN,
        move |st| active_text(st).contains(m.as_str()) && no_tab_dirty(st),
    )?;
    git(c.project, &["checkout", "--", "."])?;
    let m = mark.clone();
    a.wait_state("the open files show the restore", 2 * MIN, move |st| {
        !active_text(st).contains(m.as_str()) && no_tab_dirty(st)
    })?;
    close_others(a)?;
    if !clean(c.project) {
        return Err("the bulk area left changes".into());
    }
    Ok(())
}

// ---- lab IDE -----------------------------------------------------------------------------

fn debug(st: &Value) -> &Value {
    &st["debug"]
}

fn debugger(a: &mut App, _c: &mut Ctx) -> Res<()> {
    a.wait_state(
        "test runs ready (the ExUnit formatter prepared)",
        3 * MIN,
        |st| st["tests_blocked"].is_null(),
    )?;
    go_to_file(a, DEBUG_TEST)?;
    go_to_text(a, "a = 1")?;
    a.palette("Toggle Breakpoint")?;
    a.wait_state("one breakpoint", MIN, |st| {
        debug(st)["breakpoints"].as_u64() == Some(1)
    })?;
    go_to_text(a, "test \"steps through a sum\"")?;
    a.driver("debug-test-at-cursor")?;
    let st = a.wait_state("stopped at the breakpoint", 5 * MIN, |st| {
        debug(st)["paused"].as_u64().unwrap_or(0) >= 1 && debug(st)["execution"].as_str().is_some()
    })?;
    let at = debug(&st)["execution"].as_str().unwrap_or("").to_owned();
    a.palette("Debug: Step Over")?;
    let from = at.clone();
    a.wait_state("stepped to the next line", MIN, move |st| {
        debug(st)["paused"].as_u64().unwrap_or(0) >= 1
            && debug(st)["execution"]
                .as_str()
                .is_some_and(|e| e != from.as_str())
    })?;
    a.palette("Debug: Continue")?;
    let ended = a.wait_state("the debugged test ended", 2 * MIN, |st| {
        debug(st)["test_active"] == Value::Bool(false) && st["tests_running"] == Value::Bool(false)
    });
    // Stop: the session's end (also when the run already ended).
    a.palette("Debug: Stop")?;
    ended?;
    a.wait_state("nothing paused", MIN, |st| {
        debug(st)["paused"].as_u64() == Some(0) && debug(st)["test_active"] == Value::Bool(false)
    })?;
    a.palette("Remove All Breakpoints")?;
    a.wait_state("no breakpoint", MIN, |st| {
        debug(st)["breakpoints"].as_u64() == Some(0)
    })?;
    Ok(())
}

fn run_stopped(a: &mut App) -> Res<()> {
    a.palette("Stop App")?;
    let st = a.wait_state("the run stopped", MIN, |st| {
        st["runtime"]["run"]["alive"] != Value::Bool(true)
    })?;
    let left = st["runtime"]["run"]["remaining"].clone();
    if left.as_array().is_some_and(|l| !l.is_empty()) {
        return Err(format!("owned processes left after Stop: {left}"));
    }
    Ok(())
}

fn runtime(a: &mut App, _c: &mut Ctx) -> Res<()> {
    a.palette("Run")?;
    a.wait_state("the run attached", 3 * MIN, |st| {
        st["runtime"]["run"]["attached"] == Value::Bool(true)
    })?;
    a.palette("Show Runtime")?;
    a.wait_state("the supervision tree", MIN, |st| {
        st["aux"] == "runtime" && st["runtime"]["tree_rows"].as_u64().unwrap_or(0) > 1
    })?;
    a.wait_find("id:rt-mode-graph", MIN)?;
    a.click_id("rt-mode-graph")?;
    a.wait_state("the graph", MIN, |st| {
        st["view"]["on"] == Value::Bool(true)
            && st["view"]["graph"]["nodes"].as_u64().unwrap_or(0) > 3
    })?;
    a.palette("Runtime: Refresh")?;
    a.frames(5)?;
    a.click_id("rt-mode-tree")?;
    a.wait_state("the tree", MIN, |st| st["view"]["on"] == Value::Bool(false))?;
    a.palette("Runtime: Refresh")?;
    a.frames(5)?;
    a.driver("close-view")?;
    a.wait_state("the runtime view closed", MIN, |st| st["aux"].is_null())?;
    run_stopped(a)
}

fn iex(a: &mut App, c: &mut Ctx) -> Res<()> {
    let n = c.cycle;
    a.palette("Run in IEx")?;
    a.wait_state("the IEx run attached", 3 * MIN, |st| {
        st["runtime"]["run"]["attached"] == Value::Bool(true)
    })?;
    a.palette("Show Console")?;
    a.wait_state("the IEx terminal has the keyboard", MIN, |st| {
        st["console_term_focused"] == Value::Bool(true)
    })?;
    // IEx needs its prompt idle before input.
    std::thread::sleep(Duration::from_secs(2));
    let mark = c.marks.join("iex");
    let _ = std::fs::remove_file(&mark);
    type_q(
        a,
        &format!(
            "File.write!(~S({}), Enum.join([:soak, {n}], \"-\"))",
            mark.display()
        ),
    )?;
    a.key("enter")?;
    let want = format!("soak-{n}");
    wait_until(a, "IEx evaluated the expression", MIN, || {
        std::fs::read_to_string(&mark).is_ok_and(|t| t == want)
    })?;
    leave_terminal(a)?;
    run_stopped(a)
}

/// The marker directory for typed commands (outside the projects).
pub fn marks_dir(dir: &Path) -> PathBuf {
    dir.join("marks")
}

#[cfg(test)]
mod tests {
    use super::{Area, select};

    #[test]
    fn areas_are_selected_by_only_and_skip_in_cycle_order() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(select(&[], &[]).unwrap(), Area::ALL.to_vec());
        assert_eq!(
            select(&s(&["iex", "terminal"]), &[]).unwrap(),
            vec![Area::Terminal, Area::Iex]
        );
        let skipped = select(&[], &s(&["debugger", "editor"])).unwrap();
        assert!(!skipped.contains(&Area::Debugger) && !skipped.contains(&Area::Editor));
        assert_eq!(skipped.len(), Area::ALL.len() - 2);
        assert!(select(&s(&["vim"]), &s(&["vim"])).is_err());
        assert!(
            select(&s(&["nope"]), &[])
                .unwrap_err()
                .contains("editor, terminal")
        );
        assert!(Area::ALL.iter().filter(|a| a.lab()).count() == 3);
    }
}
