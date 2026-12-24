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
        Ok(())
    })
}
