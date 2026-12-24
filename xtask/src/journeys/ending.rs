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
