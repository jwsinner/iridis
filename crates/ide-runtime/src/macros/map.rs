//! Mapping between an expansion's text and the macro's source (ADRs 0502, 0503).
//!
//! The expander prints the expansion twice: the clean text the panel shows, and a marked
//! text in which every tracked fragment is wrapped in a marker call, `__ir__(<id>, <node>)`
//! (or `__ih__(<id>, <call>)` for an unquoted function name). The printer is the same, so
//! the two texts hold the same tokens; only the markers and the layout (line breaks,
//! indentation, and the brackets of a keyword list that became a marker's last argument)
//! differ. [`align`] walks both texts once, skipping whitespace, the markers' own text and
//! unmatched brackets, and records where each marker's content lands in the clean text.
//!
//! Positions from the Elixir side are one-based lines and one-based columns counted in
//! characters (Unicode scalar values), as Elixir's tokenizer counts them; [`LineIndex`]
//! turns them into byte offsets.

use std::ops::Range;

/// A marker call found in the marked text (positions as Elixir reports them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawMarker {
    /// The marker's ID (indexes the expansion's annotations).
    pub id: u32,
    /// `__ih__`: the marked content is a call whose *name* is the fragment.
    pub head: bool,
    /// Line of the marker call's name.
    pub line: u32,
    /// Column of the marker call's name.
    pub column: u32,
    /// Line of its closing parenthesis.
    pub close_line: u32,
    /// Column of its closing parenthesis.
    pub close_column: u32,
}

/// Byte offsets of line starts, for one-based (line, character column) positions.
#[derive(Clone, Debug)]
pub struct LineIndex<'a> {
    text: &'a str,
    starts: Vec<u32>,
}

impl<'a> LineIndex<'a> {
    /// Indexes `text` (one pass).
    pub fn new(text: &'a str) -> Self {
        let mut starts = Vec::with_capacity(text.len() / 32 + 1);
        starts.push(0);
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i as u32 + 1);
            }
        }
        LineIndex { text, starts }
    }

    /// The byte offset of one-based `line` and one-based character `column`, clamped to the
    /// line's end; `None` for a line past the end (or line 0).
    pub fn offset(&self, line: u32, column: u32) -> Option<u32> {
        let ix = (line as usize).checked_sub(1)?;
        let start = *self.starts.get(ix)? as usize;
        let end = self
            .starts
            .get(ix + 1)
            .map_or(self.text.len(), |&e| e as usize);
        let line_text = &self.text[start..end];
        let want = column.saturating_sub(1) as usize;
        let at = line_text
            .char_indices()
            .nth(want)
            .map_or(line_text.trim_end_matches('\n').len(), |(i, _)| i);
        Some((start + at) as u32)
    }

    /// The one-based line of byte `offset`.
    pub fn line_of(&self, offset: u32) -> u32 {
        match self.starts.binary_search(&offset) {
            Ok(i) => i as u32 + 1,
            Err(i) => i as u32,
        }
    }
}

/// Where each marker's content is in the clean text: `(id, range)` pairs in marker order.
/// Markers whose position cannot be found, or that come after the point where the two texts
/// stopped agreeing, are left out (a fragment without a highlight, never a wrong one).
pub fn align(marked: &str, clean: &str, markers: &[RawMarker]) -> Vec<(u32, Range<u32>)> {
    #[derive(Clone, Copy)]
    enum Ev {
        Open { at: usize, end: usize, slot: usize },
        Close { at: usize, slot: usize },
    }
    let index = LineIndex::new(marked);
    let mb = marked.as_bytes();
    let mut events: Vec<Ev> = Vec::with_capacity(markers.len() * 2);
    // Per marker: (start in clean, end in clean); usize::MAX while unknown.
    let mut spans: Vec<(usize, usize)> = vec![(usize::MAX, usize::MAX); markers.len()];
    for (slot, m) in markers.iter().enumerate() {
        let (Some(open), Some(close)) = (
            index.offset(m.line, m.column),
            index.offset(m.close_line, m.close_column),
        ) else {
            continue;
        };
        let (open, close) = (open as usize, close as usize);
        let Some(end) = open_end(mb, open) else {
            continue;
        };
        if close >= mb.len() || mb[close] != b')' || close < end {
            continue;
        }
        events.push(Ev::Open {
            at: open,
            end,
            slot,
        });
        events.push(Ev::Close { at: close, slot });
    }
    // Opens before closes at the same position cannot happen (an open has text); sort by
    // position, closes of inner markers first when two closes are adjacent (they are not
    // at the same byte).
    events.sort_by_key(|e| match *e {
        Ev::Open { at, .. } | Ev::Close { at, .. } => at,
    });
    let cb = clean.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);
    let mut ev = 0usize;
    let mut pending: Vec<usize> = Vec::new();
    let mut last_end = 0usize;
    let mut broken = false;
    loop {
        if ev < events.len() {
            match events[ev] {
                Ev::Open { at, end, slot } if at == i => {
                    pending.push(slot);
                    i = end;
                    ev += 1;
                    continue;
                }
                Ev::Close { at, slot } if at == i => {
                    if let Some(p) = pending.iter().position(|&s| s == slot) {
                        // Opened but nothing matched since: an empty fragment here.
                        pending.swap_remove(p);
                        spans[slot] = (j, j);
                    } else if spans[slot].0 != usize::MAX {
                        spans[slot].1 = last_end;
                    }
                    i += 1;
                    ev += 1;
                    continue;
                }
                Ev::Open { at, .. } | Ev::Close { at, .. } if at < i => {
                    // Skipped over (inside another marker's own text): drop it.
                    ev += 1;
                    continue;
                }
                _ => {}
            }
        }
        if i >= mb.len() {
            break;
        }
        if mb[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        while j < cb.len() && cb[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= cb.len() {
            // The clean text is done: only parentheses the marked print added may be left
            // (`use(...)` for `use ...`), with marker closes between them.
            if matches!(mb[i], b'[' | b']' | b'(' | b')') {
                i += 1;
                continue;
            }
            broken = true;
            break;
        }
        if mb[i] == cb[j] {
            for s in pending.drain(..) {
                spans[s].0 = j;
            }
            i += 1;
            j += 1;
            last_end = j;
        } else if matches!(cb[j], b'[' | b']' | b'(' | b')') {
            j += 1;
        } else if matches!(mb[i], b'[' | b']' | b'(' | b')') {
            i += 1;
        } else {
            broken = true;
            break;
        }
    }
    let _ = broken;
    let mut out = Vec::with_capacity(markers.len());
    for (slot, m) in markers.iter().enumerate() {
        let (s, e) = spans[slot];
        if s == usize::MAX || e == usize::MAX || e < s {
            continue;
        }
        let range = if m.head {
            let n = cb[s..e]
                .iter()
                .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'?' || b == b'!')
                .count();
            s..s + n.max(1).min(e - s)
        } else {
            s..e
        };
        out.push((m.id, range.start as u32..range.end as u32));
    }
    out
}

/// The end of a marker's opening text `__ir__(<digits>,` (and the whitespace after it) that
/// starts at `at`, or `None` if `at` does not hold one.
fn open_end(b: &[u8], at: usize) -> Option<usize> {
    let name = b.get(at..at + 7)?;
    if name != b"__ir__(" && name != b"__ih__(" {
        return None;
    }
    let mut k = at + 7;
    let skip_ws = |k: &mut usize| {
        while *k < b.len() && b[*k].is_ascii_whitespace() {
            *k += 1;
        }
    };
    skip_ws(&mut k);
    let digits = k;
    while k < b.len() && b[k].is_ascii_digit() {
        k += 1;
    }
    if k == digits {
        return None;
    }
    skip_ws(&mut k);
    if b.get(k) != Some(&b',') {
        return None;
    }
    k += 1;
    Some(k)
}

/// Index of the innermost (shortest) range containing `offset`. Ranges are half-open; an
/// empty range is hit at its start.
pub fn innermost(ranges: &[Range<u32>], offset: u32) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, r) in ranges.iter().enumerate() {
        if r.start <= offset && offset < r.end.max(r.start + 1) {
            match best {
                Some(b) if ranges[b].end - ranges[b].start <= r.end - r.start => {}
                _ => best = Some(i),
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: u32, head: bool, l: u32, c: u32, cl: u32, cc: u32) -> RawMarker {
        RawMarker {
            id,
            head,
            line: l,
            column: c,
            close_line: cl,
            close_column: cc,
        }
    }

    fn slice<'a>(t: &'a str, r: &Range<u32>) -> &'a str {
        &t[r.start as usize..r.end as usize]
    }

    #[test]
    fn line_index_counts_characters() {
        let t = "aé b\nxyz\n";
        let ix = LineIndex::new(t);
        assert_eq!(ix.offset(1, 1), Some(0));
        assert_eq!(ix.offset(1, 3), Some(3)); // after "aé" (é is two bytes)
        assert_eq!(ix.offset(2, 2), Some(7));
        assert_eq!(ix.offset(2, 99), Some(9)); // clamped to the line's end
        assert_eq!(ix.offset(4, 1), None);
        assert_eq!(ix.line_of(7), 2);
        assert_eq!(ix.line_of(0), 1);
    }

    #[test]
    fn aligns_a_literal_and_a_head() {
        // As printed for `defconst :max_rate_bps, 500`.
        let clean = "def max_rate_bps() do\n  500\nend";
        let marked = "def __ih__(0, max_rate_bps()) do\n  __ir__(1, 500)\nend";
        let m = [mk(0, true, 1, 5, 1, 29), mk(1, false, 2, 3, 2, 16)];
        let got = align(marked, clean, &m);
        assert_eq!(got.len(), 2);
        assert_eq!(slice(clean, &got[0].1), "max_rate_bps");
        assert_eq!(slice(clean, &got[1].1), "500");
    }

    #[test]
    fn keyword_brackets_and_parens_may_differ() {
        // A marker around a keyword list in a non-last position loses the brackets; a marker
        // around an operator expression loses the parentheses.
        let clean = "foo([a: 1], 2) * (x + y)";
        let marked = "foo(__ir__(0, a: 1), 2) * __ir__(1, x + y)";
        let m = [mk(0, false, 1, 5, 1, 19), mk(1, false, 1, 27, 1, 42)];
        let got = align(marked, clean, &m);
        assert_eq!(slice(clean, &got[0].1), "a: 1");
        assert_eq!(slice(clean, &got[1].1), "x + y");
    }

    #[test]
    fn nested_markers_and_layout_changes() {
        let clean = "Bar.baz(x, :hello)";
        let marked = "__ir__(\n  0,\n  Bar.baz(__ir__(1, x), :hello)\n)";
        let m = [mk(0, false, 1, 1, 4, 1), mk(1, false, 3, 11, 3, 22)];
        let got = align(marked, clean, &m);
        assert_eq!(got.len(), 2);
        assert_eq!(slice(clean, &got[0].1), "Bar.baz(x, :hello)");
        assert_eq!(slice(clean, &got[1].1), "x");
    }

    #[test]
    fn parens_added_at_the_very_end() {
        // `use Foo, a: 1` printed inside a marker gets parentheses: the clean text ends
        // before them (ShopWeb's `unquote(verified_routes())`).
        let clean = "import Plug.Conn\n\nuse Foo,\n  a: 1";
        let marked = "import Plug.Conn\n\n__ir__(\n  0,\n  use(Foo,\n    a: 1\n  )\n)";
        let m = [mk(0, false, 3, 1, 8, 1)];
        let got = align(marked, clean, &m);
        assert_eq!(got.len(), 1);
        assert_eq!(slice(clean, &got[0].1), "use Foo,\n  a: 1");
    }

    #[test]
    fn multibyte_text_and_strings() {
        let clean = "IO.puts(\"héllo wörld\", x)";
        let marked = "IO.puts(__ir__(0, \"héllo wörld\"), __ir__(1, x))";
        // Columns count characters: the second marker starts after 2 two-byte characters.
        let m = [mk(0, false, 1, 9, 1, 32), mk(1, false, 1, 35, 1, 46)];
        let got = align(marked, clean, &m);
        assert_eq!(slice(clean, &got[0].1), "\"héllo wörld\"");
        assert_eq!(slice(clean, &got[1].1), "x");
    }

    #[test]
    fn a_disagreement_drops_later_markers_only() {
        let clean = "a(x)\nb(y)";
        let marked = "a(__ir__(0, x))\nc(__ir__(1, y))";
        let m = [mk(0, false, 1, 3, 1, 14), mk(1, false, 2, 3, 2, 14)];
        let got = align(marked, clean, &m);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, 0);
        assert_eq!(slice(clean, &got[0].1), "x");
    }

    #[test]
    fn bad_positions_are_ignored() {
        let clean = "x";
        let marked = "__ir__(0, x)";
        // Wrong column (not at a marker), close not at a parenthesis, line past the end.
        let m = [
            mk(0, false, 1, 2, 1, 12),
            mk(1, false, 1, 1, 1, 11),
            mk(2, false, 9, 1, 9, 2),
        ];
        assert!(align(marked, clean, &m).is_empty());
    }

    #[test]
    fn innermost_prefers_the_smallest() {
        let r = [0..10, 2..5, 3..4, 20..20];
        assert_eq!(innermost(&r, 3), Some(2));
        assert_eq!(innermost(&r, 2), Some(1));
        assert_eq!(innermost(&r, 9), Some(0));
        assert_eq!(innermost(&r, 20), Some(3));
        assert_eq!(innermost(&r, 15), None);
    }
}
