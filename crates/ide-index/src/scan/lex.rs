//! Single-pass Elixir tokenizer over raw bytes (A-10b, ADR 0070).
//!
//! Produces a flat token array with bracket/`do`/`fn` links. Comments and whitespace are not
//! tokens; the next token carries [`SP`] and [`NL`] flags instead. Strings, charlists, quoted
//! atoms and sigils without interpolation are one token each; with interpolation they become
//! an open token, the interpolated code (`IOpen` … `IClose`, lexed as ordinary tokens) and a
//! close token. Lexical rules follow tree-sitter-elixir 0.3.5 (the open-buffer parser), so
//! both paths agree on what is a string, a sigil, a keyword or a heredoc terminator.

/// "No link" sentinel.
pub(crate) const NO_LINK: u32 = u32::MAX;

/// Token kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum T {
    /// Lowercase identifier; `sub` is a [`Kw`]. Also `...`.
    Ident,
    /// `Foo` or `Foo.Bar` (one token, tree-sitter's `alias`).
    Alias,
    /// `:name` or `:+` (not quoted atoms, which are strings with [`Q::Atom`]).
    Atom,
    /// `name:` keyword key (the colon is included, the following whitespace is not).
    KwKey,
    /// Integer or float.
    Num,
    /// `?x` character literal.
    Char,
    /// A complete string, charlist or quoted atom without interpolation. `sub` is the content
    /// start offset from `start`, `link` the content end (the closing delimiter's start).
    Str,
    /// Opening delimiter of an interpolated string (`link` → its [`T::StrClose`]).
    StrOpen,
    /// Closing delimiter of an interpolated string.
    StrClose,
    /// `#{` (`link` → its [`T::IClose`]).
    IOpen,
    /// `}` closing an interpolation.
    IClose,
    /// A complete sigil without interpolation; `sub`/`link` as for [`T::Str`].
    Sigil,
    /// `~x(` opening an interpolated sigil (`link` → its [`T::SigilClose`]).
    SigilOpen,
    /// Closing delimiter and modifiers of an interpolated sigil.
    SigilClose,
    /// Operator; `sub` is an [`Op`].
    Op,
    /// `(`, `[`, `{`, `<<`; `sub` is a [`Br`].
    Open,
    /// `)`, `]`, `}`, `>>`.
    Close,
    /// `do` keyword (`link` → its `end`).
    Do,
    /// `fn` keyword (`link` → its `end`).
    Fn,
    /// `end`.
    End,
    /// `else`, `after`, `rescue`, `catch`.
    BlockKw,
    /// `,`.
    Comma,
    /// `;`.
    Semi,
}

/// Bracket kinds (`sub` of [`T::Open`]/[`T::Close`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Br {
    Paren,
    Bracket,
    Brace,
    Bits,
}

/// Identifier classes the scanner reacts to (`sub` of [`T::Ident`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kw {
    None = 0,
    Def,
    Defp,
    Defmacro,
    Defmacrop,
    Defguard,
    Defguardp,
    Defdelegate,
    Defmodule,
    Defprotocol,
    Defimpl,
    Describe,
    Test,
    Quote,
    Use,
    Alias,
    Import,
    Require,
    Unquote,
    /// `true`, `false`, `nil`: literals, not identifiers.
    Literal,
}

/// Quoted-literal kinds (stored in the token flags' [`Q_MASK`] bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Q {
    /// `"..."` or `"""..."""`.
    String = 0,
    /// `'...'` or `'''...'''`.
    Charlist = 1,
    /// `:"..."` or `:'...'`.
    Atom = 2,
}

/// Operators. Word operators (`when`, `and`, `or`, `in`, `not`, `not in`) are operators too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
#[allow(missing_docs)]
pub(crate) enum Op {
    // Unary-only.
    At = 0,
    Amp,
    Bang,
    Caret,
    Tilde3,
    Not,
    Percent,
    // Both unary and binary.
    Plus,
    Minus,
    // Binary.
    LArrow,  // <-
    Default, // \\
    When,
    Type,  // ::
    Bar,   // |
    Assoc, // =>
    Match, // =
    OrOr,
    OrOrOr,
    Or,
    AndAnd,
    AndAndAnd,
    And,
    Eq,
    Neq,
    TextMatch, // =~
    StrictEq,
    StrictNeq,
    Lt,
    Gt,
    Le,
    Ge,
    Pipe,        // |>
    LShift3,     // <<<
    RShift3,     // >>>
    LShiftTilde, // <<~
    TildeRShift, // ~>>
    LTilde,      // <~
    TildeR,      // ~>
    LTildeR,     // <~>
    LBarR,       // <|>
    In,
    NotIn,
    Xor3,       // ^^^
    SlashSlash, // //
    PlusPlus,
    MinusMinus,
    Plus3,
    Minus3,
    Concat, // <>
    Range,  // ..
    Star,
    Slash,
    Pow, // **
    // Others.
    Dot,
    Stab,  // ->
    Colon, // stray `:`
    Stray, // anything else (a stray `\`, `~` or `?` at end of input)
}

/// Whitespace or a comment precedes the token.
pub(crate) const SP: u8 = 1;
/// A newline precedes the token (implies [`SP`]).
pub(crate) const NL: u8 = 2;
/// A quoted literal followed by `:` and whitespace: a quoted keyword key.
pub(crate) const KW: u8 = 4;
/// A string with escapes or interpolation (tree-sitter: not a single `quoted_content`).
pub(crate) const ESC: u8 = 8;
/// Unterminated quoted literal (ran to the end of input).
pub(crate) const UNTERM: u8 = 16;
/// A `~H` sigil (exact name `H`).
pub(crate) const HEEX: u8 = 32;
/// Quoted kind bits ([`Q`]) for `Str`/`StrOpen`.
pub(crate) const Q_SHIFT: u8 = 6;

/// One token: 16 bytes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tok {
    pub start: u32,
    pub end: u32,
    /// Matching token for openers/closers; content end for `Str`/`Sigil`; else [`NO_LINK`].
    pub link: u32,
    pub kind: T,
    pub sub: u8,
    pub flags: u8,
}

impl Tok {
    #[inline]
    pub fn sp(&self) -> bool {
        self.flags & SP != 0
    }
    #[inline]
    pub fn nl(&self) -> bool {
        self.flags & NL != 0
    }
    #[inline]
    pub fn is_op(&self, op: Op) -> bool {
        self.kind == T::Op && self.sub == op as u8
    }
    #[inline]
    pub fn op(&self) -> Option<Op> {
        (self.kind == T::Op).then(|| op_from_u8(self.sub))
    }
    #[inline]
    pub fn kw(&self) -> Kw {
        if self.kind == T::Ident {
            kw_from_u8(self.sub)
        } else {
            Kw::None
        }
    }
    #[inline]
    pub fn quoted(&self) -> Q {
        match self.flags >> Q_SHIFT {
            0 => Q::String,
            1 => Q::Charlist,
            _ => Q::Atom,
        }
    }
    /// Whether the scanner's walk acts on this token (`Parse::run`): an identifier the
    /// index cares about, `@`, a `~H` sigil, or an interpolated sigil (skipped whole).
    #[inline]
    pub fn walk_stop(&self) -> bool {
        match self.kind {
            T::Ident => !matches!(kw_from_u8(self.sub), Kw::None | Kw::Literal | Kw::Unquote),
            T::Op => self.sub == Op::At as u8,
            T::Sigil => self.flags & HEEX != 0,
            T::SigilOpen => true,
            _ => false,
        }
    }
    /// True for the opening token of a group whose `link` is its last token.
    #[inline]
    pub fn is_opener(&self) -> bool {
        matches!(
            self.kind,
            T::Open | T::StrOpen | T::SigilOpen | T::IOpen | T::Do | T::Fn
        )
    }
    #[inline]
    pub fn is_closer(&self) -> bool {
        matches!(
            self.kind,
            T::Close | T::StrClose | T::SigilClose | T::IClose | T::End
        )
    }
}

fn op_from_u8(v: u8) -> Op {
    debug_assert!(v <= Op::Stray as u8);
    // SAFETY: `Op` is `repr(u8)` with contiguous discriminants 0..=Stray, and every `sub` of an
    // `Op` token was written from an `Op` value by this module.
    unsafe { std::mem::transmute::<u8, Op>(v.min(Op::Stray as u8)) }
}

fn kw_from_u8(v: u8) -> Kw {
    debug_assert!(v <= Kw::Literal as u8);
    // SAFETY: as for `op_from_u8`: contiguous `repr(u8)` discriminants 0..=Literal.
    unsafe { std::mem::transmute::<u8, Kw>(v.min(Kw::Literal as u8)) }
}

/// What a bracket-stack entry is waiting for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Open {
    Br(Br, u32),
    /// `do` or `fn` (closed by `end`).
    Block(u32),
    /// An interpolation inside a quoted literal: `(IOpen index, literal open index, quote)`.
    Interp(u32, u32, Quote),
}

/// How a quoted body ends.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Quote {
    /// Closing delimiter byte.
    pub close: u8,
    /// `"""`/`'''`: three closing bytes, only after a newline.
    pub heredoc: bool,
    /// Lowercase sigils, strings, charlists, quoted atoms: escapes and `#{`.
    pub interp: bool,
    /// Sigils take `[a-zA-Z0-9]*` modifiers after the delimiter.
    pub sigil: bool,
    /// Strings and charlists may be quoted keyword keys (`"a b": 1`).
    pub may_key: bool,
}

// Byte classes for the main dispatch.
const C_OTHER: u8 = 0;
const C_WS: u8 = 1;
const C_NL: u8 = 2;
const C_LOWER: u8 = 3;
const C_UPPER: u8 = 4;
const C_DIGIT: u8 = 5;

static CLASS: [u8; 256] = {
    let mut t = [C_OTHER; 256];
    t[b' ' as usize] = C_WS;
    t[b'\t' as usize] = C_WS;
    t[b'\r' as usize] = C_WS;
    t[0x0c] = C_WS;
    t[b'\n' as usize] = C_NL;
    let mut c = b'a';
    while c <= b'z' {
        t[c as usize] = C_LOWER;
        c += 1;
    }
    t[b'_' as usize] = C_LOWER;
    let mut c = 0x80;
    while c <= 0xff {
        t[c] = C_LOWER;
        c += 1;
    }
    let mut c = b'A';
    while c <= b'Z' {
        t[c as usize] = C_UPPER;
        c += 1;
    }
    let mut c = b'0';
    while c <= b'9' {
        t[c as usize] = C_DIGIT;
        c += 1;
    }
    t
};

/// Token flags contributed by a whitespace byte (0: not whitespace).
static WS_FLAGS: [u8; 256] = {
    let mut t = [0u8; 256];
    t[b' ' as usize] = SP;
    t[b'\t' as usize] = SP;
    t[b'\r' as usize] = SP;
    t[0x0c] = SP;
    t[b'\n' as usize] = SP | NL;
    t
};

/// Identifier continuation: `[A-Za-z0-9_]` and any non-ASCII byte.
static IDENT: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 256 {
        let b = c as u8;
        t[c] = b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
        c += 1;
    }
    t
};

/// Words [`Lexer::ident`] classifies (keep in sync with its `match`).
const KEYWORDS: &[&[u8]] = &[
    b"do",
    b"end",
    b"fn",
    b"else",
    b"after",
    b"rescue",
    b"catch",
    b"when",
    b"and",
    b"or",
    b"in",
    b"not",
    b"true",
    b"false",
    b"nil",
    b"def",
    b"defp",
    b"defmacro",
    b"defmacrop",
    b"defguard",
    b"defguardp",
    b"defdelegate",
    b"defmodule",
    b"defprotocol",
    b"defimpl",
    b"describe",
    b"test",
    b"quote",
    b"use",
    b"alias",
    b"import",
    b"require",
    b"unquote",
];

/// Per first byte: bit `n` set if some keyword of length `n` starts with it.
static KW_LENS: [u16; 256] = {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < KEYWORDS.len() {
        let w = KEYWORDS[i];
        t[w[0] as usize] |= 1 << w.len();
        i += 1;
    }
    t
};

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGHS: u64 = 0x8080_8080_8080_8080;

/// Per byte of `x7` (high bits clear): high bit set where the byte is in `lo..=hi`.
#[inline(always)]
fn in_range(x7: u64, lo: u8, hi: u8) -> u64 {
    let ge_lo = x7 + ONES * u64::from(0x80 - lo);
    let gt_hi = x7 + ONES * u64::from(0x7f - hi);
    ge_lo & !gt_hi & HIGHS
}

/// End of the run of `[A-Za-z0-9_]` bytes (and, with `HIGH`, bytes ≥ 0x80) from `p`.
///
/// Eight bytes at a time (SWAR): identifiers average ~6 bytes, so the usual case is one
/// word and one well-predicted branch instead of a byte loop with a mispredicted exit.
#[inline(always)]
fn word_end<const HIGH: bool>(src: &[u8], mut p: usize) -> usize {
    while let Some(chunk) = src.get(p..p + 8) {
        let x = u64::from_le_bytes(chunk.try_into().expect("8 bytes"));
        let x7 = x & !HIGHS;
        let mut word = in_range(x7 | (ONES * 0x20), b'a', b'z')
            | in_range(x7, b'0', b'9')
            | in_range(x7, b'_', b'_');
        if HIGH {
            word |= x & HIGHS;
        } else {
            // A byte ≥ 0x80 whose low bits look like a word byte is not one.
            word &= !x;
        }
        let stop = !word & HIGHS;
        if stop != 0 {
            return p + (stop.trailing_zeros() / 8) as usize;
        }
        p += 8;
    }
    while p < src.len() && (WORD[src[p] as usize] || (HIGH && src[p] >= 0x80)) {
        p += 1;
    }
    p
}

/// `[A-Za-z0-9_]`.
static WORD: [bool; 256] = {
    let mut t = [false; 256];
    let mut c = 0;
    while c < 128 {
        let b = c as u8;
        t[c] = b.is_ascii_alphanumeric() || b == b'_';
        c += 1;
    }
    t
};

#[inline]
fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// tree-sitter-elixir's `is_token_end` (`scanner.c`): whitespace, an operator start, a
/// delimiter, a separator or `#`. End of input (read as NUL) is not a token end there.
#[inline]
fn is_token_end(b: u8) -> bool {
    is_ws(b)
        || matches!(
            b,
            b'@' | b'.'
                | b'+'
                | b'-'
                | b'^'
                | b'*'
                | b'/'
                | b'<'
                | b'>'
                | b'|'
                | b'~'
                | b'='
                | b'&'
                | b'\\'
                | b'%'
                | b'{'
                | b'}'
                | b'['
                | b']'
                | b'('
                | b')'
                | b'"'
                | b'\''
                | b','
                | b';'
                | b'#'
        )
}

/// The tokenizer: borrows the scanner's reusable buffers.
pub(crate) struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    toks: &'a mut Vec<Tok>,
    stack: &'a mut Vec<Open>,
    flags: u8,
    /// Structural problems seen (unclosed or stray delimiters, unterminated literals).
    pub errors: u32,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a [u8], toks: &'a mut Vec<Tok>, stack: &'a mut Vec<Open>) -> Self {
        toks.clear();
        stack.clear();
        // A UTF-8 byte order mark is not part of the program.
        let pos = if src.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        };
        Self {
            src,
            pos,
            toks,
            stack,
            flags: 0,
            errors: 0,
        }
    }

    #[inline]
    fn at(&self, i: usize) -> u8 {
        // Out of range reads as NUL, which no rule accepts.
        self.src.get(i).copied().unwrap_or(0)
    }

    #[inline]
    fn push(&mut self, kind: T, sub: u8, start: usize, end: usize) -> u32 {
        let idx = self.toks.len() as u32;
        self.toks.push(Tok {
            start: start as u32,
            end: end as u32,
            link: NO_LINK,
            kind,
            sub,
            flags: self.flags,
        });
        self.flags = 0;
        idx
    }

    #[inline]
    fn prev_is_dot(&self) -> bool {
        // `foo.do`, `range.end`: a name after `.` is never a keyword. A preceding newline or
        // space is allowed by the grammar (`foo.\n  bar`).
        self.toks.last().is_some_and(|t| t.is_op(Op::Dot))
    }

    /// Tokenizes the whole input.
    pub fn run(mut self) -> u32 {
        let src = self.src;
        let n = src.len();
        loop {
            // Whitespace before the token, inline: a conditional branch here costs far
            // less than a trip through the dispatch below (an indirect jump that misses
            // often).
            let mut p = self.pos;
            let mut f = 0;
            while p < n {
                let c = src[p];
                let w = WS_FLAGS[c as usize];
                if w == 0 {
                    break;
                }
                f |= w;
                p += 1;
                if c != b'\n' {
                    continue;
                }
                // Indentation: skip spaces eight at a time (their flag, SP, is already
                // in `f`).
                while let Some(chunk) = src.get(p..p + 8) {
                    let x = u64::from_le_bytes(chunk.try_into().expect("8 bytes"));
                    let other = x ^ (ONES * u64::from(b' '));
                    if other != 0 {
                        p += (other.trailing_zeros() / 8) as usize;
                        break;
                    }
                    p += 8;
                }
            }
            self.flags |= f;
            self.pos = p;
            let Some(&b) = src.get(p) else { break };
            match CLASS[b as usize] {
                C_LOWER => self.ident(),
                C_UPPER => self.alias(),
                C_DIGIT => self.number(),
                _ => self.punct(b),
            }
        }
        // Unclosed groups extend to the last token.
        let last = (self.toks.len() as u32).saturating_sub(1);
        while let Some(open) = self.stack.pop() {
            self.errors += 1;
            let idx = match open {
                Open::Br(_, i) | Open::Block(i) => i,
                Open::Interp(i, lit, _) => {
                    self.toks[lit as usize].link = last;
                    self.toks[lit as usize].flags |= UNTERM;
                    i
                }
            };
            self.toks[idx as usize].link = last;
        }
        self.errors
    }

    fn ident(&mut self) {
        let src = self.src;
        let start = self.pos;
        let mut p = word_end::<true>(src, start + 1);
        if matches!(self.at(p), b'?' | b'!') {
            p += 1;
        }
        // Keyword key `name: ` (tree-sitter: `/:\s/`).
        if self.at(p) == b':' && is_ws(self.at(p + 1)) {
            self.pos = p + 1;
            self.push(T::KwKey, 0, start, p + 1);
            return;
        }
        self.pos = p;
        let word = &src[start..p];
        if self.prev_is_dot() {
            self.push(T::Ident, Kw::None as u8, start, p);
            return;
        }
        // Most identifiers are not keywords: a first-byte × length filter skips the match.
        if word.len() >= 16 || KW_LENS[word[0] as usize] & (1 << word.len()) == 0 {
            self.push(T::Ident, Kw::None as u8, start, p);
            return;
        }
        let (kind, sub) = match word {
            b"do" => (T::Do, 0),
            b"end" => (T::End, 0),
            b"fn" => (T::Fn, 0),
            b"else" | b"after" | b"rescue" | b"catch" => (T::BlockKw, 0),
            b"when" => (T::Op, Op::When as u8),
            b"and" => (T::Op, Op::And as u8),
            b"or" => (T::Op, Op::Or as u8),
            b"in" => (T::Op, Op::In as u8),
            b"not" => {
                // `not in` is one operator.
                let mut q = p;
                while matches!(self.at(q), b' ' | b'\t') {
                    q += 1;
                }
                // tree-sitter-elixir's external scanner takes `not in` only when a token
                // ends after `in` (`not in?(x)` is `not` applied to the call `in?(x)`).
                if q > p
                    && self.at(q) == b'i'
                    && self.at(q + 1) == b'n'
                    && is_token_end(self.at(q + 2))
                {
                    self.pos = q + 2;
                    self.push(T::Op, Op::NotIn as u8, start, q + 2);
                    return;
                }
                (T::Op, Op::Not as u8)
            }
            b"true" | b"false" | b"nil" => (T::Ident, Kw::Literal as u8),
            b"def" => (T::Ident, Kw::Def as u8),
            b"defp" => (T::Ident, Kw::Defp as u8),
            b"defmacro" => (T::Ident, Kw::Defmacro as u8),
            b"defmacrop" => (T::Ident, Kw::Defmacrop as u8),
            b"defguard" => (T::Ident, Kw::Defguard as u8),
            b"defguardp" => (T::Ident, Kw::Defguardp as u8),
            b"defdelegate" => (T::Ident, Kw::Defdelegate as u8),
            b"defmodule" => (T::Ident, Kw::Defmodule as u8),
            b"defprotocol" => (T::Ident, Kw::Defprotocol as u8),
            b"defimpl" => (T::Ident, Kw::Defimpl as u8),
            b"describe" => (T::Ident, Kw::Describe as u8),
            b"test" => (T::Ident, Kw::Test as u8),
            b"quote" => (T::Ident, Kw::Quote as u8),
            b"use" => (T::Ident, Kw::Use as u8),
            b"alias" => (T::Ident, Kw::Alias as u8),
            b"import" => (T::Ident, Kw::Import as u8),
            b"require" => (T::Ident, Kw::Require as u8),
            b"unquote" => (T::Ident, Kw::Unquote as u8),
            _ => (T::Ident, Kw::None as u8),
        };
        let idx = self.push(kind, sub, start, p);
        match kind {
            T::Do | T::Fn => self.stack.push(Open::Block(idx)),
            T::End => self.close_block(idx),
            _ => {}
        }
    }

    fn alias(&mut self) {
        let src = self.src;
        let start = self.pos;
        let seg = |p: usize| word_end::<false>(src, p);
        let mut p = seg(start + 1);
        if self.at(p) == b':' && is_ws(self.at(p + 1)) {
            self.pos = p + 1;
            self.push(T::KwKey, 0, start, p + 1);
            return;
        }
        // `Foo.Bar`, `Foo . Bar`, `Foo.\n Bar`: tree-sitter's alias token is
        // `sep1(/[A-Z][_a-zA-Z0-9]*/, /\s*\.\s*/)`.
        loop {
            let mut q = p;
            while q < src.len() && is_ws(src[q]) {
                q += 1;
            }
            if self.at(q) != b'.' {
                break;
            }
            q += 1;
            while q < src.len() && is_ws(src[q]) {
                q += 1;
            }
            if !self.at(q).is_ascii_uppercase() {
                break;
            }
            p = seg(q + 1);
        }
        self.pos = p;
        self.push(T::Alias, 0, start, p);
    }

    fn number(&mut self) {
        let src = self.src;
        let start = self.pos;
        let mut p = start + 1;
        let run = |p: usize| word_end::<false>(src, p);
        p = run(p);
        if self.at(p) == b'.' && self.at(p + 1).is_ascii_digit() {
            p = run(p + 1);
            if matches!(self.at(p - 1), b'e' | b'E')
                && matches!(self.at(p), b'+' | b'-')
                && self.at(p + 1).is_ascii_digit()
            {
                p = run(p + 1);
            }
        }
        self.pos = p;
        self.push(T::Num, 0, start, p);
    }

    fn punct(&mut self, b: u8) {
        let p = self.pos;
        match b {
            b'#' => {
                // Comment to end of line.
                self.flags |= SP;
                self.pos = memchr::memchr(b'\n', &self.src[p..]).map_or(self.src.len(), |i| p + i);
            }
            b'"' | b'\'' => {
                let heredoc = self.at(p + 1) == b && self.at(p + 2) == b;
                let open_len = if heredoc { 3 } else { 1 };
                let q = if b == b'"' { Q::String } else { Q::Charlist };
                self.quoted(
                    p,
                    p + open_len,
                    q,
                    Quote {
                        close: b,
                        heredoc,
                        interp: true,
                        sigil: false,
                        may_key: true,
                    },
                );
            }
            b':' => self.colon(),
            b'~' => self.tilde(),
            b'?' => {
                // `?x`, `?\x` (tree-sitter: `/\?(.|\\.)/`).
                let mut e = p + 1;
                if self.at(e) == b'\\' {
                    e += 1;
                }
                if self.at(e) != b'\n' {
                    e += utf8_len(self.at(e));
                }
                let e = e.min(self.src.len());
                self.pos = e;
                self.push(T::Char, 0, p, e);
            }
            b'\\' => {
                if self.at(p + 1) == b'\\' {
                    self.pos = p + 2;
                    self.push(T::Op, Op::Default as u8, p, p + 2);
                } else if self.at(p + 1) == b'\n' {
                    // Line continuation: whitespace, not a newline.
                    self.flags |= SP;
                    self.pos = p + 2;
                } else if self.at(p + 1) == b'\r' && self.at(p + 2) == b'\n' {
                    self.flags |= SP;
                    self.pos = p + 3;
                } else {
                    self.pos = p + 1;
                    self.push(T::Op, Op::Stray as u8, p, p + 1);
                }
            }
            b'(' => self.open(Br::Paren, 1),
            b'[' => self.open(Br::Bracket, 1),
            b'{' => self.open(Br::Brace, 1),
            b')' => self.close(Br::Paren, 1),
            b']' => self.close(Br::Bracket, 1),
            b'}' => self.close(Br::Brace, 1),
            b',' => {
                self.pos = p + 1;
                self.push(T::Comma, 0, p, p + 1);
            }
            b';' => {
                self.pos = p + 1;
                self.push(T::Semi, 0, p, p + 1);
            }
            b'<' if self.at(p + 1) == b'<' && !matches!(self.at(p + 2), b'<' | b'~') => {
                self.open(Br::Bits, 2)
            }
            b'>' if self.at(p + 1) == b'>' && self.at(p + 2) != b'>' => self.close(Br::Bits, 2),
            b'.' if self.at(p + 1) == b'.' && self.at(p + 2) == b'.' => {
                // `...` is an identifier in the grammar.
                self.pos = p + 3;
                self.push(T::Ident, Kw::None as u8, p, p + 3);
            }
            _ => {
                let (op, len) = operator(&self.src[p..]).unwrap_or((Op::Stray, 1));
                self.pos = p + len;
                self.push(T::Op, op as u8, p, p + len);
            }
        }
    }

    fn open(&mut self, br: Br, len: usize) {
        let p = self.pos;
        self.pos = p + len;
        let idx = self.push(T::Open, br as u8, p, p + len);
        self.stack.push(Open::Br(br, idx));
    }

    fn close(&mut self, br: Br, len: usize) {
        let p = self.pos;
        // Fast path: the innermost open group is the one being closed.
        if let Some(&Open::Br(top, o)) = self.stack.last()
            && top == br
        {
            self.stack.pop();
            self.pos = p + len;
            let idx = self.push(T::Close, br as u8, p, p + len);
            self.toks[o as usize].link = idx;
            self.toks[idx as usize].link = o;
            return;
        }
        let limit = self
            .stack
            .iter()
            .rposition(|o| matches!(o, Open::Interp(..)));
        let found = self
            .stack
            .iter()
            .rposition(|o| matches!(o, Open::Br(b, _) if *b == br))
            // Never reach across an interpolation boundary.
            .filter(|&fi| limit.is_none_or(|li| li < fi));
        // `}` ending an interpolation resumes the quoted body.
        if br == Br::Brace
            && found.is_none()
            && let Some(ii) = limit
        {
            let last = (self.toks.len() as u32).saturating_sub(1);
            self.unwind_to(ii, last);
            let Some(Open::Interp(iopen, lit, q)) = self.stack.pop() else {
                unreachable!("unwind_to keeps the entry at ii")
            };
            self.pos = p + 1;
            let idx = self.push(T::IClose, 0, p, p + 1);
            self.toks[idx as usize].link = iopen;
            self.toks[iopen as usize].link = idx;
            self.body(lit as usize, p + 1, q, Some(lit));
            return;
        }
        self.pos = p + len;
        let idx = self.push(T::Close, br as u8, p, p + len);
        match found {
            Some(fi) => {
                self.unwind_to(fi, idx.saturating_sub(1));
                if let Some(Open::Br(_, o)) = self.stack.pop() {
                    self.toks[o as usize].link = idx;
                    self.toks[idx as usize].link = o;
                }
            }
            None => self.errors += 1,
        }
    }

    fn close_block(&mut self, idx: u32) {
        if let Some(&Open::Block(o)) = self.stack.last() {
            self.stack.pop();
            self.toks[o as usize].link = idx;
            self.toks[idx as usize].link = o;
            return;
        }
        let limit = self
            .stack
            .iter()
            .rposition(|o| matches!(o, Open::Interp(..)));
        let found = self
            .stack
            .iter()
            .rposition(|o| matches!(o, Open::Block(_)))
            .filter(|&fi| limit.is_none_or(|li| li < fi));
        match found {
            Some(fi) => {
                self.unwind_to(fi, idx.saturating_sub(1));
                if let Some(Open::Block(o)) = self.stack.pop() {
                    self.toks[o as usize].link = idx;
                    self.toks[idx as usize].link = o;
                }
            }
            None => self.errors += 1,
        }
    }

    /// Pops entries above `keep`: unclosed groups, ending at token `last`.
    fn unwind_to(&mut self, keep: usize, last: u32) {
        while self.stack.len() > keep + 1 {
            self.errors += 1;
            match self.stack.pop() {
                Some(Open::Br(_, i) | Open::Block(i)) => self.toks[i as usize].link = last,
                Some(Open::Interp(i, lit, _)) => {
                    self.toks[i as usize].link = last;
                    self.toks[lit as usize].link = last;
                    self.toks[lit as usize].flags |= UNTERM;
                }
                None => {}
            }
        }
    }

    fn colon(&mut self) {
        let p = self.pos;
        let src = self.src;
        let c = self.at(p + 1);
        if c == b':' {
            if self.at(p + 2) == b':' {
                // `:::` is the atom `:"::"`.
                self.pos = p + 3;
                self.push(T::Atom, 0, p, p + 3);
            } else {
                self.pos = p + 2;
                self.push(T::Op, Op::Type as u8, p, p + 2);
            }
            return;
        }
        if c == b'"' || c == b'\'' {
            self.quoted(
                p,
                p + 2,
                Q::Atom,
                Quote {
                    close: c,
                    heredoc: false,
                    interp: true,
                    sigil: false,
                    may_key: false,
                },
            );
            return;
        }
        if CLASS[c as usize] == C_LOWER || CLASS[c as usize] == C_UPPER {
            // `[\p{ID_Start}_][\p{ID_Continue}@]*[?!]?`
            let mut e = p + 2;
            while e < src.len() && (IDENT[src[e] as usize] || src[e] == b'@') {
                e += 1;
            }
            if matches!(self.at(e), b'?' | b'!') {
                e += 1;
            }
            self.pos = e;
            self.push(T::Atom, 0, p, e);
            return;
        }
        // Operator and special atoms: `:+`, `:..//`, `:<<>>`, `:%{}`, `:{}`, `:%`, `:...`.
        let rest = &src[p + 1..];
        let special: &[&[u8]] = &[b"..//", b"<<>>", b"%{}", b"...", b"{}", b"%"];
        for s in special {
            if rest.starts_with(s) {
                self.pos = p + 1 + s.len();
                self.push(T::Atom, 0, p, self.pos);
                return;
            }
        }
        let len = operator(rest).and_then(|(op, len)| {
            // `=>` is not an atom literal; `%` was handled above.
            (!matches!(op, Op::Assoc | Op::Stray)).then_some(len)
        });
        match len {
            Some(len) => {
                self.pos = p + 1 + len;
                self.push(T::Atom, 0, p, self.pos);
            }
            None => {
                self.pos = p + 1;
                self.push(T::Op, Op::Colon as u8, p, p + 1);
            }
        }
    }

    fn tilde(&mut self) {
        let p = self.pos;
        let src = self.src;
        let c = self.at(p + 1);
        let (name_end, interp) = if c.is_ascii_lowercase() {
            (p + 2, true)
        } else if c.is_ascii_uppercase() {
            let mut e = p + 2;
            while e < src.len() && (src[e].is_ascii_uppercase() || src[e].is_ascii_digit()) {
                e += 1;
            }
            (e, false)
        } else {
            (p + 1, false)
        };
        if name_end > p + 1 {
            let d = self.at(name_end);
            let close = match d {
                b'"' | b'\'' | b'|' | b'/' => Some(d),
                b'(' => Some(b')'),
                b'[' => Some(b']'),
                b'{' => Some(b'}'),
                b'<' => Some(b'>'),
                _ => None,
            };
            if let Some(close) = close {
                let heredoc = matches!(d, b'"' | b'\'')
                    && self.at(name_end + 1) == d
                    && self.at(name_end + 2) == d;
                let content = name_end + if heredoc { 3 } else { 1 };
                let is_h = name_end == p + 2 && c == b'H';
                let before = self.toks.len();
                self.quoted(
                    p,
                    content,
                    Q::String,
                    Quote {
                        close,
                        heredoc,
                        interp,
                        sigil: true,
                        may_key: false,
                    },
                );
                if is_h && let Some(t) = self.toks.get_mut(before) {
                    t.flags |= HEEX;
                }
                return;
            }
        }
        let (op, len) = operator(&src[p..]).unwrap_or((Op::Stray, 1));
        self.pos = p + len;
        self.push(T::Op, op as u8, p, p + len);
    }

    /// Starts a quoted literal at `start` whose content begins at `content`.
    fn quoted(&mut self, start: usize, content: usize, q: Q, quote: Quote) {
        // Reserve the token now (its flags carry the preceding whitespace); `body` fills it in
        // as a complete literal or turns it into an open token at the first interpolation.
        let kind = if quote.sigil { T::Sigil } else { T::Str };
        let idx = self.push(kind, 0, start, content);
        self.toks[idx as usize].flags |= (q as u8) << Q_SHIFT;
        self.body(idx as usize, content, quote, None);
    }

    /// Scans quoted content from `p`. `lit` is the literal's first token; `open` is set once
    /// it has become an open token (after an interpolation).
    fn body(&mut self, lit: usize, mut p: usize, quote: Quote, open: Option<u32>) {
        let src = self.src;
        let n = src.len();
        let seg_start = p;
        loop {
            let found = if quote.interp {
                memchr::memchr3(quote.close, b'\\', b'#', &src[p..])
            } else {
                memchr::memchr2(quote.close, b'\\', &src[p..])
            };
            let Some(off) = found else {
                // Unterminated: content runs to the end of input.
                self.errors += 1;
                self.finish_literal(lit, open, n, n, n, quote, true);
                return;
            };
            let i = p + off;
            let b = src[i];
            if b == quote.close {
                if quote.heredoc {
                    let three = self.at(i + 1) == b && self.at(i + 2) == b;
                    if three && after_newline(src, seg_start, i) {
                        self.finish_literal(lit, open, i, i + 3, n, quote, false);
                        return;
                    }
                    p = i + 1;
                    continue;
                }
                self.finish_literal(lit, open, i, i + 1, n, quote, false);
                return;
            }
            if b == b'\\' {
                let next = self.at(i + 1);
                if quote.interp {
                    if quote.heredoc && next == b'\n' {
                        // tree-sitter keeps `\` + newline as content in heredocs.
                        p = i + 1;
                    } else {
                        self.mark_esc(lit);
                        p = (i + 2).min(n);
                    }
                } else if next == quote.close {
                    p = i + 2;
                } else {
                    p = i + 1;
                }
                continue;
            }
            // `#`
            if self.at(i + 1) != b'{' {
                p = i + 1;
                continue;
            }
            // Interpolation: the literal becomes an open token, code is lexed normally.
            let open_idx = match open {
                Some(o) => o,
                None => {
                    let t = &mut self.toks[lit];
                    t.kind = if quote.sigil {
                        T::SigilOpen
                    } else {
                        T::StrOpen
                    };
                    lit as u32
                }
            };
            self.mark_esc(lit);
            self.pos = i + 2;
            let io = self.push(T::IOpen, 0, i, i + 2);
            self.stack.push(Open::Interp(io, open_idx, quote));
            return;
        }
    }

    fn mark_esc(&mut self, lit: usize) {
        self.toks[lit].flags |= ESC;
    }

    /// Ends a literal whose closing delimiter is `close_start..close_end`.
    #[allow(clippy::too_many_arguments)]
    fn finish_literal(
        &mut self,
        lit: usize,
        open: Option<u32>,
        close_start: usize,
        close_end: usize,
        n: usize,
        quote: Quote,
        unterminated: bool,
    ) {
        let src = self.src;
        let mut end = close_end;
        if quote.sigil {
            while end < n && src[end].is_ascii_alphanumeric() {
                end += 1;
            }
        }
        let mut key = false;
        if quote.may_key && !unterminated && self.at(end) == b':' && is_ws(self.at(end + 1)) {
            end += 1;
            key = true;
        }
        self.pos = end;
        match open {
            None => {
                let t = &mut self.toks[lit];
                let off = t.end - t.start;
                t.sub = off.min(255) as u8;
                t.end = end as u32;
                t.link = close_start as u32;
                if key {
                    t.flags |= KW;
                }
                if unterminated {
                    t.flags |= UNTERM;
                }
            }
            Some(o) => {
                let kind = if quote.sigil {
                    T::SigilClose
                } else {
                    T::StrClose
                };
                let idx = self.push(kind, 0, close_start, end);
                self.toks[idx as usize].link = o;
                let t = &mut self.toks[o as usize];
                t.link = idx;
                if key {
                    t.flags |= KW;
                    self.toks[idx as usize].flags |= KW;
                }
                if unterminated {
                    self.toks[o as usize].flags |= UNTERM;
                }
            }
        }
    }
}

/// True if `i` is preceded, back to a newline at or after `seg_start`, only by whitespace
/// (tree-sitter's heredoc terminator rule).
fn after_newline(src: &[u8], seg_start: usize, i: usize) -> bool {
    let mut j = i;
    while j > seg_start {
        match src[j - 1] {
            b'\n' => return true,
            b' ' | b'\t' | b'\r' => j -= 1,
            _ => return false,
        }
    }
    false
}

#[inline]
fn utf8_len(b: u8) -> usize {
    match b {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xff => 4,
        _ => 1,
    }
}

/// Longest operator at the start of `s`.
fn operator(s: &[u8]) -> Option<(Op, usize)> {
    use Op::*;
    let b = |i: usize| s.get(i).copied().unwrap_or(0);
    let r = match b(0) {
        b'@' => (At, 1),
        b'.' => match b(1) {
            b'.' => (Range, 2),
            _ => (Dot, 1),
        },
        b'+' => match (b(1), b(2)) {
            (b'+', b'+') => (Plus3, 3),
            (b'+', _) => (PlusPlus, 2),
            _ => (Plus, 1),
        },
        b'-' => match (b(1), b(2)) {
            (b'-', b'-') => (Minus3, 3),
            (b'-', _) => (MinusMinus, 2),
            (b'>', _) => (Stab, 2),
            _ => (Minus, 1),
        },
        b'*' => match b(1) {
            b'*' => (Pow, 2),
            _ => (Star, 1),
        },
        b'/' => match b(1) {
            b'/' => (SlashSlash, 2),
            _ => (Slash, 1),
        },
        b'=' => match (b(1), b(2)) {
            (b'=', b'=') => (StrictEq, 3),
            (b'=', _) => (Eq, 2),
            (b'~', _) => (TextMatch, 2),
            (b'>', _) => (Assoc, 2),
            _ => (Match, 1),
        },
        b'!' => match (b(1), b(2)) {
            (b'=', b'=') => (StrictNeq, 3),
            (b'=', _) => (Neq, 2),
            _ => (Bang, 1),
        },
        b'<' => match (b(1), b(2)) {
            (b'<', b'<') => (LShift3, 3),
            (b'<', b'~') => (LShiftTilde, 3),
            (b'~', b'>') => (LTildeR, 3),
            (b'|', b'>') => (LBarR, 3),
            (b'=', _) => (Le, 2),
            (b'-', _) => (LArrow, 2),
            (b'>', _) => (Concat, 2),
            (b'~', _) => (LTilde, 2),
            _ => (Lt, 1),
        },
        b'>' => match (b(1), b(2)) {
            (b'>', b'>') => (RShift3, 3),
            (b'=', _) => (Ge, 2),
            _ => (Gt, 1),
        },
        b'|' => match (b(1), b(2)) {
            (b'|', b'|') => (OrOrOr, 3),
            (b'|', _) => (OrOr, 2),
            (b'>', _) => (Pipe, 2),
            _ => (Bar, 1),
        },
        b'&' => match (b(1), b(2)) {
            (b'&', b'&') => (AndAndAnd, 3),
            (b'&', _) => (AndAnd, 2),
            _ => (Amp, 1),
        },
        b'^' => match (b(1), b(2)) {
            (b'^', b'^') => (Xor3, 3),
            _ => (Caret, 1),
        },
        b'~' => match (b(1), b(2)) {
            (b'~', b'~') => (Tilde3, 3),
            (b'>', b'>') => (TildeRShift, 3),
            (b'>', _) => (TildeR, 2),
            _ => return None,
        },
        b'%' => (Percent, 1),
        b'\\' if b(1) == b'\\' => (Default, 2),
        _ => return None,
    };
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_end_matches_bytewise() {
        let alphabet: &[u8] = b"aZ09_ .:?\x80\xff\x7f@[`{/\n";
        // Every string of up to 11 bytes over a small alphabet at every alignment would
        // be large; a deterministic pseudo-random sample covers the lanes instead.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..20_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let len = (seed % 24) as usize;
            let buf: Vec<u8> = (0..len)
                .map(|i| alphabet[((seed >> (i * 2 % 60)) as usize + i) % alphabet.len()])
                .collect();
            for p in 0..=len {
                let naive = |high: bool| {
                    let mut q = p;
                    while q < len
                        && (buf[q].is_ascii_alphanumeric()
                            || buf[q] == b'_'
                            || (high && buf[q] >= 0x80))
                    {
                        q += 1;
                    }
                    q
                };
                assert_eq!(word_end::<true>(&buf, p), naive(true), "{buf:?} at {p}");
                assert_eq!(word_end::<false>(&buf, p), naive(false), "{buf:?} at {p}");
            }
        }
        // Every byte value in every lane.
        for b in 0..=255u8 {
            for lane in 0..8 {
                let mut buf = [b'a'; 12];
                buf[lane] = b;
                let ok = b.is_ascii_alphanumeric() || b == b'_';
                let want = |high: bool| if ok || (high && b >= 0x80) { 12 } else { lane };
                assert_eq!(
                    word_end::<true>(&buf, 0),
                    want(true),
                    "byte {b:#x} lane {lane}"
                );
                assert_eq!(
                    word_end::<false>(&buf, 0),
                    want(false),
                    "byte {b:#x} lane {lane}"
                );
            }
        }
    }
}
