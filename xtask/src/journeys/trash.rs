//! `trash-undo` (hardening batch J; ADRs 1090–1092): Move to Trash and its Undo, as a user
//! does it, on Linux's freedesktop trash in a scratch `XDG_DATA_HOME` (never the user's).
//!
//! 1. `money.ex` open with unsaved text; Reveal Active File in Tree, Show Files; Del. The file is gone
//!    from the disk, the tree and the tabs; it is in `$XDG_DATA_HOME/Trash/files` with its
//!    `.trashinfo`; the tab is kept (dirty); the status bar offers Undo; Files keeps the
//!    keyboard.
//! 2. Ctrl+Z in Files: the file is back with its saved bytes; the tab is back with the
//!    unsaved text, not flagged as changed or deleted on disk; the trash is empty again.
//! 3. Escape to the editor, Ctrl+Z: the editor's own undo takes the typed text back (the
//!    undo history survived the close); no file is touched.
//! 4. Del again, then Ctrl+Z in another file's editor: text undo there, the delete stays;
//!    the palette's Undo Move to Trash brings `money.ex` back.
//! 5. Hardening Q (ADR 1182): unsaved text, Del, the folder made read-only, Ctrl+Z: the
//!    restore fails and the delete stays undoable with its kept tab; the folder writable
//!    again, Ctrl+Z restores it with the text.
//! 6. Hardening Q (ADR 1180), a second start with a 4 s Undo window: unsaved text, Del, the
//!    window ends: the text is kept in `held/` (said so), and Restore Unsaved Changes…
//!    brings it back into a tab (the file deleted on disk); Ctrl+S recreates it.
//! 7. A third start: unsaved text, Del, quit at once (nothing to ask: no tab is unsaved).
//!    A fourth start offers the text; Restore, Ctrl+S.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::Env;
use super::alpha::{drive, type_q};
use super::app::active_text;
use super::flows::{go_to_file, go_to_text, project_copy, s, wait_open};
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);
const UNSAVED: &str = " # unsaved trash-undo";

fn tabs_have(st: &Value, suffix: &str) -> bool {
    st["tabs"].as_array().is_some_and(|t| {
        t.iter()
            .any(|t| t["path"].as_str().is_some_and(|p| p.ends_with(suffix)))
    })
}

fn parked_dirty(st: &Value, suffix: &str) -> bool {
    st["parked"].as_array().is_some_and(|t| {
        t.iter().any(|t| {
            t["path"].as_str().is_some_and(|p| p.ends_with(suffix))
                && t["dirty"] == Value::Bool(true)
        })
    })
}

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |d| d.count())
}

/// The journey (Linux: the freedesktop trash in a scratch data home).
pub fn trash_undo(env: &mut Env, steps: &mut Vec<String>, notes: &mut Vec<String>) -> Res<()> {
    if !cfg!(target_os = "linux") {
        notes.push("skipped: the scratch trash is the freedesktop one (Linux)".into());
        return Ok(());
    }
    let project = project_copy(env, "trash-undo", "library")?;
    let money = project.join("lib/sample_bank/money.ex");
    let saved = std::fs::read_to_string(&money).map_err(|e| e.to_string())?;
    let mut spec = env.spec("trash-undo", vec![s(&project), s(&money)], &project);
    // The spec's own lookup: $XDG_DATA_HOME/Trash, a scratch one (not IRIDIS_TRASH_DIR).
    let xdg = spec.dir.join("xdg-data");
    spec.env.retain(|(k, _)| k != "IRIDIS_TRASH_DIR");
    spec.env.push(("XDG_DATA_HOME".into(), s(&xdg)));
    // Trusted without the dialog, as the other journeys (nothing here runs project code).
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    let trash = xdg.join("Trash");
    // What the user sees, kept in the run's folder (Linux under Xvfb).
    let display = env.display.clone();
    let shots = spec.dir.clone();
    drive(env, &spec, 0, steps, notes, |a, notes| {
        let st = wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        let files = st["tree_files"]
            .as_u64()
            .ok_or("no tree_files in the probe")?;
        // Unsaved text in money.ex.
        go_to_text(a, "defmodule SampleBank.Money do")?;
        a.key("end")?;
        type_q(a, UNSAVED)?;
        a.wait_state("money.ex has unsaved text", MIN, |st| {
            active_text(st).contains(UNSAVED) && st["active"]["dirty"] == Value::Bool(true)
        })?;

        // 1. Del in Files.
        a.palette("Reveal Active File in Tree")?;
        a.palette("Show Files")?;
        a.wait_state("Files has the keyboard", MIN, |st| st["focus"] == "files")?;
        a.step("Del in Files");
        a.key("delete")?;
        let st = a.wait_state("moved to the trash, tab kept", MIN, |st| {
            !tabs_have(st, "money.ex")
                && parked_dirty(st, "money.ex")
                && st["trash_undoable"].as_u64() == Some(1)
                && st["tree_files"].as_u64() == Some(files - 1)
                && st["status"]["notice"]
                    .as_str()
                    .is_some_and(|n| n == "Moved money.ex to the Trash")
                && st["status"]["notice_action"] == "Undo"
        })?;
        a.frames(2)?;
        a.screenshot(display.as_deref(), &shots.join("trash-moved.png"));
        notes.push(format!(
            "after Del: notice {:?} · {:?}, focus {}",
            st["status"]["notice"], st["status"]["notice_action"], st["focus"]
        ));
        if st["focus"] != "files" {
            return Err(format!("the keyboard left Files: {}", st["focus"]));
        }
        if money.exists() {
            return Err("money.ex is still on disk".into());
        }
        let in_trash = trash.join("files/money.ex");
        let info = trash.join("info/money.ex.trashinfo");
        if std::fs::read_to_string(&in_trash).map_err(|e| e.to_string())? != saved {
            return Err("the trash does not hold money.ex's saved bytes".into());
        }
        let info_text = std::fs::read_to_string(&info).map_err(|e| e.to_string())?;
        if !info_text.starts_with("[Trash Info]\nPath=/")
            || !info_text.contains("/lib/sample_bank/money.ex\nDeletionDate=")
        {
            return Err(format!("unexpected .trashinfo: {info_text:?}"));
        }

        // 2. Ctrl+Z in Files.
        a.step("Ctrl/Cmd+Z in Files");
        a.key("secondary-z")?;
        let st = a.wait_state("restored, tab back with the unsaved text", MIN, |st| {
            tabs_have(st, "money.ex")
                && st["parked"].as_array().is_some_and(Vec::is_empty)
                && st["trash_undoable"].as_u64() == Some(0)
                && st["tree_files"].as_u64() == Some(files)
                && st["active"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("money.ex"))
                && active_text(st).contains(UNSAVED)
                && st["active"]["dirty"] == Value::Bool(true)
                && st["status"]["notice"] == "Restored money.ex"
        })?;
        if st["focus"] != "files" {
            return Err(format!(
                "Undo moved the keyboard out of Files: {}",
                st["focus"]
            ));
        }
        a.frames(2)?;
        a.screenshot(display.as_deref(), &shots.join("trash-restored.png"));
        if std::fs::read_to_string(&money).map_err(|e| e.to_string())? != saved {
            return Err("the restored money.ex differs from its saved bytes".into());
        }
        if in_trash.exists() || info.exists() || files_in(&trash.join("files")) != 0 {
            return Err("the trash still holds money.ex after Undo".into());
        }
        // The watcher sees the restore: it must not read as an external change.
        std::thread::sleep(Duration::from_millis(1500));
        a.frames(3)?;
        let st = a.state().ok_or("no probe state")?;
        if st["active"]["deleted_on_disk"] != Value::Bool(false)
            || st["active"]["conflict"] != Value::Bool(false)
            || !active_text(&st).contains(UNSAVED)
        {
            return Err(format!(
                "the restore looked like an external change: deleted {} conflict {} notice {:?}",
                st["active"]["deleted_on_disk"], st["active"]["conflict"], st["status"]["notice"]
            ));
        }

        // 3. Ctrl+Z in the editor is the editor's: the typed text goes, the file stays.
        a.key("escape")?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        a.step("Ctrl/Cmd+Z in the editor");
        a.key("secondary-z")?;
        a.wait_state("the editor's undo took the typed text back", MIN, |st| {
            !active_text(st).contains(UNSAVED) && st["trash_undoable"].as_u64() == Some(0)
        })?;
        if !money.exists() {
            return Err("text undo touched the file".into());
        }

        // 4. Del again; Ctrl+Z in another editor does not undo it; the palette does.
        a.palette("Reveal Active File in Tree")?;
        a.palette("Show Files")?;
        a.wait_state("Files has the keyboard", MIN, |st| st["focus"] == "files")?;
        a.key("delete")?;
        a.wait_state("moved to the trash again", MIN, |st| {
            !tabs_have(st, "money.ex") && st["trash_undoable"].as_u64() == Some(1)
        })?;
        go_to_file(a, "account.ex", "lib/sample_bank/account.ex")?;
        go_to_text(a, "defmodule")?;
        a.key("end")?;
        type_q(a, " # x")?;
        a.wait_state("typed in account.ex", MIN, |st| {
            active_text(st).contains(" # x")
        })?;
        a.key("secondary-z")?;
        a.wait_state("text undo in account.ex", MIN, |st| {
            !active_text(st).contains(" # x") && st["trash_undoable"].as_u64() == Some(1)
        })?;
        if money.exists() {
            return Err("Ctrl+Z in the editor undid the delete".into());
        }
        a.palette("Undo Move to Trash")?;
        a.wait_state("the palette's Undo restored money.ex", MIN, |st| {
            tabs_have(st, "money.ex") && st["trash_undoable"].as_u64() == Some(0)
        })?;
        if std::fs::read_to_string(&money).map_err(|e| e.to_string())? != saved {
            return Err("money.ex differs after the second restore".into());
        }
        notes.push(format!(
            "trash at {} (scratch XDG_DATA_HOME), empty at the end",
            trash.display()
        ));

        // 5. A restore that fails keeps the delete undoable, with its kept tab.
        type_unsaved(a, UNSAVED)?;
        delete_in_files(a)?;
        let folder = money.parent().ok_or("no folder")?.to_path_buf();
        set_writable(&folder, false)?;
        a.step("Ctrl/Cmd+Z in Files with the folder read-only");
        a.key("secondary-z")?;
        let st = a.wait_state("the restore failed", MIN, |st| {
            st["status"]["notice"]
                .as_str()
                .is_some_and(|n| n.starts_with("Could not restore money.ex"))
        });
        set_writable(&folder, true)?;
        let st = st?;
        notes.push(format!(
            "restore into a read-only folder: {:?}",
            st["status"]["notice"]
        ));
        if st["trash_undoable"].as_u64() != Some(1) || !parked_dirty(&st, "money.ex") {
            return Err(format!(
                "a failed restore lost its Undo: undoable {}, parked {}",
                st["trash_undoable"], st["parked"]
            ));
        }
        a.step("Ctrl/Cmd+Z in Files again");
        a.key("secondary-z")?;
        a.wait_state(
            "restored on the second try, with the unsaved text",
            MIN,
            |st| {
                tabs_have(st, "money.ex")
                    && st["trash_undoable"].as_u64() == Some(0)
                    && active_text(st).contains(UNSAVED)
            },
        )?;
        // Leave money.ex clean for the next start.
        a.key("escape")?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        a.key("secondary-z")?;
        a.wait_state("the typed text undone, clean", MIN, |st| {
            !active_text(st).contains(UNSAVED) && st["active"]["dirty"] == Value::Bool(false)
        })?;
        Ok(())
    })?;

    // 6. The Undo window ends: the unsaved text is kept, and Restore Unsaved Changes… has it.
    let held = spec.data_dir().join("recovery/held");
    let mut short = spec.clone();
    short
        .env
        .push(("IRIDIS_JOURNEY_UNDO_WINDOW_SECS".into(), "4".into()));
    drive(env, &short, 1, steps, notes, |a, notes| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        go_to_file(a, "money.ex", "lib/sample_bank/money.ex")?;
        type_unsaved(a, UNSAVED)?;
        delete_in_files(a)?;
        a.step("wait for the 4 s Undo window to end");
        let st = a.wait_state("the Undo window ended", MIN, |st| {
            st["parked"].as_array().is_some_and(Vec::is_empty)
                && st["trash_undoable"].as_u64() == Some(0)
        })?;
        let kept = held_texts(&held);
        notes.push(format!(
            "window ended: notice {:?}, {} held",
            st["status"]["notice"],
            kept.len()
        ));
        if !kept.iter().any(|t| t.contains(UNSAVED)) {
            return Err(format!(
                "the Undo window ended and the unsaved text was dropped (held: {}, notice {:?})",
                kept.len(),
                st["status"]["notice"]
            ));
        }
        a.wait_state("the user is told", MIN, |st| {
            st["status"]["notice"].as_str().is_some_and(|n| {
                n == "Kept the unsaved changes to money.ex: Restore Unsaved Changes… brings them back"
            })
        })?;
        a.palette("Restore Unsaved Changes…")?;
        a.wait_find("id:recovery-restore", MIN)?;
        a.click_id("recovery-restore")?;
        restored_then_saved(a, &money, UNSAVED)?;
        Ok(())
    })?;

    // 7. Quit with a kept tab's unsaved text: nothing to ask, the text is offered next start.
    const QUIT: &str = " # unsaved at quit";
    drive(env, &spec, 2, steps, notes, |a, _| {
        wait_open(a, &project)?;
        a.wait_state("the editor has focus", MIN, |st| st["focus"] == "editor")?;
        go_to_file(a, "money.ex", "lib/sample_bank/money.ex")?;
        type_unsaved(a, QUIT)?;
        delete_in_files(a)?;
        Ok(())
    })?;
    drive(env, &spec, 3, steps, notes, |a, notes| {
        a.step("the next start");
        if a.wait_find("id:recovery-restore", MIN).is_err() {
            return Err(
                "after quitting with a kept tab's unsaved text, the next start offered nothing"
                    .into(),
            );
        }
        a.click_id("recovery-restore")?;
        restored_then_saved(a, &money, QUIT)?;
        notes.push("the kept tab's text came back after the quit".into());
        Ok(())
    })
}

/// Unsaved text at the end of `defmodule SampleBank.Money do`.
fn type_unsaved(a: &mut super::app::App, text: &str) -> Res<()> {
    go_to_text(a, "defmodule SampleBank.Money do")?;
    a.key("end")?;
    type_q(a, text)?;
    let want = text.to_owned();
    a.wait_state("money.ex has unsaved text", MIN, move |st| {
        active_text(st).contains(&want) && st["active"]["dirty"] == Value::Bool(true)
    })?;
    Ok(())
}

/// Del in Files on the active file: its tab is kept, dirty.
fn delete_in_files(a: &mut super::app::App) -> Res<()> {
    a.palette("Reveal Active File in Tree")?;
    a.palette("Show Files")?;
    a.wait_state("Files has the keyboard", MIN, |st| st["focus"] == "files")?;
    a.step("Del in Files");
    a.key("delete")?;
    a.wait_state("moved to the trash, tab kept", MIN, |st| {
        !tabs_have(st, "money.ex") && parked_dirty(st, "money.ex")
    })?;
    Ok(())
}

/// After Restore in the recovery dialog: the tab has `text`, deleted on disk; Ctrl+S writes
/// it back.
fn restored_then_saved(a: &mut super::app::App, money: &Path, text: &str) -> Res<()> {
    let want = text.to_owned();
    a.wait_state("restored into a tab", MIN, move |st| {
        tabs_have(st, "money.ex") && active_text(st).contains(&want)
    })?;
    a.key("secondary-s")?;
    a.wait_state("saved", MIN, |st| {
        st["active"]["dirty"] == Value::Bool(false)
    })?;
    let on_disk = std::fs::read_to_string(money).map_err(|e| e.to_string())?;
    if !on_disk.contains(text) {
        return Err("the restored text was not saved".into());
    }
    Ok(())
}

fn held_texts(held: &Path) -> Vec<String> {
    std::fs::read_dir(held)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".snap"))
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn set_writable(dir: &Path, yes: bool) -> Res<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if yes { 0o755 } else { 0o555 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn set_writable(_: &Path, _: bool) -> Res<()> {
    Ok(())
}
