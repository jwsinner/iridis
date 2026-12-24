//! Positions: the API's UTF-8 positions and their translation to LSP positions.
//!
//! The IDE (and this crate's public API) addresses text by **UTF-8 byte offsets**, or by
//! [`TextPos`] (zero-based line, UTF-8 byte column). LSP addresses text by line and a column
//! counted in the negotiated [`PositionEncoding`] (spec §8.3): UTF-8 code units if the server
//! offers them, else UTF-16 code units, the protocol default. [`LineIndex`] translates
//! between the two.
//!
//! LSP lines end at `\n`, `\r\n` and a lone `\r` (LSP 3.17 §Position; Expert's
//! `Forge.Document.LineParser` splits the same way). [`TextPos`] lines are the editor's rows,
//! which end only at `\n` (ropey's LF metric), so a lone `\r` is text inside a row there.
//! The two agree except in a text with a lone `\r`, where every row below it is a different
//! LSP line (ZED-39). A column past the end of its line is clamped to the line's end; an
//! offset or column that falls inside a character is moved back to the character's start,
//! so every result is a char boundary of the text.

use std::cmp::Ordering;

/// How LSP columns are counted, negotiated in `initialize` (`general.positionEncodings`
/// offered by the client, `capabilities.positionEncoding` chosen by the server).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PositionEncoding {
    /// UTF-8 code units (bytes): no translation needed.
    Utf8,
    /// UTF-16 code units: the protocol default when the server names no encoding.
    #[default]
    Utf16,
}

impl PositionEncoding {
    /// The protocol's name for it (`utf-8`, `utf-16`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
        }
    }
}

/// A position in a document: zero-based row and UTF-8 byte column within the row. Rows end
/// at `\n` only, as in the editor; see the module notes for a lone `\r`.
///
/// This is the position type of the whole public API, for requests and results alike. It
/// maps directly to an editor's (row, byte column) point; to get a byte offset use
/// [`LineIndex::offset`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextPos {
    /// Zero-based line.
    pub line: u32,
    /// UTF-8 bytes from the start of the line.
    pub col: u32,
}

impl TextPos {
    /// A position.
    pub const fn new(line: u32, col: u32) -> Self {
        Self { line, col }
    }
}

/// A half-open range `[start, end)` of [`TextPos`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextRange {
    /// First position in the range.
    pub start: TextPos,
    /// Position just past the range.
    pub end: TextPos,
}

/// Line starts of one text, for translating offsets and positions.
///
/// Invariant: `starts[0] == 0`, strictly increasing, one entry per line (a text ending in a
/// line break has an empty last line). Built in one pass over the bytes; the translations
/// touch only the line in question (and only scan it when it contains non-ASCII text and
/// the encoding is UTF-16).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineIndex {
    /// LSP line starts.
    starts: Vec<u32>,
    /// Row starts (`\n` only), when they differ from `starts`: the text has a lone `\r`.
    rows: Option<Vec<u32>>,
    len: u32,
}

impl LineIndex {
    /// Indexes `text`. Texts over 4 GiB are not supported (offsets are `u32`).
    pub fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut starts = Vec::with_capacity(bytes.len() / 32 + 1);
        starts.push(0u32);
        let mut lone_cr = false;
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => starts.push((i + 1) as u32),
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    } else {
                        lone_cr = true;
                    }
                    starts.push((i + 1) as u32);
                }
                _ => {}
            }
            i += 1;
        }
        let rows = lone_cr.then(|| {
            let mut rows = vec![0u32];
            rows.extend(
                bytes
                    .iter()
                    .enumerate()
                    .filter(|&(_, &b)| b == b'\n')
                    .map(|(i, _)| (i + 1) as u32),
            );
            rows
        });
        Self {
            starts,
            rows,
            len: bytes.len() as u32,
        }
    }

    /// Row starts: `\n` only.
    fn rows(&self) -> &[u32] {
        self.rows.as_deref().unwrap_or(&self.starts)
    }

    /// Number of lines (at least 1).
    pub fn line_count(&self) -> u32 {
        self.starts.len() as u32
    }

    /// Byte length of the indexed text.
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// True if the indexed text is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Byte range of line `line`'s content, without its line break. Lines past the end map
    /// to the empty range at the end of the text.
    pub fn line_range(&self, text: &str, line: u32) -> std::ops::Range<usize> {
        Self::range_in(&self.starts, true, self.len(), text, line)
    }

    /// Line `line` of `starts` without its break; `cr_ends` when a lone `\r` is a break.
    fn range_in(
        starts: &[u32],
        cr_ends: bool,
        len: usize,
        text: &str,
        line: u32,
    ) -> std::ops::Range<usize> {
        let Some(&start) = starts.get(line as usize) else {
            return len..len;
        };
        let start = start as usize;
        let next = starts.get(line as usize + 1).map_or(len, |&s| s as usize);
        let b = text.as_bytes();
        let mut end = next;
        let mut lf = false;
        if end > start && b[end - 1] == b'\n' {
            end -= 1;
            lf = true;
        }
        if (lf || cr_ends) && end > start && b[end - 1] == b'\r' {
            end -= 1;
        }
        start..end
    }

    /// The line in `starts` containing byte `offset` (clamped to the text).
    fn line_in(starts: &[u32], len: usize, offset: usize) -> u32 {
        let off = offset.min(len) as u32;
        match starts.binary_search(&off) {
            Ok(i) => i as u32,
            Err(i) => (i - 1) as u32,
        }
    }

    /// (line, byte column) of `offset` against `starts`.
    fn locate(
        starts: &[u32],
        cr_ends: bool,
        len: usize,
        text: &str,
        offset: usize,
    ) -> (u32, usize, usize) {
        let offset = floor_boundary(text, offset.min(len));
        let line = Self::line_in(starts, len, offset);
        let r = Self::range_in(starts, cr_ends, len, text, line);
        (line, r.start, offset.min(r.end))
    }

    /// The [`TextPos`] (row) of byte `offset`. Offsets past the end clamp to the end; an
    /// offset inside a line break maps to the end of that row; inside a character, to its
    /// start.
    pub fn pos(&self, text: &str, offset: usize) -> TextPos {
        let (line, start, at) = Self::locate(self.rows(), false, self.len(), text, offset);
        TextPos {
            line,
            col: (at - start) as u32,
        }
    }

    /// The byte offset of `pos` (a row and column). A column past the row's end clamps to
    /// it; a row past the end clamps to the end of the text.
    pub fn offset(&self, text: &str, pos: TextPos) -> usize {
        let rows = self.rows();
        if pos.line as usize >= rows.len() {
            return self.len();
        }
        let r = Self::range_in(rows, false, self.len(), text, pos.line);
        floor_boundary(text, (r.start + pos.col as usize).min(r.end))
    }

    /// The LSP position of byte `offset` in `encoding`.
    pub fn to_lsp(&self, text: &str, offset: usize, encoding: PositionEncoding) -> LspPosition {
        let (line, start, at) = Self::locate(&self.starts, true, self.len(), text, offset);
        LspPosition {
            line,
            character: encoded_len(&text[start..at], encoding),
        }
    }

    /// The byte offset of LSP position `pos` in `encoding`. Columns past the line's end clamp
    /// to it; a UTF-16 column inside a surrogate pair moves back to the character's start.
    pub fn from_lsp(&self, text: &str, pos: LspPosition, encoding: PositionEncoding) -> usize {
        if pos.line as usize >= self.starts.len() {
            return self.len();
        }
        let r = self.line_range(text, pos.line);
        let line = &text[r.clone()];
        r.start + byte_col(line, pos.character, encoding)
    }

    /// [`TextPos`] to LSP position.
    pub fn text_pos_to_lsp(
        &self,
        text: &str,
        pos: TextPos,
        encoding: PositionEncoding,
    ) -> LspPosition {
        self.to_lsp(text, self.offset(text, pos), encoding)
    }

    /// LSP position to [`TextPos`].
    pub fn lsp_to_text_pos(
        &self,
        text: &str,
        pos: LspPosition,
        encoding: PositionEncoding,
    ) -> TextPos {
        self.pos(text, self.from_lsp(text, pos, encoding))
    }
}

/// An LSP position (line, column in the negotiated encoding). Same fields as
/// `lsp_types::Position`, kept separate so the translation code stays dependency-free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LspPosition {
    /// Zero-based line.
    pub line: u32,
    /// Column in code units of the negotiated encoding.
    pub character: u32,
}

impl PartialOrd for LspPosition {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for LspPosition {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.line, self.character).cmp(&(other.line, other.character))
    }
}

impl From<lsp_types::Position> for LspPosition {
    fn from(p: lsp_types::Position) -> Self {
        Self {
            line: p.line,
            character: p.character,
        }
    }
}

impl From<LspPosition> for lsp_types::Position {
    fn from(p: LspPosition) -> Self {
        lsp_types::Position::new(p.line, p.character)
    }
}

/// Length of `s` in code units of `encoding`.
pub fn encoded_len(s: &str, encoding: PositionEncoding) -> u32 {
    match encoding {
        PositionEncoding::Utf8 => s.len() as u32,
        PositionEncoding::Utf16 if s.is_ascii() => s.len() as u32,
        PositionEncoding::Utf16 => s.chars().map(|c| c.len_utf16() as u32).sum(),
    }
}

/// Byte column in `line` of column `col` (in `encoding` units), clamped to the line and
/// floored to a char boundary.
fn byte_col(line: &str, col: u32, encoding: PositionEncoding) -> usize {
    match encoding {
        PositionEncoding::Utf8 => floor_boundary(line, (col as usize).min(line.len())),
        PositionEncoding::Utf16 if line.is_ascii() => (col as usize).min(line.len()),
        PositionEncoding::Utf16 => {
            let mut units = 0u32;
            for (i, c) in line.char_indices() {
                let next = units + c.len_utf16() as u32;
                if next > col {
                    return i;
                }
                units = next;
            }
            line.len()
        }
    }
}

/// One incremental change of the editor's text, as the server is told it: the editor
/// replaced bytes `range` of `text` with `new`. Returns the byte range and text that the
/// LSP range stands for (replacing that range with that text gives the editor's result
/// too) and the LSP start and end to send.
///
/// An LSP position cannot name the point between `\r` and `\n`: `to_lsp` moves it back
/// before the `\r`, so a server would apply a different edit than the editor made (an
/// insert there, or a reload from CRLF to LF that deletes only the `\r`). Such an end is
/// widened over its half of the pair, and the pair's other half goes into the text sent,
/// so the server's copy stays equal to the editor's (hardening R, ADR 1196).
pub(crate) fn incremental_change(
    text: &str,
    index: &LineIndex,
    range: std::ops::Range<usize>,
    new: &str,
    encoding: PositionEncoding,
) -> (std::ops::Range<usize>, LspPosition, LspPosition, String) {
    let len = text.len();
    let mut s = range.start.min(len);
    let mut e = range.end.min(len).max(s);
    while !text.is_char_boundary(s) {
        s -= 1;
    }
    while !text.is_char_boundary(e) {
        e += 1;
    }
    let b = text.as_bytes();
    let splits = |i: usize| i > 0 && i < len && b[i - 1] == b'\r' && b[i] == b'\n';
    let mut sent = String::with_capacity(new.len() + 2);
    if splits(s) {
        s -= 1;
        sent.push('\r');
    }
    sent.push_str(new);
    if splits(e) {
        e += 1;
        sent.push('\n');
    }
    let start = index.to_lsp(text, s, encoding);
    let end = index.to_lsp(text, e, encoding);
    (s..e, start, end, sent)
}

/// The largest char boundary of `s` at or below `i` (`i <= s.len()`).
fn floor_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const U8: PositionEncoding = PositionEncoding::Utf8;
    const U16: PositionEncoding = PositionEncoding::Utf16;

    #[test]
    fn line_breaks() {
        let t = "a\r\nb\rc\n\nd";
        let ix = LineIndex::new(t);
        assert_eq!(ix.line_count(), 5);
        assert_eq!(&t[ix.line_range(t, 0)], "a");
        assert_eq!(&t[ix.line_range(t, 1)], "b");
        assert_eq!(&t[ix.line_range(t, 2)], "c");
        assert_eq!(&t[ix.line_range(t, 3)], "");
        assert_eq!(&t[ix.line_range(t, 4)], "d");
        assert_eq!(ix.line_range(t, 9), t.len()..t.len());
        // Inside "\r\n": end of line 0.
        assert_eq!(ix.pos(t, 2), TextPos::new(0, 1));
        assert_eq!(
            ix.to_lsp(t, 2, U16),
            LspPosition {
                line: 0,
                character: 1
            }
        );
        let ix = LineIndex::new("x\n");
        assert_eq!(ix.line_count(), 2);
        assert_eq!(LineIndex::new("").line_count(), 1);
    }

    /// ZED-39: a lone `\r` ends an LSP line (as in Expert) but not an editor row, so every
    /// row below it maps to a later LSP line, and back. CRLF counts once on both sides.
    #[test]
    fn a_lone_cr_ends_an_lsp_line_but_not_a_row() {
        let t = "s = \"é\rb\"\r\nfoo(ü)\n";
        let ix = LineIndex::new(t);
        let foo = t.find("foo").unwrap();
        let close = t.find(')').unwrap();
        assert_eq!(ix.pos(t, foo), TextPos::new(1, 0));
        assert_eq!(ix.offset(t, TextPos::new(1, 0)), foo);
        assert_eq!(ix.offset(t, TextPos::new(0, 99)), foo - 2);
        let at = |line, character| LspPosition { line, character };
        assert_eq!(ix.to_lsp(t, foo, U16), at(2, 0));
        // Byte column 5 is inside "ü": back to its start.
        assert_eq!(ix.text_pos_to_lsp(t, TextPos::new(1, 5), U16), at(2, 4));
        assert_eq!(ix.text_pos_to_lsp(t, TextPos::new(1, 6), U16), at(2, 5));
        assert_eq!(ix.to_lsp(t, close, U8), at(2, 6));
        assert_eq!(ix.lsp_to_text_pos(t, at(2, 5), U16), TextPos::new(1, 6));
        // "b" after the lone "\r": row 0, column 8; LSP line 1, column 0.
        let b = t.find('b').unwrap();
        assert_eq!(ix.pos(t, b), TextPos::new(0, 8));
        assert_eq!(ix.to_lsp(t, b, U16), at(1, 0));
        assert_eq!(ix.lsp_to_text_pos(t, at(1, 0), U16), TextPos::new(0, 8));
        // Without a lone "\r" rows and LSP lines are one table.
        assert!(LineIndex::new("a\r\nb\n").rows.is_none());
    }

    #[test]
    fn utf16_columns() {
        // "é" is 2 bytes / 1 UTF-16 unit; "😀" is 4 bytes / 2 units; "€" 3 bytes / 1 unit.
        let t = "é😀€x\nzé";
        let ix = LineIndex::new(t);
        let x = t.find('x').unwrap();
        assert_eq!(
            ix.to_lsp(t, x, U16),
            LspPosition {
                line: 0,
                character: 4
            }
        );
        assert_eq!(
            ix.to_lsp(t, x, U8),
            LspPosition {
                line: 0,
                character: 9
            }
        );
        assert_eq!(
            ix.from_lsp(
                t,
                LspPosition {
                    line: 0,
                    character: 4
                },
                U16
            ),
            x
        );
        // Inside the surrogate pair: back to the emoji's start.
        assert_eq!(
            ix.from_lsp(
                t,
                LspPosition {
                    line: 0,
                    character: 2
                },
                U16
            ),
            2
        );
        // Past the end of the line: clamped to the line end (before "\n").
        assert_eq!(
            ix.from_lsp(
                t,
                LspPosition {
                    line: 0,
                    character: 99
                },
                U16
            ),
            x + 1
        );
        // Past the last line: end of text.
        assert_eq!(
            ix.from_lsp(
                t,
                LspPosition {
                    line: 7,
                    character: 0
                },
                U16
            ),
            t.len()
        );
        // UTF-8 column inside a character floors to its start.
        assert_eq!(
            ix.from_lsp(
                t,
                LspPosition {
                    line: 1,
                    character: 2
                },
                U8
            ),
            t.len() - 2
        );
        assert_eq!(
            ix.lsp_to_text_pos(
                t,
                LspPosition {
                    line: 1,
                    character: 2
                },
                U16
            ),
            TextPos::new(1, 3)
        );
    }

    fn text_strategy() -> impl Strategy<Value = String> {
        // ASCII, line breaks of all three kinds, 2-, 3- and 4-byte characters.
        prop::collection::vec(
            prop::sample::select(vec![
                "a", "Z", " ", "\n", "\r\n", "\r", "é", "ß", "€", "中", "😀", "𝄞", "\t",
            ]),
            0..64,
        )
        .prop_map(|parts| parts.concat())
    }

    proptest! {
        #[test]
        fn round_trips_on_char_boundaries(t in text_strategy()) {
            let ix = LineIndex::new(&t);
            let mut prev: Option<LspPosition> = None;
            for (off, _) in t.char_indices().chain(std::iter::once((t.len(), ' '))) {
                // Offsets inside "\r\n" are not positions of their own.
                if off > 0 && t.as_bytes()[off - 1] == b'\r' && t.as_bytes().get(off) == Some(&b'\n') {
                    continue;
                }
                for enc in [U8, U16] {
                    let p = ix.to_lsp(&t, off, enc);
                    prop_assert_eq!(ix.from_lsp(&t, p, enc), off, "{:?} {:?}", enc, p);
                }
                // Rows end at "\n" only: a lone "\r" is inside a row.
                let tp = ix.pos(&t, off);
                prop_assert_eq!(ix.offset(&t, tp), off);
                let rows = t[..off].matches('\n').count() as u32;
                prop_assert_eq!(tp.line, rows);
                // UTF-16 column equals the UTF-16 length of the line prefix.
                let p16 = ix.to_lsp(&t, off, U16);
                let r = ix.line_range(&t, p16.line);
                let units = t[r.start..off].encode_utf16().count() as u32;
                prop_assert_eq!(p16.character, units);
                // Monotone in the offset.
                if let Some(q) = prev {
                    prop_assert!(q < p16);
                }
                prev = Some(p16);
            }
        }

        #[test]
        fn arbitrary_inputs_land_on_boundaries(t in text_strategy(), line in 0u32..20, col in 0u32..80, off in 0usize..300) {
            let ix = LineIndex::new(&t);
            for enc in [U8, U16] {
                let o = ix.from_lsp(&t, LspPosition { line, character: col }, enc);
                prop_assert!(t.is_char_boundary(o));
            }
            let o = ix.offset(&t, TextPos::new(line, col));
            prop_assert!(t.is_char_boundary(o));
            let p = ix.pos(&t, off);
            prop_assert!(p.line < ix.line_count());
        }
    }

    /// Hardening R (ADR 1196): a reload from CRLF to LF plans "delete 1..2" in `a\r\nb`;
    /// sent as is it became an empty LSP range and the server kept its `\r`.
    #[test]
    fn a_change_between_cr_and_lf_is_widened() {
        let at = |line, character| LspPosition { line, character };
        let t = "a\r\nb";
        let ix = LineIndex::new(t);
        let (r, start, end, sent) = incremental_change(t, &ix, 1..2, "", U16);
        assert_eq!((r, sent.as_str()), (1..3, "\n"));
        assert_eq!((start, end), (at(0, 1), at(1, 0)));
        let (r, start, end, sent) = incremental_change(t, &ix, 2..2, "x", U16);
        assert_eq!((r, sent.as_str()), (1..3, "\rx\n"));
        assert_eq!((start, end), (at(0, 1), at(1, 0)));
        // Elsewhere the change goes as it is.
        let (r, _, _, sent) = incremental_change(t, &ix, 3..4, "y", U16);
        assert_eq!((r, sent.as_str()), (3..4, "y"));
    }

    /// What a server that follows LSP 3.17 does with a change: line breaks at `\n`, `\r\n`
    /// and a lone `\r`, the range's ends found in its own copy of the text.
    fn server_apply(
        server: &mut String,
        start: LspPosition,
        end: LspPosition,
        text: &str,
        enc: PositionEncoding,
    ) {
        let ix = LineIndex::new(server);
        let s = ix.from_lsp(server, start, enc);
        let e = ix.from_lsp(server, end, enc).max(s);
        server.replace_range(s..e, text);
    }

    fn edit_strategy() -> impl Strategy<Value = Vec<(usize, usize, String)>> {
        prop::collection::vec(
            (
                0usize..80,
                0usize..6,
                prop::collection::vec(
                    prop::sample::select(vec!["a", "\n", "\r\n", "\r", "é", "😀", "x\r", "\ny"]),
                    0..4,
                )
                .prop_map(|p| p.concat()),
            ),
            1..12,
        )
    }

    proptest! {
        /// Hardening R (ADR 1196): after every change the server's text equals the
        /// editor's, also when a change starts or ends between `\r` and `\n`, next to a
        /// lone `\r`, or beside a multi-byte character.
        #[test]
        fn the_servers_text_follows_every_edit(t in text_strategy(), edits in edit_strategy()) {
            for enc in [U8, U16] {
                let mut editor = t.clone();
                let mut server = t.clone();
                for (at, del, ins) in &edits {
                    let mut s = (*at).min(editor.len());
                    while !editor.is_char_boundary(s) {
                        s -= 1;
                    }
                    let mut e = (s + del).min(editor.len());
                    while !editor.is_char_boundary(e) {
                        e += 1;
                    }
                    let ix = LineIndex::new(&editor);
                    let (r, start, end, sent) = incremental_change(&editor, &ix, s..e, ins, enc);
                    // The actor keeps its copy with the widened range and text.
                    let mut copy = editor.clone();
                    copy.replace_range(r, &sent);
                    editor.replace_range(s..e, ins);
                    prop_assert_eq!(&copy, &editor);
                    server_apply(&mut server, start, end, &sent, enc);
                    prop_assert_eq!(&server, &editor, "{:?} {}..{} {:?} sent {:?} as {:?}..{:?}", enc, s, e, ins, sent, start, end);
                }
            }
        }
    }
}
