//! Narrowing a replacement to the bytes that actually differ (common prefix and suffix).

use ropey::{Rope, RopeSlice};

/// The text of a byte range as chunks, without allocating and without computing the
/// range's metrics when it lies in one leaf (the common case for keystrokes): ropey's
/// `slice()` summarizes the sliced range and its `chunks()` iterator allocates a node stack,
/// both far above the cost of a one-character edit (docs/perf/b-01-doc.md).
pub(crate) enum SliceChunks<'a> {
    One(Option<&'a str>),
    Many(ropey::iter::Chunks<'a>),
}

/// Chunks of `rope[range]`. `range` must be in bounds and on char boundaries.
pub(crate) fn range_chunks(rope: &Rope, range: std::ops::Range<usize>) -> SliceChunks<'_> {
    if range.is_empty() {
        return SliceChunks::One(None);
    }
    let (c, cs) = rope.chunk(range.start);
    if range.end <= cs + c.len() {
        return SliceChunks::One(Some(&c[range.start - cs..range.end - cs]));
    }
    SliceChunks::Many(rope.slice(range).chunks())
}

impl<'a> Iterator for SliceChunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        match self {
            SliceChunks::One(s) => s.take(),
            SliceChunks::Many(c) => c.next(),
        }
    }
}

/// Length of the longest common prefix of `a` and `b`, on a char boundary of both.
pub(crate) fn common_prefix(a: RopeSlice<'_>, b: RopeSlice<'_>) -> usize {
    let max = a.len().min(b.len());
    let mut n = 0;
    while n < max {
        let (ca, sa) = a.chunk(n);
        let (cb, sb) = b.chunk(n);
        let pa = &ca.as_bytes()[n - sa..];
        let pb = &cb.as_bytes()[n - sb..];
        let k = pa.len().min(pb.len()).min(max - n);
        if k == 0 {
            break;
        }
        if pa[..k] == pb[..k] {
            n += k;
            continue;
        }
        n += pa[..k]
            .iter()
            .zip(&pb[..k])
            .position(|(x, y)| x != y)
            .unwrap_or(k);
        break;
    }
    while n > 0 && !(a.is_char_boundary(n) && b.is_char_boundary(n)) {
        n -= 1;
    }
    n
}

/// Length of the longest common suffix of `a` and `b`, at most `max` bytes, on a char
/// boundary of both.
pub(crate) fn common_suffix(a: RopeSlice<'_>, b: RopeSlice<'_>, max: usize) -> usize {
    let max = max.min(a.len()).min(b.len());
    let (la, lb) = (a.len(), b.len());
    let mut n = 0;
    while n < max {
        // Chunks containing the byte just before the suffix found so far.
        let (ca, sa) = a.chunk(la - n - 1);
        let (cb, sb) = b.chunk(lb - n - 1);
        let pa = &ca.as_bytes()[..la - n - sa];
        let pb = &cb.as_bytes()[..lb - n - sb];
        let k = pa.len().min(pb.len()).min(max - n);
        if k == 0 {
            break;
        }
        let ta = &pa[pa.len() - k..];
        let tb = &pb[pb.len() - k..];
        if ta == tb {
            n += k;
            continue;
        }
        n += ta
            .iter()
            .rev()
            .zip(tb.iter().rev())
            .position(|(x, y)| x != y)
            .unwrap_or(k);
        break;
    }
    while n > 0 && !(a.is_char_boundary(la - n) && b.is_char_boundary(lb - n)) {
        n -= 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    #[test]
    fn prefix_suffix() {
        let a = Rope::from_str("hello wörld, how are you");
        let b = Rope::from_str("hello wörld! how are you");
        let p = common_prefix(a.slice(..), b.slice(..));
        assert_eq!(p, "hello wörld".len());
        let s = common_suffix(a.slice(..), b.slice(..), a.len() - p);
        assert_eq!(s, " how are you".len());
        // Differing inside a multi-byte char backs off to its start.
        let a = Rope::from_str("aé");
        let b = Rope::from_str("aè");
        assert_eq!(common_prefix(a.slice(..), b.slice(..)), 1);
        let a = Rope::from_str("éa");
        let b = Rope::from_str("èa");
        assert_eq!(common_suffix(a.slice(..), b.slice(..), 3), 1);
        // Identical.
        let a = Rope::from_str("same");
        assert_eq!(common_prefix(a.slice(..), a.slice(..)), 4);
        assert_eq!(common_suffix(a.slice(..), a.slice(..), 0), 0);
    }
}
