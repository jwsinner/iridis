//! A planned refactoring: every file's text before and after, the file moves, what may also
//! be affected but is not edited, and the conflicts (ADR 0543). The preview shows exactly
//! this; applying writes exactly this, through the C-17 change set (one undo).

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ide_mix::generators::{ChangeKind, ChangeSet, FileChange};

use crate::project::{Project, ScanStats, Source};
use crate::syntax;

/// What an edit is, for the usage list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UsageKind {
    /// The definition (`defmodule`, a `def` clause, a variable's binding).
    Definition,
    /// `@spec`.
    Spec,
    /// `alias` / `import` / `require` / `use` / `@behaviour`.
    Directive,
    /// A reference in code (a call, a struct, a module name).
    Reference,
    /// `&f/2`.
    Capture,
    /// `defdelegate`.
    Delegate,
    /// `import …, only:` / `except:`.
    ImportList,
    /// A HEEx component call.
    Template,
    /// In a string, a doc or a comment.
    Text,
    /// A restructuring's edit.
    Code,
}

impl UsageKind {
    /// A short label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Definition => "definition",
            Self::Spec => "@spec",
            Self::Directive => "directive",
            Self::Reference => "reference",
            Self::Capture => "capture",
            Self::Delegate => "defdelegate",
            Self::ImportList => "import list",
            Self::Template => "template",
            Self::Text => "text",
            Self::Code => "code",
        }
    }
}

/// One edit, as listed in the preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    /// 0-based line in the text before.
    pub line: u32,
    /// Byte column.
    pub col: u32,
    /// What it is.
    pub kind: UsageKind,
    /// The line, trimmed.
    pub excerpt: String,
}

/// One file the refactoring changes.
#[derive(Clone, Debug)]
pub struct FileEdit {
    /// Project-relative path.
    pub rel: String,
    /// The path it moves to.
    pub moved_to: Option<String>,
    /// The bytes on disk when planned (what apply checks).
    pub disk: Option<Arc<[u8]>>,
    /// The text the edits were made on (the unsaved buffer, when there is one).
    pub before: Arc<str>,
    /// The new text.
    pub after: Arc<str>,
    /// Write a BOM before `after`.
    pub bom: bool,
    /// `before` is an unsaved buffer: applying saves it.
    pub unsaved: bool,
    /// The edits, in order.
    pub usages: Vec<Usage>,
}

impl FileEdit {
    /// `after` as bytes to write.
    pub fn after_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(self.after.len() + 3);
        if self.bom {
            b.extend_from_slice(b"\xEF\xBB\xBF");
        }
        b.extend_from_slice(self.after.as_bytes());
        b
    }

    /// The path after the refactoring.
    pub fn final_rel(&self) -> &str {
        self.moved_to.as_deref().unwrap_or(&self.rel)
    }
}

/// Something that may also be affected and is left alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The file.
    pub rel: String,
    /// 0-based line.
    pub line: u32,
    /// Byte column.
    pub col: u32,
    /// The line, trimmed.
    pub excerpt: String,
    /// Why it is not edited.
    pub reason: String,
}

/// How bad a conflict is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Applying is allowed after reviewing it.
    Warning,
    /// Applying is refused.
    Error,
}

/// A reason the refactoring would break something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// Error or warning.
    pub severity: Severity,
    /// What is wrong.
    pub message: String,
    /// Where, when it is one place.
    pub rel: Option<String>,
    /// 0-based.
    pub line: Option<u32>,
}

/// Where the cursor goes after applying (an extracted function's name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focus {
    /// The file (its path after the refactoring).
    pub rel: String,
    /// Byte range in the new text.
    pub range: Range<usize>,
}

/// What planning cost.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Files listed, read and parsed.
    pub scan: ScanStats,
    /// Planning time.
    pub elapsed: Duration,
    /// Its phases (`refs`, `uses`, `users`, …), for the log and the perf report.
    pub phases: Vec<(&'static str, Duration)>,
}

/// A planned refactoring.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// "Rename module Hexpm.Accounts to Hexpm.Identity".
    pub title: String,
    /// Changed files, by path.
    pub files: Vec<FileEdit>,
    /// What may also be affected and is not edited.
    pub notes: Vec<Note>,
    /// Errors refuse applying; warnings ask to review.
    pub conflicts: Vec<Conflict>,
    /// Where the cursor goes after applying.
    pub focus: Option<Focus>,
    /// What planning cost.
    pub stats: Stats,
}

impl Plan {
    /// Whether an error conflict refuses applying.
    pub fn is_blocked(&self) -> bool {
        self.conflicts.iter().any(|c| c.severity == Severity::Error)
    }

    /// Number of edits.
    pub fn edit_count(&self) -> usize {
        self.files.iter().map(|f| f.usages.len()).sum()
    }

    /// The file `rel` (before the refactoring).
    pub fn file(&self, rel: &str) -> Option<&FileEdit> {
        self.files.iter().find(|f| f.rel == rel)
    }

    /// What apply writes, as a C-17 change set: an edit is a modified file; a move is the
    /// old path removed and the new one created (so one undo also moves it back). Files in
    /// `exclude` are left out.
    pub fn change_set(&self, root: &Path, exclude: &BTreeSet<String>) -> ChangeSet {
        let mut files = Vec::new();
        for f in self.files.iter().filter(|f| !exclude.contains(&f.rel)) {
            let after: Arc<[u8]> = f.after_bytes().into();
            match &f.moved_to {
                Some(to) => {
                    files.push(FileChange {
                        rel: f.rel.clone(),
                        kind: ChangeKind::Deleted,
                        before: f.disk.clone(),
                        after: None,
                        executable: false,
                    });
                    files.push(FileChange {
                        rel: to.clone(),
                        kind: ChangeKind::Created,
                        before: None,
                        after: Some(after),
                        executable: false,
                    });
                }
                None => {
                    if f.disk.as_deref() == Some(&after[..]) {
                        continue;
                    }
                    files.push(FileChange {
                        rel: f.rel.clone(),
                        kind: ChangeKind::Modified,
                        before: f.disk.clone(),
                        after: Some(after),
                        executable: false,
                    });
                }
            }
        }
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        ChangeSet {
            root: root.to_path_buf(),
            files,
            stale: Vec::new(),
            skipped: Vec::new(),
        }
    }

    pub(crate) fn conflict(&mut self, severity: Severity, message: impl Into<String>) {
        self.conflicts.push(Conflict {
            severity,
            message: message.into(),
            rel: None,
            line: None,
        });
    }

    pub(crate) fn conflict_at(
        &mut self,
        severity: Severity,
        message: impl Into<String>,
        rel: &str,
        src: &str,
        at: usize,
    ) {
        self.conflicts.push(Conflict {
            severity,
            message: message.into(),
            rel: Some(rel.to_owned()),
            line: Some(syntax::line_col(src, at).0),
        });
    }

    pub(crate) fn note(&mut self, rel: &str, src: &str, at: usize, reason: impl Into<String>) {
        let (line, col) = syntax::line_col(src, at);
        let n = Note {
            rel: rel.to_owned(),
            line,
            col,
            excerpt: syntax::line_text(src, at).to_owned(),
            reason: reason.into(),
        };
        if !self.notes.contains(&n) {
            self.notes.push(n);
        }
    }

    /// Sorts files, notes and conflicts for display.
    pub(crate) fn finish(&mut self) {
        self.files.sort_by(|a, b| a.rel.cmp(&b.rel));
        self.notes
            .sort_by(|a, b| (&a.rel, a.line, a.col).cmp(&(&b.rel, b.line, b.col)));
        self.conflicts
            .sort_by(|a, b| b.severity.cmp(&a.severity).then(a.rel.cmp(&b.rel)));
        self.conflicts.dedup();
    }
}

/// Text edits to one file.
#[derive(Clone, Debug, Default)]
pub(crate) struct Edits {
    list: Vec<(Range<usize>, String, UsageKind)>,
}

impl Edits {
    pub fn push(&mut self, range: Range<usize>, text: impl Into<String>, kind: UsageKind) {
        self.list.push((range, text.into(), kind));
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The new text, and the usages; `Err` when two different edits overlap.
    pub fn apply(mut self, src: &str) -> Result<(String, Vec<Usage>), Range<usize>> {
        self.list.sort_by_key(|a| (a.0.start, a.0.end));
        self.list.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
        let mut out = String::with_capacity(src.len() + 64);
        let mut usages = Vec::with_capacity(self.list.len());
        let mut at = 0usize;
        for (r, t, k) in &self.list {
            if r.start < at {
                return Err(r.clone());
            }
            out.push_str(&src[at..r.start]);
            out.push_str(t);
            at = r.end;
            let (line, col) = syntax::line_col(src, r.start);
            usages.push(Usage {
                line,
                col,
                kind: *k,
                excerpt: syntax::line_text(src, r.start).to_owned(),
            });
        }
        out.push_str(&src[at..]);
        Ok((out, usages))
    }
}

/// Builds a file's edit (`None`: nothing changed and not moved).
pub(crate) fn file_edit(
    rel: &str,
    src: &Source,
    edits: Edits,
    moved_to: Option<String>,
    plan: &mut Plan,
) -> Option<FileEdit> {
    if edits.is_empty() && moved_to.is_none() {
        return None;
    }
    match edits.apply(&src.text) {
        Ok((after, usages)) => Some(FileEdit {
            rel: rel.to_owned(),
            moved_to,
            disk: src.disk.clone(),
            before: src.text.clone(),
            after: after.into(),
            bom: src.bom,
            unsaved: src.unsaved,
            usages,
        }),
        Err(r) => {
            plan.conflict_at(
                Severity::Error,
                "Two edits overlap here; the refactoring cannot be applied safely",
                rel,
                &src.text,
                r.start,
            );
            None
        }
    }
}

/// One file's plan, for single-file restructurings.
pub(crate) fn single(project: &Project, rel: &str) -> Result<Source, String> {
    project
        .read(rel)
        .ok_or_else(|| format!("{rel} cannot be read as UTF-8 text"))
}
