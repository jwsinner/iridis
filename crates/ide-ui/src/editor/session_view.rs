//! Per-tab view state kept in the session (B-06; ADR 0323): the selection's anchor and
//! head as line:byte-column, and the vertical scroll offset, as one short string
//! (`1 <anchor line>:<col> <head line>:<col> <scroll y>`, zero-based). Lines and columns
//! rather than offsets, so an edit made while the IDE was closed moves the view by what
//! changed above it, not by bytes; both are clamped to the file as it is now.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::input::EditorState;
use gpui_kit::*;
use ide_doc::Rope;
use ide_fs::session::SessionDoc;

use super::Editors;

const VERSION: &str = "1";

/// The view string of `state`.
pub fn view_string(state: &EditorState) -> String {
    let rope: &Rope = state.text();
    let range = state.selected_range();
    let (anchor, head) = if state.is_selection_reversed() {
        (range.end, range.start)
    } else {
        (range.start, range.end)
    };
    let (al, ac) = line_col(rope, anchor);
    let (hl, hc) = line_col(rope, head);
    let y = state.scroll_y_f64();
    format!("{VERSION} {al}:{ac} {hl}:{hc} {y:.1}")
}

const LT: ide_doc::ropey::LineType = ide_doc::ropey::LineType::LF;

fn line_col(rope: &Rope, offset: usize) -> (usize, usize) {
    let offset = offset.min(rope.len());
    let line = rope.byte_to_line_idx(offset, LT);
    (line, offset - rope.line_to_byte_idx(line, LT))
}

/// A parsed view: anchor and head offsets in `rope`, and the scroll offset.
pub fn parse_view(view: &str, rope: &Rope) -> Option<(usize, usize, f64)> {
    let mut it = view.split(' ');
    if it.next()? != VERSION {
        return None;
    }
    let mut pos = || -> Option<usize> {
        let (l, c) = it.next()?.split_once(':')?;
        Some(offset(rope, l.parse().ok()?, c.parse().ok()?))
    };
    let anchor = pos()?;
    let head = pos()?;
    let y: f64 = it.next()?.parse().ok()?;
    Some((anchor, head, if y.is_finite() { y.min(0.0) } else { 0.0 }))
}

/// The offset of `line`:`col`, clamped to the line (its line break excluded) and the text.
fn offset(rope: &Rope, line: usize, col: usize) -> usize {
    let lines = rope.len_lines(LT);
    if line >= lines {
        return rope.len();
    }
    let start = rope.line_to_byte_idx(line, LT);
    let end = if line + 1 < lines {
        let next = rope.line_to_byte_idx(line + 1, LT);
        // Exclude "\n" or "\r\n".
        let mut e = next.saturating_sub(1).max(start);
        if e > start && rope.byte(e - 1) == b'\r' {
            e -= 1;
        }
        e
    } else {
        rope.len()
    };
    (start + col).min(end)
}

/// Applies a view string (if it parses) without focusing the editor.
pub fn apply_view(state: &Entity<EditorState>, view: &str, cx: &mut App) {
    state.update(cx, |s, cx| {
        let Some((anchor, head, y)) = parse_view(view, s.text()) else {
            return;
        };
        let reversed = head < anchor;
        let range = anchor.min(head)..anchor.max(head);
        s.set_selected_range_with_direction(range, reversed, cx);
        s.set_scroll_y_f64(y, cx);
    });
}

impl Editors {
    /// Views to apply as these paths' tabs are restored (from the session).
    pub fn set_restore_views(&mut self, views: HashMap<PathBuf, String>) {
        self.pending_views = views;
    }

    /// The session's documents in tab order (view strings and disk stamps), and the active
    /// one's index. O(tabs).
    pub fn session_docs(&self, cx: &App) -> (Vec<SessionDoc>, Option<usize>) {
        // Group after group in reading order; a file shown in two groups is listed twice,
        // each with its own view, and the `editor-groups` layout line says which is where
        // (B-08; ADR 0775).
        let (views, active) = self.session_views();
        let docs = views
            .into_iter()
            .filter_map(|(doc, state)| {
                let t = self.tabs.iter().find(|t| t.doc == doc)?;
                Some(SessionDoc {
                    path: t.path.clone(),
                    view: view_string(state.read(cx)),
                    stamp: self
                        .store
                        .get(t.doc)
                        .and_then(|d| d.disk_stamp())
                        .map(Into::into),
                })
            })
            .collect();
        (docs, active)
    }
}

#[cfg(test)]
mod tests {
    use super::{Rope, line_col, parse_view};

    #[test]
    fn views_survive_edits_above_and_clamp() {
        let rope = Rope::from_str("one\r\ntwo\nthree");
        assert_eq!(parse_view("1 1:2 2:5 -40.0", &rope), Some((7, 14, -40.0)));
        // Past the line end (CRLF excluded), past the last line, a bad version.
        assert_eq!(parse_view("1 0:99 9:0 0", &rope), Some((3, 14, 0.0)));
        assert_eq!(parse_view("2 0:0 0:0 0", &rope), None);
        assert_eq!(parse_view("1 0:0", &rope), None);
        assert_eq!(line_col(&rope, 7), (1, 2));
    }
}
