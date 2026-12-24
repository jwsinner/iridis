//! Line model shared by the marker engine and the diff view.
//!
//! A text of `n` LF line breaks has `n + 1` lines (ropey's `LineType::LF` count): each line
//! holds its bytes *including* its `\n`, and the last line is what follows the last `\n`
//! (empty when the text ends with one). Editor rows and line indices are therefore the
//! same numbers. `\r` stays part of a line's bytes, as in git's own line diff, except for a
//! path git converts line endings for (`eol`, `text`, `core.autocrlf`): there a `\r\n` ends a
//! line as `\n` does, so the hashes agree with `git diff` (`eol_blind`, ADR 1138).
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

/// The hash of a line ending in `\n` (`piece`), with `spanning` holding its start when it
/// began in an earlier chunk. `eol_blind`: a `\r\n` ending hashes as `\n`; `cr_withheld` is
/// a `\r` the earlier chunk ended with, not yet hashed.
fn end_line(
    spanning: Option<Xxh3Default>,
    cr_withheld: &mut bool,
    piece: &[u8],
    eol_blind: bool,
) -> u64 {
    let cr = std::mem::take(cr_withheld);
    let body = &piece[..piece.len() - 1];
    if !eol_blind || (!cr && !body.ends_with(b"\r")) {
        return match spanning {
            Some(mut h) => {
                if cr {
                    h.update(b"\r");
                }
                h.update(piece);
                h.digest()
            }
            None => hash_line(piece),
        };
    }
    let mut h = spanning.unwrap_or_default();
    if !body.is_empty() {
        // A withheld `\r` with more bytes after it was not the line's ending.
        if cr {
            h.update(b"\r");
        }
        h.update(body.strip_suffix(b"\r").unwrap_or(body));
    }
    h.update(b"\n");
    h.digest()
}

/// Line hashes and line start offsets of a byte buffer (`eol_blind`: see the module notes).
pub(crate) fn split_bytes(
    bytes: &[u8],
    hashes: &mut Vec<u64>,
    starts: &mut Vec<u32>,
    eol_blind: bool,
) {
    hashes.clear();
    starts.clear();
    let mut at = 0usize;
    let mut no_cr = false;
    for nl in memchr::memchr_iter(b'\n', bytes) {
        starts.push(at as u32);
        hashes.push(end_line(None, &mut no_cr, &bytes[at..=nl], eol_blind));
        at = nl + 1;
    }
    starts.push(at as u32);
    hashes.push(hash_line(&bytes[at..]));
}

/// Writes the hashes of lines `first..first + out.len()` of `text` into `out`.
///
/// Walks the rope's chunks once; a line inside one chunk is hashed in one call, a
/// line spanning chunks through a streaming hasher (same result: xxh3's streaming and
/// one-shot forms agree). Allocates nothing. `eol_blind`: see the module notes.
pub(crate) fn hash_rope_lines(text: &Rope, first: usize, out: &mut [u64], eol_blind: bool) {
    if out.is_empty() {
        return;
    }
    let start = text.line_to_byte_idx(first, LineType::LF);
    let end = text.line_to_byte_idx(first + out.len(), LineType::LF);
    let mut n = 0usize;
    // A line that started in an earlier chunk.
    let mut spanning: Option<Xxh3Default> = None;
    // A `\r` that ended a chunk mid-line, held back in case a `\n` follows (`eol_blind`).
    let mut cr_withheld = false;
    // `Rope::chunk` per chunk rather than a `Chunks` iterator: the iterator keeps its
    // tree path on the heap.
    let mut pos = start;
    while pos < end {
        let (chunk, chunk_start) = text.chunk(pos);
        let b = &chunk.as_bytes()[pos - chunk_start..(end - chunk_start).min(chunk.len())];
        pos += b.len();
        let mut at = 0usize;
        for nl in memchr::memchr_iter(b'\n', b) {
            out[n] = end_line(spanning.take(), &mut cr_withheld, &b[at..=nl], eol_blind);
            n += 1;
            at = nl + 1;
        }
        if at < b.len() {
            let rest = &b[at..];
            let h = spanning.get_or_insert_with(Xxh3Default::new);
            if std::mem::take(&mut cr_withheld) {
                h.update(b"\r");
            }
            match rest.strip_suffix(b"\r") {
                Some(r) if eol_blind => {
                    h.update(r);
                    cr_withheld = true;
                }
                _ => h.update(rest),
            }
        }
    }
    // The last line of the text has no `\n` (possibly empty).
    if n < out.len() {
        out[n] = match spanning.take() {
            Some(mut h) => {
                if cr_withheld {
                    h.update(b"\r");
                }
                h.digest()
            }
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
        hash_rope_lines(t, 0, &mut v, false);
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
            split_bytes(s.as_bytes(), &mut h, &mut st, false);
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
        split_bytes(s.as_bytes(), &mut h, &mut st, false);
        let r = Rope::from_str(&s);
        assert!(r.chunks().count() > 1);
        assert_eq!(rope_hashes(&r), h);
        let mut part = vec![0; 30];
        hash_rope_lines(&r, 100, &mut part, false);
        assert_eq!(&part[..], &h[100..130]);
    }

    /// ADR 1138: where git converts line endings, `\r\n` and `\n` end a line alike; a
    /// `\r` elsewhere, and a missing last line break, still count.
    #[test]
    fn eol_blind_hashes() {
        let blind = |s: &str| {
            let (mut h, mut st) = (Vec::new(), Vec::new());
            split_bytes(s.as_bytes(), &mut h, &mut st, true);
            let r = Rope::from_str(s);
            let mut v = vec![0; rope_lines(&r)];
            hash_rope_lines(&r, 0, &mut v, true);
            assert_eq!(v, h, "rope and bytes agree on {s:?}");
            h
        };
        assert_eq!(blind("a\r\nb\r\n"), blind("a\nb\n"));
        assert_eq!(blind("a\r\nb"), blind("a\nb"));
        assert_ne!(blind("a\rb\n"), blind("ab\n"));
        assert_ne!(blind("a\r\n"), blind("a\r\r\n"));
        assert_ne!(blind("a"), blind("a\n")[..1]);
        assert_eq!(blind("\r\n\r\n"), blind("\n\n"));
        // Not blind: the `\r` is part of the line.
        let (mut h, mut st) = (Vec::new(), Vec::new());
        split_bytes(b"a\r\n", &mut h, &mut st, false);
        assert_ne!(h, blind("a\n"));
        // Long CRLF lines across chunks, whatever ropey does at a `\r\n`.
        let mut crlf = String::new();
        let mut lf = String::new();
        for i in 0..300 {
            let l = "y".repeat(i * 5 + 1);
            crlf.push_str(&l);
            crlf.push_str("\r\n");
            lf.push_str(&l);
            lf.push('\n');
        }
        assert!(Rope::from_str(&crlf).chunks().count() > 1);
        assert_eq!(blind(&crlf), blind(&lf));
    }
}
