//! Tabs closed by a delete to the trash, kept for its Undo (ADR 1092).
//!
//! Deleting a file closes its tab; deleting a folder closes the tabs of the files under
//! it. The document stays in the store (its text, unsaved changes and recovery snapshot)
//! and the tab keeps its editor (the undo history, cursors, folds), out of every group
//! and closed in the language server. Undo puts the tab back in the focused group, as it
//! was; when the window for Undo passes, the workspace discards it, which closes the
//! document as closing the tab would have.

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

    /// The Undo window passed: closes the parked documents for good (their recovery
    /// snapshots go, as closing a tab without saving does).
    pub fn discard_parked(&mut self, ids: &[ParkId], cx: &mut Context<Self>) {
        for id in ids {
            let Some(pos) = self.parked.tabs.iter().position(|e| e.id == *id) else {
                continue;
            };
            let e = self.parked.tabs.remove(pos);
            if e.tab.dirty {
                cx.emit(EditorsEvent::EditsDiscarded(e.tab.path.clone()));
            }
            self.store.close(e.tab.doc);
        }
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
    use super::moved_path;
    use std::path::Path;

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
