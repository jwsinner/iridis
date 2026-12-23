//! A lexical scan of Elixir source for its block structure (ADR 0853): `do`/`fn` openers
//! and the `end` that closes each, bracket pairs, and every line's indentation.
//!
//! It is not a parser. It skips what can hide a keyword (strings, heredocs, charlists,
//! sigils, comments, `?c` character literals, quoted atoms, `do:` keyword keys, `:do`
//! atoms, `.end` fields) and pairs the rest, the way the tokenizer does. That is all the
//! missing-`end` search and the clause and `case` locators need, it works on code that does
//! not parse, and it runs in microseconds per file.

/// What opened a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    /// A `do` (of `defmodule`, `def`, `if`, `case`, …).
    Do,
    /// An anonymous `fn`.
    Fn,
}

/// An opener: a `do` or `fn`, or a bracket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opener {
    /// `do` or `fn`.
    pub kind: OpenKind,
    /// 0-based line.
    pub line: u32,
    /// Byte offset of the keyword.
    pub at: usize,
}

/// A block and the `end` that closed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// The opener.
    pub open: Opener,
    /// 0-based line of the `end`.
    pub end_line: u32,
    /// Byte offset of the `end`.
    pub end_at: usize,
    /// The `end` is the first token on its line.
    pub end_first: bool,
}

/// One source line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// Byte offset of its first character.
    pub start: usize,
    /// Byte offset of its end (before `\n`, or `\r\n`).
    pub end: usize,
    /// Leading spaces (a tab counts 2, as the formatter writes none).
    pub indent: u32,
    /// Blank, a comment only, or inside a string or heredoc: no code starts here.
    pub no_code: bool,
}

/// The scan of one file.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    /// Every line.
    pub lines: Vec<Line>,
    /// Closed blocks, in the order their `end` came.
    pub blocks: Vec<Block>,
    /// Openers still open at the end of the file, outermost first.
    pub unclosed: Vec<Opener>,
    /// `end`s with no opener (0-based lines).
    pub stray_ends: Vec<u32>,
    /// Brackets still open at the end of the file: (the bracket, 0-based line, offset).
    pub open_brackets: Vec<(u8, u32, usize)>,
}

impl Scan {
    /// The 0-based line holding byte `at`.
    pub fn line_of(&self, at: usize) -> u32 {
        match self.lines.binary_search_by(|l| l.start.cmp(&at)) {
            Ok(i) => i as u32,
            Err(i) => i.saturating_sub(1) as u32,
        }
    }

    /// The block whose opener is on 0-based `line` (the first, if several).
    pub fn block_opened_on(&self, line: u32) -> Option<&Block> {
        self.blocks
            .iter()
            .filter(|b| b.open.line == line && b.open.kind == OpenKind::Do)
            .min_by_key(|b| b.open.at)
    }

    /// The indentation of 0-based `line`.
    pub fn indent(&self, line: u32) -> u32 {
        self.lines.get(line as usize).map_or(0, |l| l.indent)
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

struct Scanner<'a> {
    s: &'a [u8],
    i: usize,
    line: u32,
    out: Scan,
    stack: Vec<Opener>,
    brackets: Vec<(u8, u32, usize)>,
    /// The first token of the current line was seen.
    token_on_line: bool,
}

/// Scans `text`.
pub fn scan(text: &str) -> Scan {
    let mut sc = Scanner {
        s: text.as_bytes(),
        i: 0,
        line: 0,
        out: Scan::default(),
        stack: Vec::new(),
        brackets: Vec::new(),
        token_on_line: false,
    };
    sc.lines(text);
    sc.run();
    let mut out = sc.out;
    out.unclosed = sc.stack;
    out.open_brackets = sc.brackets;
    out
}

impl Scanner<'_> {
    fn lines(&mut self, text: &str) {
        let mut start = 0;
        for (n, l) in text.split('\n').enumerate() {
            let body = l.strip_suffix('\r').unwrap_or(l);
            let indent = body
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .map(|b| if b == b'\t' { 2 } else { 1 })
                .sum();
            let t = body.trim_start();
            self.out.lines.push(Line {
                start,
                end: start + body.len(),
                indent,
                no_code: t.is_empty() || t.starts_with('#'),
            });
            start += l.len() + 1;
            let _ = n;
        }
    }

    fn peek(&self, k: usize) -> u8 {
        self.s.get(self.i + k).copied().unwrap_or(0)
    }

    fn newline(&mut self) {
        self.line += 1;
        self.token_on_line = false;
    }

    /// Marks the lines from `from` up to the current one (exclusive) as inside a string.
    fn mark_string_lines(&mut self, from: u32) {
        for l in from + 1..=self.line {
            if let Some(x) = self.out.lines.get_mut(l as usize) {
                x.no_code = true;
            }
        }
    }

    fn run(&mut self) {
        while self.i < self.s.len() {
            let b = self.s[self.i];
            match b {
                b'\n' => {
                    self.newline();
                    self.i += 1;
                }
                b' ' | b'\t' | b'\r' => self.i += 1,
                b'#' => {
                    while self.i < self.s.len() && self.s[self.i] != b'\n' {
                        self.i += 1;
                    }
                }
                b'"' | b'\'' => {
                    self.token_on_line = true;
                    let from = self.line;
                    self.string(b);
                    self.mark_string_lines(from);
                }
                b'~' if self.peek(1).is_ascii_alphabetic() => {
                    self.token_on_line = true;
                    let from = self.line;
                    self.sigil();
                    self.mark_string_lines(from);
                }
                b'?' if self.i + 1 < self.s.len() => {
                    // `?a`, `?\n`, `?\\`: a character literal (`?` also ends `foo?`, but
                    // that is consumed with its identifier).
                    self.token_on_line = true;
                    self.i += 1;
                    if self.peek(0) == b'\\' {
                        self.i += 1;
                    }
                    if self.i < self.s.len() && self.s[self.i] != b'\n' {
                        self.i += utf8_len(self.s[self.i]);
                    }
                }
                b':' => {
                    self.token_on_line = true;
                    match self.peek(1) {
                        b':' => self.i += 2,
                        b'"' | b'\'' => {
                            self.i += 1;
                            let q = self.s[self.i];
                            let from = self.line;
                            self.string(q);
                            self.mark_string_lines(from);
                        }
                        c if is_ident_start(c) => {
                            // `:do`, `:end`, `:fn` are atoms.
                            self.i += 1;
                            while self.i < self.s.len() && is_ident(self.s[self.i]) {
                                self.i += 1;
                            }
                            if matches!(self.peek(0), b'?' | b'!') {
                                self.i += 1;
                            }
                        }
                        _ => self.i += 1,
                    }
                }
                b'(' | b'[' | b'{' => {
                    self.token_on_line = true;
                    self.brackets.push((b, self.line, self.i));
                    self.i += 1;
                }
                b')' | b']' | b'}' => {
                    self.token_on_line = true;
                    let want = match b {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    if self.brackets.last().is_some_and(|(o, _, _)| *o == want) {
                        self.brackets.pop();
                    }
                    self.i += 1;
                }
                c if is_ident_start(c) => self.word(),
                c if c >= 0x80 => {
                    self.token_on_line = true;
                    self.i += utf8_len(c);
                }
                _ => {
                    self.token_on_line = true;
                    self.i += 1;
                }
            }
        }
    }

    fn word(&mut self) {
        let start = self.i;
        let first = !self.token_on_line;
        self.token_on_line = true;
        while self.i < self.s.len() && is_ident(self.s[self.i]) {
            self.i += 1;
        }
        if matches!(self.peek(0), b'?' | b'!') {
            self.i += 1;
            return;
        }
        let w = &self.s[start..self.i];
        // `foo.end` is a field; `do:` a keyword key (but `do::` cannot happen).
        let after_dot =
            start > 0 && self.s[start - 1] == b'.' && !(start > 1 && self.s[start - 2] == b'.');
        let key = self.peek(0) == b':' && self.peek(1) != b':';
        if after_dot || key {
            return;
        }
        match w {
            b"do" => self.stack.push(Opener {
                kind: OpenKind::Do,
                line: self.line,
                at: start,
            }),
            b"fn" => self.stack.push(Opener {
                kind: OpenKind::Fn,
                line: self.line,
                at: start,
            }),
            b"end" => match self.stack.pop() {
                Some(open) => self.out.blocks.push(Block {
                    open,
                    end_line: self.line,
                    end_at: start,
                    end_first: first,
                }),
                None => self.out.stray_ends.push(self.line),
            },
            _ => {}
        }
    }

    /// Skips a string or charlist starting at the quote `q` (`"""` heredocs too).
    fn string(&mut self, q: u8) {
        if self.peek(1) == q && self.peek(2) == q {
            self.heredoc(q);
            return;
        }
        self.i += 1;
        self.until(q, None);
    }

    fn heredoc(&mut self, q: u8) {
        self.i += 3;
        // Until a line whose first non-blank characters are the three quotes.
        loop {
            while self.i < self.s.len() && self.s[self.i] != b'\n' {
                self.i += 1;
            }
            if self.i >= self.s.len() {
                return;
            }
            self.i += 1;
            self.newline();
            let mut j = self.i;
            while j < self.s.len() && matches!(self.s[j], b' ' | b'\t') {
                j += 1;
            }
            if self.s.get(j..j + 3) == Some(&[q, q, q][..]) {
                self.i = j + 3;
                return;
            }
        }
    }

    /// Skips to after the closing `close` (escapes honoured; `open` nests, for sigils).
    fn until(&mut self, close: u8, open: Option<u8>) {
        let mut depth = 0u32;
        while self.i < self.s.len() {
            let b = self.s[self.i];
            match b {
                b'\\' => self.i += 2,
                b'\n' => {
                    self.newline();
                    self.i += 1;
                }
                b'#' if self.peek(1) == b'{' => {
                    // Interpolation: skip to the matching `}`.
                    self.i += 2;
                    let mut d = 1u32;
                    while self.i < self.s.len() && d > 0 {
                        match self.s[self.i] {
                            b'{' => d += 1,
                            b'}' => d -= 1,
                            b'\n' => self.newline(),
                            _ => {}
                        }
                        self.i += 1;
                    }
                }
                _ if Some(b) == open && open != Some(close) => {
                    depth += 1;
                    self.i += 1;
                }
                _ if b == close => {
                    self.i += 1;
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                _ => self.i += 1,
            }
        }
    }

    fn sigil(&mut self) {
        self.i += 1;
        while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
            self.i += 1;
        }
        let d = self.peek(0);
        let (open, close) = match d {
            b'(' => (Some(b'('), b')'),
            b'[' => (Some(b'['), b']'),
            b'{' => (Some(b'{'), b'}'),
            b'<' => (Some(b'<'), b'>'),
            b'"' | b'\'' if self.peek(1) == d && self.peek(2) == d => {
                self.heredoc(d);
                self.modifiers();
                return;
            }
            b'/' | b'|' | b'"' | b'\'' => (None, d),
            _ => return,
        };
        self.i += 1;
        self.until(close, open);
        self.modifiers();
    }

    fn modifiers(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_alphabetic() {
            self.i += 1;
        }
    }
}

fn utf8_len(b: u8) -> usize {
    match b {
        0xf0..=0xff => 4,
        0xe0..=0xef => 3,
        0xc0..=0xdf => 2,
        _ => 1,
    }
}

/// The arguments of the call or head whose `(` is at byte `open` of `text`: each
/// argument's byte range, trimmed, split at top-level commas. `None` if unbalanced.
pub fn split_args(text: &str, open: usize) -> Option<(Vec<std::ops::Range<usize>>, usize)> {
    let s = text.as_bytes();
    if s.get(open) != Some(&b'(') {
        return None;
    }
    let mut depth = 0i32;
    let mut i = open;
    let mut start = open + 1;
    let mut args = Vec::new();
    let push = |args: &mut Vec<std::ops::Range<usize>>, a: usize, b: usize| {
        let seg = &text[a..b];
        let lead = seg.len() - seg.trim_start().len();
        let trail = seg.len() - seg.trim_end().len();
        if a + lead < b - trail {
            args.push(a + lead..b - trail);
        }
    };
    while i < s.len() {
        match s[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    push(&mut args, start, i);
                    return Some((args, i));
                }
            }
            b',' if depth == 1 => {
                push(&mut args, start, i);
                start = i + 1;
            }
            b'"' | b'\'' => {
                let q = s[i];
                i += 1;
                while i < s.len() && s[i] != q {
                    if s[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'?' => i += 1,
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_blocks_and_skips_strings_atoms_and_keywords() {
        let src = "defmodule A do\n  @doc \"\"\"\n  do this end\n  \"\"\"\n  def f(x), do: x\n  def g(x) do\n    s = \"end\" <> ~s(do) <> ?e\n    k = [do: 1, end: 2]\n    a = :end\n    x.end\n    Enum.map(x, fn y -> y end)\n  end\nend\n";
        let s = scan(src);
        assert!(s.unclosed.is_empty(), "{:?}", s.unclosed);
        assert!(s.stray_ends.is_empty());
        let lines: Vec<(u32, u32)> = s.blocks.iter().map(|b| (b.open.line, b.end_line)).collect();
        assert_eq!(lines, vec![(10, 10), (5, 11), (0, 12)]);
        assert!(s.lines[2].no_code, "inside the heredoc");
    }

    #[test]
    fn a_missing_end_leaves_the_module_open() {
        let s = scan("defmodule A do\n  def f(x) do\n    x\nend\n");
        assert_eq!(s.unclosed.len(), 1);
        assert_eq!(s.blocks[0].open.line, 1);
        assert_eq!(s.blocks[0].end_line, 3);
    }

    #[test]
    fn args_split_at_top_level_commas() {
        let t = "def add(%{items: [a, b]} = cart, \"x,y\", item)";
        let (args, close) = split_args(t, 7).unwrap();
        let got: Vec<&str> = args.iter().map(|r| &t[r.clone()]).collect();
        assert_eq!(got, vec!["%{items: [a, b]} = cart", "\"x,y\"", "item"]);
        assert_eq!(close, t.len() - 1);
    }
}
