//! Credo's and Dialyzer's problems in the editor (C-22; ADRs 0837, 0838): squiggles and
//! gutter marks next to Expert's, mapped from the file on disk the tool read to the text
//! as it is now, the popover with the check's own documentation, and their fixes.
//!
//! A tool's issues carry byte offsets in the file as saved ([`Issue::offsets`], computed
//! off the UI thread). Each tab remembers the document version its file on disk has
//! (`disk_version`: set on open, save and reload), so a result that lands after more
//! typing is moved through the edits made since, like Expert's (ADR 0242). Issues of
//! files that are not open wait in `closed_lint` until their tab opens.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::*;
use ide_doc::{Changes, Version};
use ide_lsp::{Severity, TextPos};
use ide_mix::lint::credo::Priority;
use ide_mix::lint::{Issue, IssueKind, Level, dialyzer};

use super::lsp_sync::{Diag, problem_of, replace_producer};
use super::{Editors, EditorsEvent};
use crate::lsp::map_range;
use crate::problems::{FileProblems, LintDocs, Problem, Producer};

/// The severity a lint issue is shown with.
pub(crate) fn severity_of(i: &Issue) -> Severity {
    match i.level {
        Level::Warning => Severity::Warning,
        Level::Info => Severity::Information,
    }
}

/// The check's short name (`IoInspect`), or Dialyzer's warning (`invalid_contract`).
pub(crate) fn short_code(i: &Issue) -> &str {
    let c = i.kind.code();
    c.rsplit('.').next().unwrap_or(c)
}

/// The issue's start as Problems lists it (line, byte column) when its file is not open.
fn start_of(i: &Issue) -> TextPos {
    TextPos::new(i.line.saturating_sub(1), i.span.map_or(0, |(from, _)| from))
}

impl Editors {
    /// A result from Credo or Dialyzer (`producer`): `issues` replace that producer's
    /// problems of the files in `scope` (`None`: the whole project, so every file it had
    /// problems in), in the editors and in Problems.
    pub fn set_lint(
        &mut self,
        producer: Producer,
        scope: Option<&[PathBuf]>,
        issues: Vec<Issue>,
        cx: &mut Context<Self>,
    ) {
        let norm = |p: &Path| ide_lsp::uri::normalize(p);
        let mut by_file: BTreeMap<PathBuf, Vec<Arc<Issue>>> = BTreeMap::new();
        for i in issues {
            by_file.entry(norm(&i.path)).or_default().push(Arc::new(i));
        }
        let mut touched: BTreeSet<PathBuf> = by_file.keys().cloned().collect();
        match scope {
            Some(files) => touched.extend(files.iter().map(|p| norm(p))),
            None => {
                touched.extend(self.problems.paths_of(producer));
                touched.extend(
                    self.closed_lint
                        .keys()
                        .filter(|(_, p)| *p == producer)
                        .map(|(path, _)| path.clone()),
                );
                touched.extend(
                    self.tabs
                        .iter()
                        .filter(|t| t.diags.iter().any(|d| d.producer == producer))
                        .map(|t| norm(&t.path)),
                );
            }
        }
        for path in touched {
            let issues = by_file.remove(&path).unwrap_or_default();
            let display = self.display_path(&path);
            let ix = self
                .tabs
                .iter()
                .position(|t| super::lsp_sync::same_path(&t.path, &path));
            let mut edited = false;
            let items: Vec<Problem> =
                match ix.and_then(|ix| Some((ix, self.store.get(self.tabs[ix].doc)?))) {
                    Some((ix, doc)) => {
                        let base = self.tabs[ix].disk_version;
                        edited = base.is_some_and(|b| b != doc.version());
                        let diags = lint_diags(&issues, producer, doc, base);
                        let items = diags.iter().map(|d| problem_of(d, doc)).collect();
                        replace_producer(&mut self.tabs[ix].diags, producer, diags);
                        self.apply_diags(ix, cx);
                        items
                    }
                    None => issues
                        .iter()
                        .map(|i| Problem {
                            severity: severity_of(i),
                            message: i.message.clone().into(),
                            source: Some(producer.label().into()),
                            start: start_of(i),
                            lint: Some(i.clone()),
                        })
                        .collect(),
                };
            if issues.is_empty() {
                self.closed_lint.remove(&(path.clone(), producer));
            } else {
                self.closed_lint.insert((path.clone(), producer), issues);
            }
            self.problems.set(FileProblems {
                path,
                display,
                producer,
                items,
                received: Instant::now(),
                edited,
            });
        }
        cx.emit(EditorsEvent::Problems);
    }

    /// A tab opened: the lint issues reported for its file (their offsets are for the
    /// file on disk, which is what the tab holds now).
    pub(super) fn lint_from_closed(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.closed_lint.is_empty() {
            return;
        }
        let key = ide_lsp::uri::normalize(&self.tabs[ix].path);
        let Some(doc) = self.store.get(self.tabs[ix].doc) else {
            return;
        };
        let base = self.tabs[ix].disk_version;
        let mut any = false;
        for producer in [Producer::Credo, Producer::Dialyzer] {
            let Some(issues) = self.closed_lint.get(&(key.clone(), producer)) else {
                continue;
            };
            let diags = lint_diags(issues, producer, doc, base);
            replace_producer(&mut self.tabs[ix].diags, producer, diags);
            any = true;
        }
        if any {
            self.apply_diags(ix, cx);
        }
    }

    /// Tab `ix` was reloaded from disk: its lint issues go back to where they were reported.
    pub(super) fn lint_reloaded(&mut self, ix: usize, cx: &mut Context<Self>) {
        let doc = self.tabs[ix].doc;
        self.tabs[ix].disk_version = self.store.get(doc).map(|d| d.version());
        self.lint_from_closed(ix, cx);
    }

    /// The checks' documentation arrived: popovers are built again with it.
    pub fn set_lint_docs(&mut self, docs: Rc<LintDocs>, cx: &mut Context<Self>) {
        self.lint_docs = docs;
        for ix in 0..self.tabs.len() {
            let mut any = false;
            for d in self.tabs[ix].diags.iter_mut().filter(|d| d.lint.is_some()) {
                d.explained = None;
                any = true;
            }
            if any {
                self.apply_diags(ix, cx);
            }
        }
        self.popover_seen = 0;
    }

    /// The popover text of a Credo or Dialyzer diagnostic.
    pub(super) fn lint_popover(&self, d: &Diag, cx: &App) -> Option<SharedString> {
        let issue = d.lint.as_deref()?;
        let keys = crate::whats_new::keys_for(&crate::actions::ApplySuggestedFix, cx);
        Some(SharedString::from(lint_markdown(
            issue,
            &self.lint_docs,
            keys.first().map_or("", |k| k.as_ref()),
        )))
    }

    /// Problems' "fix" on the problem at `at` of `path`: opens it there and applies the
    /// problem's first fix (Apply Suggested Fix), once the file is open.
    pub fn apply_fix_at(
        &mut self,
        path: PathBuf,
        at: TextPos,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .tabs
            .iter()
            .any(|t| super::lsp_sync::same_path(&t.path, &path));
        if open {
            self.jump_to(path, at, true, window, cx);
            self.fix_and_report(window, cx);
        } else {
            self.pending_fix = Some(path.clone());
            self.jump_to(path, at, true, window, cx);
        }
    }

    /// A pending fix's file opened (after its jump placed the cursor).
    pub(super) fn finish_pending_fix(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .pending_fix
            .as_deref()
            .is_some_and(|p| super::lsp_sync::same_path(p, &self.tabs[ix].path))
        {
            self.pending_fix = None;
            self.fix_and_report(window, cx);
        }
    }

    fn fix_and_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let msg = match self.apply_suggested_fix(window, cx) {
            Ok(label) => format!("{label}: done (Undo puts it back)"),
            Err(why) => why.to_owned(),
        };
        cx.emit(EditorsEvent::Notice(msg.into()));
    }
}

/// Diagnostics of `issues` in `doc`, from offsets in the file on disk (version `base`)
/// moved through the edits since; issues an edit touched are dropped.
fn lint_diags(
    issues: &[Arc<Issue>],
    producer: Producer,
    doc: &ide_doc::Document,
    base: Option<Version>,
) -> Vec<Diag> {
    let len = doc.len();
    let mut diags: Vec<Diag> = issues
        .iter()
        .filter_map(|i| {
            let (a, b) = match i.offsets {
                Some((a, b)) => (a as usize, b as usize),
                None => {
                    let line = i.line.saturating_sub(1) as usize;
                    (doc.line_start(line)?, doc.line_end(line)?)
                }
            };
            let a = a.min(len);
            Some(Diag {
                range: a..b.clamp(a, len),
                severity: severity_of(i),
                message: i.message.clone().into(),
                source: Some(producer.label().into()),
                code: Some(short_code(i).to_owned().into()),
                producer,
                lint: Some(i.clone()),
                explained: None,
            })
        })
        .collect();
    diags.sort_by_key(|d| (d.range.start, d.range.end));
    if let Some(base) = base
        && base != doc.version()
    {
        match doc.changes_since(base) {
            Changes::Edits(it) => {
                for e in it {
                    let n = e.text.len();
                    diags.retain_mut(|d| match map_range(&d.range, e.start, e.old_end, n) {
                        Some(r) => {
                            d.range = r;
                            true
                        }
                        None => false,
                    });
                }
            }
            Changes::Resync { .. } => diags.clear(),
            Changes::UpToDate => {}
        }
    }
    // A stale offset can land inside a character: keep the range on boundaries.
    let rope = doc.rope();
    for d in &mut diags {
        let a = rope.floor_char_boundary(d.range.start);
        let b = rope.floor_char_boundary(d.range.end);
        d.range = a..b.max(a);
    }
    diags
}

/// The popover's Markdown for a lint issue: the check and its classification, the
/// message, the explanation from the check's own documentation, its fix and its key,
/// and (Dialyzer) what a success typing proves.
pub(crate) fn lint_markdown(issue: &Issue, docs: &LintDocs, apply_keys: &str) -> String {
    let mut md = String::with_capacity(issue.message.len() + 512);
    let code = short_code(issue);
    match &issue.kind {
        IssueKind::Credo {
            category, priority, ..
        } => {
            md.push_str(&format!(
                "**{code}** · Credo · {} · {} priority\n\n",
                category.label(),
                Priority::of(*priority).label().to_lowercase()
            ));
            md.push_str(issue.message.trim_end());
            md.push_str("\n\n");
        }
        IssueKind::Dialyzer { .. } => {
            md.push_str(&format!("**Dialyzer: {code}**\n\n```text\n"));
            md.push_str(issue.message.trim_end());
            md.push_str("\n```\n\n");
        }
    }
    let module = issue.kind.doc_module();
    if let Some(doc) = module.as_ref().and_then(|m| docs.markdown.get(m)) {
        md.push_str("---\n\n");
        md.push_str(doc.trim_end());
        md.push_str("\n\n");
    }
    if let Some(fix) = issue.fixes.first() {
        md.push_str("**Fix:** ");
        md.push_str(&fix.label);
        if apply_keys.is_empty() {
            md.push_str(" (Apply Suggested Fix in the Command Palette)");
        } else {
            md.push_str(&format!(" (press {apply_keys})"));
        }
        md.push_str("\n\n");
    }
    if matches!(issue.kind, IssueKind::Dialyzer { .. }) {
        md.push('_');
        md.push_str(dialyzer::NOTE);
        md.push_str("_\n\n");
    }
    if let Some(url) = module.as_ref().and_then(|m| docs.links.get(m)) {
        md.push_str(&format!("[{code} on HexDocs]({url})\n"));
    }
    md.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ide_mix::explain::Fix;
    use ide_mix::lint::credo::Category;
    use ide_mix::lint::{Issue, IssueKind, Level};

    use super::lint_markdown;
    use crate::problems::LintDocs;

    fn credo() -> Issue {
        Issue {
            path: PathBuf::from("/p/lib/a.ex"),
            line: 14,
            column: Some(8),
            column_end: Some(20),
            span: Some((7, 19)),
            offsets: Some((300, 312)),
            message: "There should be no calls to `IO.inspect/1`.".into(),
            level: Level::Warning,
            kind: IssueKind::Credo {
                check: "Credo.Check.Warning.IoInspect".into(),
                category: Category::Warning,
                priority: 12,
            },
            fixes: vec![Fix {
                label: "Disable IoInspect for This Line".into(),
                find: "|> IO.inspect()".into(),
                replace:
                    "# credo:disable-for-next-line Credo.Check.Warning.IoInspect\n|> IO.inspect()"
                        .into(),
            }],
        }
    }

    #[test]
    fn credo_popover_has_the_check_its_docs_and_the_fix_key() {
        let mut docs = LintDocs::default();
        docs.markdown.insert(
            "Credo.Check.Warning.IoInspect".into(),
            "While calls to IO.inspect might appear in some parts of production code…".into(),
        );
        docs.links.insert(
            "Credo.Check.Warning.IoInspect".into(),
            "https://hexdocs.pm/credo/Credo.Check.Warning.IoInspect.html".into(),
        );
        let md = lint_markdown(&credo(), &docs, "Alt+Enter");
        assert!(md.starts_with("**IoInspect** · Credo · Warning · high priority"));
        assert!(md.contains("no calls to `IO.inspect/1`"));
        assert!(md.contains("might appear in some parts"));
        assert!(md.contains("**Fix:** Disable IoInspect for This Line (press Alt+Enter)"));
        assert!(md.ends_with(
            "[IoInspect on HexDocs](https://hexdocs.pm/credo/Credo.Check.Warning.IoInspect.html)"
        ));
    }

    #[test]
    fn dialyzer_popover_fences_the_message_and_says_what_it_proves() {
        let i = Issue {
            message:
                "Invalid type specification for function.\n\nFunction:\nLintDemo.Prices.with_tax/1"
                    .into(),
            kind: IssueKind::Dialyzer {
                warning: "invalid_contract".into(),
            },
            fixes: Vec::new(),
            ..credo()
        };
        let md = lint_markdown(&i, &LintDocs::default(), "");
        assert!(md.starts_with("**Dialyzer: invalid_contract**\n\n```text\nInvalid type"));
        assert!(md.contains("no warning is not a proof"));
        assert!(!md.contains("**Fix:**") && !md.contains("HexDocs"));
    }
}
