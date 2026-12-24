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

    /// The new text, and the usages; `Err` when two different edits overlap. In a file
    /// whose line breaks are mostly CRLF, the edits' line breaks become CRLF too (JB-14,
    /// ADR 1112): the refactorings build their text with `\n`.
    pub fn apply(mut self, src: &str) -> Result<(String, Vec<Usage>), Range<usize>> {
        self.list.sort_by_key(|a| (a.0.start, a.0.end));
        self.list.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
        let crlf = crlf(src);
        let mut out = String::with_capacity(src.len() + 64);
        let mut usages = Vec::with_capacity(self.list.len());
        let mut at = 0usize;
        for (r, t, k) in &self.list {
            if r.start < at {
                return Err(r.clone());
            }
            out.push_str(&src[at..r.start]);
            if crlf {
                out.push_str(&to_crlf(t));
            } else {
                out.push_str(t);
            }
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

impl Edits {
    /// Where offset `o` of the text [`apply`](Self::apply) would give without converting
    /// line breaks is in the text it gives: the same, unless `src` is a CRLF file and edits
    /// before `o` hold `\n`s (a refactoring's cursor target, computed with `\n`s).
    pub fn map_converted(&self, src: &str, o: usize) -> usize {
        if !crlf(src) {
            return o;
        }
        let mut list = self.list.clone();
        list.sort_by_key(|a| (a.0.start, a.0.end));
        list.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
        let mut shift: isize = 0;
        let mut added = 0;
        for (r, t, _) in &list {
            let start = (r.start as isize + shift) as usize;
            if o < start {
                break;
            }
            let end = start + t.len();
            added += bare_lf(&t[..o.min(end) - start]);
            if o <= end {
                break;
            }
            shift += t.len() as isize - r.len() as isize;
        }
        o + added
    }
}

/// Whether `src`'s line breaks are mostly CRLF pairs (more CRLF than bare LF).
pub(crate) fn crlf(src: &str) -> bool {
    let b = src.as_bytes();
    let all = memchr::memchr_iter(b'\n', b).count();
    let pairs = memchr::memmem::find_iter(b, b"\r\n").count();
    pairs > all - pairs
}

/// The `\n`s of `t` not preceded by `\r`.
fn bare_lf(t: &str) -> usize {
    let b = t.as_bytes();
    memchr::memchr_iter(b'\n', b)
        .filter(|&i| i == 0 || b[i - 1] != b'\r')
        .count()
}

/// `t` with each bare `\n` made `\r\n`.
fn to_crlf(t: &str) -> std::borrow::Cow<'_, str> {
    if bare_lf(t) == 0 {
        return std::borrow::Cow::Borrowed(t);
    }
    let mut out = String::with_capacity(t.len() + 16);
    let mut prev = '\0';
    for c in t.chars() {
        if c == '\n' && prev != '\r' {
            out.push('\r');
        }
        out.push(c);
        prev = c;
    }
    std::borrow::Cow::Owned(out)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// JB-14 (ADR 1112): a multi-line edit in a CRLF file adds CRLF lines, and offsets
    /// computed with `\n`s move with the added `\r`s.
    #[test]
    fn edits_in_a_crlf_file_add_crlf_lines() {
        let src = "defmodule A do\r\n  def f, do: 1\r\nend\r\n";
        let at = src.find("end").unwrap();
        let mut e = Edits::default();
        e.push(at..at, "  def g do\n    2\n  end\n", UsageKind::Code);
        e.push(0..0, "# a\n", UsageKind::Code);
        let o = 4 + at + "  def g do\n    ".len();
        let mapped = e.map_converted(src, o);
        let (after, _) = e.apply(src).unwrap();
        assert_eq!(
            after,
            "# a\r\ndefmodule A do\r\n  def f, do: 1\r\n  def g do\r\n    2\r\n  end\r\nend\r\n"
        );
        assert_eq!(&after[mapped..mapped + 1], "2");
        // An LF file is left as it is, and so are offsets.
        let lf = src.replace("\r\n", "\n");
        let mut e = Edits::default();
        e.push(0..0, "# a\n", UsageKind::Code);
        assert_eq!(e.map_converted(&lf, 9), 9);
        assert_eq!(e.apply(&lf).unwrap().0, format!("# a\n{lf}"));
    }
}
