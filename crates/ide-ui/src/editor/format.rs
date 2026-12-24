//! Formatting in the editor area (C-07; ADRs 0361, 0363): what to format, and applying a
//! formatter's result to the open buffer as one minimal, undoable edit.
//!
//! The workspace (`workspace_format.rs`) decides where the text is formatted (Expert or the
//! `mix format` runner) and plans the edit off the UI thread (`ide_doc::Reformat`); this
//! module only snapshots the buffer and applies the plan, after checking that the buffer is
//! still at the version the plan was made from.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::*;
use ide_doc::{LineEnding, Reformat, Rope};

use super::Editors;
use super::syntax::{SharedParse, Split};
use gpui_kit::component::input::EditorState;

/// Whether `path` is a file the formatter handles: Elixir sources and scripts and HEEx
/// templates (Phoenix's formatter plugin claims `.heex`).
pub fn formattable(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ex" | "exs" | "heex")
    )
}

/// The active document, as it is when formatting starts.
pub struct Target {
    /// The file.
    pub path: PathBuf,
    /// ide-doc's version of `rope` (the plan is applied only at this version).
    pub version: u64,
    /// The text (an O(1) rope clone; turned into a string off the UI thread).
    pub rope: Rope,
    /// The file's dominant line ending (formatters print `\n`).
    pub newline: LineEnding,
    /// Format Selection: the selected byte range (the cursor's line when empty).
    pub selection: Option<Range<usize>>,
    /// The LSP version Expert has for this text, when Expert can take a format request
    /// now (ready, advertises formatting, the file is in its session and up to date).
    pub expert: Option<i32>,
}

/// What applying a plan did.
pub struct Applied {
    /// Changed regions.
    pub hunks: usize,
}

impl Editors {
    /// The active tab as a format [`Target`] (with its selection when `selection`), after
    /// sending Expert the edits it has not seen yet; or why it cannot be formatted.
    pub fn format_target(
        &mut self,
        selection: bool,
        cx: &mut Context<Self>,
    ) -> Result<Target, SharedString> {
        let Some(ix) = self.active else {
            return Err("No file is open".into());
        };
        let tab = &self.tabs[ix];
        if tab.read_only {
            return Err("This file was opened read-only (not UTF-8)".into());
        }
        if !formattable(&tab.path) {
            return Err("Formatting is for Elixir (.ex, .exs) and HEEx (.heex) files".into());
        }
        let (path, doc, state) = (tab.path.clone(), tab.doc, tab.state.clone());
        let sel = selection.then(|| state.read(cx).selected_range());
        let expert = self.lsp_flush_tab(ix);
        let d = self.store.get(doc).ok_or("The file was closed")?;
        let version = d.version();
        let ready = self.lsp.as_ref().is_some_and(|c| {
            let c = c.borrow();
            c.ready()
                && c.caps().is_some_and(|caps| {
                    caps.support(ide_lsp::Feature::Formatting) == ide_lsp::Support::Advertised
                })
        });
        Ok(Target {
            path,
            version: version.get(),
            rope: d.snapshot().rope,
            newline: d.newline(),
            selection: sel,
            expert: expert.filter(|v| ready && *v == version.lsp()),
        })
    }

    /// Applies `plan`, made from `old` (the text of `doc` at `version`), to the open tab
    /// for `path` as one editor edit (one undo step). Cursors and selections move with the
    /// code they were on (`Reformat::map`), and the view keeps its first visible line.
    /// Refused (nothing changes) when the tab is gone or the buffer changed meanwhile.
    pub fn apply_reformat(
        &mut self,
        path: &Path,
        version: u64,
        plan: &Reformat,
        old: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Applied, SharedString> {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return Err("Not formatted: the file was closed".into());
        };
        let Some(doc) = self.store.get(tab.doc) else {
            return Err("Not formatted: the file was closed".into());
        };
        if doc.version().get() != version {
            return Err("Not formatted: the file changed while it was being formatted".into());
        }
        if tab.read_only {
            return Err("This file was opened read-only (not UTF-8)".into());
        }
        let state = tab.state.clone();
        let parse = tab.parse.clone();
        state.update(cx, |s, cx| {
            apply_plan(s, plan, old, parse.as_ref(), window, cx)
        });
        Ok(Applied {
            hunks: plan.hunks(),
        })
    }

    /// Saves the open tab for `path` (format on save: after the formatted text is in).
    pub fn save_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            self.save(ix, false, None, window, cx);
        }
    }

    /// Whether the active tab is a file format-on-save applies to.
    pub fn active_formattable(&self) -> Option<PathBuf> {
        self.active()
            .filter(|t| !t.read_only && formattable(&t.path))
            .map(|t| t.path.clone())
    }
}

/// Applies `plan`, made from `old` (the view's text), to the view as one edit (one undo
/// step): selections move with the code they were on (`Reformat::map`) and the first
/// visible line stays where it is. With a parse, a plan of several regions reparses only
/// them (ADRs 0361, 0431). Shared by formatting and reloading a file (ADR 1110).
pub(super) fn apply_plan(
    s: &mut EditorState,
    plan: &Reformat,
    old: &str,
    parse: Option<&SharedParse>,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let range = plan.range();
    let selections = map_selections(s.selections(), plan, old);
    let y = s.scroll_y_f64();
    let shift = scroll_shift(s, plan, old);
    if let Some(parse) = parse
        && plan.hunks() >= 2
    {
        parse.borrow_mut().split = Some(Split {
            start: range.start,
            old_end: range.end,
            new_end: range.start + plan.text().len(),
            pieces: plan.pieces(old).map(|(r, t)| (r, t.to_owned())).collect(),
        });
    }
    s.set_selected_range(range.clone(), cx);
    s.replace(plan.text().to_owned(), window, cx);
    if let Some(parse) = parse {
        parse.borrow_mut().split = None;
    }
    s.set_selections(selections, cx);
    if let Some(dy) = shift
        && dy != 0.0
    {
        s.set_scroll_y_f64((y - dy).min(0.0), cx);
    }
}

/// `sels` (offsets in `old`) moved through `plan`.
pub(super) fn map_selections(
    sels: Vec<(Range<usize>, bool)>,
    plan: &Reformat,
    old: &str,
) -> Vec<(Range<usize>, bool)> {
    sels.into_iter()
        .map(|(r, rev)| {
            let (a, b) = (r.start.min(old.len()), r.end.min(old.len()));
            (plan.map(old, a)..plan.map(old, b), rev)
        })
        .collect()
}

/// How far (in pixels) `plan` moves the view's first visible line: the lines it adds or
/// removes above it. `None` before the view's first layout.
pub(super) fn scroll_shift(s: &EditorState, plan: &Reformat, old: &str) -> Option<f64> {
    let range = plan.range();
    let y = s.scroll_y_f64();
    s.line_height().map(|lh| {
        let lh = f64::from(f32::from(lh));
        let rope = s.text();
        let lt = ide_doc::ropey::LineType::LF;
        let top = ((-y / lh).floor().max(0.0) as usize).min(rope.len_lines(lt) - 1);
        let at = rope.line_to_byte_idx(top, lt).min(old.len());
        let new_at = plan.map(old, at);
        // Lines in the new text before `new_at`: the old count, adjusted by the newlines
        // the edit removed and added before it.
        let removed = old[range.start.min(at)..range.end.min(at)]
            .bytes()
            .filter(|&b| b == b'\n')
            .count() as f64;
        let added = if new_at > range.start {
            let n = (new_at - range.start).min(plan.text().len());
            plan.text().as_bytes()[..n]
                .iter()
                .filter(|&&b| b == b'\n')
                .count() as f64
        } else {
            0.0
        };
        (added - removed) * lh
    })
}

#[cfg(test)]
mod tests {
    use super::formattable;
    use std::path::Path;

    #[test]
    fn formattable_files() {
        assert!(formattable(Path::new("/p/lib/a.ex")));
        assert!(formattable(Path::new("/p/test/a_test.exs")));
        assert!(formattable(Path::new("/p/lib/a.html.heex")));
        assert!(!formattable(Path::new("/p/README.md")));
        assert!(!formattable(Path::new("/p/mix.lock")));
        assert!(!formattable(Path::new("/p/lib/a.eex")));
    }
}
