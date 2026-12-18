//! What to do with open documents when their files change on disk (ED-04, G8; ADR 0143).
//!
//! The watcher says *that* a path changed; the document's disk stamp (ide-doc, ADR 0124:
//! length, modification time, xxh3 of the bytes) says *whether its content did*. The
//! decision table:
//!
//! | Buffer | Disk                         | [`DocAction`]                                 |
//! |--------|------------------------------|-----------------------------------------------|
//! | any    | same stamp                   | `Unchanged`                                   |
//! | any    | new mtime, same bytes        | `AdoptStamp` (e.g. `touch`, checkout of equal bytes) |
//! | clean  | different bytes              | `Reload` (silently, or with a notice)         |
//! | dirty  | different bytes              | `Conflict`: compare / reload / keep mine      |
//! | any    | renamed (watcher paired it)  | `Moved { to }`: the document follows the file |
//! | any    | gone                         | `Deleted { dirty }`: mark the tab, keep the text |
//! | any    | a save of ours is in flight  | `Deferred`: decide again after `finish_save`  |
//!
//! A dirty buffer is never overwritten without the user choosing "reload" (ED-04).

use std::io;
use std::path::{Path, PathBuf};

use ide_doc::{DiskStamp, DiskState, DocId, DocStore, Document, LoadedFile};

use crate::watch::{FsBatch, FsChange};

/// The decision for one open document after its file changed on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocAction {
    /// Nothing to do.
    Unchanged,
    /// The bytes are the same; record the new stamp ([`Document::set_disk_stamp`]).
    AdoptStamp(DiskStamp),
    /// The buffer is clean and the file changed: reload it (no question asked).
    Reload(DiskStamp),
    /// The buffer has unsaved changes and the file changed: offer compare / reload / keep
    /// mine. Nothing is changed until the user chooses ([`resolve`]).
    Conflict(DiskStamp),
    /// The file was renamed on disk; the document should follow it
    /// ([`Document::set_path`]).
    Moved {
        /// The new path.
        to: PathBuf,
    },
    /// The file no longer exists. The text stays; saving recreates the file (ide-doc
    /// reports the missing file as a conflict, the UI confirms and forces the save).
    Deleted {
        /// Whether the buffer has unsaved changes.
        dirty: bool,
    },
    /// A save of this document is running; decide again once it finished.
    Deferred,
}

/// Decides for one document by comparing its disk stamp with the file (a `stat`, and a
/// read plus hash only when length or mtime differ). Untitled documents are `Unchanged`.
pub fn decide(doc: &Document) -> io::Result<DocAction> {
    Ok(match doc.check_disk()? {
        None | Some(DiskState::Unchanged) => DocAction::Unchanged,
        Some(DiskState::Touched(s)) => DocAction::AdoptStamp(s),
        Some(DiskState::Modified(s)) if doc.is_dirty() => DocAction::Conflict(s),
        Some(DiskState::Modified(s)) => DocAction::Reload(s),
        Some(DiskState::Deleted) => DocAction::Deleted {
            dirty: doc.is_dirty(),
        },
    })
}

/// Decisions for every open document the batch touches (a change of its path, or a
/// rescanned subtree containing it). `saving(id)` reports documents with a save in flight.
/// Documents whose action is `Unchanged` are left out. I/O errors (e.g. permission denied
/// while reading the new content) leave the document out too; the next batch retries.
pub fn decide_batch(
    store: &DocStore,
    batch: &FsBatch,
    saving: impl Fn(DocId) -> bool,
) -> Vec<(DocId, DocAction)> {
    let mut out = Vec::new();
    for doc in store.iter() {
        let Some(path) = doc.path() else { continue };
        if !batch.touches(path) {
            continue;
        }
        if saving(doc.id()) {
            out.push((doc.id(), DocAction::Deferred));
            continue;
        }
        let moved = batch.changes.iter().find_map(|c| match c {
            FsChange::Renamed { from, to } if from == path => Some(to.clone()),
            _ => None,
        });
        let action = match (moved, decide(doc)) {
            (Some(to), Ok(DocAction::Deleted { .. })) => DocAction::Moved { to },
            (_, Ok(a)) => a,
            (_, Err(_)) => continue,
        };
        if action != DocAction::Unchanged {
            out.push((doc.id(), action));
        }
    }
    out
}

/// The user's answer to a [`DocAction::Conflict`] ("compare" is a view over
/// [`read_disk_text`] and the buffer; it ends in one of these).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Replace the buffer with the file (one undoable change).
    Reload,
    /// Keep the buffer; the next save overwrites the file with it.
    KeepMine,
}

/// Applies a choice to a document without an attached view (headless; the GUI reloads
/// through the editor and `Document::reload_from_view` instead, see the crate README).
pub fn resolve(doc: &mut Document, choice: Choice, disk: DiskStamp) -> io::Result<()> {
    match choice {
        Choice::KeepMine => {
            doc.set_disk_stamp(Some(disk));
            Ok(())
        }
        Choice::Reload => {
            let path = doc
                .path()
                .map(Path::to_path_buf)
                .ok_or_else(|| io::Error::other("untitled document"))?;
            let file = LoadedFile::read(path)?;
            doc.reload(file)
                .map(|_| ())
                .map_err(|e| io::Error::other(e.to_string()))
        }
    }
}

/// The file's current content, for the compare view.
pub fn read_disk_text(path: &Path) -> io::Result<LoadedFile> {
    LoadedFile::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;
    use std::time::{Duration, SystemTime};

    fn bump_mtime(p: &Path) {
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
    }

    #[test]
    fn decision_table() {
        let d = TempDir::new();
        let p = d.path().join("a.ex");
        fs::write(&p, "one\n").unwrap();
        let mut store = DocStore::new();
        let id = store.open(&p).unwrap();
        assert_eq!(
            decide(store.get(id).unwrap()).unwrap(),
            DocAction::Unchanged
        );
        // Touched: same bytes, new mtime.
        bump_mtime(&p);
        let DocAction::AdoptStamp(s) = decide(store.get(id).unwrap()).unwrap() else {
            panic!()
        };
        store.get_mut(id).unwrap().set_disk_stamp(Some(s));
        assert_eq!(
            decide(store.get(id).unwrap()).unwrap(),
            DocAction::Unchanged
        );
        // Clean + modified → reload.
        fs::write(&p, "two\n").unwrap();
        let DocAction::Reload(s) = decide(store.get(id).unwrap()).unwrap() else {
            panic!()
        };
        resolve(store.get_mut(id).unwrap(), Choice::Reload, s).unwrap();
        assert_eq!(store.get(id).unwrap().text_string(), "two\n");
        assert!(!store.get(id).unwrap().is_dirty());
        // Dirty + modified → conflict; nothing changes until resolved.
        store.get_mut(id).unwrap().insert(0, "mine ").unwrap();
        fs::write(&p, "three\n").unwrap();
        let DocAction::Conflict(s) = decide(store.get(id).unwrap()).unwrap() else {
            panic!()
        };
        assert_eq!(store.get(id).unwrap().text_string(), "mine two\n");
        // Keep mine: the next save overwrites the file.
        resolve(store.get_mut(id).unwrap(), Choice::KeepMine, s).unwrap();
        store.save(id).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "mine two\n");
        // Dirty + modified, reload chosen: the disk text wins, undo can bring mine back.
        store.get_mut(id).unwrap().insert(0, "x").unwrap();
        fs::write(&p, "four\n").unwrap();
        let DocAction::Conflict(s) = decide(store.get(id).unwrap()).unwrap() else {
            panic!()
        };
        resolve(store.get_mut(id).unwrap(), Choice::Reload, s).unwrap();
        assert_eq!(store.get(id).unwrap().text_string(), "four\n");
        store.get_mut(id).unwrap().undo().unwrap();
        assert_eq!(store.get(id).unwrap().text_string(), "xmine two\n");
        // Deleted.
        fs::remove_file(&p).unwrap();
        assert_eq!(
            decide(store.get(id).unwrap()).unwrap(),
            DocAction::Deleted { dirty: true }
        );
    }

    #[test]
    fn batch_decisions_and_moves() {
        let d = TempDir::new();
        let a = d.path().join("a.ex");
        let b = d.path().join("b.ex");
        let c = d.path().join("sub").join("c.ex");
        fs::create_dir_all(c.parent().unwrap()).unwrap();
        for p in [&a, &b, &c] {
            fs::write(p, "x").unwrap();
        }
        let mut store = DocStore::new();
        let ia = store.open(&a).unwrap();
        let ib = store.open(&b).unwrap();
        let ic = store.open(&c).unwrap();
        let moved = d.path().join("moved.ex");
        fs::rename(&a, &moved).unwrap();
        fs::write(&b, "changed").unwrap();
        fs::write(&c, "changed too").unwrap();
        let batch = FsBatch {
            changes: vec![
                FsChange::Renamed {
                    from: a.clone(),
                    to: moved.clone(),
                },
                FsChange::Modified(b.clone()),
            ],
            rescan: vec![d.path().join("sub")],
        };
        let mut got = decide_batch(&store, &batch, |id| id == ib);
        got.sort_by_key(|(id, _)| id.index());
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], (ia, DocAction::Moved { to: moved.clone() }));
        assert_eq!(got[1], (ib, DocAction::Deferred));
        assert!(matches!(got[2], (id, DocAction::Reload(_)) if id == ic));
        // After following the move, the document is unchanged.
        store.get_mut(ia).unwrap().set_path(Some(moved));
        assert_eq!(
            decide(store.get(ia).unwrap()).unwrap(),
            DocAction::Unchanged
        );
    }
}
