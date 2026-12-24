//! Gutter change markers for an open buffer: which rows are added, modified or have lines
//! deleted above them, compared with a base text (the index or `HEAD` version, see
//! [`crate::Repo::read_base`]).
//!
//! ```text
//! base lines  (hashes, fixed)        ──┐
//!                                       ├─ hunks: sorted, disjoint (base range, row range)
//! buffer rows (hashes, kept in step) ──┘
//! ```
//!
//! [`LineMarkers::new`] diffs the whole text once (imara-diff's histogram algorithm, git's
//! default for readable hunks). Each later change re-hashes only the rows it touched and
//! re-diffs a window: the touched rows widened to the hunks they meet. Rows outside the
//! window keep their alignment (they and their base lines did not change), so the result is
//! still a correct diff of the whole text; it may differ from a fresh whole-text diff only in
//! where an ambiguous hunk boundary falls. [`LineMarkers::recompute`] re-runs the whole diff
//! (after the base changed, or when [`LineMarkers::needs_recompute`] says a window was too
//! different to diff in bounds).
//!
//! Invariants:
//! - `rows.len()` is the text's line count ([`crate::lines`]); `hunks` are sorted by row and
//!   base line, never overlap, and are separated by at least one unchanged line.
//! - Outside hunks, row `r` equals base line `r + offset` where `offset` is the
//!   `base_end - row_end` of the last hunk before `r` (0 before the first).
//! - [`LineMarkers::update`] allocates nothing once its buffers have grown to the file's
//!   size (`tests/allocs.rs`).

use std::ops::Range;
use std::sync::Arc;

use ide_doc::Rope;

use crate::lines::{hash_rope_lines, rope_lines, split_bytes};
use crate::myers::{Myers, Run};

/// One changed region: base lines `base` were replaced by buffer rows `rows`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// First base line.
    pub base_start: u32,
    /// One past the last base line (`== base_start` for a pure insertion).
    pub base_end: u32,
    /// First buffer row.
    pub row_start: u32,
    /// One past the last row (`== row_start` for a pure deletion).
    pub row_end: u32,
}

impl Hunk {
    /// The marker kind for this hunk's rows.
    pub fn kind(&self) -> MarkerKind {
        match (
            self.base_start == self.base_end,
            self.row_start == self.row_end,
        ) {
            (true, _) => MarkerKind::Added,
            (false, true) => MarkerKind::Deleted,
            (false, false) => MarkerKind::Modified,
        }
    }

    /// Base lines.
    pub fn base_lines(&self) -> Range<u32> {
        self.base_start..self.base_end
    }

    /// Buffer rows.
    pub fn rows(&self) -> Range<u32> {
        self.row_start..self.row_end
    }

    fn from_run(r: Run) -> Hunk {
        Hunk {
            base_start: r.a_start,
            base_end: r.a_end,
            row_start: r.b_start,
            row_end: r.b_end,
        }
    }
}

/// What a gutter marker shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkerKind {
    /// Rows not in the base.
    Added,
    /// Rows that replace base lines.
    Modified,
    /// Base lines removed between two rows: drawn on the top edge of `rows.start` (the
    /// bottom edge of the last row when `rows.start` is the line count).
    Deleted,
}

/// One gutter marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    /// What to draw.
    pub kind: MarkerKind,
    /// Rows covered; empty for [`MarkerKind::Deleted`].
    pub rows: Range<u32>,
}

/// The bytes a text change left untouched: the first `prefix` bytes and the last `suffix`
/// bytes are identical before and after it. Cheap to compute on the UI thread and to send
/// with a rope clone to wherever the markers are updated; two changes merge with
/// [`ByteChange::merge`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteChange {
    /// Unchanged leading bytes.
    pub prefix: usize,
    /// Unchanged trailing bytes.
    pub suffix: usize,
}

impl ByteChange {
    /// No change.
    pub const NONE: ByteChange = ByteChange {
        prefix: usize::MAX,
        suffix: usize::MAX,
    };

    /// The change made by sequential edits `(start, old_end, inserted_len)`, each in the
    /// coordinates of the text the previous one produced (ide-doc's [`ide_doc::Edit`]
    /// order), starting from a text of `old_len` bytes.
    pub fn from_edits(
        old_len: usize,
        edits: impl IntoIterator<Item = (usize, usize, usize)>,
    ) -> ByteChange {
        let mut c = ByteChange::NONE;
        let mut len = old_len;
        for (start, old_end, ins) in edits {
            c.prefix = c.prefix.min(start);
            c.suffix = c.suffix.min(len.saturating_sub(old_end));
            len = len - (old_end - start) + ins;
        }
        c
    }

    /// The change made by ide-doc edits (see [`ide_doc::Changes::Edits`]).
    pub fn from_doc_edits<'a>(
        old_len: usize,
        edits: impl IntoIterator<Item = ide_doc::Edit<'a>>,
    ) -> ByteChange {
        ByteChange::from_edits(
            old_len,
            edits
                .into_iter()
                .map(|e| (e.start, e.old_end, e.text.len())),
        )
    }

    /// `self` followed by `next`.
    pub fn merge(self, next: ByteChange) -> ByteChange {
        ByteChange {
            prefix: self.prefix.min(next.prefix),
            suffix: self.suffix.min(next.suffix),
        }
    }

    /// Whether nothing changed.
    pub fn is_none(&self) -> bool {
        *self == ByteChange::NONE
    }
}

/// The base text a buffer is compared with: its bytes, line starts and line hashes.
///
/// Built once per base blob and shared (`Arc`) by every view of the same file.
#[derive(Debug)]
pub struct BaseLines {
    bytes: Arc<[u8]>,
    starts: Vec<u32>,
    hashes: Vec<u64>,
    /// git converts this path's line endings, so `\r\n` and `\n` end a line alike (ADR 1138).
    eol_blind: bool,
}

impl BaseLines {
    /// Splits `bytes` (worktree form: what the file would contain if checked out, without a
    /// UTF-8 byte order mark, as ide-doc holds text).
    pub fn new(bytes: Arc<[u8]>) -> BaseLines {
        BaseLines::with_eol(bytes, false)
    }

    /// [`BaseLines::new`] for a path git converts line endings for (`eol_blind`): a buffer
    /// with the other endings differs from it only where `git diff` says (ADR 1138).
    pub fn with_eol(bytes: Arc<[u8]>, eol_blind: bool) -> BaseLines {
        let (mut hashes, mut starts) = (Vec::new(), Vec::new());
        split_bytes(&bytes, &mut hashes, &mut starts, eol_blind);
        BaseLines {
            bytes,
            starts,
            hashes,
            eol_blind,
        }
    }

    /// Whether `\r\n` and `\n` end a line alike.
    pub fn eol_blind(&self) -> bool {
        self.eol_blind
    }

    /// Number of lines.
    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    /// Always false: a text has at least one (possibly empty) line.
    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    /// The bytes of line `i`, including its `\n`.
    pub fn line(&self, i: u32) -> &[u8] {
        let i = i as usize;
        let s = self.starts[i] as usize;
        let e = self
            .starts
            .get(i + 1)
            .map_or(self.bytes.len(), |&e| e as usize);
        &self.bytes[s..e]
    }

    /// The bytes of lines `r` (for a hunk's "show original" popup or a revert).
    pub fn lines(&self, r: Range<u32>) -> &[u8] {
        if r.start >= r.end {
            return &[];
        }
        let s = self.starts[r.start as usize] as usize;
        let e = self
            .starts
            .get(r.end as usize)
            .map_or(self.bytes.len(), |&e| e as usize);
        &self.bytes[s..e]
    }

    /// The whole base text.
    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }
}

/// Change markers of one buffer against one base.
#[derive(Debug)]
pub struct LineMarkers {
    base: Arc<BaseLines>,
    rows: Vec<u64>,
    len_bytes: usize,
    hunks: Vec<Hunk>,
    // Reused buffers.
    myers: Myers,
    runs: Vec<Run>,
    needs_recompute: bool,
}

impl LineMarkers {
    /// Markers for `text` against `base`; diffs the whole text (histogram).
    pub fn new(base: Arc<BaseLines>, text: &Rope) -> LineMarkers {
        let mut m = LineMarkers {
            base,
            rows: Vec::new(),
            len_bytes: 0,
            hunks: Vec::new(),
            myers: Myers::default(),
            runs: Vec::new(),
            needs_recompute: false,
        };
        m.recompute(text);
        m
    }

    /// The base.
    pub fn base(&self) -> &Arc<BaseLines> {
        &self.base
    }

    /// Replaces the base (the index or `HEAD` changed) and re-diffs.
    pub fn set_base(&mut self, base: Arc<BaseLines>, text: &Rope) {
        self.base = base;
        self.recompute(text);
    }

    /// Re-hashes every row and re-diffs the whole text (histogram). Costs a pass over the
    /// text and an O(N) diff in the common case; meant for background threads.
    pub fn recompute(&mut self, text: &Rope) {
        let n = rope_lines(text);
        self.rows.clear();
        self.rows.resize(n, 0);
        hash_rope_lines(text, 0, &mut self.rows, self.base.eol_blind);
        self.len_bytes = text.len();
        self.hunks.clear();
        histogram(&self.base.hashes, &self.rows, &mut self.hunks);
        self.needs_recompute = false;
    }

    /// Brings the markers up to date with `text`, which differs from the text of the last
    /// call only inside `change`. Re-hashes the touched rows and re-diffs a window.
    pub fn update(&mut self, text: &Rope, change: ByteChange) {
        if change.is_none() {
            return;
        }
        let new_len = text.len();
        let limit = self.len_bytes.min(new_len);
        let prefix = change.prefix.min(limit);
        let suffix = change.suffix.min(limit - prefix);
        let old_lines = self.rows.len();
        let new_lines = rope_lines(text);
        let first = text.byte_to_line_idx(prefix, ide_doc::ropey::LineType::LF);
        let last_new = text.byte_to_line_idx(new_len - suffix, ide_doc::ropey::LineType::LF);
        // Lines after the one holding the suffix's start are the same, counted from the end.
        let last_old = old_lines - (new_lines - last_new);
        let (new_end, old_end) = (last_new + 1, last_old + 1);
        debug_assert!(first <= last_old + 1 && first <= new_end);
        self.splice_rows(text, first, old_end, new_end);
        self.len_bytes = new_len;
        self.rediff(first as u32, old_end as u32, new_end as u32);
    }

    /// [`update`](Self::update) from ide-doc edits (sequential, in the coordinates of the
    /// previous text).
    pub fn apply_edits<'a>(
        &mut self,
        text: &Rope,
        edits: impl IntoIterator<Item = ide_doc::Edit<'a>>,
    ) {
        let c = ByteChange::from_doc_edits(self.len_bytes, edits);
        self.update(text, c);
    }

    /// Whether a window was too different to diff in bounds and was marked as one replaced
    /// block; [`recompute`](Self::recompute) (on a background thread) gives the precise hunks.
    pub fn needs_recompute(&self) -> bool {
        self.needs_recompute
    }

    /// All hunks, sorted.
    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    /// Number of rows (the text's line count).
    pub fn rows(&self) -> u32 {
        self.rows.len() as u32
    }

    /// The hunks touching `rows` (deletions at `rows.start..=rows.end` included), for
    /// painting the visible part of the gutter. O(log hunks + visible hunks).
    pub fn markers(&self, rows: Range<u32>) -> impl Iterator<Item = Marker> + '_ {
        let from = self.hunks.partition_point(|h| h.row_end < rows.start);
        self.hunks[from..]
            .iter()
            .take_while(move |h| {
                h.row_start < rows.end || (h.row_start == rows.end && h.row_start == h.row_end)
            })
            .map(|h| Marker {
                kind: h.kind(),
                rows: h.rows(),
            })
    }

    /// The hunk covering `row`, or a deletion right above it.
    pub fn hunk_at(&self, row: u32) -> Option<&Hunk> {
        let i = self.hunks.partition_point(|h| h.row_end < row);
        self.hunks.get(i).filter(|h| {
            (h.row_start <= row && row < h.row_end) || (h.row_start == row && h.row_end == row)
        })
    }

    /// Next hunk starting after `row` (for "next change" navigation).
    pub fn next_hunk(&self, row: u32) -> Option<&Hunk> {
        let i = self.hunks.partition_point(|h| h.row_start <= row);
        self.hunks.get(i)
    }

    /// Previous hunk ending before `row`.
    pub fn prev_hunk(&self, row: u32) -> Option<&Hunk> {
        let i = self
            .hunks
            .partition_point(|h| h.row_end.max(h.row_start + 1) <= row);
        i.checked_sub(1).map(|i| &self.hunks[i])
    }

    /// Rows `[first, old_end)` of the old text became rows `[first, new_end)` of `text`.
    fn splice_rows(&mut self, text: &Rope, first: usize, old_end: usize, new_end: usize) {
        let old_n = self.rows.len();
        let grow = new_end as isize - old_end as isize;
        if grow > 0 {
            self.rows.resize(old_n + grow as usize, 0);
            self.rows.copy_within(old_end..old_n, new_end);
        } else if grow < 0 {
            self.rows.copy_within(old_end..old_n, new_end);
            self.rows.truncate((old_n as isize + grow) as usize);
        }
        hash_rope_lines(
            text,
            first,
            &mut self.rows[first..new_end],
            self.base.eol_blind,
        );
    }

    /// Re-diffs the window around old rows `[first, old_end)` (now `[first, new_end)`).
    fn rediff(&mut self, first: u32, old_end: u32, new_end: u32) {
        let delta = new_end as i64 - old_end as i64;
        // Hunks touching the changed rows (adjacent ones included, so they can merge).
        let i0 = self.hunks.partition_point(|h| h.row_end < first);
        let i1 = i0 + self.hunks[i0..].partition_point(|h| h.row_start <= old_end);
        let offset_before = if i0 > 0 {
            let h = &self.hunks[i0 - 1];
            h.base_end as i64 - h.row_end as i64
        } else {
            0
        };
        let (w0, b0) = match self.hunks.get(i0) {
            Some(h) if i0 < i1 && h.row_start <= first => (h.row_start, h.base_start),
            _ => (first, (first as i64 + offset_before) as u32),
        };
        let offset_after = if i1 > i0 {
            let h = &self.hunks[i1 - 1];
            h.base_end as i64 - h.row_end as i64
        } else {
            offset_before
        };
        let (w1, b1) = match i1.checked_sub(1).map(|i| &self.hunks[i]) {
            Some(h) if i1 > i0 && h.row_end >= old_end => (h.row_end, h.base_end),
            _ => (old_end, (old_end as i64 + offset_after) as u32),
        };
        let w1_new = (w1 as i64 + delta) as u32;
        let base = &self.base.hashes[b0 as usize..b1 as usize];
        let rows = &self.rows[w0 as usize..w1_new as usize];
        self.runs.clear();
        if !self.myers.diff(base, rows, b0, w0, &mut self.runs) {
            self.runs.push(Run {
                a_start: b0,
                a_end: b1,
                b_start: w0,
                b_end: w1_new,
            });
            self.needs_recompute = true;
        }
        // Shift the hunks after the window, then replace the window's hunks.
        for h in &mut self.hunks[i1..] {
            h.row_start = (h.row_start as i64 + delta) as u32;
            h.row_end = (h.row_end as i64 + delta) as u32;
        }
        let new_n = self.runs.len();
        let old_n = i1 - i0;
        let len = self.hunks.len();
        if new_n > old_n {
            let blank = Hunk::from_run(self.runs[0]);
            self.hunks.resize(len + new_n - old_n, blank);
            self.hunks.copy_within(i1..len, i0 + new_n);
        } else if new_n < old_n {
            self.hunks.copy_within(i1..len, i0 + new_n);
            self.hunks.truncate(len - (old_n - new_n));
        }
        for (slot, r) in self.hunks[i0..i0 + new_n].iter_mut().zip(&self.runs) {
            *slot = Hunk::from_run(*r);
        }
        self.coalesce(i0.saturating_sub(1), (i0 + new_n + 1).min(self.hunks.len()));
    }

    /// Merges hunks in `range` that touch (no unchanged line between them).
    fn coalesce(&mut self, from: usize, to: usize) {
        let mut i = from;
        let mut to = to;
        while i + 1 < to {
            let (a, b) = (self.hunks[i], self.hunks[i + 1]);
            if a.row_end >= b.row_start && a.base_end >= b.base_start {
                self.hunks[i] = Hunk {
                    base_start: a.base_start,
                    base_end: b.base_end,
                    row_start: a.row_start,
                    row_end: b.row_end,
                };
                self.hunks.remove(i + 1);
                to -= 1;
            } else {
                i += 1;
            }
        }
    }

    #[cfg(test)]
    fn check_invariants(&self) {
        let mut row = 0u32;
        let mut base = 0u32;
        for h in &self.hunks {
            assert!(
                h.row_start >= row && h.base_start >= base,
                "{:?}",
                self.hunks
            );
            assert_eq!(h.row_start - row, h.base_start - base, "{:?}", self.hunks);
            for k in 0..h.row_start - row {
                assert_eq!(
                    self.rows[(row + k) as usize],
                    self.base.hashes[(base + k) as usize]
                );
            }
            assert!(h.row_start < h.row_end || h.base_start < h.base_end);
            row = h.row_end;
            base = h.base_end;
        }
        assert_eq!(self.rows.len() as u32 - row, self.base.len() as u32 - base);
    }
}

/// Whole-text diff with imara-diff's histogram algorithm (git's `--histogram`); hunks
/// appended to `out`.
fn histogram(base: &[u64], rows: &[u64], out: &mut Vec<Hunk>) {
    use imara_diff::{Algorithm, Diff, InternedInput};
    let mut input: InternedInput<u64> = InternedInput::default();
    input.reserve(base.len() as u32, rows.len() as u32);
    input.update_before(base.iter().copied());
    input.update_after(rows.iter().copied());
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_no_heuristic(&input);
    out.extend(diff.hunks().map(|h| Hunk {
        base_start: h.before.start,
        base_end: h.before.end,
        row_start: h.after.start,
        row_end: h.after.end,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(s: &str) -> Arc<BaseLines> {
        Arc::new(BaseLines::new(Arc::from(s.as_bytes())))
    }

    fn kinds(m: &LineMarkers) -> Vec<(MarkerKind, Range<u32>)> {
        m.markers(0..u32::MAX).map(|k| (k.kind, k.rows)).collect()
    }

    /// Applies a single edit to `text` and the markers, then checks invariants and that the
    /// incremental hunks describe the text exactly.
    fn edit(m: &mut LineMarkers, text: &mut Rope, start: usize, end: usize, ins: &str) {
        let old_len = text.len();
        text.remove(start..end);
        text.insert(start, ins);
        m.update(
            text,
            ByteChange::from_edits(old_len, [(start, end, ins.len())]),
        );
        m.check_invariants();
        let fresh = LineMarkers::new(m.base.clone(), text);
        assert_eq!(fresh.rows, m.rows);
    }

    #[test]
    fn whole_file_kinds() {
        let b = base("a\nb\nc\nd\n");
        let m = LineMarkers::new(b.clone(), &Rope::from_str("a\nB\nc\nd\nnew\n"));
        assert_eq!(
            kinds(&m),
            vec![(MarkerKind::Modified, 1..2), (MarkerKind::Added, 4..5)]
        );
        let m = LineMarkers::new(b, &Rope::from_str("a\nd\n"));
        assert_eq!(kinds(&m), vec![(MarkerKind::Deleted, 1..1)]);
        assert_eq!(m.hunk_at(1).map(|h| h.base_lines()), Some(1..3));
        assert_eq!(m.base().lines(1..3), b"b\nc\n");
    }

    #[test]
    fn typing_inside_a_line_and_back() {
        let b = base("one\ntwo\nthree\n");
        let mut t = Rope::from_str("one\ntwo\nthree\n");
        let mut m = LineMarkers::new(b, &t);
        assert!(m.hunks().is_empty());
        edit(&mut m, &mut t, 5, 5, "X");
        assert_eq!(kinds(&m), vec![(MarkerKind::Modified, 1..2)]);
        edit(&mut m, &mut t, 5, 6, "");
        assert!(m.hunks().is_empty());
    }

    #[test]
    fn newline_insert_delete_and_paste() {
        let src: String = (0..50).map(format_line).collect();
        let b = base(&src);
        let mut t = Rope::from_str(&src);
        let mut m = LineMarkers::new(b, &t);
        // New line after line 10.
        let at = t.line_to_byte_idx(11, ide_doc::ropey::LineType::LF);
        edit(&mut m, &mut t, at, at, "inserted\n");
        assert_eq!(kinds(&m), vec![(MarkerKind::Added, 11..12)]);
        // Delete lines 20..23.
        let s = t.line_to_byte_idx(20, ide_doc::ropey::LineType::LF);
        let e = t.line_to_byte_idx(23, ide_doc::ropey::LineType::LF);
        edit(&mut m, &mut t, s, e, "");
        assert_eq!(
            kinds(&m),
            vec![(MarkerKind::Added, 11..12), (MarkerKind::Deleted, 20..20)]
        );
        // Paste 5 lines in the middle of line 30.
        let p = t.line_to_byte_idx(30, ide_doc::ropey::LineType::LF) + 2;
        edit(&mut m, &mut t, p, p, "p1\np2\np3\np4\np5\n");
        assert_eq!(m.hunks().len(), 3);
        // Undo everything by restoring the original text in one replacement.
        let len = t.len();
        edit(&mut m, &mut t, 0, len, &src);
        assert!(m.hunks().is_empty());
    }

    #[test]
    fn edits_merging_hunks_and_at_the_ends() {
        let src: String = (0..20).map(format_line).collect();
        let mut t = Rope::from_str(&src);
        let mut m = LineMarkers::new(base(&src), &t);
        // Two hunks two lines apart, then edit the line between them.
        for line in [5usize, 7, 6] {
            let at = t.line_to_byte_idx(line, ide_doc::ropey::LineType::LF);
            edit(&mut m, &mut t, at, at + 1, "Z");
        }
        assert_eq!(kinds(&m), vec![(MarkerKind::Modified, 5..8)]);
        // Start and end of the text, including removing the final newline.
        edit(&mut m, &mut t, 0, 0, "head\n");
        let len = t.len();
        edit(&mut m, &mut t, len - 1, len, "");
        let len = t.len();
        edit(&mut m, &mut t, len, len, "\ntail");
        let len = t.len();
        edit(&mut m, &mut t, 0, len, "");
        assert_eq!(m.rows(), 1);
    }

    #[test]
    fn random_edits_stay_consistent() {
        let src: String = (0..200).map(|i| format_line(i % 37)).collect();
        let mut t = Rope::from_str(&src);
        let mut m = LineMarkers::new(base(&src), &t);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let pieces = ["", "x", "\n", "line\n", "a\nb\n", "fn() do\nend\n"];
        for _ in 0..2000 {
            let len = t.len();
            let s = rnd(len + 1);
            let e = (s + rnd(12)).min(len);
            let ins = pieces[rnd(pieces.len())];
            // Keep the text on char boundaries (ASCII only here).
            edit(&mut m, &mut t, s, e, ins);
        }
    }

    #[test]
    fn byte_change_merges() {
        let a = ByteChange::from_edits(100, [(10, 12, 5), (50, 50, 1)]);
        assert_eq!(
            a,
            ByteChange {
                prefix: 10,
                suffix: 53
            }
        );
        let b = ByteChange::from_edits(104, [(90, 104, 0)]); // the text is 104 bytes now
        assert_eq!(
            a.merge(b),
            ByteChange {
                prefix: 10,
                suffix: 0
            }
        );
    }

    fn format_line(i: usize) -> String {
        let mut s = String::from("  def f");
        s.push_str(&i.to_string());
        s.push_str("(x), do: x\n");
        s
    }
}
