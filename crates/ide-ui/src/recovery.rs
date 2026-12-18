//! Startup recovery of unsaved text (G7, ADR 0152): snapshots a previous session left behind.
//!
//! `ide-doc` writes a snapshot of every dirty document to `<data>/recovery/` about once a
//! second and deletes it when the document is saved or closed clean, so a snapshot that is
//! still there at startup is text the user never saved (a crash, a kill, a power cut).
//!
//! [`start`] runs on a plain thread from `main()`, before the UI exists, so nothing here
//! touches the UI thread:
//!
//! 1. Every readable snapshot whose text equals its file on disk is deleted: nothing would be
//!    lost (the user saved elsewhere, or undid back to the saved text).
//! 2. The rest move to `<data>/recovery/held/` before this session's store can write a
//!    snapshot under the same name (snapshot names derive from the file's path), so editing
//!    that file again cannot overwrite the text waiting for a decision.
//! 3. Everything in `held/` (including ones the user put off last time) is offered in the
//!    recovery dialog. Restore applies the text to the file's tab as an undoable edit, then
//!    deletes the held snapshot; Discard deletes it; Decide Later leaves it for the next start
//!    or the "Restore Unsaved Changes…" command.
//!
//! Unreadable or corrupt snapshots are logged and left where they are (never deleted).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use ide_doc::{LoadedFile, Recovered, recovery};

/// `<data>/recovery`: where the store writes snapshots.
pub fn dir() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join("recovery"))
}

fn held_dir(dir: &Path) -> PathBuf {
    dir.join("held")
}

/// One recovered file offered to the user.
pub struct Offer {
    /// The snapshot (`path` is always set: untitled buffers are not offered yet).
    pub rec: Recovered,
    /// The file on disk changed after the snapshot's session loaded or saved it.
    pub disk_changed: bool,
    /// The file no longer exists.
    pub missing: bool,
}

/// Triage on a background thread; the receiver yields the offers (possibly none).
pub fn start() -> Option<Receiver<Vec<Offer>>> {
    let dir = dir()?;
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("iridis-recovery".into())
        .spawn(move || {
            let _ = tx.send(triage(&dir));
        })
        .ok()?;
    Some(rx)
}

/// Re-reads the held snapshots (the "Restore Unsaved Changes…" command). Blocking.
pub fn held() -> Vec<Offer> {
    dir().map(|d| offers(&held_dir(&d))).unwrap_or_default()
}

/// Steps 1–3 of the module docs. Blocking.
pub fn triage(dir: &Path) -> Vec<Offer> {
    let held = held_dir(dir);
    let found = match recovery::scan(dir) {
        Ok(found) => found,
        Err(e) => {
            log::warn!("recovery: cannot list {}: {e}", dir.display());
            Vec::new()
        }
    };
    for (file, rec) in found {
        let rec = match rec {
            Ok(rec) => rec,
            Err(e) => {
                log::warn!("recovery: {} left in place: {e}", file.display());
                continue;
            }
        };
        if same_as_disk(&rec) {
            log::info!(
                "recovery: {:?} matches the file on disk; snapshot deleted",
                rec.path
            );
            if let Err(e) = rec.discard() {
                log::warn!("recovery: delete {}: {e}", file.display());
            }
            continue;
        }
        let to = held.join(file.file_name().unwrap_or_default());
        let moved = std::fs::create_dir_all(&held).and_then(|()| {
            if to.exists() {
                // An older held snapshot of the same file: the newer one supersedes it.
                std::fs::remove_file(&to)?;
            }
            std::fs::rename(&file, &to)
        });
        if let Err(e) = moved {
            log::warn!("recovery: cannot hold {}: {e}", file.display());
        }
    }
    offers(&held)
}

fn offers(held: &Path) -> Vec<Offer> {
    let found = match recovery::scan(held) {
        Ok(found) => found,
        Err(e) => {
            log::warn!("recovery: cannot list {}: {e}", held.display());
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for (file, rec) in found {
        let rec = match rec {
            Ok(rec) => rec,
            Err(e) => {
                log::warn!("recovery: {} left in place: {e}", file.display());
                continue;
            }
        };
        let Some(path) = rec.path.clone() else {
            log::warn!(
                "recovery: untitled buffer {} kept (no untitled tabs yet)",
                file.display()
            );
            continue;
        };
        if same_as_disk(&rec) {
            let _ = rec.discard();
            continue;
        }
        let missing = !path.exists();
        let disk_changed = !missing && rec.disk_changed().unwrap_or(true);
        out.push(Offer {
            rec,
            disk_changed,
            missing,
        });
    }
    out.sort_by(|a, b| a.rec.path.cmp(&b.rec.path));
    out
}

/// The snapshot's text is exactly the file's current text.
fn same_as_disk(rec: &Recovered) -> bool {
    let Some(path) = &rec.path else { return false };
    match LoadedFile::read(path) {
        Ok(f) => !f.is_lossy() && f.text() == rec.text,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_doc::DocStore;

    /// A dirty document's snapshot survives a "crash" (the store is leaked, not closed), is
    /// held and offered; a document undone back to its saved text is not offered.
    #[test]
    fn triage_holds_unsaved_and_drops_matching() {
        let tmp = std::env::temp_dir().join(format!("iridis-recovery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rdir = tmp.join("recovery");
        let a = tmp.join("a.ex");
        let b = tmp.join("b.ex");
        std::fs::write(&a, "defmodule A do\nend\n").unwrap();
        std::fs::write(&b, "defmodule B do\nend\n").unwrap();
        {
            let mut store = DocStore::with_recovery(rdir.clone()).unwrap();
            let ida = store.open(&a).unwrap();
            let idb = store.open(&b).unwrap();
            store
                .get_mut(ida)
                .unwrap()
                .insert(0, "# unsaved\n")
                .unwrap();
            store.get_mut(idb).unwrap().insert(0, "x").unwrap();
            assert!(store.snapshot_all(std::time::Duration::from_secs(5)));
            // b's on-disk text catches up with its snapshot (saved by another editor).
            std::fs::write(&b, "xdefmodule B do\nend\n").unwrap();
            std::mem::forget(store);
        }
        let offers = triage(&rdir);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].rec.path.as_deref(), Some(a.as_path()));
        assert_eq!(offers[0].rec.text, "# unsaved\ndefmodule A do\nend\n");
        assert!(!offers[0].disk_changed);
        assert!(offers[0].rec.file.starts_with(rdir.join("held")));
        // Nothing left in the store's own directory: a new snapshot cannot overwrite it.
        assert!(recovery::scan(&rdir).unwrap().is_empty());
        // Decide Later: offered again next time.
        assert_eq!(offers_len(&rdir), 1);
        offers[0].rec.discard().unwrap();
        assert_eq!(offers_len(&rdir), 0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn offers_len(rdir: &Path) -> usize {
        triage(rdir).len()
    }
}
