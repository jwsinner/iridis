//! Source positions: byte spans with line/column, and a line-start index.

/// A position in a document.
///
/// Invariants: `line` is 0-based; `col` is a 0-based **UTF-8 byte** offset from the start of
/// the line (tree-sitter's convention). Converting to UTF-16 or grapheme columns is the
/// caller's job (the GUI or the LSP layer).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    /// 0-based line number.
    pub line: u32,
    /// 0-based byte column within the line.
    pub col: u32,
}

impl Pos {
    /// Creates a position.
    pub const fn new(line: u32, col: u32) -> Self {
        Self { line, col }
    }

    pub(crate) fn from_point(p: tree_sitter::Point) -> Self {
        Self {
            line: p.row as u32,
            col: p.column as u32,
        }
    }

    pub(crate) fn to_point(self) -> tree_sitter::Point {
        tree_sitter::Point {
            row: self.line as usize,
            column: self.col as usize,
        }
    }
}

/// A range of source text: bytes plus start and end positions.
///
/// Invariants: `start_byte <= end_byte`; `start`/`end` are the positions of those bytes in the
/// same text; the range is half-open (`end_byte` is exclusive). Documents are limited to
/// `u32::MAX` bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// First byte (inclusive).
    pub start_byte: u32,
    /// One past the last byte (exclusive).
    pub end_byte: u32,
    /// Position of `start_byte`.
    pub start: Pos,
    /// Position of `end_byte`.
    pub end: Pos,
}

impl Span {
    /// The byte range as `usize`s, for slicing the source text.
    pub fn bytes(&self) -> std::ops::Range<usize> {
        self.start_byte as usize..self.end_byte as usize
    }

    /// Length in bytes.
    pub fn len(&self) -> u32 {
        self.end_byte - self.start_byte
    }

    /// True if the span covers no bytes.
    pub fn is_empty(&self) -> bool {
        self.start_byte == self.end_byte
    }

    /// True if `byte` lies inside the half-open range.
    pub fn contains_byte(&self, byte: u32) -> bool {
        self.start_byte <= byte && byte < self.end_byte
    }

    pub(crate) fn of(node: tree_sitter::Node<'_>) -> Self {
        Self {
            start_byte: node.start_byte() as u32,
            end_byte: node.end_byte() as u32,
            start: Pos::from_point(node.start_position()),
            end: Pos::from_point(node.end_position()),
        }
    }

    /// Span from the start of `a` to the end of `b`.
    pub(crate) fn join(a: Span, b: Span) -> Self {
        Self {
            start_byte: a.start_byte,
            end_byte: b.end_byte,
            start: a.start,
            end: b.end,
        }
    }
}

/// Byte offsets of line starts, kept in sync with a text under edits.
///
/// Invariants: `starts[0] == 0`; strictly increasing; `starts[i]` is the byte after the `i`-th
/// `'\n'`. A `"\r\n"` line ending counts as one break at the `'\n'` (tree-sitter's rows).
#[derive(Clone, Debug, Default)]
pub struct LineIndex {
    starts: Vec<u32>,
}

impl LineIndex {
    /// Builds the index for `text`.
    pub fn new(text: &str) -> Self {
        let mut idx = Self {
            starts: Vec::with_capacity(text.len() / 32 + 1),
        };
        idx.rebuild(text);
        idx
    }

    /// Recomputes the index for `text`, reusing the allocation.
    pub fn rebuild(&mut self, text: &str) {
        self.starts.clear();
        self.starts.push(0);
        push_line_starts(&mut self.starts, text.as_bytes(), 0);
    }

    /// Number of lines (a text with no `'\n'` has one line).
    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Byte offset where `line` starts, if the line exists.
    pub fn line_start(&self, line: u32) -> Option<u32> {
        self.starts.get(line as usize).copied()
    }

    /// Position of `byte` (clamped to the last line).
    pub fn pos(&self, byte: u32) -> Pos {
        let line = self.starts.partition_point(|&s| s <= byte) - 1;
        Pos {
            line: line as u32,
            col: byte - self.starts[line],
        }
    }

    /// Byte offset of `pos`; columns past the end of a line are not clamped.
    pub fn byte(&self, pos: Pos) -> u32 {
        let line = (pos.line as usize).min(self.starts.len() - 1);
        self.starts[line] + pos.col
    }

    /// Updates the index for replacing `old_start..old_end` with `new_text`.
    ///
    /// Must be called with the same edit applied to the text; costs O(lines after the edit)
    /// integer adds and allocates only if the number of lines grows past capacity.
    pub fn apply_edit(&mut self, old_start: u32, old_end: u32, new_text: &str) {
        // Lines starting inside (old_start, old_end] are removed.
        let first = self.starts.partition_point(|&s| s <= old_start);
        let last = self.starts.partition_point(|&s| s <= old_end);
        let delta = new_text.len() as i64 - (old_end - old_start) as i64;
        for s in &mut self.starts[last..] {
            *s = (*s as i64 + delta) as u32;
        }
        // Count new line starts first so the splice is a single memmove.
        let nb = new_text.as_bytes();
        let added = nb.iter().filter(|&&b| b == b'\n').count();
        let removed = last - first;
        let len = self.starts.len();
        if added > removed {
            let grow = added - removed;
            self.starts.resize(len + grow, 0);
            self.starts.copy_within(last..len, last + grow);
        } else if added < removed {
            self.starts.copy_within(last..len, first + added);
            self.starts.truncate(len - (removed - added));
        }
        let mut i = first;
        for (off, &b) in nb.iter().enumerate() {
            if b == b'\n' {
                self.starts[i] = old_start + off as u32 + 1;
                i += 1;
            }
        }
    }
}

fn push_line_starts(out: &mut Vec<u32>, bytes: &[u8], base: u32) {
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            out.push(base + i as u32 + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str, start: usize, end: usize, new: &str) {
        let mut idx = LineIndex::new(text);
        let mut t = text.to_owned();
        t.replace_range(start..end, new);
        idx.apply_edit(start as u32, end as u32, new);
        assert_eq!(
            idx.starts,
            LineIndex::new(&t).starts,
            "{text:?} {start}..{end} {new:?}"
        );
    }

    #[test]
    fn line_index_edits() {
        let t = "ab\ncd\nef\n";
        for s in 0..=t.len() {
            for e in s..=t.len() {
                for n in ["", "x", "\n", "x\ny\n", "\n\n\n"] {
                    check(t, s, e, n);
                }
            }
        }
    }

    #[test]
    fn pos_and_byte() {
        let idx = LineIndex::new("ab\ncd\n");
        assert_eq!(idx.pos(0), Pos::new(0, 0));
        assert_eq!(idx.pos(2), Pos::new(0, 2));
        assert_eq!(idx.pos(3), Pos::new(1, 0));
        assert_eq!(idx.pos(6), Pos::new(2, 0));
        assert_eq!(idx.byte(Pos::new(1, 1)), 4);
    }
}
