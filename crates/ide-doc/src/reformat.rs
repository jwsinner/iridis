//! A formatter's output applied to a buffer as **one minimal edit** (ticket C-07, ADR 0361).
//!
//! A formatter (Expert or `mix format`) returns the whole formatted text. Replacing the
//! buffer with it would move every cursor to the start, drop every diagnostic and gutter
//! marker, and store two copies of the file in the undo history. [`Reformat::plan`] instead
//! diffs the formatted text against the buffer by lines (imara-diff's histogram algorithm,
//! as ide-git), keeps the changed hunks (all of them, or only those touching a selection),
//! and returns the single byte range to replace and its replacement, narrowed to the bytes
//! that differ. [`Reformat::map`] moves an offset of the old text to where the same token
//! is in the new one, so cursors and selections stay on the code they were on.
//!
//! Everything here is a pure function of the two texts: run it off the UI thread.

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};

use crate::text::LineEnding;

/// One changed region, as absolute byte ranges: `old` in the buffer before the edit, `new`
/// in the buffer after it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hunk {
    old: Range<usize>,
    new: Range<usize>,
}

/// One edit that takes a buffer to its formatted text (or to the formatted text of a
/// selection's lines). Made by [`Reformat::plan`].
#[derive(Clone, Debug)]
pub struct Reformat {
    range: Range<usize>,
    text: String,
    /// Applied hunks in order (old offsets in the buffer, new offsets in the result).
    hunks: Vec<Hunk>,
    /// The applied hunks' text in the result, concatenated (for [`Reformat::map`]).
    new_text: String,
    /// Where each hunk's text starts in `new_text`.
    new_at: Vec<usize>,
    old_lines: usize,
}

impl Reformat {
    /// The edit taking `old` to `formatted`, or `None` if nothing would change.
    ///
    /// With `keep`, a byte range of `old` (a selection), only the hunks touching the lines
    /// it covers are applied; an empty range keeps the hunks touching its line. The other
    /// lines stay as they are, so the result is `old` with just those lines formatted.
    ///
    /// `old` and `formatted` must be the complete texts; offsets are UTF-8 bytes.
    pub fn plan(old: &str, formatted: &str, keep: Option<Range<usize>>) -> Option<Reformat> {
        if old == formatted {
            return None;
        }
        let ob = old.as_bytes();
        let nb = formatted.as_bytes();
        // Common prefix and suffix first: most of a formatted file is untouched, and the
        // line diff below then only sees the changed middle.
        let prefix = common_prefix(ob, nb);
        let suffix = common_suffix(&ob[prefix..], &nb[prefix..]);
        // Widen to whole lines, the line diff's unit (the prefix is identical in both, so
        // the line start is too; the suffix likewise for the line end).
        let start = ob[..prefix]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        let old_end = ob.len() - suffix;
        let end = if old_end == 0 || ob[old_end - 1] == b'\n' {
            old_end
        } else {
            ob[old_end..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(ob.len(), |i| old_end + i + 1)
        };
        let new_end = end + nb.len() - ob.len();
        let os = &ob[start..end];
        let ns = &nb[start..new_end];

        let input = InternedInput::new(
            imara_diff::sources::byte_lines(os),
            imara_diff::sources::byte_lines(ns),
        );
        let mut diff = Diff::compute(Algorithm::Histogram, &input);
        diff.postprocess_lines(&input);
        let old_starts = line_starts(os, start);
        let new_starts = line_starts(ns, start);

        // Lines a selection covers, as an old byte range of whole lines.
        let keep = keep.map(|r| {
            let a = r.start.min(ob.len());
            let b = r.end.clamp(a, ob.len());
            let ls = ob[..a]
                .iter()
                .rposition(|&c| c == b'\n')
                .map_or(0, |i| i + 1);
            // A selection ending at a line start does not include that line.
            let b = if b > a && ob[b - 1] == b'\n' {
                b - 1
            } else {
                b
            };
            let le = ob[b..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(ob.len(), |i| b + i);
            ls..le
        });

        let mut hunks = Vec::new();
        let mut pieces = Vec::new();
        for h in diff.hunks() {
            split_hunk(
                ob,
                nb,
                &old_starts,
                &new_starts,
                h.before.start as usize..h.before.end as usize,
                h.after.start as usize..h.after.end as usize,
                &mut pieces,
            );
        }
        for (o, n) in pieces {
            if let Some(k) = &keep {
                // Touching: overlapping the selected lines, or an insertion at their edge.
                let touches = if o.is_empty() {
                    o.start >= k.start && o.start <= k.end + 1
                } else {
                    o.start <= k.end && o.end > k.start
                };
                if !touches {
                    continue;
                }
            }
            hunks.push(Hunk { old: o, new: n });
        }
        let (first, last) = (hunks.first()?.old.start, hunks.last()?.old.end);

        // The replacement for first..last: new text for kept hunks, old text in between.
        let mut text = String::with_capacity(last - first + 64);
        let mut new_text = String::new();
        let mut new_at = Vec::with_capacity(hunks.len());
        let mut at = first;
        let mut delta: isize = 0;
        for h in &mut hunks {
            text.push_str(&old[at..h.old.start]);
            text.push_str(&formatted[h.new.clone()]);
            new_at.push(new_text.len());
            new_text.push_str(&formatted[h.new.clone()]);
            at = h.old.end;
            // Re-express `new` in result offsets (it was an offset into `formatted`, which
            // differs from the result when hunks were skipped).
            let len = h.new.len();
            let s = (h.old.start as isize + delta) as usize;
            delta += len as isize - h.old.len() as isize;
            h.new = s..s + len;
        }
        text.push_str(&old[at..last]);

        // Narrow to the bytes that differ (e.g. only the first line's indentation).
        let mut range = first..last;
        let p = common_prefix(&ob[range.clone()], text.as_bytes());
        let s = common_suffix(&ob[range.start + p..range.end], &text.as_bytes()[p..]);
        text.truncate(text.len() - s);
        text.drain(..p);
        range = range.start + p..range.end - s;
        if range.is_empty() && text.is_empty() {
            return None;
        }
        let old_lines = old_starts.len().saturating_sub(1);
        Some(Reformat {
            range,
            text,
            hunks,
            new_text,
            new_at,
            old_lines,
        })
    }

    /// The byte range of the old text to replace.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// The replacement for [`range`](Self::range).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Number of changed regions (line hunks) applied.
    pub fn hunks(&self) -> usize {
        self.hunks.len()
    }

    /// Lines the line diff compared (the changed middle of the file), for logs.
    pub fn compared_lines(&self) -> usize {
        self.old_lines
    }

    /// The edit as its changed regions, in order: each region's byte range in `old` (the
    /// text the plan was made from) and its replacement, narrowed to the bytes that differ.
    /// Applying them (last first, so earlier offsets hold) gives the same text as
    /// [`apply`](Self::apply); a region may reach a few bytes outside
    /// [`range`](Self::range), where the one edit's narrowing slid a repeated character
    /// (deleting one of two blank lines). For consumers
    /// that redo work in proportion to an edit's size, such as an incremental parser: the
    /// one edit spans from the first change to the last, the regions only what changed.
    pub fn pieces<'a>(
        &'a self,
        old: &'a str,
    ) -> impl ExactSizeIterator<Item = (Range<usize>, &'a str)> + 'a {
        self.hunks.iter().zip(&self.new_at).map(move |(h, &at)| {
            let (a, b) = (&old[h.old.clone()], &self.new_text[at..at + h.new.len()]);
            let p = common_prefix(a.as_bytes(), b.as_bytes());
            let q = common_suffix(&a.as_bytes()[p..], &b.as_bytes()[p..]);
            (h.old.start + p..h.old.end - q, &b[p..b.len() - q])
        })
    }

    /// `old` with the edit applied (tests, and callers without an editor).
    pub fn apply(&self, old: &str) -> String {
        let mut s = String::with_capacity(old.len() + self.text.len());
        s.push_str(&old[..self.range.start]);
        s.push_str(&self.text);
        s.push_str(&old[self.range.end..]);
        s
    }

    /// Where byte offset `old` of the old text is after the edit: unchanged lines shift by
    /// the size change before them; inside a changed region the offset follows the code,
    /// counting non-whitespace characters (formatters mostly move whitespace): an offset
    /// just before a token stays just before it, one after a token stays after it, and one
    /// in indentation or on a removed blank line moves to the next token. `old` must be on
    /// a char boundary of `old_text`, the text the plan was made from.
    pub fn map(&self, old_text: &str, old: usize) -> usize {
        let mut delta: isize = 0;
        for (i, h) in self.hunks.iter().enumerate() {
            if old < h.old.start {
                break;
            }
            if old < h.old.end {
                let start = self.new_at[i];
                let new = &self.new_text[start..start + h.new.len()];
                return h.new.start + map_in(&old_text[h.old.clone()], old - h.old.start, new);
            }
            delta += h.new.len() as isize - h.old.len() as isize;
        }
        (old as isize + delta).max(0) as usize
    }
}

/// Offset in `new` (a changed region's new text) matching offset `at` of `old` (its old
/// text), by the count of non-whitespace characters before it.
fn map_in(old: &str, at: usize, new: &str) -> usize {
    let before = &old[..at];
    let want = before.chars().filter(|c| !c.is_whitespace()).count();
    let tokens = |n: usize| {
        new.char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .nth(n)
    };
    // Just before a token: just before the same token.
    if old[at..].chars().next().is_some_and(|c| !c.is_whitespace()) {
        return tokens(want).map_or(new.len(), |(i, _)| i);
    }
    // After a token: just after it, unless a line break lies between it and the offset
    // (indentation, a blank line): then at the next token.
    let gap = &before[before.trim_end_matches(char::is_whitespace).len()..];
    let q = match want {
        0 => 0,
        n => match tokens(n - 1) {
            Some((i, c)) => i + c.len_utf8(),
            None => return new.len(),
        },
    };
    if gap.contains('\n') || want == 0 {
        return tokens(want).map_or(new.len(), |(i, _)| i.max(q));
    }
    q
}

/// Converts a formatter's `\n` line breaks to `ending` (formatters print `\n`; a CRLF file
/// keeps CRLF). Returns `None` when nothing changes.
pub fn with_line_ending(formatted: &str, ending: LineEnding) -> Option<String> {
    if ending == LineEnding::Lf || !formatted.contains('\n') {
        return None;
    }
    let mut out = String::with_capacity(formatted.len() + formatted.len() / 32);
    let mut prev = '\0';
    for c in formatted.chars() {
        if c == '\n' && prev != '\r' {
            out.push('\r');
        }
        out.push(c);
        prev = c;
    }
    Some(out)
}

/// Splits a hunk (line ranges into `old_starts`/`new_starts`) into byte-range pieces: line
/// pairs at its start and end that differ only in whitespace become a piece each (a
/// formatter's typical change, so a selection formats just its lines and offsets map line
/// by line); the rest stays one piece.
fn split_hunk(
    ob: &[u8],
    nb: &[u8],
    old_starts: &[usize],
    new_starts: &[usize],
    mut o: Range<usize>,
    mut n: Range<usize>,
    out: &mut Vec<(Range<usize>, Range<usize>)>,
) {
    let line = |starts: &[usize], i: usize| starts[i]..starts[i + 1];
    let same = |a: Range<usize>, b: Range<usize>| {
        let x = ob[a].iter().filter(|c| !c.is_ascii_whitespace());
        let y = nb[b].iter().filter(|c| !c.is_ascii_whitespace());
        x.eq(y)
    };
    let mut tail = Vec::new();
    while !o.is_empty() && !n.is_empty() {
        let (a, b) = (line(old_starts, o.start), line(new_starts, n.start));
        if !same(a.clone(), b.clone()) {
            break;
        }
        out.push((a, b));
        o.start += 1;
        n.start += 1;
    }
    while !o.is_empty() && !n.is_empty() {
        let (a, b) = (line(old_starts, o.end - 1), line(new_starts, n.end - 1));
        if !same(a.clone(), b.clone()) {
            break;
        }
        tail.push((a, b));
        o.end -= 1;
        n.end -= 1;
    }
    if !o.is_empty() || !n.is_empty() {
        out.push((
            old_starts[o.start]..old_starts[o.end],
            new_starts[n.start]..new_starts[n.end],
        ));
    }
    out.extend(tail.into_iter().rev());
}

/// Start offset (plus `base`) of every line of `s`, and one past the end.
fn line_starts(s: &[u8], base: usize) -> Vec<usize> {
    let mut v = Vec::with_capacity(s.len() / 32 + 2);
    v.push(base);
    for i in memchr::memchr_iter(b'\n', s) {
        if i + 1 < s.len() {
            v.push(base + i + 1);
        }
    }
    v.push(base + s.len());
    v
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let mut n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    // Back off to a char boundary (both are UTF-8 and equal up to `n`).
    while n > 0 && n < a.len() && (a[n] & 0xC0) == 0x80 {
        n -= 1;
    }
    n
}

fn common_suffix(a: &[u8], b: &[u8]) -> usize {
    let mut n = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    // The suffix must start on a char boundary.
    while n > 0 && n < a.len() && (a[a.len() - n] & 0xC0) == 0x80 {
        n -= 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str =
        "defmodule X do\ndef a(  x ),do: x\n  def b,   do: 2\n\n\n  def c, do: 3\nend\n";
    const NEW: &str = "defmodule X do\n  def a(x), do: x\n  def b, do: 2\n\n  def c, do: 3\nend\n";

    #[test]
    fn whole_document() {
        let r = Reformat::plan(OLD, NEW, None).unwrap();
        assert_eq!(r.apply(OLD), NEW);
        // Narrowed: the first line and the last two are untouched.
        assert!(r.range().start >= "defmodule X do\n".len());
        assert!(r.range().end <= OLD.len() - "  def c, do: 3\nend\n".len());
        assert!(Reformat::plan(NEW, NEW, None).is_none());
    }

    #[test]
    fn selection_keeps_other_lines() {
        // Select inside `def b`: only its line is formatted.
        let at = OLD.find("def b").unwrap() + 2;
        let r = Reformat::plan(OLD, NEW, Some(at..at)).unwrap();
        let out = r.apply(OLD);
        assert!(out.contains("def a(  x ),do: x"), "{out}");
        assert!(out.contains("  def b, do: 2\n"), "{out}");
        // A selection of lines that are already formatted changes nothing.
        let at = OLD.find("def c").unwrap();
        assert!(Reformat::plan(OLD, NEW, Some(at..at + 3)).is_none());
    }

    #[test]
    fn offsets_follow_the_code() {
        let r = Reformat::plan(OLD, NEW, None).unwrap();
        let new = r.apply(OLD);
        // Cursor before `x` inside `a(  x )`.
        let o = OLD.find("x ),").unwrap();
        assert_eq!(&new[r.map(OLD, o)..r.map(OLD, o) + 4], "x), ");
        // Cursor at the start of the unindented `def a` line lands on `def`.
        let o = OLD.find("def a").unwrap();
        assert_eq!(&new[r.map(OLD, o)..r.map(OLD, o) + 5], "def a");
        // Unchanged line after the hunks shifts by the size change.
        let o = OLD.find("def c").unwrap();
        assert_eq!(&new[r.map(OLD, o)..r.map(OLD, o) + 5], "def c");
        // Before the hunks: unchanged.
        assert_eq!(r.map(OLD, 3), 3);
        assert_eq!(r.map(OLD, OLD.len()), new.len());
    }

    #[test]
    fn crlf() {
        assert_eq!(
            with_line_ending("a\nb\r\nc", LineEnding::CrLf).unwrap(),
            "a\r\nb\r\nc"
        );
        assert!(with_line_ending("a\nb", LineEnding::Lf).is_none());
    }

    #[test]
    fn multibyte_boundaries() {
        let old = "é = 1\nü  =  2\n";
        let new = "é = 1\nü = 2\n";
        let r = Reformat::plan(old, new, None).unwrap();
        assert_eq!(r.apply(old), new);
        let old = "aé\n";
        let new = "aè\n";
        let r = Reformat::plan(old, new, None).unwrap();
        assert_eq!(r.apply(old), new);
        assert_eq!(r.range(), 1..3);
    }

    #[test]
    fn no_trailing_newline() {
        let old = "a(  1 )";
        let new = "a(1)\n";
        let r = Reformat::plan(old, new, None).unwrap();
        assert_eq!(r.apply(old), new);
        let r = Reformat::plan(new, old, None).unwrap();
        assert_eq!(r.apply(new), old);
    }
}
