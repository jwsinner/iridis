//! Git change markers of open tabs (C-09 steps 7–9; ADR 0322): added, modified and
//! deleted-lines bars in the gutter strip before the line numbers, the same marks on the
//! scrollbar's left lane, and "next/previous change".
//!
//! Each tab compares its buffer with the file's index version (`ide_git::LineMarkers`).
//! The first diff, and any full re-diff, runs off the UI thread on a rope clone and is
//! installed only if the document did not change meanwhile (otherwise it runs again on the
//! newer text). Every edit then updates the markers on the UI thread (≈1 µs, no
//! allocation once warm). The editor's decoration collections track edits themselves, so
//! the hunks are pushed to them only when they actually changed: O(hunks) then, nothing
//! per frame.

use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    GutterDecoration, GutterDecorationCollection, OverviewRulerDecoration,
    OverviewRulerDecorationCollection, OverviewRulerLane, Position,
};
use gpui_kit::*;
use ide_doc::{DocId, Rope};
use ide_git::{BaseLines, ByteChange, Hunk, LineMarkers, MarkerKind, ObjectId};

use super::{Editors, EditorsEvent};

/// One tab's markers.
pub(super) struct GitMarks {
    /// Its base blob (a re-read with the same ID changes nothing).
    base_id: ObjectId,
    markers: Option<LineMarkers>,
    gutter: GutterDecorationCollection,
    ruler: OverviewRulerDecorationCollection,
    /// The hunks last pushed to the editor.
    shown: Vec<Hunk>,
    /// A background diff in flight (dropping it cancels the install).
    computing: Option<Task<()>>,
}

fn line_start(rope: &Rope, row: u32) -> usize {
    let lt = ide_doc::ropey::LineType::LF;
    if (row as usize) < rope.len_lines(lt) {
        rope.line_to_byte_idx(row as usize, lt)
    } else {
        rope.len()
    }
}

impl Editors {
    /// The index version of the open file at `path` was read (`None`: untracked,
    /// conflicted, binary or no repository: no markers). Diffs it against the buffer off the
    /// UI thread.
    pub fn set_git_base(
        &mut self,
        path: &Path,
        base: Option<ide_git::Base>,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
            return;
        };
        let Some(base) = base else {
            if let Some(g) = self.tabs[ix].git.take() {
                g.gutter.dispose(cx);
                g.ruler.dispose(cx);
            }
            return;
        };
        if self.tabs[ix]
            .git
            .as_ref()
            .is_some_and(|g| g.base_id == base.id && g.markers.is_some())
        {
            return;
        }
        let tab = &mut self.tabs[ix];
        let g = tab.git.get_or_insert_with(|| GitMarks {
            base_id: base.id,
            markers: None,
            gutter: tab.state.update(cx, |s, cx| {
                s.create_gutter_decorations_collection(Vec::new(), cx)
            }),
            ruler: tab.state.update(cx, |s, cx| {
                s.create_overview_ruler_decorations_collection(Vec::new(), cx)
            }),
            shown: Vec::new(),
            computing: None,
        });
        g.base_id = base.id;
        let doc = tab.doc;
        self.git_diff_in_background(doc, base.lines, cx);
    }

    /// Diffs `doc`'s current text against `base` on the background executor, then installs.
    fn git_diff_in_background(&mut self, doc: DocId, base: Arc<BaseLines>, cx: &mut Context<Self>) {
        let Some(d) = self.store.get(doc) else { return };
        let (rope, version) = (d.rope().clone(), d.version().get());
        let Some(tab) = self.tabs.iter_mut().find(|t| t.doc == doc) else {
            return;
        };
        let Some(g) = tab.git.as_mut() else { return };
        g.computing = Some(cx.spawn(async move |this, cx| {
            let b = base.clone();
            let markers = cx
                .background_executor()
                .spawn(async move { LineMarkers::new(b, &rope) })
                .await;
            this.update(cx, |this, cx| {
                this.install_git(doc, version, base, markers, cx)
            })
            .ok();
        }));
    }

    fn install_git(
        &mut self,
        doc: DocId,
        version: u64,
        base: Arc<BaseLines>,
        markers: LineMarkers,
        cx: &mut Context<Self>,
    ) {
        let current = self.store.get(doc).map(|d| d.version().get());
        if current != Some(version) {
            // Edited while diffing: diff the newer text.
            self.git_diff_in_background(doc, base, cx);
            return;
        }
        let Some(ix) = self.tabs.iter().position(|t| t.doc == doc) else {
            return;
        };
        if let Some(g) = self.tabs[ix].git.as_mut() {
            g.computing = None;
            g.markers = Some(markers);
        }
        self.push_git(ix, cx);
    }

    /// Every edit of tab `ix` (after the store synced): update the markers on the UI
    /// thread; a window too different for the bounded diff is re-diffed in the background.
    pub(super) fn git_follow_edits(
        &mut self,
        ix: usize,
        edits: &[(
            gpui_kit::component::input::InputEdit,
            gpui_kit::component::input::Rope,
        )],
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.tabs[ix];
        let Some(g) = tab.git.as_mut() else { return };
        let Some(d) = self.store.get(tab.doc) else {
            return;
        };
        let rope = d.rope();
        let Some(m) = g.markers.as_mut() else {
            // The first diff is still running; it re-runs if the version moved.
            return;
        };
        let mut old_len = rope.len() as isize;
        for (e, _) in edits {
            old_len -= e.new_end_byte as isize - e.old_end_byte as isize;
        }
        let change = ByteChange::from_edits(
            old_len.max(0) as usize,
            edits
                .iter()
                .map(|(e, _)| (e.start_byte, e.old_end_byte, e.new_end_byte - e.start_byte)),
        );
        m.update(rope, change);
        if m.needs_recompute() {
            let base = m.base().clone();
            let doc = tab.doc;
            self.git_diff_in_background(doc, base, cx);
        }
        self.push_git(ix, cx);
    }

    /// The text of tab `ix` was replaced (reload): diff it again.
    pub(super) fn git_rediff(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &self.tabs[ix];
        let Some(base) = tab
            .git
            .as_ref()
            .and_then(|g| g.markers.as_ref())
            .map(|m| m.base().clone())
        else {
            return;
        };
        let doc = tab.doc;
        self.git_diff_in_background(doc, base, cx);
    }

    /// Gives document `ix`'s new view its git change bars (B-08): the next push repeats
    /// the owner's bars to every view.
    pub(super) fn git_mirror_bars(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(g) = self.tabs[ix].git.as_mut() {
            g.shown.clear();
        }
        self.push_git(ix, cx);
    }

    /// Pushes tab `ix`'s hunks to its editor if they changed since the last push.
    fn push_git(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[ix];
        let Some(g) = tab.git.as_mut() else { return };
        let Some(m) = g.markers.as_ref() else { return };
        if g.shown.as_slice() == m.hunks() {
            return;
        }
        g.shown.clear();
        g.shown.extend_from_slice(m.hunks());
        let Some(d) = self.store.get(tab.doc) else {
            return;
        };
        let rope = d.rope();
        let t = cx.theme();
        let (added, modified, deleted) = (t.success, t.blue, t.danger);
        let mut bars = Vec::with_capacity(g.shown.len());
        let mut ruler = Vec::with_capacity(g.shown.len());
        for h in &g.shown {
            let start = line_start(rope, h.row_start);
            let (range, color) = match h.kind() {
                MarkerKind::Deleted => (start..start, deleted),
                k => {
                    let mut end = line_start(rope, h.row_end);
                    if end <= start {
                        end = (start + 1).min(rope.len());
                    }
                    let color = if k == MarkerKind::Added {
                        added
                    } else {
                        modified
                    };
                    (start..end, color)
                }
            };
            bars.push(GutterDecoration::new(range.clone()).with_color(color));
            ruler.push(
                OverviewRulerDecoration::new(range)
                    .with_lane(OverviewRulerLane::Left)
                    .with_color(color),
            );
        }
        // The file's other views show the same bars (B-08), so the gutters line up.
        for m in &mut tab.mirrors {
            m.set_git_bars(bars.clone(), cx);
        }
        g.gutter.set(bars, cx);
        g.ruler.set(ruler, cx);
    }

    /// Paths of the open tabs (to read their bases).
    pub fn tab_paths(&self) -> Vec<std::path::PathBuf> {
        self.tabs.iter().map(|t| t.path.clone()).collect()
    }

    /// The open file at `path` has unsaved edits.
    pub fn tab_dirty(&self, path: &Path) -> bool {
        self.tabs.iter().any(|t| t.path == path && t.dirty)
    }

    /// An open file with unsaved edits at `path` or under it (a folder): what a Discard
    /// of `path` would close (ADR 1180).
    pub fn dirty_tab_under(&self, path: &Path) -> Option<&Path> {
        self.tabs
            .iter()
            .find(|t| t.dirty && is_under(&t.path, path))
            .map(|t| t.path.as_path())
    }

    /// The active tab's selected lines, one-based and inclusive (the cursor's line twice
    /// without a selection; a selection ending at a line's start leaves that line out).
    pub fn selected_rows(&self, cx: &App) -> Option<(u32, u32)> {
        let tab = self.active()?;
        let s = tab.state.read(cx);
        let rope = s.text();
        let sel = s.selected_range();
        let lt = ide_doc::ropey::LineType::LF;
        let first = rope.byte_to_line_idx(sel.start.min(rope.len()), lt);
        let mut last = rope.byte_to_line_idx(sel.end.min(rope.len()), lt);
        if sel.end > sel.start && last > first && rope.line_to_byte_idx(last, lt) == sel.end {
            last -= 1;
        }
        Some((first as u32 + 1, last as u32 + 1))
    }

    /// Replaces `range` of the open file at `path` with `text` as one edit (one undo step),
    /// if its text is still `expected`. Discard Hunk in the editor (C-09b).
    pub fn replace_in(
        &mut self,
        path: &Path,
        expected: &Rope,
        range: std::ops::Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return false;
        };
        if tab.read_only || self.store.get(tab.doc).is_none_or(|d| d.rope() != expected) {
            return false;
        }
        let state = tab.state.clone();
        let caret = range.start;
        state.update(cx, |s, cx| {
            s.set_selected_range(range, cx);
            s.replace(text.to_owned(), window, cx);
            s.set_selected_range(caret..caret, cx);
        });
        true
    }

    /// "Next Change" / "Previous Change" in the active tab (wrapping around). Returns
    /// whether there was one.
    pub fn goto_change(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.active() else {
            return false;
        };
        let Some(m) = tab.git.as_ref().and_then(|g| g.markers.as_ref()) else {
            return false;
        };
        let hunks = m.hunks();
        if hunks.is_empty() {
            return false;
        }
        let row = tab.state.read(cx).cursor_position().line;
        let h = if next {
            m.next_hunk(row).or(hunks.first())
        } else {
            m.prev_hunk(row).or(hunks.last())
        };
        let Some(h) = h.copied() else { return false };
        let line = h.row_start.min(m.rows().saturating_sub(1));
        let state = tab.state.clone();
        state.update(cx, |s, cx| {
            s.set_cursor_position(Position { line, character: 0 }, window, cx)
        });
        true
    }

    /// A press on the change strip of the active editor's gutter at `row`: open the diff
    /// there (the hunk under it, or a deletion just above).
    pub(super) fn git_strip_press(&mut self, row: usize, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.active() else {
            return false;
        };
        let Some(m) = tab.git.as_ref().and_then(|g| g.markers.as_ref()) else {
            return false;
        };
        let Some(h) = m.hunk_at(row as u32).copied() else {
            return false;
        };
        cx.emit(EditorsEvent::GitHunk(tab.path.clone(), h.row_start + 1));
        true
    }
}

/// `path` is `top` or inside it (by component: `lib2/x` is not under `lib`).
fn is_under(path: &Path, top: &Path) -> bool {
    path.starts_with(top)
}

#[cfg(test)]
mod under_tests {
    use super::is_under;
    use std::path::Path;

    /// Hardening Q (finding 1): the Discard guard covers the files under a discarded
    /// untracked folder. On main it compared whole paths only, so a dirty `new/a.ex` did not
    /// stop the Discard of `new/`.
    #[test]
    fn files_under_a_discarded_folder_count() {
        assert!(is_under(Path::new("/p/new/a.ex"), Path::new("/p/new")));
        assert!(is_under(
            Path::new("/p/new/deep/b.ex"),
            Path::new("/p/new/")
        ));
        assert!(is_under(Path::new("/p/a.ex"), Path::new("/p/a.ex")));
        assert!(!is_under(Path::new("/p/new2/a.ex"), Path::new("/p/new")));
        assert!(!is_under(Path::new("/p/a.ex"), Path::new("/p/new")));
    }
}
