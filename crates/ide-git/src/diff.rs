//! Unified diff data for a diff view: hunks of context, removed and added lines with
//! their line numbers on both sides (ADR 0221).
//!
//! Lines are compared byte for byte (no hashing), with imara-diff's histogram algorithm
//! and its indent heuristic (git's defaults `--histogram` aside: git's default algorithm
//! is Myers, which `--diff-algorithm=myers` reproduces through [`Algorithm::Myers`]).
//! The line model is git's: a final line without `\n` is a line, an empty text has none.
//!
//! Invariants: hunks are sorted, separated by more than `2 × context` unchanged lines;
//! line numbers are 1-based as in unified diff headers; a hunk's `lines` index
//! [`FileDiff::lines`] and list its context, removed and added lines in display order.

use std::ops::Range;

use ide_doc::Rope;
use imara_diff::{Diff, InternedInput};

pub use imara_diff::Algorithm;

/// What a diff line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// Unchanged.
    Context,
    /// Only in the old text.
    Removed,
    /// Only in the new text.
    Added,
}

/// One displayed line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffLine {
    /// What it is.
    pub kind: LineKind,
    /// 1-based line number in the old text (`None` for added lines).
    pub old_line: Option<u32>,
    /// 1-based line number in the new text (`None` for removed lines).
    pub new_line: Option<u32>,
}

/// One hunk (`@@ -old_start,old_len +new_start,new_len @@`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    /// First old line (1-based; the line before the hunk when `old_len` is 0, as git).
    pub old_start: u32,
    /// Old lines in the hunk.
    pub old_len: u32,
    /// First new line (1-based; see `old_start`).
    pub new_start: u32,
    /// New lines in the hunk.
    pub new_len: u32,
    /// Its lines, as indices into [`FileDiff::lines`].
    pub lines: Range<usize>,
}

/// A computed diff of two texts. Holds both texts so line text can be shown.
#[derive(Clone, Debug)]
pub struct FileDiff {
    old: Vec<u8>,
    new: Vec<u8>,
    old_starts: Vec<u32>,
    new_starts: Vec<u32>,
    hunks: Vec<DiffHunk>,
    lines: Vec<DiffLine>,
    binary: bool,
}

/// Options.
#[derive(Clone, Copy, Debug)]
pub struct DiffOptions {
    /// Unchanged lines around each change (git's `-U`, default 3).
    pub context: u32,
    /// Algorithm (histogram by default).
    pub algorithm: Algorithm,
    /// Slide hunks to readable boundaries (git's `diff.indentHeuristic`, default on).
    pub indent_heuristic: bool,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions {
            context: 3,
            algorithm: Algorithm::Histogram,
            indent_heuristic: true,
        }
    }
}

fn line_starts(b: &[u8]) -> Vec<u32> {
    let mut v = Vec::with_capacity(b.len() / 32 + 1);
    let mut at = 0usize;
    while at < b.len() {
        v.push(at as u32);
        at = memchr::memchr(b'\n', &b[at..]).map_or(b.len(), |i| at + i + 1);
    }
    v
}

impl FileDiff {
    /// Diffs `old` against `new`. Binary content (git's NUL heuristic) gives a diff with no
    /// hunks and [`is_binary`](Self::is_binary) set.
    pub fn compute(old: &[u8], new: &[u8], options: DiffOptions) -> FileDiff {
        let mut d = FileDiff {
            old: old.to_vec(),
            new: new.to_vec(),
            old_starts: line_starts(old),
            new_starts: line_starts(new),
            hunks: Vec::new(),
            lines: Vec::new(),
            binary: crate::repo::is_binary(old) || crate::repo::is_binary(new),
        };
        if d.binary || old == new {
            return d;
        }
        let input = InternedInput::new(
            imara_diff::sources::byte_lines(old),
            imara_diff::sources::byte_lines(new),
        );
        let mut diff = Diff::compute(options.algorithm, &input);
        if options.indent_heuristic {
            diff.postprocess_lines(&input);
        } else {
            diff.postprocess_no_heuristic(&input);
        }
        d.build(&diff, options.context);
        d
    }

    /// A diff that only says "binary files differ".
    pub fn binary() -> FileDiff {
        FileDiff {
            old: Vec::new(),
            new: Vec::new(),
            old_starts: Vec::new(),
            new_starts: Vec::new(),
            hunks: Vec::new(),
            lines: Vec::new(),
            binary: true,
        }
    }

    /// Diffs a base against an editor buffer.
    pub fn compute_rope(old: &[u8], new: &Rope, options: DiffOptions) -> FileDiff {
        let mut buf = Vec::with_capacity(new.len());
        for c in new.chunks() {
            buf.extend_from_slice(c.as_bytes());
        }
        FileDiff::compute(old, &buf, options)
    }

    fn build(&mut self, diff: &Diff, context: u32) {
        let (n_old, n_new) = (self.old_starts.len() as u32, self.new_starts.len() as u32);
        let changes: Vec<imara_diff::Hunk> = diff.hunks().collect();
        let mut i = 0;
        while i < changes.len() {
            // Group changes whose gaps are at most 2 × context.
            let mut j = i;
            while j + 1 < changes.len()
                && changes[j + 1].before.start - changes[j].before.end <= 2 * context
            {
                j += 1;
            }
            let first = &changes[i];
            let last = &changes[j];
            let old_from = first.before.start.saturating_sub(context);
            let new_from = first.after.start - (first.before.start - old_from);
            let old_to = (last.before.end + context).min(n_old);
            let new_to = last.after.end + (old_to - last.before.end);
            let new_to = new_to.min(n_new);
            let start = self.lines.len();
            let (mut o, mut n) = (old_from, new_from);
            for c in &changes[i..=j] {
                while o < c.before.start {
                    self.push(LineKind::Context, Some(o), Some(n));
                    o += 1;
                    n += 1;
                }
                for k in c.before.clone() {
                    self.push(LineKind::Removed, Some(k), None);
                }
                for k in c.after.clone() {
                    self.push(LineKind::Added, None, Some(k));
                }
                o = c.before.end;
                n = c.after.end;
            }
            while o < old_to && n < new_to {
                self.push(LineKind::Context, Some(o), Some(n));
                o += 1;
                n += 1;
            }
            let (old_len, new_len) = (old_to - old_from, new_to - new_from);
            self.hunks.push(DiffHunk {
                // git: a hunk with no old lines starts at the line before it.
                old_start: if old_len == 0 { old_from } else { old_from + 1 },
                old_len,
                new_start: if new_len == 0 { new_from } else { new_from + 1 },
                new_len,
                lines: start..self.lines.len(),
            });
            i = j + 1;
        }
    }

    fn push(&mut self, kind: LineKind, old: Option<u32>, new: Option<u32>) {
        self.lines.push(DiffLine {
            kind,
            old_line: old.map(|l| l + 1),
            new_line: new.map(|l| l + 1),
        });
    }

    /// Hunks.
    pub fn hunks(&self) -> &[DiffHunk] {
        &self.hunks
    }

    /// All hunks' lines.
    pub fn lines(&self) -> &[DiffLine] {
        &self.lines
    }

    /// The old text (worktree form, no BOM).
    pub fn old_text(&self) -> &[u8] {
        &self.old
    }

    /// The new text.
    pub fn new_text(&self) -> &[u8] {
        &self.new
    }

    /// The bytes of old line `n` (1-based), with its `\n` when it has one.
    pub fn old_line(&self, n: u32) -> &[u8] {
        Self::side_line(&self.old, &self.old_starts, n)
    }

    /// Old lines in all.
    pub fn old_len(&self) -> u32 {
        self.old_starts.len() as u32
    }

    /// Whether either side is binary (no hunks computed).
    pub fn is_binary(&self) -> bool {
        self.binary
    }

    /// Whether the texts are identical.
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty() && !self.binary
    }

    /// Lines added and removed.
    pub fn stats(&self) -> (u32, u32) {
        let mut a = 0;
        let mut r = 0;
        for l in &self.lines {
            match l.kind {
                LineKind::Added => a += 1,
                LineKind::Removed => r += 1,
                LineKind::Context => {}
            }
        }
        (a, r)
    }

    fn side_line<'a>(text: &'a [u8], starts: &[u32], n: u32) -> &'a [u8] {
        let i = (n - 1) as usize;
        let s = starts[i] as usize;
        let e = starts.get(i + 1).map_or(text.len(), |&e| e as usize);
        &text[s..e]
    }

    /// The text of a line, including its `\n` if it has one.
    pub fn text(&self, line: &DiffLine) -> &[u8] {
        match (line.kind, line.old_line, line.new_line) {
            (LineKind::Added, _, Some(n)) => Self::side_line(&self.new, &self.new_starts, n),
            (_, Some(o), _) => Self::side_line(&self.old, &self.old_starts, o),
            (_, _, Some(n)) => Self::side_line(&self.new, &self.new_starts, n),
            _ => &[],
        }
    }

    /// The diff as unified text (`--- a/…`, `+++ b/…`, `@@ … @@`, `\ No newline at end of
    /// file`), byte-compatible with `git diff`'s hunks for the same algorithm.
    pub fn to_unified(&self, old_name: &str, new_name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        if self.binary {
            out.extend_from_slice(b"Binary files ");
            out.extend_from_slice(old_name.as_bytes());
            out.extend_from_slice(b" and ");
            out.extend_from_slice(new_name.as_bytes());
            out.extend_from_slice(b" differ\n");
            return out;
        }
        if self.hunks.is_empty() {
            return out;
        }
        out.extend_from_slice(b"--- ");
        out.extend_from_slice(old_name.as_bytes());
        out.extend_from_slice(b"\n+++ ");
        out.extend_from_slice(new_name.as_bytes());
        out.push(b'\n');
        let num = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(v.to_string().as_bytes());
        for h in &self.hunks {
            out.extend_from_slice(b"@@ -");
            num(&mut out, h.old_start);
            if h.old_len != 1 {
                out.push(b',');
                num(&mut out, h.old_len);
            }
            out.extend_from_slice(b" +");
            num(&mut out, h.new_start);
            if h.new_len != 1 {
                out.push(b',');
                num(&mut out, h.new_len);
            }
            out.extend_from_slice(b" @@\n");
            for l in &self.lines[h.lines.clone()] {
                out.push(match l.kind {
                    LineKind::Context => b' ',
                    LineKind::Removed => b'-',
                    LineKind::Added => b'+',
                });
                let t = self.text(l);
                out.extend_from_slice(t);
                if !t.ends_with(b"\n") {
                    out.extend_from_slice(b"\n\\ No newline at end of file\n");
                }
            }
        }
        out
    }
}

/// The new side of [`diff_file`].
#[derive(Clone, Copy, Debug)]
pub enum NewSide<'a> {
    /// The file on disk.
    Worktree,
    /// An editor buffer (unsaved changes included).
    Buffer(&'a Rope),
    /// The staged version (with `old = BaseSide::Head`: the staged diff).
    Index,
}

/// Diffs the file at `abs`: `old` (index or `HEAD`; empty when the path is not there)
/// against `new`. Texts are in worktree form without a UTF-8 BOM on both sides.
pub fn diff_file(
    repo: &crate::Repo,
    abs: &std::path::Path,
    old: crate::BaseSide,
    new: NewSide<'_>,
    options: DiffOptions,
) -> Result<FileDiff, crate::GitError> {
    use crate::BaseRead;
    let side_bytes = |side| -> Result<Option<Vec<u8>>, crate::GitError> {
        Ok(match repo.read_base(abs, side)? {
            BaseRead::Text(b) => Some(b.lines.bytes().to_vec()),
            BaseRead::Missing | BaseRead::Conflicted => Some(Vec::new()),
            // Binary or not a file: report binary.
            BaseRead::Binary | BaseRead::NotAFile => None,
        })
    };
    let Some(old_bytes) = side_bytes(old)? else {
        return Ok(FileDiff::binary());
    };
    match new {
        NewSide::Buffer(r) => {
            let mut b = Vec::with_capacity(r.len());
            for c in r.chunks() {
                b.extend_from_slice(c.as_bytes());
            }
            // As for the file on disk: in checkout form when git converts its endings.
            if let Some(rel) = repo.rel_path(abs)
                && let Some(form) = repo.checkout_form(rel.as_ref(), &b)
            {
                b = form;
            }
            Ok(FileDiff::compute(&old_bytes, &b, options))
        }
        NewSide::Worktree => {
            // As for a base: past the size cap the file counts as binary and is not read,
            // so an untracked 2 GB archive costs a stat, not 2 GB (ZED-30, ADR 1129).
            if std::fs::metadata(abs).is_ok_and(|m| m.len() > crate::repo::MAX_BASE_BYTES) {
                return Ok(FileDiff::binary());
            }
            let mut b = match std::fs::read(abs) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(crate::GitError::new(e.to_string())),
            };
            if let Some(rel) = repo.rel_path(abs)
                && let Some(form) = repo.checkout_form(rel.as_ref(), &b)
            {
                b = form;
            }
            if b.starts_with(b"\xEF\xBB\xBF") {
                b.drain(..3);
            }
            Ok(FileDiff::compute(&old_bytes, &b, options))
        }
        NewSide::Index => {
            let Some(new_bytes) = side_bytes(crate::BaseSide::Index)? else {
                return Ok(FileDiff::binary());
            };
            Ok(FileDiff::compute(&old_bytes, &new_bytes, options))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(old: &str, new: &str) -> String {
        String::from_utf8(
            FileDiff::compute(old.as_bytes(), new.as_bytes(), DiffOptions::default())
                .to_unified("a/f", "b/f"),
        )
        .unwrap()
    }

    #[test]
    fn basic_hunks() {
        assert_eq!(u("a\nb\nc\n", "a\nb\nc\n"), "");
        assert_eq!(
            u("a\nb\nc\n", "a\nB\nc\n"),
            "--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n"
        );
        assert_eq!(u("", "x\n"), "--- a/f\n+++ b/f\n@@ -0,0 +1 @@\n+x\n");
        assert_eq!(
            u("x", "x\n"),
            "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-x\n\\ No newline at end of file\n+x\n"
        );
    }

    #[test]
    fn context_groups() {
        let old: String = (0..30).map(line).collect();
        let mut new = old.replace("l5\n", "L5\n");
        new = new.replace("l20\n", "L20\n");
        let d = FileDiff::compute(old.as_bytes(), new.as_bytes(), DiffOptions::default());
        assert_eq!(d.hunks().len(), 2);
        assert_eq!((d.hunks()[0].old_start, d.hunks()[0].old_len), (3, 7));
        let new2 = old.replace("l5\n", "L5\n").replace("l10\n", "L10\n");
        let d = FileDiff::compute(old.as_bytes(), new2.as_bytes(), DiffOptions::default());
        assert_eq!(d.hunks().len(), 1);
        assert_eq!(d.stats(), (2, 2));
        let l = d.lines()[d.hunks()[0].lines.start + 3];
        assert_eq!((l.kind, d.text(&l)), (LineKind::Removed, &b"l5\n"[..]));
    }

    fn line(i: usize) -> String {
        let mut s = String::from("l");
        s.push_str(&i.to_string());
        s.push('\n');
        s
    }
}
