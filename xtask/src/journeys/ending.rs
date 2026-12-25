//! Hardening batch AC (ADR 1300): the system ends Iridis. A logout (systemd-logind sends
//! `SIGTERM`, then `SIGKILL` after its timeout), `kill <pid>`, a container stop, or the
//! terminal that started Iridis closing (`SIGHUP`) must lose no typed text and leave
//! nothing behind. Nobody can answer a question then, so nothing is asked.
//!
//! - `sigterm-mid-edit`: a tab has unsaved text, part of it typed just before the signal; a
//!   terminal runs `sleep 600`; the app runs (`mix run --no-halt`); Expert runs; a zoom step
//!   was just made while another holder had `settings.lock`. After `kill -TERM`: Iridis
//!   exits within its budget, every process it owned is gone, the project is untouched, no
//!   temporary file is left, `settings.txt` holds the zoom, and the next start offers the
//!   unsaved text, the newest keystrokes included.
//! - `sighup-mid-edit`: the same for `SIGHUP`, on an idle folder: the newest keystrokes are
//!   offered at the next start.
//! - `display-gone-mid-edit`: the X server goes away under Iridis (a logout ends the
//!   display before logind's `SIGTERM`), so GPUI quits by itself, as Windows' end of a session
//!   does: the newest keystrokes are offered at the next start.
//!
//! Hardening batch AF (ADRs 1330–1334):
//!
//! - `sighup-twice-mid-edit`: two `SIGHUP`s 2 ms apart, as a closed terminal sends them
//!   (bash's hangup of its jobs, then the kernel's when bash exits): the end under way goes
//!   on, the exit is clean and the newest keystrokes are offered.
//! - `sigterm-then-sighup-mid-edit`: a logout's `SIGTERM`, then `SIGHUP` (logind's
//!   `SendSIGHUP=yes`): the same.
//! - `terminal-closed-mid-edit` (Linux): Iridis is the foreground job of `bash -i` in a
//!   pseudo-terminal, and the terminal closes: the same.
//! - `sigterm-many-dirty`: a project-wide replace leaves 40 open files unsaved, then
//!   `SIGTERM`: all 40 are kept, more than the snapshot writer's queue holds.
//!
//! Hardening batch AI (ADRs 1360–1367):
//!
//! - `rename-mid-edit`: a file with unsaved edits is renamed in Iridis (Rename…), then
//!   `kill -9`: the next start offers the text for the new name, and Restore writes the new
//!   file and leaves no old one.
//! - `sigterm-mid-save`: Ctrl+S, more typing, then `SIGTERM` while the save is still in
//!   flight (held by `IRIDIS_JOURNEY_SLOW_SAVE_MS`): the save finishes, and the next start
//!   offers the newer text without saying the file changed on disk since.
//! - `sigint-again-mid-end`: Ctrl+C, then Ctrl+C again 1.5 s later while the end is stuck
//!   after the text was kept (`IRIDIS_JOURNEY_STALL_END=settle`): Iridis exits at once
//!   (130), and the next start offers the newest text.
//! - `sigterm-hung-keep`: `SIGTERM` while the keep itself hangs
//!   (`IRIDIS_JOURNEY_STALL_END=keep`): the budget ends Iridis by about 4 s (143), nothing
//!   is torn, and the next start offers the last snapshot written before.
//! - `display-gone-hung-save`: the display goes away (no signal) and the end hangs after the
//!   text was kept, as a save on a stuck network mount: the budget ends Iridis all the same.
//!
//! Hardening batch AK (ADRs 1380–1384):
//!
//! - `sigterm-mid-save` now holds the save inside its write, with the document's save lock
//!   taken (`IRIDIS_JOURNEY_SLOW_SAVE_MS`, ADR 1383), and checks that the end waited for it.
//! - `rename-mid-save`: Ctrl+S, and the file renamed in Iridis while the save is inside its
//!   write, so the write lands at the old name: the tab ends clean at the new name with the
//!   saved text, no file is left at the old name, nothing is asked, and the next start
//!   offers nothing (ADR 1380).
//!
//! Hardening batch AM (ADRs 1400–1404):
//!
//! - `move-mid-save`: Ctrl+S, and another program moves the file inside the save's write,
//!   20 ms before its rename (`IRIDIS_JOURNEY_MOVE_IN_SAVE`), so the rename makes the old
//!   name again and the watcher reports no rename: the save sees the move itself, the tab
//!   ends clean at the new name with the saved text, the copy at the old name is in the
//!   trash (not removed), nothing is asked, and the next start offers nothing (ADR 1402).

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::app::{App, active_text};
use super::crash::{copy_fixture, diff, keep, quit_clean, s, snapshot, type_unsaved};
use super::{Env, procs};
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);

/// Iridis's own bound on ending for the system (ADR 1300), with room for a loaded host.
const EXIT_WITHIN: Duration = Duration::from_secs(6);

/// Files a writer left half-done in `dir`: a snapshot's `.tmp`, the safe writer's
/// `.<name>.iridis-…` temporary files.
fn stray_temps(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                walk(&p, out);
            } else if name.ends_with(".tmp") || (name.starts_with('.') && name.contains(".iridis-"))
            {
                out.push(p.to_string_lossy().into_owned());
            }
        }
    }
    walk(dir, &mut out);
    out
}

/// How long until every owned process (epmd aside) is gone, at most `within`.
fn gone_after(seen: &[procs::Proc], within: Duration) -> Option<Duration> {
    let t0 = Instant::now();
    loop {
        if !seen
            .iter()
            .any(|p| !procs::is_epmd(&p.args) && procs::alive(p))
        {
            return Some(t0.elapsed());
        }
        if t0.elapsed() > within {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The `ui.font_size` in `settings.txt`, if set.
fn ui_size(data: &Path) -> Option<f32> {
    std::fs::read_to_string(data.join("settings.txt"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("ui.font_size ")?.trim().parse().ok())
}

/// Holds `settings.lock` in `dir` (as another Iridis would) until the returned closure runs.
fn hold_settings_lock(dir: &Path) -> Res<impl FnOnce() + Send + use<>> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("settings.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock()
        .map_err(|e| format!("cannot take the settings lock: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _ = rx.recv_timeout(Duration::from_secs(120));
        drop(lock);
    });
    Ok(move || {
        let _ = tx.send(());
        let _ = holder.join();
    })
}

/// Types `text` on a new line and waits until the buffer holds it (it is then a few
/// hundred milliseconds old at most: no recovery snapshot can have it yet, ADR 0123).
fn type_newest(a: &mut App, text: &str) -> Res<()> {
    a.step(&format!("type, just before the signal: {text}"));
    a.key("enter")?;
    a.ok(&format!("type {text}"))?;
    let t = text.to_owned();
    a.wait_state("the newest text is in the buffer", MIN, move |st| {
        active_text(st).contains(&t)
    })
    .map(drop)
}

/// The next start offers the unsaved text; Restore puts back all of it; saved, nothing is
/// left held. `found` collects what went wrong.
fn offered_back(
    b: &mut App,
    spec_data: &Path,
    file_suffix: &str,
    marks: &[&str],
    found: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    if b.wait_find("id:recovery-restore", MIN).is_err() {
        found.push("the next start offered no unsaved text".into());
        return Ok(());
    }
    notes.push("the next start offered the unsaved text".into());
    b.click_id("recovery-restore")?;
    let suffix = file_suffix.to_owned();
    let first = marks[0].to_owned();
    let st = b.wait_state("restored, unsaved", MIN, move |st| {
        st["active"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with(&suffix))
            && st["active"]["dirty"] == Value::Bool(true)
            && active_text(st).contains(&first)
    })?;
    for m in marks {
        if !active_text(&st).contains(m) {
            found.push(format!("the restored text lacks {m:?}"));
        }
    }
    b.key("secondary-s")?;
    b.wait_state("saved", MIN, |st| {
        st["active"]["dirty"] == Value::Bool(false)
    })?;
    let left = std::fs::read_dir(spec_data.join("recovery/held"))
        .map(|d| d.count())
        .unwrap_or(0);
    if left > 0 {
        found.push(format!(
            "{left} held snapshot(s) left after Restore and save"
        ));
    }
    Ok(())
}

/// `kill -TERM` with unsaved text, a terminal command, the app, Expert and a fresh settings
/// change.
pub(super) fn sigterm_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, "sigterm-mid-edit", "otp")?;
    let file = project.join("lib/otp_lab/config.ex");
    let mut spec = env.spec("sigterm-mid-edit", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push(("HEX_OFFLINE".into(), "1".into()));
    let data = spec.data_dir();
    let before = snapshot(&project);
    let marker = "# hac line typed a while before the SIGTERM";
    let newest = "# hac typed just before the SIGTERM";
    let mut found: Vec<String> = Vec::new();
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
        a.wait_state("Expert ready", 3 * MIN, |st| {
            st["status"]["expert"] == "Expert: ready"
        })?;
        super::leaving::sleep_in_terminal(&mut a)?;
        a.palette("Run")?;
        a.wait_state("the app runs", 3 * MIN, |st| {
            st["runtime"]["run"]["attached"] == Value::Bool(true)
        })?;
        super::flows::go_to_file(&mut a, "config.ex", "lib/otp_lab/config.ex")?;
        type_unsaved(&mut a, "defmodule OtpLab.Config do", marker)?;
        // ide-doc snapshots dirty documents about once a second (ADR 0123): this line is
        // in a snapshot before the signal, the newest one is not.
        std::thread::sleep(Duration::from_millis(2500));
        // Another holder has the settings lock for a moment: the zoom waits for it.
        let zoom_from = ui_size(&data).unwrap_or(13.);
        let release = hold_settings_lock(&data)?;
        a.step("a zoom step while another holder has the settings lock");
        let r = a
            .key("secondary-=")
            .and_then(|()| type_newest(&mut a, newest));
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            release();
        });
        let r = r.and_then(|()| {
            super::track_descendants(a.pid, &mut a.seen);
            let n = a.seen.iter().filter(|p| !procs::is_epmd(&p.args)).count();
            notes.push(format!("{n} owned process(es) were running at the signal"));
            let t0 = Instant::now();
            a.signal("TERM")?;
            let st = a.wait_exit(MIN)?;
            let took = t0.elapsed();
            notes.push(format!(
                "SIGTERM to exit: {:.2} s ({st})",
                took.as_secs_f64()
            ));
            if took > EXIT_WITHIN {
                found.push(format!(
                    "the exit took {:.1} s after SIGTERM",
                    took.as_secs_f64()
                ));
            }
            if !st.success() {
                found.push(format!("the app ended by the signal itself ({st})"));
            }
            match gone_after(&a.seen, Duration::from_secs(15)) {
                Some(d) => notes.push(format!(
                    "every owned process gone {} ms after the exit",
                    d.as_millis()
                )),
                None => found.push("owned processes outlived Iridis by 15 s".into()),
            }
            Ok(zoom_from)
        });
        let _ = releaser.join();
        let zoom_from = r?;
        super::check_reaped(&a.seen, Duration::from_secs(5))?;
        let d = diff(&before, &snapshot(&project));
        if !d.is_empty() {
            found.push(format!("the project changed: {d:?}"));
        }
        let temps = stray_temps(&data);
        if !temps.is_empty() {
            found.push(format!("temporary files left: {temps:?}"));
        }
        match ui_size(&data) {
            Some(v) if v > zoom_from => notes.push(format!("settings.txt: ui.font_size {v}")),
            other => found.push(format!(
                "settings.txt lost the zoom step (ui.font_size {other:?}, was {zoom_from})"
            )),
        }
        let log = a.log_text();
        if let Some(l) = log.lines().find(|l| l.contains("kept for the next start")) {
            notes.push(l.trim().to_owned());
        }
        Ok(())
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = offered_back(
        &mut b,
        &data,
        "config.ex",
        &[marker, newest],
        &mut found,
        notes,
    );
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// How the end comes in the hangup cases.
#[derive(Clone, Copy)]
enum End {
    /// These signals, about the gap apart.
    Signals(&'static [&'static str], Duration),
    /// The terminal Iridis was started from closes (Linux).
    Terminal,
}

/// `SIGHUP` (the terminal that started Iridis closed) with text typed just before.
pub(super) fn sighup_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    hangup_mid_edit(
        env,
        "sighup-mid-edit",
        "# hac typed just before the SIGHUP",
        End::Signals(&["HUP"], Duration::ZERO),
        steps,
        notes,
    )
}

/// Two `SIGHUP`s 2 ms apart (a closed terminal: bash's, then the kernel's).
pub(super) fn sighup_twice_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    hangup_mid_edit(
        env,
        "sighup-twice-mid-edit",
        "# haf typed just before two SIGHUPs",
        End::Signals(&["HUP", "HUP"], Duration::from_millis(2)),
        steps,
        notes,
    )
}

/// `SIGTERM`, then `SIGHUP` 2 ms later (a logout with logind's `SendSIGHUP=yes`).
pub(super) fn sigterm_then_sighup_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    hangup_mid_edit(
        env,
        "sigterm-then-sighup-mid-edit",
        "# haf typed just before SIGTERM and SIGHUP",
        End::Signals(&["TERM", "HUP"], Duration::from_millis(2)),
        steps,
        notes,
    )
}

/// Iridis is the foreground job of `bash -i` in a terminal, and the terminal closes.
pub(super) fn terminal_closed_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    hangup_mid_edit(
        env,
        "terminal-closed-mid-edit",
        "# haf typed just before the terminal closed",
        End::Terminal,
        steps,
        notes,
    )
}

/// Text typed just before `end`, on an idle folder: the exit is clean and the next start
/// offers the text.
fn hangup_mid_edit(
    env: &mut Env,
    name: &str,
    newest: &str,
    end: End,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, name, "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec(name, vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let data = spec.data_dir();
    let mut found: Vec<String> = Vec::new();
    let mut a = match end {
        End::Signals(..) => App::start(&spec, 0)?,
        #[cfg(target_os = "linux")]
        End::Terminal => App::start_in_terminal(&spec, 0)?,
        #[cfg(not(target_os = "linux"))]
        End::Terminal => return Err(format!("{name} needs Linux (bash in a pty)")),
    };
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        super::crash::go_to_line(&mut a, "defmodule SampleBank.Money do")?;
        type_newest(&mut a, newest)?;
        let t0 = Instant::now();
        let what = match end {
            End::Signals(sigs, gap) => {
                let gaps = a.signals(sigs, gap)?;
                if !gaps.is_empty() {
                    let ms: Vec<String> = gaps
                        .iter()
                        .map(|g| format!("{:.1}", g.as_secs_f64() * 1000.))
                        .collect();
                    notes.push(format!("signals sent {} ms apart", ms.join(", ")));
                }
                sigs.iter()
                    .map(|s| format!("SIG{s}"))
                    .collect::<Vec<_>>()
                    .join(" + ")
            }
            End::Terminal => {
                #[cfg(target_os = "linux")]
                a.close_terminal()?;
                "the terminal closing".to_owned()
            }
        };
        let st = a.wait_exit(MIN)?;
        let took = t0.elapsed();
        notes.push(format!(
            "{what} to exit: {:.2} s ({st})",
            took.as_secs_f64()
        ));
        if took > EXIT_WITHIN {
            found.push(format!(
                "the exit took {:.1} s after {what}",
                took.as_secs_f64()
            ));
        }
        if !st.success() {
            found.push(format!("the app ended by the signal itself ({st})"));
        }
        let log = a.log_text();
        for l in log
            .lines()
            .filter(|l| l.contains("kept for the next start") || l.contains("already ending"))
        {
            notes.push(l.trim().to_owned());
        }
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = offered_back(&mut b, &data, "money.ex", &[newest], &mut found, notes);
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// The open files a project-wide replace changes in `sigterm-many-dirty`: more than the
/// snapshot writer's queue (16).
const MANY: usize = 40;

/// Recovery snapshots under `data`'s instance folders holding `text`.
fn snapshots_with(data: &Path, text: &str) -> usize {
    let Ok(rd) = std::fs::read_dir(data.join("recovery")) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("run-"))
        .filter_map(|e| std::fs::read_dir(e.path()).ok())
        .flat_map(|d| d.flatten())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".snap"))
        .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains(text)))
        .count()
}

/// A project-wide replace changes 40 open files, then `SIGTERM` at once: every one is kept.
pub(super) fn sigterm_many_dirty(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, "sigterm-many-dirty", "library")?;
    let dir = project.join("lib/haf_many");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut args = vec![s(&project)];
    for n in 0..MANY {
        let f = dir.join(format!("f{n:02}.ex"));
        std::fs::write(
            &f,
            format!("defmodule HafMany.F{n:02} do\n  def token, do: :haf_token\nend\n"),
        )
        .map_err(|e| e.to_string())?;
        args.push(s(&f));
    }
    let mut spec = env.spec("sigterm-many-dirty", args, &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let data = spec.data_dir();
    let before = snapshot(&project);
    let mut found: Vec<String> = Vec::new();
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        a.wait_state("every file open", 2 * MIN, |st| {
            st["tabs"].as_array().map_or(0, Vec::len) >= MANY
        })?;
        a.palette("Find in Project")?;
        super::flows::fill_input(
            &mut a,
            "the project search",
            |l, _| l == "Search",
            "haf_token",
        )?;
        a.key("enter")?;
        a.wait_state("search results", MIN, |st| {
            st["search"]["lines"].as_u64().unwrap_or(0) >= MANY as u64
        })?;
        super::flows::fill_input(
            &mut a,
            "the replacement",
            |l, _| l == "Replace",
            "haf_replaced",
        )?;
        a.click_when_enabled("search-preview", MIN)?;
        a.click_when_enabled("search-apply", MIN)?;
        // The open files changed in their buffers just now: ide-doc's ticks have written
        // none of them yet (ADR 0123).
        let t0 = Instant::now();
        a.signal("TERM")?;
        let st = a.wait_exit(MIN)?;
        notes.push(format!(
            "SIGTERM to exit: {:.2} s ({st})",
            t0.elapsed().as_secs_f64()
        ));
        if !st.success() {
            found.push(format!("the app ended by the signal itself ({st})"));
        }
        let log = a.log_text();
        if let Some(l) = log.lines().find(|l| l.contains("kept for the next start")) {
            notes.push(l.trim().to_owned());
        }
        let kept = snapshots_with(&data, ":haf_replaced");
        notes.push(format!(
            "{kept} of {MANY} replaced files' text in snapshots"
        ));
        if kept != MANY {
            found.push(format!(
                "{kept} of {MANY} unsaved files kept for the next start"
            ));
        }
        let d = diff(&before, &snapshot(&project));
        if !d.is_empty() {
            found.push(format!("the project changed: {d:?}"));
        }
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        if b.wait_find("id:recovery-restore", MIN).is_err() {
            found.push("the next start offered no unsaved text".into());
            return Ok(());
        }
        let held = std::fs::read_dir(data.join("recovery/held"))
            .map(|d| d.count())
            .unwrap_or(0);
        notes.push(format!("the next start offered {held} file(s)"));
        if held != MANY {
            found.push(format!("the next start offered {held} of {MANY} files"));
        }
        b.click_id("recovery-discard")?;
        quit_clean(&mut b, notes)
    })();
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// The display goes away with text typed just before: GPUI quits by itself.
pub(super) fn display_gone_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    if !cfg!(target_os = "linux") {
        return Err("display-gone-mid-edit needs an X server of its own (Linux)".into());
    }
    let project = copy_fixture(env, "display-gone-mid-edit", "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec(
        "display-gone-mid-edit",
        vec![s(&project), s(&file)],
        &project,
    );
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let data = spec.data_dir();
    let newest = "# hac typed just before the display went away";
    let mut found: Vec<String> = Vec::new();
    // An X server of its own, to end under it.
    let x = crate::perf::e2e::Xvfb::start()?;
    let mut own = spec.clone();
    own.display = Some(x.display.clone());
    let mut a = App::start(&own, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        super::crash::go_to_line(&mut a, "defmodule SampleBank.Money do")?;
        type_newest(&mut a, newest)?;
        super::track_descendants(a.pid, &mut a.seen);
        a.step("the X server goes away");
        drop(x);
        let st = a.wait_exit(MIN)?;
        notes.push(format!("after the display went away: {st}"));
        let log = a.log_text();
        if let Some(l) = log.lines().find(|l| l.contains("kept for the next start")) {
            notes.push(l.trim().to_owned());
        }
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = offered_back(&mut b, &data, "money.ex", &[newest], &mut found, notes);
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// A snapshot under `data`'s instance folders whose `path` header is `path` and whose text
/// holds `text`.
fn snapshot_for(data: &Path, path: &Path, text: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(data.join("recovery")) else {
        return false;
    };
    let header = format!("\npath {}\n", path.display());
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("run-"))
        .filter_map(|e| std::fs::read_dir(e.path()).ok())
        .flat_map(|d| d.flatten())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".snap"))
        .any(|e| {
            std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains(&header) && t.contains(text))
        })
}

/// A file with unsaved edits renamed in Iridis, then `kill -9`: the text is offered for the
/// new name (ADR 1360).
pub(super) fn rename_mid_edit(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, "rename-mid-edit", "library")?;
    let from = project.join("lib/sample_bank/money.ex");
    let to = project.join("lib/sample_bank/money_renamed.ex");
    let mut spec = env.spec("rename-mid-edit", vec![s(&project), s(&from)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let data = spec.data_dir();
    let marker = "# hai unsaved line, then the file renamed";
    let mut found: Vec<String> = Vec::new();
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Money do", marker)?;
        // A snapshot of the edit lands at the next ticks (ADR 0123), naming money.ex.
        std::thread::sleep(Duration::from_millis(2500));
        a.palette("Rename…")?;
        super::flows::fill_input(
            &mut a,
            "the new name",
            |_, v| v == "money.ex",
            "money_renamed.ex",
        )?;
        a.key("enter")?;
        a.wait_state("the tab follows the rename", MIN, |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("money_renamed.ex"))
                && st["active"]["dirty"] == Value::Bool(true)
        })?;
        if from.exists() || !to.exists() {
            return Err("the file was not renamed on disk".into());
        }
        // The snapshot follows the rename at the next ticks.
        let t0 = Instant::now();
        while !snapshot_for(&data, &to, marker) && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
        if snapshot_for(&data, &to, marker) {
            notes.push(format!(
                "the snapshot names the new path {} ms after the rename",
                t0.elapsed().as_millis()
            ));
        } else {
            found.push(format!(
                "10 s after the rename the snapshot still named {}",
                if snapshot_for(&data, &from, marker) {
                    "the old path"
                } else {
                    "no path holding the text"
                }
            ));
        }
        a.kill()?;
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        if b.wait_find("id:recovery-restore", MIN).is_err() {
            found.push("the next start offered no unsaved text".into());
            return Ok(());
        }
        b.click_id("recovery-restore")?;
        let m = marker.to_owned();
        let st = b.wait_state("restored, unsaved", MIN, move |st| {
            st["active"]["dirty"] == Value::Bool(true) && active_text(st).contains(&m)
        })?;
        let path = st["active"]["path"].as_str().unwrap_or("").to_owned();
        notes.push(format!("restored into {path}"));
        if !path.ends_with("money_renamed.ex") {
            found.push(format!(
                "the text was restored for {path}, not the renamed file"
            ));
        }
        b.key("secondary-s")?;
        b.wait_state("saved", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        std::thread::sleep(Duration::from_millis(500));
        if from.exists() {
            found.push("Restore and save made the old file again".into());
        }
        let new = std::fs::read_to_string(&to).unwrap_or_default();
        if !new.contains(marker) {
            found.push("the renamed file lacks the restored text".into());
        }
        quit_clean(&mut b, notes)
    })();
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// How long `sigterm-mid-save` holds its save inside the write (ADR 1383): long enough that
/// the end has to wait for it, short enough to stay well inside the 4 s budget.
const SAVE_HELD: Duration = Duration::from_millis(2500);

/// The log line the driver build writes when a held save reaches its hold.
const HELD_LOG: &str = "journey: a save is held";

/// The log line the driver build writes when a held save goes on to its rename.
const HELD_GOES_ON: &str = "journey: the held save goes on";

/// Waits for the save just started to be held inside its write (more than `seen` held
/// lines); a build whose hook holds the save elsewhere (before its lock, as before ADR 1383)
/// writes no such line: noted in `found` after 3 s, and the case goes on.
fn wait_held(a: &mut App, seen: usize, found: &mut Vec<String>) {
    if a.wait_log_after(HELD_LOG, seen, Duration::from_secs(3))
        .is_err()
    {
        found.push("the save was never held inside its write (no held-save log line)".into());
    }
}

/// Ctrl+S, more typing, then `SIGTERM` while the save is inside its write: the end waits for
/// it, and the next start offers the newer text without a false "changed on disk"
/// (ADRs 1361, 1383).
pub(super) fn sigterm_mid_save(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, "sigterm-mid-save", "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec("sigterm-mid-save", vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push((
        "IRIDIS_JOURNEY_SLOW_SAVE_MS".into(),
        SAVE_HELD.as_millis().to_string(),
    ));
    let saved = "# hai line saved by Ctrl+S";
    let newest = "# hai typed while the save was in flight";
    let mut found: Vec<String> = Vec::new();
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Money do", saved)?;
        a.step("Ctrl+S: the save is held inside its write");
        let held = a.log_count(HELD_LOG);
        a.key("secondary-s")?;
        let t_save = Instant::now();
        wait_held(&mut a, held, &mut found);
        type_newest(&mut a, newest)?;
        let t0 = Instant::now();
        let left = SAVE_HELD.saturating_sub(t0 - t_save);
        a.signal("TERM")?;
        let st = a.wait_exit(MIN)?;
        let took = t0.elapsed();
        notes.push(format!(
            "SIGTERM to exit: {:.2} s ({st}); the save had {:.2} s of its hold left",
            took.as_secs_f64(),
            left.as_secs_f64()
        ));
        if !st.success() {
            found.push(format!("the app ended by the signal itself ({st})"));
        }
        if took > EXIT_WITHIN {
            found.push(format!("the exit took {:.1} s", took.as_secs_f64()));
        }
        let log = a.log_text();
        if let Some(l) = log.lines().find(|l| l.contains("kept for the next start")) {
            notes.push(l.trim().to_owned());
        }
        // The end waited for the save mid-write: the settle took about what was left of it.
        let settled = log
            .lines()
            .find(|l| l.contains("saves in flight: 1 settled in"))
            .and_then(|l| l.split("settled in ").nth(1))
            .and_then(|r| r.split(" ms").next())
            .and_then(|n| n.trim().parse::<u64>().ok());
        match settled {
            Some(ms) => {
                notes.push(format!("the end waited {ms} ms for the save in flight"));
                let want = left.saturating_sub(Duration::from_millis(400));
                if Duration::from_millis(ms) < want {
                    found.push(format!(
                        "the end waited {ms} ms for a save with {} ms of its hold left: it \
                         did not wait for the save mid-write",
                        left.as_millis()
                    ));
                }
            }
            None => found.push("the end settled no save in flight".into()),
        }
        if !log.contains(HELD_GOES_ON) {
            found.push("the held save never finished its write".into());
        }
        let disk = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        if !disk.contains(saved) || disk.contains(newest) {
            found.push("the save in flight did not finish with the saved text".into());
        }
        let temps = stray_temps(&project);
        if !temps.is_empty() {
            found.push(format!("temporary files left: {temps:?}"));
        }
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let r = (|| -> Res<()> {
        if b.wait_find("id:recovery-restore", MIN).is_err() {
            found.push("the next start offered no unsaved text".into());
            return Ok(());
        }
        b.click_id("recovery-restore")?;
        let m = newest.to_owned();
        b.wait_state("restored, unsaved", MIN, move |st| {
            st["active"]["dirty"] == Value::Bool(true) && active_text(st).contains(&m)
        })?;
        // A restore over a file that changed since shows the conflict banner (ADR 0152).
        std::thread::sleep(Duration::from_millis(1500));
        let st = b.state().ok_or("no probe state")?;
        if st["active"]["conflict"] == Value::Bool(true)
            || st["status"]["notice"]
                .as_str()
                .is_some_and(|n| n.contains("changed on disk since"))
        {
            found.push(format!(
                "the next start said the file changed on disk since (notice {:?}), though \
                 only Iridis's own save changed it",
                st["status"]["notice"]
            ));
        } else {
            notes.push("restored with no changed-on-disk warning".into());
        }
        if st["active"]["conflict"] == Value::Bool(true) {
            b.click_id("conflict-keep")?;
        }
        b.key("secondary-s")?;
        b.wait_state("saved", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false)
        })?;
        quit_clean(&mut b, notes)
    })();
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// Ctrl+S, then the file renamed in Iridis while the save is inside its write, so the write
/// lands at the old name after the move: the save is made again at the new name and the
/// file at the old name goes; nothing is asked; the next start offers nothing (ADR 1380).
pub(super) fn rename_mid_save(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    const HELD: Duration = Duration::from_millis(7000);
    let project = copy_fixture(env, "rename-mid-save", "library")?;
    let from = project.join("lib/sample_bank/money.ex");
    let to = project.join("lib/sample_bank/money_renamed.ex");
    let mut spec = env.spec("rename-mid-save", vec![s(&project), s(&from)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push((
        "IRIDIS_JOURNEY_SLOW_SAVE_MS".into(),
        HELD.as_millis().to_string(),
    ));
    let saved = "# hai line saved by Ctrl+S, then the file renamed";
    let mut found: Vec<String> = Vec::new();
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Money do", saved)?;
        a.step("Ctrl+S: the save is held inside its write");
        let held = a.log_count(HELD_LOG);
        let went_on = a.log_count(HELD_GOES_ON);
        a.key("secondary-s")?;
        let t_save = Instant::now();
        a.palette("Rename…")?;
        super::flows::fill_input(
            &mut a,
            "the new name",
            |_, v| v == "money.ex",
            "money_renamed.ex",
        )?;
        a.key("enter")?;
        // The rename on disk, while the save is still held (the tab follows it when the save
        // ends: a rename reported during a save is put off until then, ADR 1252).
        let deadline = Instant::now() + Duration::from_secs(10);
        while !to.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let renamed_at = t_save.elapsed();
        let still_held = a.log_count(HELD_GOES_ON) == went_on;
        if !to.exists() {
            return Err("the file was not renamed on disk".into());
        }
        notes.push(format!(
            "renamed on disk {:.2} s after Ctrl+S, inside the save's {:.1} s hold",
            renamed_at.as_secs_f64(),
            HELD.as_secs_f64()
        ));
        if a.log_count(HELD_LOG) <= held {
            found.push("the save was never held inside its write (no held-save log line)".into());
        } else if !still_held || renamed_at >= HELD {
            return Err("the rename came after the held save had written".into());
        }
        a.wait_state("the tab follows the rename", MIN, |st| {
            st["active"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("money_renamed.ex"))
        })?;
        // The held write lands, at the old name; the save is then made at the new one.
        let t0 = Instant::now();
        let clean = a.wait_state("the tab is saved at the new name", MIN, |st| {
            st["active"]["dirty"] == Value::Bool(false) || st["dialog"] == Value::Bool(true)
        });
        let st = a.state().ok_or("no probe state")?;
        if clean.is_err() || st["dialog"] == Value::Bool(true) {
            found.push(format!(
                "the save asked a question or never ended (dialog {}, notice {:?}, dirty {})",
                st["dialog"], st["status"]["notice"], st["active"]["dirty"]
            ));
        } else {
            notes.push(format!(
                "saved at the new name {:.2} s after the rename",
                t0.elapsed().as_secs_f64()
            ));
        }
        let path = st["active"]["path"].as_str().unwrap_or("").to_owned();
        if !path.ends_with("money_renamed.ex") {
            found.push(format!("the tab is at {path}"));
        }
        std::thread::sleep(Duration::from_millis(500));
        if from.exists() {
            let left = std::fs::read_to_string(&from).unwrap_or_default();
            found.push(format!(
                "a file is left at the old name ({})",
                if left.contains(saved) {
                    "holding the saved text"
                } else {
                    "without the saved text"
                }
            ));
        }
        if !std::fs::read_to_string(&to)
            .unwrap_or_default()
            .contains(saved)
        {
            found.push("the renamed file lacks the saved text".into());
        }
        let temps = stray_temps(&project);
        if !temps.is_empty() {
            found.push(format!("temporary files left: {temps:?}"));
        }
        a.kill()?;
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    // The next start opens the file at its new name.
    let mut next = spec.clone();
    next.args = vec![s(&project), s(&to)];
    let mut b = App::start(&next, 1)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut b, &project)?;
        if b.wait_find("id:recovery-restore", Duration::from_secs(5))
            .is_ok()
        {
            found.push("the next start offered unsaved text for a saved file".into());
            b.click_id("recovery-later")?;
        } else {
            notes.push("the next start offered nothing".into());
        }
        if from.exists() {
            found.push("the next start made the old file again".into());
        }
        quit_clean(&mut b, notes)
    })();
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

/// Ctrl+S, and another program moves the file 20 ms before the save's rename: the save
/// sees the move (the watcher cannot pair it once the old name is made again), the tab
/// follows, the saved text is at the new name, the old name's copy goes to the trash
/// (ADRs 1400, 1402).
pub(super) fn move_mid_save(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    const HELD: Duration = Duration::from_millis(20);
    let project = copy_fixture(env, "move-mid-save", "library")?;
    let from = project.join("lib/sample_bank/money.ex");
    let to = project.join("lib/sample_bank/money_moved.ex");
    let mut spec = env.spec("move-mid-save", vec![s(&project), s(&from)], &project);
    let trash = spec.dir.join("trash");
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    spec.env.push((
        "IRIDIS_JOURNEY_SLOW_SAVE_MS".into(),
        HELD.as_millis().to_string(),
    ));
    spec.env
        .push(("IRIDIS_JOURNEY_MOVE_IN_SAVE".into(), s(&to)));
    let saved = "# hai line saved by Ctrl+S while another program moved the file";
    let mut found: Vec<String> = Vec::new();
    let mut a = App::start(&spec, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Money do", saved)?;
        a.step("Ctrl+S: the file is moved inside the save's write, 20 ms before its rename");
        let moved = a.log_count(MOVED_LOG);
        a.key("secondary-s")?;
        let t0 = Instant::now();
        let clean = a.wait_state("the tab is saved at the new name", MIN, |st| {
            st["dialog"] == Value::Bool(true)
                || (st["active"]["dirty"] == Value::Bool(false)
                    && st["active"]["path"]
                        .as_str()
                        .is_some_and(|p| p.ends_with("money_moved.ex")))
        });
        if a.log_count(MOVED_LOG) <= moved {
            return Err("the file was never moved inside the save".into());
        }
        std::thread::sleep(Duration::from_millis(500));
        let st = a.state().ok_or("no probe state")?;
        let path = st["active"]["path"].as_str().unwrap_or("").to_owned();
        if clean.is_err() || st["dialog"] == Value::Bool(true) {
            found.push(format!(
                "the tab did not end clean at the new name (at {}, dirty {}, dialog {}, notice {:?})",
                path.rsplit('/').next().unwrap_or(""),
                st["active"]["dirty"],
                st["dialog"],
                st["status"]["notice"]
            ));
        } else {
            notes.push(format!(
                "the tab followed and was saved at the new name {:.2} s after Ctrl+S",
                t0.elapsed().as_secs_f64()
            ));
        }
        if from.exists() {
            let left = std::fs::read_to_string(&from).unwrap_or_default();
            found.push(format!(
                "a file is left at the old name ({})",
                if left.contains(saved) {
                    "holding the saved text"
                } else {
                    "without the saved text"
                }
            ));
        }
        if !std::fs::read_to_string(&to)
            .unwrap_or_default()
            .contains(saved)
        {
            found.push("the moved file lacks the saved text".into());
        }
        // The copy the save made at the old name is in the trash, restorable.
        let in_trash = trash.join("files/money.ex");
        if !from.exists() {
            if std::fs::read_to_string(&in_trash)
                .unwrap_or_default()
                .contains(saved)
            {
                notes.push("the copy at the old name is in the trash".into());
            } else {
                found.push("the copy at the old name was removed, not put in the trash".into());
            }
        }
        let temps = stray_temps(&project);
        if !temps.is_empty() {
            found.push(format!("temporary files left: {temps:?}"));
        }
        a.kill()?;
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut next = spec.clone();
    next.args = vec![s(&project), s(&to)];
    next.env
        .retain(|(k, _)| k != "IRIDIS_JOURNEY_MOVE_IN_SAVE" && k != "IRIDIS_JOURNEY_SLOW_SAVE_MS");
    let mut b = App::start(&next, 1)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut b, &project)?;
        if b.wait_find("id:recovery-restore", Duration::from_secs(5))
            .is_ok()
        {
            found.push("the next start offered unsaved text for a saved file".into());
            b.click_id("recovery-later")?;
        } else {
            notes.push("the next start offered nothing".into());
        }
        if from.exists() {
            found.push("the next start made the old file again".into());
        }
        quit_clean(&mut b, notes)
    })();
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}

const MOVED_LOG: &str = "journey: another program moved the file inside its save";

/// How the end is stuck, and how it comes, in the budget cases.
#[derive(Clone, Copy)]
enum Stuck {
    /// Ctrl+C, then Ctrl+C again this long after, the end stuck after the keep.
    CtrlCAgain(Duration),
    /// `SIGTERM`, the keep itself stuck.
    Keep,
    /// The display goes away, the end stuck after the keep.
    DisplaySettle,
}

/// `sigint-again-mid-end`.
pub(super) fn sigint_again_mid_end(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    stuck_end(
        env,
        "sigint-again-mid-end",
        Stuck::CtrlCAgain(Duration::from_millis(1500)),
        steps,
        notes,
    )
}

/// `sigterm-hung-keep`.
pub(super) fn sigterm_hung_keep(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    stuck_end(env, "sigterm-hung-keep", Stuck::Keep, steps, notes)
}

/// `display-gone-hung-save`.
pub(super) fn display_gone_hung_save(
    env: &mut Env,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    if !cfg!(target_os = "linux") {
        return Err("display-gone-hung-save needs an X server of its own (Linux)".into());
    }
    stuck_end(
        env,
        "display-gone-hung-save",
        Stuck::DisplaySettle,
        steps,
        notes,
    )
}

/// A system end that gets stuck (`IRIDIS_JOURNEY_STALL_END`, 20 s): Iridis exits by its
/// budget or at Ctrl+C pressed again, with the expected code, nothing torn, and the next
/// start offers what was kept.
fn stuck_end(
    env: &mut Env,
    name: &str,
    how: Stuck,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Res<()> {
    let project = copy_fixture(env, name, "library")?;
    let file = project.join("lib/sample_bank/money.ex");
    let mut spec = env.spec(name, vec![s(&project), s(&file)], &project);
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let at = match how {
        Stuck::Keep => "keep",
        Stuck::CtrlCAgain(_) | Stuck::DisplaySettle => "settle",
    };
    spec.env
        .push(("IRIDIS_JOURNEY_STALL_END".into(), at.into()));
    let data = spec.data_dir();
    let before = snapshot(&project);
    let older = "# hai line in a snapshot before the end";
    let newest = "# hai typed just before the end";
    let mut found: Vec<String> = Vec::new();
    let x = match how {
        Stuck::DisplaySettle => Some(crate::perf::e2e::Xvfb::start()?),
        _ => None,
    };
    let mut own = spec.clone();
    if let Some(x) = &x {
        own.display = Some(x.display.clone());
    }
    let mut a = App::start(&own, 0)?;
    let r = (|| -> Res<()> {
        super::flows::wait_open(&mut a, &project)?;
        type_unsaved(&mut a, "defmodule SampleBank.Money do", older)?;
        std::thread::sleep(Duration::from_millis(2500));
        type_newest(&mut a, newest)?;
        super::track_descendants(a.pid, &mut a.seen);
        let t0 = Instant::now();
        let (what, want, within) = match how {
            Stuck::CtrlCAgain(gap) => {
                a.signal("INT")?;
                std::thread::sleep(gap);
                a.step("Ctrl+C pressed again");
                a.signal("INT")?;
                (
                    "Ctrl+C, then again",
                    Some(130),
                    gap + Duration::from_millis(1500),
                )
            }
            Stuck::Keep => {
                a.signal("TERM")?;
                ("SIGTERM", Some(143), EXIT_WITHIN)
            }
            Stuck::DisplaySettle => {
                a.step("the X server goes away");
                drop(x);
                ("the display going away", Some(1), EXIT_WITHIN)
            }
        };
        let st = a.wait_exit(MIN)?;
        let took = t0.elapsed();
        notes.push(format!(
            "{what} to exit: {:.2} s ({st})",
            took.as_secs_f64()
        ));
        if took > within {
            found.push(format!(
                "the exit took {:.1} s after {what} (the end stalls 20 s)",
                took.as_secs_f64()
            ));
        }
        if st.code() != want {
            found.push(format!("exit {st}, expected code {want:?}"));
        }
        let log = a.log_text();
        for l in log.lines().filter(|l| {
            l.contains("kept for the next start")
                || l.contains("exiting now")
                || l.contains("stalls at")
        }) {
            notes.push(l.trim().to_owned());
        }
        if !log.contains("exiting now") {
            found.push("the log has no word of the exit".into());
        }
        let d = diff(&before, &snapshot(&project));
        if !d.is_empty() {
            found.push(format!("the project changed: {d:?}"));
        }
        let temps = stray_temps(&data);
        if !temps.is_empty() {
            found.push(format!("temporary files left: {temps:?}"));
        }
        super::check_reaped(&a.seen, Duration::from_secs(15))
    })();
    keep(env, &mut a, steps, "first start");
    r?;
    let mut b = App::start(&spec, 1)?;
    let marks: &[&str] = match how {
        // Stuck before any snapshot of the end: the last tick's is offered, whole.
        Stuck::Keep => &[older],
        _ => &[older, newest],
    };
    let r = offered_back(&mut b, &data, "money.ex", marks, &mut found, notes);
    let r = r.and_then(|()| quit_clean(&mut b, notes));
    keep(env, &mut b, steps, "restart");
    r?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(found.join("; "))
    }
}
