//! What quick fixes and Go to Suspect read from and write to the editors (O-02; ADRs
//! 0861, 0862): the diagnostics on the cursor's line, Expert's code actions for it, and a
//! fix's edits applied to a buffer as one editor edit (one undo step).
//!
//! Nothing here runs on the edit path: each is called when the user asks (Ctrl+., a fix's
//! Apply).

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use ide_lsp::{CodeAction, LspError, TextPos, TextRange};
use ide_mix::explain::Fix;

use super::Editors;

/// One diagnostic on the cursor's line.
pub struct CursorDiag {
    /// The whole message.
    pub message: String,
    /// Byte range in the buffer.
    pub range: Range<usize>,
    /// Credo's or Dialyzer's own fixes (C-22), and which tool.
    pub tool_fixes: Vec<Fix>,
    pub tool: Option<&'static str>,
    /// An error (Go to Suspect takes the cursor's error before the panels' output).
    pub error: bool,
}

/// The active editor at the cursor, for Ctrl+.
pub struct CursorInfo {
    /// The file.
    pub path: PathBuf,
    /// The buffer's text.
    pub text: Arc<str>,
    /// The cursor's 0-based line.
    pub line: u32,
    /// The line's byte range (without its line break).
    pub line_range: Range<usize>,
    /// Diagnostics on that line, the one under the cursor first.
    pub diags: Vec<CursorDiag>,
}

impl Editors {
    /// The active editor's cursor, line and the diagnostics on the line (`None` without an
    /// editor). Copies the buffer's text once.
    pub fn cursor_info(&self, cx: &App) -> Option<CursorInfo> {
        let ix = self.active?;
        let tab = self.tabs.get(ix)?;
        let doc = self.store.get(tab.doc)?;
        let cursor = tab.state.read(cx).cursor();
        let line = doc.pos(cursor).line;
        let (a, b) = (doc.line_start(line as usize)?, doc.line_end(line as usize)?);
        let mut diags: Vec<(bool, CursorDiag)> = tab
            .diags
            .iter()
            .filter(|d| doc.pos(d.range.start).line == line)
            .map(|d| {
                let under = d.range.start <= cursor && cursor <= d.range.end;
                (
                    under,
                    CursorDiag {
                        message: d.message.to_string(),
                        range: d.range.clone(),
                        tool_fixes: d.lint.as_ref().map(|i| i.fixes.clone()).unwrap_or_default(),
                        tool: d.lint.as_ref().map(|i| i.kind.tool().label()),
                        error: d.severity == ide_lsp::Severity::Error,
                    },
                )
            })
            .collect();
        diags.sort_by_key(|(under, _)| !*under);
        Some(CursorInfo {
            path: tab.path.clone(),
            text: Arc::from(doc.text_string()),
            line,
            line_range: a..b,
            diags: diags.into_iter().map(|(_, d)| d).collect(),
        })
    }

    /// The unsaved buffers' texts (a fix is made against what the editor holds).
    pub fn unsaved_texts(&self) -> Vec<(PathBuf, Arc<str>)> {
        self.dirty_paths()
            .into_iter()
            .filter_map(|p| {
                let rope = self.rope_of(&p)?;
                Some((p, Arc::<str>::from(rope.to_string())))
            })
            .collect()
    }

    /// Expert's code actions for line `line` (0-based) of `path`'s open buffer, if Expert
    /// takes requests: flushes the buffer's edits first, like hover does.
    pub fn lsp_code_actions(
        &mut self,
        path: &Path,
        line: u32,
    ) -> Option<async_channel::Receiver<Result<Vec<CodeAction>, LspError>>> {
        let ix = self.tabs.iter().position(|t| t.path == path)?;
        let version = self.lsp_flush_tab(ix)?;
        let client = self.lsp.clone()?;
        if !client.borrow().ready() {
            return None;
        }
        let doc = self.store.get(self.tabs[ix].doc)?;
        let end = doc
            .line_end(line as usize)
            .map(|e| doc.pos(e).col)
            .unwrap_or(0);
        let range = TextRange {
            start: TextPos::new(line, 0),
            end: TextPos::new(line, end),
        };
        let mut c = client.borrow_mut();
        let p = c.session()?.code_actions(path, version, range);
        Some(c.track(p))
    }

    /// Applies `edits` (byte ranges into `before`, in any order, not overlapping) to the
    /// open tab of `path` as one editor edit (one undo step), after checking the buffer is
    /// still `before`. The cursor goes to the end of the first edit.
    pub fn apply_text_edits(
        &mut self,
        path: &Path,
        before: &str,
        edits: &[(Range<usize>, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return Err("it is not open".to_owned());
        };
        if tab.read_only {
            return Err("it is open read-only (not UTF-8)".to_owned());
        }
        let state = tab.state.clone();
        if self.text_of(path).as_deref() != Some(before) {
            return Err("it was edited since the preview".to_owned());
        }
        let Some((span, repl, caret)) = splice(before, edits)? else {
            return Ok(());
        };
        state.update(cx, |s, cx| {
            s.set_selected_range(span.clone(), cx);
            s.replace(repl, window, cx);
            s.set_selected_range(caret..caret, cx);
        });
        Ok(())
    }
}

/// The one replacement that applies `edits` (byte ranges into `before`) as a single
/// edit: the span from the first edit's start to the last one's end, its new text, and
/// where the caret goes. `None` for no edits; an error for overlapping or misplaced ones.
fn splice(
    before: &str,
    edits: &[(Range<usize>, String)],
) -> Result<Option<(Range<usize>, String, usize)>, String> {
    let mut sorted: Vec<&(Range<usize>, String)> = edits.iter().collect();
    sorted.sort_by_key(|(r, _)| (r.start, r.end));
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return Ok(None);
    };
    let span = first.0.start
        ..sorted
            .iter()
            .map(|(r, _)| r.end)
            .max()
            .unwrap_or(last.0.end);
    if span.end > before.len()
        || !before.is_char_boundary(span.start)
        || !before.is_char_boundary(span.end)
    {
        return Err("the fix does not fit the file".to_owned());
    }
    let mut repl = String::new();
    let mut at = span.start;
    for (r, t) in &sorted {
        if r.start < at || !before.is_char_boundary(r.start) || !before.is_char_boundary(r.end) {
            return Err("the fix's edits overlap".to_owned());
        }
        repl.push_str(&before[at..r.start]);
        repl.push_str(t);
        at = r.end;
    }
    repl.push_str(&before[at..span.end]);
    let caret = first.0.start + first.1.len();
    Ok(Some((span, repl, caret)))
}

#[cfg(test)]
mod tests {
    use super::splice;

    fn edits(e: &[(std::ops::Range<usize>, &str)]) -> Vec<(std::ops::Range<usize>, String)> {
        e.iter()
            .map(|(r, t)| (r.clone(), (*t).to_owned()))
            .collect()
    }

    #[test]
    fn several_edits_are_one_replacement() {
        let before = "alias A\nx = 1\ny = 2\n";
        // Out of order on purpose: an insertion at 0 and a rename at the `y`.
        let (span, repl, caret) = splice(before, &edits(&[(14..15, "_y"), (0..0, "# a\n")]))
            .unwrap()
            .unwrap();
        assert_eq!(span, 0..15);
        let mut after = before.to_owned();
        after.replace_range(span, &repl);
        assert_eq!(after, "# a\nalias A\nx = 1\n_y = 2\n");
        assert_eq!(caret, 4);
    }

    #[test]
    fn overlapping_or_misplaced_edits_are_refused() {
        let before = "abcdef";
        assert!(splice(before, &edits(&[(1..4, "x"), (2..3, "y")])).is_err());
        assert!(splice(before, &edits(&[(4..9, "x")])).is_err());
        assert_eq!(splice(before, &[]), Ok(None));
    }
}
