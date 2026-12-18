//! Line model shared by the marker engine and the diff view.
//!
//! A text of `n` LF line breaks has `n + 1` lines (ropey's `LineType::LF` count): each line
//! holds its bytes *including* its `\n`, and the last line is what follows the last `\n`
//! (empty when the text ends with one). Editor rows and line indices are therefore the
//! same numbers. `\r` stays part of a line's bytes, as in git's own line diff.
//!
//! Lines are compared through a 64-bit xxh3 hash of their bytes. The probability that two
//! different lines of one file collide is about `n² / 2^65` (10⁻¹¹ for a million lines);
//! a collision only makes one changed line look unchanged in the gutter. The diff view
//! ([`crate::diff`]) compares exact bytes instead.

use ide_doc::Rope;
use ide_doc::ropey::LineType;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

/// Hash of one line's bytes.
#[inline]
pub(crate) fn hash_line(bytes: &[u8]) -> u64 {
    xxh3_64(bytes)
}

/// Number of lines of `text` (line breaks + 1).
pub(crate) fn rope_lines(text: &Rope) -> usize {
    text.len_lines(LineType::LF)
}

/// Line hashes and line start offsets of a byte buffer.
pub(crate) fn split_bytes(bytes: &[u8], hashes: &mut Vec<u64>, starts: &mut Vec<u32>) {
    hashes.clear();
    starts.clear();
    let mut at = 0usize;
    for nl in memchr::memchr_iter(b'\n', bytes) {
        starts.push(at as u32);
        hashes.push(hash_line(&bytes[at..=nl]));
        at = nl + 1;
    }
    starts.push(at as u32);
    hashes.push(hash_line(&bytes[at..]));
}

/// Writes the hashes of lines `first..first + out.len()` of `text` into `out`.
///
/// Walks the rope's chunks once; a line inside one chunk is hashed in one call, a
/// line spanning chunks through a streaming hasher (same result: xxh3's streaming and
/// one-shot forms agree). Allocates nothing.
pub(crate) fn hash_rope_lines(text: &Rope, first: usize, out: &mut [u64]) {
    if out.is_empty() {
        return;
    }
    let start = text.line_to_byte_idx(first, LineType::LF);
    let end = text.line_to_byte_idx(first + out.len(), LineType::LF);
    let mut n = 0usize;
    // A line that started in an earlier chunk.
    let mut spanning: Option<Xxh3Default> = None;
    // `Rope::chunk` per chunk rather than a `Chunks` iterator: the iterator keeps its
    // tree path on the heap.
    let mut pos = start;
    while pos < end {
        let (chunk, chunk_start) = text.chunk(pos);
        let b = &chunk.as_bytes()[pos - chunk_start..(end - chunk_start).min(chunk.len())];
        pos += b.len();
        let mut at = 0usize;
        for nl in memchr::memchr_iter(b'\n', b) {
            let piece = &b[at..=nl];
            out[n] = match spanning.take() {
                Some(mut h) => {
                    h.update(piece);
                    h.digest()
                }
                None => hash_line(piece),
            };
            n += 1;
            at = nl + 1;
        }
        if at < b.len() {
            spanning
                .get_or_insert_with(Xxh3Default::new)
                .update(&b[at..]);
        }
    }
    // The last line of the text has no `\n` (possibly empty).
    if n < out.len() {
        out[n] = match spanning.take() {
            Some(h) => h.digest(),
            None => hash_line(b""),
        };
        n += 1;
    }
    debug_assert_eq!(n, out.len(), "line count mismatch");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rope_hashes(t: &Rope) -> Vec<u64> {
        let mut v = vec![0; rope_lines(t)];
        hash_rope_lines(t, 0, &mut v);
        v
    }

    #[test]
    fn rope_and_bytes_agree() {
        for s in [
            "",
            "a",
            "a\n",
            "a\nb",
            "a\r\nb\r\n",
            "\n\n\n",
            "x\ny\nz\n\nend",
        ] {
            let (mut h, mut st) = (Vec::new(), Vec::new());
            split_bytes(s.as_bytes(), &mut h, &mut st);
            let r = Rope::from_str(s);
            assert_eq!(rope_hashes(&r), h, "{s:?}");
            assert_eq!(h.len(), rope_lines(&r));
        }
    }

    #[test]
    fn lines_spanning_chunks() {
        // Long lines force ropey to split them across chunks.
        let mut s = String::new();
        for i in 0..200 {
            s.push_str(&"x".repeat(i * 7));
            s.push('\n');
        }
        let (mut h, mut st) = (Vec::new(), Vec::new());
        split_bytes(s.as_bytes(), &mut h, &mut st);
        let r = Rope::from_str(&s);
        assert!(r.chunks().count() > 1);
        assert_eq!(rope_hashes(&r), h);
        let mut part = vec![0; 30];
        hash_rope_lines(&r, 100, &mut part);
        assert_eq!(&part[..], &h[100..130]);
    }
}
