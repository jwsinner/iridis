//! A file the IDE itself rewrote (a generator's apply or undo, C-17; ADR 0517) and that
//! is open in a clean tab: the tab takes the new text as one editor edit, so it is one
//! undo step in that editor as well, and is clean against the new file. The edit is the
//! changed span only (common prefix and suffix kept), so cursors, folds and the
//! highlighter's incremental reparse see a local change, as P-08's bulk edits do.

use std::path::Path;

use gpui_kit::*;
use ide_doc::LoadedFile;

use super::{Editors, EditorsEvent};

/// What became of an open tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adopted {
    /// Not open.
    NotOpen,
    /// The buffer now holds the file's text, as one edit.
    Edited,
    /// Already the file's text.
    Same,
    /// It has unsaved edits: left alone (the disk-change banner offers the choice).
    Dirty,
    /// Read-only or not UTF-8: reloaded instead.
    Reloaded,
}

/// The changed span of `old` (byte range) and its replacement in `new`, on character
/// boundaries.
pub(crate) fn changed_span<'a>(old: &str, new: &'a str) -> (std::ops::Range<usize>, &'a str) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(p) || !new.is_char_boundary(p) {
        p -= 1;
    }
    let max = (a.len() - p).min(b.len() - p);
    let mut s = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max)
        .take_while(|(x, y)| x == y)
        .count();
    while !old.is_char_boundary(a.len() - s) || !new.is_char_boundary(b.len() - s) {
        s -= 1;
    }
    (p..a.len() - s, &new[p..b.len() - s])
}

impl Editors {
    /// `file` (just read from disk) replaces the text of the clean tab open on `path` as
    /// one edit; the tab is clean against it afterwards (see the module docs).
    pub fn adopt_written(
        &mut self,
        path: &Path,
        file: LoadedFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Adopted {
        let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
            return Adopted::NotOpen;
        };
        let doc_id = self.tabs[ix].doc;
        let Some(doc) = self.store.get_mut(doc_id) else {
            return Adopted::NotOpen;
        };
        if doc.refresh_dirty() {
            return Adopted::Dirty;
        }
        if self.tabs[ix].read_only || file.is_lossy() {
            let base = doc.version();
            let read = super::reload::Reread {
                file,
                base,
                plan: super::reload::Plan::Whole,
            };
            self.apply_reload(ix, Ok(read), window, cx);
            return Adopted::Reloaded;
        }
        let old = doc.text_string();
        let state = self.tabs[ix].state.clone();
        if old == file.text() {
            let view = state.read(cx).text().clone();
            if let Some(doc) = self.store.get_mut(doc_id)
                && let Err(e) = doc.reload_from_view(file, &view)
            {
                log::warn!("adopt {}: {e}", path.display());
            }
            return Adopted::Same;
        }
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
        // The editor's change reaches the document when its events are handled, after
        // this update; adopt the file's metadata (clean) once it has.
        let me = cx.entity().downgrade();
        cx.defer(move |cx| {
            me.update(cx, |this, cx| this.adopted(doc_id, file, cx))
                .ok();
        });
        Adopted::Edited
    }

    /// After the edit reached the document: it adopts the file's metadata (clean).
    fn adopted(&mut self, doc_id: ide_doc::DocId, file: LoadedFile, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t.doc == doc_id) else {
            return;
        };
        let view = self.tabs[ix].state.read(cx).text().clone();
        let tab = &mut self.tabs[ix];
        let Some(doc) = self.store.get_mut(doc_id) else {
            return;
        };
        match doc.reload_from_view(file, &view) {
            Ok(_) => {
                tab.dirty = false;
                tab.conflict = None;
                tab.deleted = false;
            }
            Err(e) => log::warn!("adopt {:?}: {e}", tab.path),
        }
        self.git_rediff(ix, cx);
        cx.emit(EditorsEvent::DirtyChanged);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::changed_span;

    #[test]
    fn the_changed_span_is_local() {
        let old = "scope \"/\" do\n  get \"/\", Page, :home\nend\n";
        let new = "scope \"/\" do\n  get \"/\", Page, :home\n  live \"/items\", X\nend\n";
        let (r, t) = changed_span(old, new);
        assert_eq!(&old[..r.start], &new[..r.start]);
        assert_eq!(format!("{}{t}{}", &old[..r.start], &old[r.end..]), new);
        assert!(r.is_empty() && t == "  live \"/items\", X\n");
        // Multi-byte characters stay whole.
        let (r, t) = changed_span("aé", "aè");
        assert_eq!((r, t), (1..3, "è"));
        assert_eq!(changed_span("same", "same"), (4..4, ""));
        assert_eq!(changed_span("", "new"), (0..0, "new"));
        assert_eq!(changed_span("gone", ""), (0..4, ""));
    }
}
