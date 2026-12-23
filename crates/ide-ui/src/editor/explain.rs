//! Plain-language explanations in the diagnostic popover, and Apply Suggested Fix (N-01;
//! ADRs 0696, 0697).
//!
//! Nothing here runs when diagnostics arrive. When the editor shows a diagnostic's
//! popover, the active tab's observer calls [`Editors::explain_popover`]: the first time
//! for that diagnostic it asks `ide_mix::explain` (a few substring searches over one
//! message), keeps the Markdown on the diagnostic, and shows the popover again with it.
//! A new diagnostics set starts over, unexplained.

use std::rc::Rc;

use gpui_kit::*;
use ide_mix::explain::{self, Report};

use super::Editors;

impl Editors {
    /// Adds the explanation to the popover the active editor just opened (once per
    /// diagnostic; a cheap pointer check otherwise).
    pub(super) fn explain_popover(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.active else { return };
        let Some(tab) = self.tabs.get(ix) else { return };
        let Some(entry) = tab.state.read(cx).diagnostic_popover() else {
            self.popover_seen = 0;
            return;
        };
        let seen = Rc::as_ptr(&entry) as usize;
        if self.popover_seen == seen {
            return;
        }
        self.popover_seen = seen;
        let shown = entry.message.as_ref();
        let Some(i) = tab.diags.iter().position(|d| {
            d.range.start < entry.range.end.max(entry.range.start + 1)
                && entry.range.start < d.range.end.max(d.range.start + 1)
                && (d.message.as_ref() == shown
                    || matches!(&d.explained, Some(Some(md)) if md.as_ref() == shown))
        }) else {
            return;
        };
        if tab.diags[i].explained.is_some() {
            return;
        }
        // Credo and Dialyzer (C-22): the check's own documentation, not N-01's table.
        let md = if tab.diags[i].lint.is_some() {
            self.lint_popover(&tab.diags[i], cx)
        } else {
            let line = self.line_at(ix, tab.diags[i].range.start);
            let keys = crate::whats_new::keys_for(&crate::actions::ApplySuggestedFix, cx);
            explain::explain(&Report::Diagnostic {
                message: &tab.diags[i].message,
            })
            .map(|e| {
                SharedString::from(crate::learn_ui::explain::popover_markdown(
                    &tab.diags[i].message,
                    &e,
                    line.as_deref(),
                    keys.first().map_or("", |k| k.as_ref()),
                ))
            })
        };
        let tab = &mut self.tabs[ix];
        tab.diags[i].explained = Some(md.clone());
        let Some(md) = md else { return };
        self.apply_diags(ix, cx);
        let state = self.tabs[ix].state.clone();
        let at = entry.range.start;
        state.update(cx, |s, cx| {
            // The same diagnostic, now with its explanation (another may share the offset).
            let fresh = s
                .diagnostics()
                .and_then(|set| {
                    set.iter()
                        .find(|e| e.message == md)
                        .or_else(|| set.for_offset(at))
                })
                .cloned();
            if let Some(fresh) = fresh {
                s.present_diagnostic(fresh, cx);
            }
        });
        if let Some(p) = self.tabs[ix].state.read(cx).diagnostic_popover() {
            self.popover_seen = Rc::as_ptr(&p) as usize;
        }
    }

    /// The text of the line holding byte `at` of tab `ix` (without its line break).
    fn line_at(&self, ix: usize, at: usize) -> Option<String> {
        let doc = self.store.get(self.tabs[ix].doc)?;
        let line = doc.pos(at).line as usize;
        let (a, b) = (doc.line_start(line)?, doc.line_end(line)?);
        Some(doc.slice(a..b).to_string())
    }

    /// The fix of the diagnostic at the active editor's cursor (or on its line), as
    /// (tab, line range in bytes, new line, caret after the fix, label); `Err` says why
    /// there is none.
    fn suggested_fix(&self, cx: &App) -> Result<SuggestedFix, &'static str> {
        let ix = self.active.ok_or("Open a file to apply a fix")?;
        let tab = &self.tabs[ix];
        let doc = self
            .store
            .get(tab.doc)
            .ok_or("Open a file to apply a fix")?;
        let cursor = tab.state.read(cx).cursor();
        let line = doc.pos(cursor).line;
        // The diagnostic under the cursor first, then the others on its line.
        let mut on_line: Vec<&super::lsp_sync::Diag> = tab
            .diags
            .iter()
            .filter(|d| doc.pos(d.range.start).line == line)
            .collect();
        on_line.sort_by_key(|d| !(d.range.start <= cursor && cursor <= d.range.end));
        let (a, b) = (
            doc.line_start(line as usize).ok_or("No fix here")?,
            doc.line_end(line as usize).ok_or("No fix here")?,
        );
        let text = doc.slice(a..b).to_string();
        for d in on_line {
            // The tool's own fixes first (Credo's disable comment; O-02's), then N-01's.
            let mut fixes: Vec<explain::Fix> =
                d.lint.as_ref().map(|i| i.fixes.clone()).unwrap_or_default();
            if let Some(e) = explain::explain(&Report::Diagnostic {
                message: &d.message,
            }) {
                fixes.extend(e.fixes);
            }
            for fix in fixes {
                if let (Some(at), Some(new)) = (fix.locate(&text), fix.apply(&text)) {
                    return Ok(SuggestedFix {
                        tab: ix,
                        line: a..b,
                        new,
                        caret: a + at.start + fix.replace.len(),
                        label: fix.label,
                    });
                }
            }
        }
        Err("No suggested fix on this line")
    }

    /// Apply Suggested Fix (Alt+Enter): the safe one-line fix of the diagnostic at the
    /// cursor, as one editor edit (one undo step). Returns what was done, or why not.
    pub fn apply_suggested_fix(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, &'static str> {
        let f = self.suggested_fix(cx)?;
        if self.tabs[f.tab].read_only {
            return Err("This file is open read-only");
        }
        let state = self.tabs[f.tab].state.clone();
        state.update(cx, |s, cx| {
            s.set_selected_range(f.line.clone(), cx);
            s.replace(f.new, window, cx);
            s.set_selected_range(f.caret..f.caret, cx);
        });
        Ok(f.label)
    }
}

/// A fix found for Apply Suggested Fix.
struct SuggestedFix {
    tab: usize,
    /// The line, in bytes, without its line break.
    line: std::ops::Range<usize>,
    /// The line after the fix.
    new: String,
    /// Where the cursor goes: after the replaced name.
    caret: usize,
    label: String,
}
