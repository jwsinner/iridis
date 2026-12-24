//! Encoding and line endings of a document's bytes, and text positions.

/// How the document's text is stored on disk.
///
/// The text in memory never contains the byte order mark; saving writes it back when the
/// file had one, so a file round-trips byte for byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Encoding {
    /// UTF-8 without a byte order mark.
    #[default]
    Utf8,
    /// UTF-8 starting with the byte order mark `EF BB BF`.
    Utf8Bom,
}

impl Encoding {
    /// The bytes written before the text.
    pub fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8 => b"",
            Encoding::Utf8Bom => b"\xEF\xBB\xBF",
        }
    }
}

/// A line terminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineEnding {
    /// `\n`.
    #[default]
    Lf,
    /// `\r\n`.
    CrLf,
}

impl LineEnding {
    /// The terminator's text.
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }

    /// `text` with its line breaks made this terminator (ADR 1112): for CRLF every bare `\n`
    /// gets its `\r`, for LF every `\r\n` loses it. Lone `\r`s are left alone. Borrows when
    /// nothing changes (one `memchr` pass).
    pub fn convert(self, text: &str) -> std::borrow::Cow<'_, str> {
        match self {
            LineEnding::CrLf => {
                let b = text.as_bytes();
                let bare = memchr::memchr_iter(b'\n', b).any(|i| i == 0 || b[i - 1] != b'\r');
                if !bare {
                    return std::borrow::Cow::Borrowed(text);
                }
                let mut out = String::with_capacity(text.len() + text.len() / 16 + 2);
                let mut at = 0;
                for i in memchr::memchr_iter(b'\n', b) {
                    if i == 0 || b[i - 1] != b'\r' {
                        out.push_str(&text[at..i]);
                        out.push_str("\r\n");
                        at = i + 1;
                    }
                }
                out.push_str(&text[at..]);
                std::borrow::Cow::Owned(out)
            }
            LineEnding::Lf => {
                if memchr::memmem::find(text.as_bytes(), b"\r\n").is_none() {
                    std::borrow::Cow::Borrowed(text)
                } else {
                    std::borrow::Cow::Owned(text.replace("\r\n", "\n"))
                }
            }
        }
    }

    /// Where byte offset `o` of `text` is in [`convert`](Self::convert)`(text)`: shifted by
    /// the bytes the conversion added (CRLF) or removed (LF) before it. An offset between a
    /// `\r` and its `\n` maps to after the pair's converted form.
    pub fn convert_offset(self, text: &str, o: usize) -> usize {
        let mut at = o.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let b = text.as_bytes();
        match self {
            LineEnding::CrLf => {
                let added = memchr::memchr_iter(b'\n', &b[..at])
                    .filter(|&i| i == 0 || b[i - 1] != b'\r')
                    .count();
                o + added
            }
            LineEnding::Lf => {
                let removed = memchr::memmem::find_iter(&b[..at], b"\r\n").count();
                // Between `\r` and `\n`: the `\r` goes too.
                let split = at > 0 && at < b.len() && b[at - 1] == b'\r' && b[at] == b'\n';
                o - removed - usize::from(split)
            }
        }
    }

    /// Whether `text` holds a line break of the other kind (one this terminator's
    /// [`convert`](Self::convert) would change).
    pub fn foreign_in(self, text: &str) -> bool {
        matches!(self.convert(text), std::borrow::Cow::Owned(_))
    }
}

/// Line terminators counted in a text.
///
/// Documents keep their bytes verbatim (mixed endings stay mixed); this only tells the
/// editor which terminator to insert for a new line and the UI what to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LineEndings {
    /// Bare `\n` (not preceded by `\r`).
    pub lf: u32,
    /// `\r\n` pairs.
    pub crlf: u32,
    /// Bare `\r` (not followed by `\n`; classic Mac OS).
    pub cr: u32,
}

impl LineEndings {
    /// Counts the terminators in `bytes` (one vectorized pass to count `\n`, plus a
    /// `memchr` scan for `\r`, which is absent in most files).
    pub fn detect(bytes: &[u8]) -> LineEndings {
        let newlines = count_byte(bytes, b'\n');
        let mut crlf = 0usize;
        let mut cr = 0usize;
        for i in memchr::memchr_iter(b'\r', bytes) {
            if bytes.get(i + 1) == Some(&b'\n') {
                crlf += 1;
            } else {
                cr += 1;
            }
        }
        let sat = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        LineEndings {
            lf: sat(newlines - crlf),
            crlf: sat(crlf),
            cr: sat(cr),
        }
    }

    /// The terminator to use for new lines: CRLF when CRLF pairs are the majority of
    /// terminators, LF otherwise (also for a file without any line break).
    pub fn dominant(&self) -> LineEnding {
        if self.crlf > self.lf && self.crlf >= self.cr {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        }
    }

    /// More than one kind of terminator occurs.
    pub fn is_mixed(&self) -> bool {
        [self.lf, self.crlf, self.cr]
            .iter()
            .filter(|&&n| n > 0)
            .count()
            > 1
    }
}

/// Number of `needle` bytes in `bytes`: a `u8` sum per 255-byte block, which the compiler
/// vectorizes (compare + subtract per vector, one horizontal sum per block); a plain
/// `filter().count()` with a `usize` counter does not vectorize (~5 instructions per byte).
fn count_byte(bytes: &[u8], needle: u8) -> usize {
    bytes
        .chunks(255)
        .map(|block| {
            block
                .iter()
                .map(|&b| u8::from(b == needle))
                .fold(0u8, u8::wrapping_add) as usize
        })
        .sum()
}

/// A position as 0-based line and column.
///
/// Lines end at `\n` (the `\r` of a CRLF pair is the last byte of its line), as in
/// gpui-base's editor and ide-index. The column unit depends on the method that produced
/// the position: UTF-8 bytes ([`Document::pos`](crate::Document::pos)), UTF-16 code units
/// ([`Document::pos_utf16`](crate::Document::pos_utf16)) or chars
/// ([`Document::pos_chars`](crate::Document::pos_chars)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Pos {
    /// 0-based line.
    pub line: u32,
    /// 0-based column.
    pub col: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_bytes() {
        for n in [
            0,
            1,
            31,
            32,
            33,
            255 * 32 - 1,
            255 * 32,
            255 * 32 + 7,
            100_000,
        ] {
            let v: Vec<u8> = (0..n)
                .map(|i| if i % 3 == 0 { b'\n' } else { b'a' })
                .collect();
            assert_eq!(
                count_byte(&v, b'\n'),
                v.iter().filter(|&&b| b == b'\n').count()
            );
        }
        let all = vec![b'\n'; 300 * 32];
        assert_eq!(count_byte(&all, b'\n'), all.len());
    }

    #[test]
    fn detects_endings() {
        let e = LineEndings::detect(b"a\nb\r\nc\rd\r\n");
        assert_eq!(
            e,
            LineEndings {
                lf: 1,
                crlf: 2,
                cr: 1
            }
        );
        assert!(e.is_mixed());
        assert_eq!(e.dominant(), LineEnding::CrLf);
        assert_eq!(LineEndings::detect(b"no breaks").dominant(), LineEnding::Lf);
        assert!(!LineEndings::detect(b"a\r\nb\r\n").is_mixed());
        assert_eq!(LineEndings::detect(b"\r").cr, 1);
    }

    #[test]
    fn converts_line_breaks_to_a_terminator() {
        let crlf = LineEnding::CrLf;
        assert_eq!(crlf.convert("a\nb\r\nc\n"), "a\r\nb\r\nc\r\n");
        assert_eq!(crlf.convert("\n"), "\r\n");
        assert_eq!(crlf.convert("\n\n"), "\r\n\r\n");
        assert!(matches!(
            crlf.convert("a\r\nb"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert!(matches!(
            crlf.convert("plain"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(crlf.convert("é\n😀\n"), "é\r\n😀\r\n");
        // A lone CR is not a line break this changes.
        assert_eq!(crlf.convert("a\rb"), "a\rb");
        let lf = LineEnding::Lf;
        assert_eq!(lf.convert("a\r\nb\nc\r\n"), "a\nb\nc\n");
        assert!(matches!(lf.convert("a\nb"), std::borrow::Cow::Borrowed(_)));
        assert!(crlf.foreign_in("x\n") && !crlf.foreign_in("x\r\n"));
        // Offsets follow the conversion.
        let t = "ab\nc\nd";
        let c = crlf.convert(t);
        for (o, want) in [(0, 0), (2, 2), (3, 4), (4, 5), (5, 7), (6, 8)] {
            assert_eq!(crlf.convert_offset(t, o), want, "{o}");
            assert_eq!(&c[want..], &t[o..].replace('\n', "\r\n"), "{o}");
        }
        let t = "a\r\nb\r\n";
        // Between `\r` and `\n` (offset 2) the `\r` goes: the offset is before the `\n`.
        for (o, want) in [(0, 0), (1, 1), (2, 1), (3, 2), (4, 3), (6, 4)] {
            assert_eq!(lf.convert_offset(t, o), want, "{o}");
        }
        assert!(lf.foreign_in("x\r\n") && !lf.foreign_in("x\n"));
    }
}
