//! Tabs of files a refactoring rewrote (C-19; ADR 0544). Like a generator's files
//! (`adopt.rs`), an open tab takes the new text as one editor edit and is clean against
//! it; two things differ:
//!
//! - **Moves.** A module rename moves its file: the tab follows it (same document, its
//!   undo history and cursors kept; the language server sees a close and an open).
//! - **Unsaved buffers.** The refactoring planned on the buffer's text, so its tab may be
//!   dirty: it adopts the written file when the buffer is still the text planned on (Apply
//!   saved it with the change). Undo writes the file's old bytes back and then puts the
//!   unsaved text back into the buffer, so the tab is dirty again, as before the apply.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use ide_doc::LoadedFile;

use super::adopt::{Adopted, changed_span};
use super::{Editors, EditorsEvent};

impl Editors {
    /// The tab at `ix` now shows `to` (its file was moved there).
    pub(super) fn move_tab(&mut self, ix: usize, to: PathBuf, cx: &mut Context<Self>) {
        self.lsp_close_tab(ix);
        let doc = self.tabs[ix].doc;
        if let Some(doc) = self.store.get_mut(doc) {
            doc.set_path(Some(to.clone()));
        }
        let display = self.display_path(&to);
        let tab = &mut self.tabs[ix];
        tab.title = to
            .file_name()
            .map(|n| SharedString::from(n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| tab.title.clone());
        tab.display_path = display;
        tab.path = to;
        tab.deleted = false;
        // A rename pending for the old name is done with (ADR 1282).
        tab.disk_read.moved = None;
        self.lsp_open_tab(ix);
        cx.emit(EditorsEvent::ActiveChanged);
        cx.notify();
    }

    /// A refactoring moved `from` to `to`: its tab, if open, follows. `false`: not open.
    pub fn retarget(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) -> bool {
        match self.tabs.iter().position(|t| t.path == from) {
            Some(ix) => {
                self.move_tab(ix, to.to_path_buf(), cx);
                true
            }
            None => false,
        }
    }

    /// `file` was written by a refactoring planned on `planned` (the tab's text then):
    /// the tab takes it as one edit and is clean against it, even when it had unsaved
    /// edits, provided its text is still `planned` (else it is left alone: `Dirty`).
    pub fn adopt_refactored(
        &mut self,
        path: &Path,
        file: LoadedFile,
        planned: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Adopted {
        let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
            return Adopted::NotOpen;
        };
        if self.tabs[ix].dirty || self.is_dirty_path(path) {
            let same = *self.tabs[ix].state.read(cx).text() == *planned;
            if !same {
                return Adopted::Dirty;
            }
            return self.adopt_then(ix, file, None, window, cx);
        }
        self.adopt_written(path, file, window, cx)
    }

    /// Undo of a refactoring that saved an unsaved buffer: the tab takes `file` (the old
    /// bytes, back on disk), then `text` (its unsaved text before the apply), so it is
    /// dirty again as it was.
    pub fn restore_unsaved(
        &mut self,
        path: &Path,
        file: LoadedFile,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Adopted {
        let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
            return Adopted::NotOpen;
        };
        if self.tabs[ix].read_only || file.is_lossy() {
            return self.adopt_written(path, file, window, cx);
        }
        self.adopt_then(ix, file, Some(text), window, cx)
    }

    /// The tab at `ix` takes `file`'s text as one edit and is clean against it; then,
    /// with `then`, takes that text as a second edit (unsaved).
    fn adopt_then(
        &mut self,
        ix: usize,
        file: LoadedFile,
        then: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Adopted {
        let doc_id = self.tabs[ix].doc;
        let state = self.tabs[ix].state.clone();
        let old = state.read(cx).text().to_string();
        if old != file.text() {
            let (span, repl) = changed_span(&old, file.text());
            let repl = repl.to_owned();
            self.tabs[ix].file_text_edits += 1;
            state.update(cx, |s, cx| {
                let keep = s.selected_range();
                s.set_selected_range(span.clone(), cx);
                s.replace(repl, window, cx);
                if keep.end <= span.start {
                    s.set_selected_range(keep, cx);
                }
            });
        }
        // The edit reaches the document when the editor's events are handled: adopt the
        // file's metadata after that, then the unsaved text.
        cx.defer_in(window, move |this, window, cx| {
            this.adopted_refactored(doc_id, file, cx);
            if let Some(text) = then {
                this.edit_to(doc_id, &text, window, cx);
            }
        });
        Adopted::Edited
    }

    fn adopted_refactored(
        &mut self,
        doc_id: ide_doc::DocId,
        file: LoadedFile,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.doc == doc_id) else {
            return;
        };
        let view = self.tabs[ix].state.read(cx).text().clone();
        let Some(doc) = self.store.get_mut(doc_id) else {
            return;
        };
        match doc.reload_from_view(file, &view) {
            Ok(_) => {
                let tab = &mut self.tabs[ix];
                tab.dirty = false;
                tab.conflict = None;
                tab.deleted = false;
            }
            Err(e) => log::warn!("refactor adopt {:?}: {e}", self.tabs[ix].path),
        }
        self.git_rediff(ix, cx);
        cx.emit(EditorsEvent::DirtyChanged);
        cx.notify();
    }

    /// The document's tab takes `text` as one edit (it becomes unsaved).
    fn edit_to(
        &mut self,
        doc_id: ide_doc::DocId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.doc == doc_id) else {
            return;
        };
        let state = self.tabs[ix].state.clone();
        let old = state.read(cx).text().to_string();
        if old == text {
            return;
        }
        let (span, repl) = changed_span(&old, text);
        let repl = repl.to_owned();
        self.tabs[ix].file_text_edits += 1;
        state.update(cx, |s, cx| {
            s.set_selected_range(span.clone(), cx);
            s.replace(repl, window, cx);
        });
    }
}
