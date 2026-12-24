//! Tabs closed by a delete to the trash, kept for its Undo (ADR 1092).
//!
//! Deleting a file closes its tab; deleting a folder closes the tabs of the files under
//! it. The document stays in the store (its text, unsaved changes and recovery snapshot)
//! and the tab keeps its editor (the undo history, cursors, folds), out of every group
//! and closed in the language server. Undo puts the tab back in the focused group, as it
//! was. When the window for Undo passes, or Iridis quits, the document closes; unsaved text
//! is never dropped with it: it is kept as a recovery snapshot of its own in `held/`, which
//! **Restore Unsaved Changes…** and the next start offer (ADR 1180).

use std::path::{Path, PathBuf};

use gpui_kit::*;

use super::{Editors, EditorsEvent, Tab, syntax};

/// A parked tab's handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParkId(u64);

/// The parked tabs.
#[derive(Default)]
pub(super) struct Parked {
    next: u64,
    tabs: Vec<Entry>,
}

struct Entry {
    id: ParkId,
    tab: Tab,
    /// It was the active tab when it was closed (Undo makes it active again).
    was_active: bool,
}

impl Parked {
    /// The documents of every parked tab (closed with the store at shutdown).
    pub(super) fn docs(&self) -> impl Iterator<Item = ide_doc::DocId> + '_ {
        self.tabs.iter().map(|e| e.tab.doc)
    }
}

/// Closes a parked document for good, keeping its unsaved text (ADR 1180): a dirty one is
/// written to a snapshot of its own in the recovery folder's `held/`, offered by Restore
/// Unsaved Changes… and at the next start. Returns whether text was kept.
pub(super) fn close_keeping(store: &mut ide_doc::DocStore, doc: ide_doc::DocId) -> bool {
    let dirty = store.get_mut(doc).is_some_and(|d| d.refresh_dirty());
    // Without a snapshot writer (recovery off: no data folder, or its claim failed) nothing
    // would be written: the caller must not say the text was kept.
    let to = crate::recovery::kept_path().filter(|_| store.recovery_dir().is_some());
    match to {
        Some(to) if dirty => {
            store.close_keeping(doc, to);
            true
        }
        _ => {
            if dirty {
                log::warn!("no recovery folder: unsaved text of a kept tab is not kept");
            }
            store.close(doc);
            false
        }
    }
}

impl Editors {
    /// Closes the tab of `path` and the tabs of every file under it, keeping their
    /// documents and editors for [`unpark`](Self::unpark). Nothing is asked: unsaved
    /// changes are kept, not lost.
    pub fn park_under(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<ParkId> {
        let active = self.active().map(|t| t.path.clone());
        let mut ids = Vec::new();
        while let Some(ix) = self.tabs.iter().position(|t| t.path.starts_with(path)) {
            self.lsp_close_tab(ix);
            let doc = self.tabs[ix].doc;
            self.drop_entries_of(doc);
            let mut tab = self.tabs.remove(ix);
            if let Some(d) = self.store.get_mut(tab.doc) {
                tab.dirty = d.refresh_dirty();
            }
            // Its other views were in the groups just left; the banner's question is moot.
            tab.mirrors.clear();
            tab.conflict = None;
            let id = ParkId(self.parked.next);
            self.parked.next += 1;
            let was_active = active.as_deref() == Some(tab.path.as_path());
            self.parked.tabs.push(Entry {
                id,
                tab,
                was_active,
            });
            ids.push(id);
        }
        if ids.is_empty() {
            return ids;
        }
        self.active = self.focused_doc_ix();
        if self.active.is_some() {
            self.show_focused(window, cx);
        } else {
            syntax::set_focused(None);
            self.observe_active = None;
            self.update_cursor_facts(cx);
            cx.emit(EditorsEvent::ActiveChanged);
        }
        cx.emit(EditorsEvent::DirtyChanged);
        cx.emit(EditorsEvent::SessionChanged);
        cx.notify();
        ids
    }

    /// Reopens those of the parked tabs that are under `from`, with their text, unsaved
    /// changes and undo history. Each follows the item to `to` (a restore beside the original); `gone`
    /// marks the file deleted on disk (the trash was emptied: saving recreates it). A tab
    /// whose path is open again is left parked. Returns how many reopened.
    pub fn unpark(
        &mut self,
        ids: &[ParkId],
        from: &Path,
        to: &Path,
        gone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let mut active = None;
        let mut n = 0;
        for id in ids {
            let Some(pos) = self.parked.tabs.iter().position(|e| e.id == *id) else {
                continue;
            };
            if !self.parked.tabs[pos].tab.path.starts_with(from) {
                continue;
            }
            let target = moved_path(&self.parked.tabs[pos].tab.path, from, to);
            if self.tabs.iter().any(|t| t.path == target) {
                continue;
            }
            let Entry {
                mut tab,
                was_active,
                ..
            } = self.parked.tabs.remove(pos);
            tab.deleted = gone;
            let moved = tab.path != target;
            let ix = self.tabs.len();
            self.tabs.push(tab);
            self.place_new_tab(ix, true, cx);
            if moved {
                self.move_tab(ix, target, cx);
            } else {
                self.lsp_open_tab(ix);
            }
            self.tabs[ix].deleted = gone;
            if was_active || active.is_none() {
                active = Some(ix);
            }
            n += 1;
        }
        if let Some(ix) = active {
            self.activate(ix, window, cx);
        }
        if n > 0 {
            cx.emit(EditorsEvent::DirtyChanged);
            cx.emit(EditorsEvent::SessionChanged);
            cx.notify();
        }
        n
    }

    /// The Undo window passed: closes the parked documents for good. Unsaved text is kept
    /// (ADR 1180) and the user is told where.
    pub fn discard_parked(&mut self, ids: &[ParkId], cx: &mut Context<Self>) {
        let mut kept = Vec::new();
        let mut held_open = Vec::new();
        let can_keep = self.can_keep();
        for id in ids {
            let Some(pos) = self.parked.tabs.iter().position(|e| e.id == *id) else {
                continue;
            };
            // Recovery is off, so closing would drop the text: the document stays (out of
            // sight) until quit, whose prompt counts it and says it would be lost.
            let e = &mut self.parked.tabs[pos];
            if let Some(d) = self.store.get_mut(e.tab.doc) {
                e.tab.dirty = d.refresh_dirty();
            }
            if e.tab.dirty && !can_keep {
                held_open.push(e.tab.title.clone());
                continue;
            }
            let e = self.parked.tabs.remove(pos);
            if e.tab.dirty {
                cx.emit(EditorsEvent::EditsDiscarded(e.tab.path.clone()));
            }
            if close_keeping(&mut self.store, e.tab.doc) {
                log::info!(
                    "kept the unsaved text of {} (its Undo ended)",
                    e.tab.path.display()
                );
                kept.push(e.tab.title.clone());
            }
        }
        if !kept.is_empty() {
            let what = match kept.as_slice() {
                [one] => format!("the unsaved changes to {one}"),
                more => format!("the unsaved changes to {} files", more.len()),
            };
            cx.emit(EditorsEvent::Notice(
                format!("Kept {what}: Restore Unsaved Changes… brings them back").into(),
            ));
        }
        if !held_open.is_empty() {
            let what = match held_open.as_slice() {
                [one] => format!("The unsaved changes to {one} are"),
                more => format!("The unsaved changes to {} files are", more.len()),
            };
            log::warn!(
                "recovery off: {} kept tab(s) stay open until quit",
                held_open.len()
            );
            cx.emit(EditorsEvent::Notice(
                format!("{what} kept until Iridis quits: recovery snapshots are off").into(),
            ));
        }
    }

    /// Whether a kept tab's unsaved text can be kept when it closes: the store has its
    /// snapshot writer and there is a recovery folder (ADR 1180).
    pub fn can_keep(&self) -> bool {
        self.store.recovery_dir().is_some() && crate::recovery::kept_path().is_some()
    }

    /// Parked tabs with unsaved changes (re-checked against their saved text): counted by
    /// the quit prompt (ADR 1180).
    pub fn parked_dirty(&mut self) -> Vec<SharedString> {
        let mut out = Vec::new();
        for e in &mut self.parked.tabs {
            if let Some(d) = self.store.get_mut(e.tab.doc) {
                e.tab.dirty = d.refresh_dirty();
            }
            if e.tab.dirty {
                out.push(e.tab.title.clone());
            }
        }
        out
    }

    /// Whether parked tab `id` is of a file at or under `path`.
    pub fn parked_under(&self, id: ParkId, path: &Path) -> bool {
        self.parked
            .tabs
            .iter()
            .any(|e| e.id == id && e.tab.path.starts_with(path))
    }

    /// Which of `ids` are still parked (an Undo that could not reopen them all).
    pub fn still_parked(&self, ids: &[ParkId]) -> Vec<ParkId> {
        ids.iter()
            .copied()
            .filter(|id| self.parked.tabs.iter().any(|e| e.id == *id))
            .collect()
    }

    /// The active tab's disk flags (deleted on disk, changed-on-disk banner), for the
    /// journey probe: a restore must not look like an external change.
    pub fn active_disk_flags(&self) -> Option<(bool, bool)> {
        let t = self.active()?;
        Some((t.deleted, t.conflict.is_some()))
    }

    /// Parked tabs (path, unsaved changes), for the journey probe and tests.
    pub fn parked_tabs(&self) -> Vec<(PathBuf, bool)> {
        self.parked
            .tabs
            .iter()
            .map(|e| (e.tab.path.clone(), e.tab.dirty))
            .collect()
    }
}

/// `path` with its `from` prefix replaced by `to`.
fn moved_path(path: &Path, from: &Path, to: &Path) -> PathBuf {
    match path.strip_prefix(from) {
        Ok(rest) if rest.as_os_str().is_empty() => to.to_path_buf(),
        Ok(rest) => to.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::{close_keeping, moved_path};
    use std::path::Path;

    /// Without a snapshot writer nothing is written, so `close_keeping` must not report the
    /// text kept (the caller would say "Kept…", and quit would ask nothing).
    #[test]
    fn without_recovery_unsaved_text_is_not_reported_kept() {
        let dir = std::env::temp_dir().join(format!("iridis-parked-norec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.ex");
        std::fs::write(&file, "defmodule A do\nend\n").unwrap();
        let mut store = ide_doc::DocStore::new();
        let id = store.open(&file).unwrap();
        store.get_mut(id).unwrap().insert(0, "# unsaved\n").unwrap();
        assert!(
            !close_keeping(&mut store, id),
            "reported kept with recovery off"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tabs_follow_a_restore_beside() {
        let (from, to) = (Path::new("/p/lib"), Path::new("/p/lib (restored)"));
        assert_eq!(moved_path(Path::new("/p/lib"), from, to), to);
        assert_eq!(
            moved_path(Path::new("/p/lib/a/b.ex"), from, to),
            Path::new("/p/lib (restored)/a/b.ex")
        );
        assert_eq!(
            moved_path(Path::new("/p/other.ex"), from, to),
            Path::new("/p/other.ex")
        );
        // `starts_with` is by component: lib2 is not under lib.
        assert_eq!(
            moved_path(Path::new("/p/lib2/x.ex"), from, to),
            Path::new("/p/lib2/x.ex")
        );
    }
}
