//! Purpose-built cold scanner (ticket A-10b, tickets T7, ADR 0070–0072).
//!
//! Extracts the same [`FileSymbols`] as the tree-sitter path ([`crate::Extractor`]) without
//! building a syntax tree: one tokenizer pass over the bytes ([`lex`]), then a walk over the
//! token array that recognizes the handful of calls the index cares about (`defmodule`,
//! `def`…, `describe`/`test`, `@spec`…, `use Mix.Project`, `quote`, `alias`/`import`/
//! `require`, `~H`) and analyses only their heads with a small precedence parser.
//!
//! The rules mirror `extract.rs` node for node; where they need a tree-sitter notion (a call's
//! extent, the root operator of a head, a keyword list) it is recomputed from tokens:
//!
//! - A call without parentheses extends to the first token at its own nesting level that
//!   ends the expression: `;`, a closing bracket or `end` of an enclosing group, a block
//!   keyword (`else`…), `->`, or a newline after a complete expression that is not followed
//!   by a binary operator (tree-sitter-elixir's `_newline_before_binary_operator`). A `do` at
//!   that level attaches a block, which ends at its `end`.
//! - Groups (`(…)`, `[…]`, `{…}`, `<<…>>`, `do…end`, `fn…end`, interpolated literals) are
//!   skipped in O(1) through the links the tokenizer stores.
//!
//! The open-buffer path keeps tree-sitter (incremental reparse, highlighting, error
//! recovery); this scanner is for cold indexing of files on disk. `tests/scan_diff.rs`
//! checks both produce identical facts on the fixtures and the conformance corpus.

mod exunit;
mod lex;

pub use exunit::{ExUnitDecl, ExUnitDeclKind};

use crate::extract::{
    AttrKind, AttributeDecl, Clause, DefKind, DepElement, DepsDecl, FileSymbols, FunctionDef,
    HeexRegion, ModuleDef, ModuleKind, NONE, TestBlock, TestKind,
};
use crate::span::{Pos, Span};
use lex::{Br, ESC, HEEX, KW, Kw, Lexer, NO_LINK, Op, Q, T, Tok, UNTERM};

/// Reusable scanner: token, line and frame buffers grow to the largest file seen and are
/// reused, so scanning allocates nothing in steady state.
#[derive(Debug, Default)]
pub struct Scanner {
    toks: Vec<Tok>,
    stack: Vec<lex::Open>,
    lines: Vec<u32>,
    frames: Vec<Frame>,
    uses_mix: Vec<bool>,
    symbols: FileSymbols,
}

impl Scanner {
    /// Creates a scanner with empty buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Scans `src` and returns its symbols (valid until the next call).
    ///
    /// `error_nodes` counts structural problems the tokenizer saw (unclosed or stray
    /// delimiters, unterminated literals); `missing_nodes` is always 0. Both are 0 for valid
    /// code, as with tree-sitter.
    pub fn scan(&mut self, src: &[u8]) -> &FileSymbols {
        let mut out = std::mem::take(&mut self.symbols);
        self.scan_into(src, &mut out);
        self.symbols = out;
        &self.symbols
    }

    /// Profiling hook: tokenize only; returns the token count.
    #[doc(hidden)]
    pub fn bench_lex(&mut self, src: &[u8]) -> usize {
        Lexer::new(src, &mut self.toks, &mut self.stack).run();
        self.toks.len()
    }

    /// Scans `src` into `out` (cleared first, capacity kept).
    pub fn scan_into(&mut self, src: &[u8], out: &mut FileSymbols) {
        out.clear();
        // Spans are u32 (Span invariant): larger inputs are not indexed.
        if src.len() >= u32::MAX as usize {
            return;
        }
        let errors = Lexer::new(src, &mut self.toks, &mut self.stack).run();
        self.lines.clear();
        self.lines.push(0);
        for i in memchr::memchr_iter(b'\n', src) {
            self.lines.push(i as u32 + 1);
        }
        self.frames.clear();
        self.uses_mix.clear();
        let mut p = Parse {
            src,
            toks: &self.toks,
            lines: &self.lines,
            frames: &mut self.frames,
            uses_mix: &mut self.uses_mix,
            out,
        };
        p.run();
        out.error_nodes = errors;
    }
}

/// Lexical context, like the tree-sitter extractor's frame stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FK {
    Module(u32),
    Describe(u32),
    Test,
    DefBody,
    Quote,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    /// Last token of the call.
    end: u32,
    kind: FK,
}

/// A recognized call: `name args`, `name(args)`, `name do … end`.
#[derive(Clone, Copy, Debug)]
struct Call {
    /// Argument tokens (`do` block excluded), as `start..end`.
    args: Option<(usize, usize)>,
    /// Byte where tree-sitter's `arguments` node starts.
    args_start: u32,
    /// The `do` keyword of an attached block.
    do_tok: Option<usize>,
    /// Last token of the call.
    last: usize,
}

/// Root of an expression: what tree-sitter's node for it would be.
#[derive(Clone, Copy, Debug)]
enum Root {
    /// `binary_operator`; the operator token.
    Binary(usize),
    /// `unary_operator`; the operator token.
    Unary(usize),
    /// Anything else, as `start..end` tokens.
    Primary(usize, usize),
}

/// Deepest operator nesting analysed in a head before giving up (malicious input guard).
const MAX_DEPTH: u32 = 200;

struct Parse<'a> {
    src: &'a [u8],
    toks: &'a [Tok],
    lines: &'a [u32],
    frames: &'a mut Vec<Frame>,
    uses_mix: &'a mut Vec<bool>,
    out: &'a mut FileSymbols,
}

impl Parse<'_> {
    fn run(&mut self) {
        let n = self.toks.len();
        let mut i = 0;
        loop {
            // Most tokens are nothing to the walk: skip them in a tight loop, and only
            // then pay for the frame stack and the dispatch.
            while i < n && !self.toks[i].walk_stop() {
                i += 1;
            }
            if i >= n {
                break;
            }
            while let Some(f) = self.frames.last()
                && (f.end as usize) < i
            {
                self.frames.pop();
            }
            let t = self.toks[i];
            i = match t.kind {
                T::Ident if !matches!(t.kw(), Kw::None | Kw::Literal | Kw::Unquote) => {
                    self.special(i)
                }
                T::Op if t.is_op(Op::At) => self.attribute(i),
                T::Sigil => {
                    if t.flags & HEEX != 0 {
                        self.heex(t);
                    }
                    i + 1
                }
                // Sigils are leaves in tree-sitter: their interpolations are not walked.
                T::SigilOpen => self.group_end(i) + 1,
                _ => i + 1,
            };
        }
    }

    // ---- token helpers ------------------------------------------------------------------

    #[inline]
    fn text(&self, t: Tok) -> &[u8] {
        &self.src[t.start as usize..t.end as usize]
    }

    /// Last token of the group opened at `k` (or `k` itself if it opens none).
    #[inline]
    fn group_end(&self, k: usize) -> usize {
        let t = self.toks[k];
        if t.is_opener() {
            if t.link == NO_LINK {
                self.toks.len() - 1
            } else {
                (t.link as usize).max(k)
            }
        } else {
            k
        }
    }

    fn pos(&self, byte: u32) -> Pos {
        let line = self.lines.partition_point(|&s| s <= byte) - 1;
        Pos {
            line: line as u32,
            col: byte - self.lines[line],
        }
    }

    fn span(&self, start: u32, end: u32) -> Span {
        Span {
            start_byte: start,
            end_byte: end,
            start: self.pos(start),
            end: self.pos(end),
        }
    }

    fn tok_span(&self, k: usize) -> Span {
        let t = self.toks[k];
        self.span(t.start, t.end)
    }

    /// Span from the start of token `a` to the end of token `b`.
    fn range_span(&self, a: usize, b: usize) -> Span {
        self.span(self.toks[a].start, self.toks[b].end)
    }

    fn top(&self) -> Option<FK> {
        self.frames.last().map(|f| f.kind)
    }

    fn current_module(&self) -> u32 {
        for f in self.frames.iter().rev() {
            if let FK::Module(m) = f.kind {
                return m;
            }
        }
        NONE
    }

    /// Next comma-separated piece of `*k..b` at nesting level 0.
    fn next_piece(&self, k: &mut usize, b: usize) -> Option<(usize, usize)> {
        while *k < b {
            let s = *k;
            let mut e = s;
            while e < b && self.toks[e].kind != T::Comma {
                e = self.group_end(e) + 1;
            }
            let e = e.min(b);
            *k = e + 1;
            if e > s {
                return Some((s, e));
            }
        }
        None
    }

    fn first_piece(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let mut k = a;
        self.next_piece(&mut k, b)
    }

    /// A piece starting with a keyword key is a `pair` of tree-sitter's `keywords` node.
    fn is_kw_piece(&self, k: usize) -> bool {
        let t = self.toks[k];
        t.kind == T::KwKey || (matches!(t.kind, T::Str | T::StrOpen) && t.flags & KW != 0)
    }

    fn key_starts_with(&self, k: usize, key: &[u8]) -> bool {
        let t = self.toks[k];
        t.kind == T::KwKey && self.text(t).starts_with(key)
    }

    /// Value tokens of the first `do:` pair in `a..b`'s keywords (tree-sitter: last
    /// `keywords` child, first `do:` pair).
    fn do_keyword(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let mut k = a;
        let mut in_kw = false;
        while let Some((pa, pb)) = self.next_piece(&mut k, b) {
            in_kw |= self.is_kw_piece(pa);
            if in_kw && self.key_starts_with(pa, b"do:") {
                return Some((pa + 1, pb));
            }
        }
        None
    }

    // ---- expression structure -----------------------------------------------------------

    /// Whether token `p` leaves an expression complete (a following newline can end it).
    fn complete(&self, p: usize) -> bool {
        let t = self.toks[p];
        match t.kind {
            T::Op
            | T::Comma
            | T::KwKey
            | T::Do
            | T::Fn
            | T::BlockKw
            | T::Open
            | T::StrOpen
            | T::SigilOpen
            | T::IOpen
            | T::Semi => false,
            T::Str | T::StrClose => t.flags & KW == 0,
            _ => true,
        }
    }

    /// Whether a newline before token `k` continues the expression (tree-sitter-elixir's
    /// `_newline_before_binary_operator` and `_newline_before_do`).
    fn continues(&self, k: usize) -> bool {
        let t = self.toks[k];
        match t.kind {
            T::Do => true,
            T::Op => {
                let op = t.sub;
                op == Op::Dot as u8 || (Op::LArrow as u8..=Op::Pow as u8).contains(&op)
            }
            _ => false,
        }
    }

    /// Whether token `k` (not the first argument) ends a call without parentheses.
    fn terminates(&self, k: usize) -> bool {
        let t = self.toks[k];
        match t.kind {
            T::Semi | T::BlockKw => true,
            T::Op if t.is_op(Op::Stab) => true,
            _ if t.is_closer() => true,
            _ => t.nl() && self.complete(k - 1) && !self.continues(k),
        }
    }

    /// Whether token `j` can start an argument of a call without parentheses.
    fn arg_start(&self, j: usize) -> bool {
        let t = self.toks[j];
        match t.kind {
            T::Ident
            | T::Alias
            | T::Atom
            | T::KwKey
            | T::Num
            | T::Char
            | T::Str
            | T::StrOpen
            | T::Sigil
            | T::SigilOpen
            | T::Open
            | T::Fn => true,
            T::Op => match t.op() {
                Some(
                    Op::At | Op::Amp | Op::Bang | Op::Caret | Op::Tilde3 | Op::Not | Op::Percent,
                ) => true,
                // `foo -1` is a call, `foo - 1` a subtraction (`_before_unary_op`).
                Some(Op::Plus | Op::Minus) => self
                    .toks
                    .get(j + 1)
                    .is_some_and(|u| u.start == t.end && !u.sp()),
                _ => false,
            },
            _ => false,
        }
    }

    /// The call whose target identifier is token `i`, if it is one.
    fn call(&self, i: usize) -> Option<Call> {
        let n = self.toks.len();
        let j = i + 1;
        let nt = *self.toks.get(j)?;
        if nt.kind == T::Open && nt.sub == Br::Paren as u8 && !nt.sp() {
            let close = self.group_end(j);
            let args_end = if self.toks[close].kind == T::Close {
                close
            } else {
                close + 1
            };
            let mut do_tok = None;
            let mut last = close;
            if close + 1 < n && self.toks[close + 1].kind == T::Do {
                do_tok = Some(close + 1);
                last = self.group_end(close + 1);
            }
            return Some(Call {
                args: Some((j + 1, args_end)),
                args_start: nt.start,
                do_tok,
                last,
            });
        }
        if !nt.sp() || nt.nl() {
            return None;
        }
        if nt.kind == T::Do {
            // `for x <- @list do … end` attaches the block to the outermost call (`for`):
            // inside another call's arguments `name do` is just an identifier.
            if self.in_call_args(i) {
                return None;
            }
            return Some(Call {
                args: None,
                args_start: nt.start,
                do_tok: Some(j),
                last: self.group_end(j),
            });
        }
        if !self.arg_start(j) {
            return None;
        }
        let mut k = j;
        let mut last = j;
        while k < n {
            if k > j && self.terminates(k) {
                break;
            }
            if self.toks[k].kind == T::Do {
                return Some(Call {
                    args: Some((j, k)),
                    args_start: nt.start,
                    do_tok: Some(k),
                    last: self.group_end(k),
                });
            }
            last = self.group_end(k);
            k = last + 1;
        }
        Some(Call {
            args: Some((j, k.min(n))),
            args_start: nt.start,
            do_tok: None,
            last,
        })
    }

    /// Whether token `i` lies in the arguments of a call without parentheses that starts
    /// earlier in the same expression (scanning back to the expression's start).
    fn in_call_args(&self, i: usize) -> bool {
        let mut k = i;
        while k > 0 {
            if self.terminates(k) {
                return false;
            }
            k -= 1;
            let t = self.toks[k];
            if t.is_closer() {
                if t.link == NO_LINK || t.link as usize >= k {
                    return false;
                }
                k = t.link as usize;
                continue;
            }
            if t.is_opener() || matches!(t.kind, T::Semi | T::BlockKw) || t.is_op(Op::Stab) {
                return false;
            }
            if t.kind == T::Ident && t.kw() != Kw::Literal {
                let u = self.toks[k + 1];
                if u.sp() && !u.nl() && self.arg_start(k + 1) {
                    return true;
                }
            }
        }
        false
    }

    /// Precedence of a prefix operator at `i`.
    fn prefix_prec(&self, i: usize) -> Option<u8> {
        let t = self.toks[i];
        Some(match t.op()? {
            Op::At => 220,
            Op::Amp => {
                if self
                    .toks
                    .get(i + 1)
                    .is_some_and(|u| u.kind == T::Num && u.start == t.end)
                {
                    235
                } else {
                    60
                }
            }
            Op::Bang | Op::Caret | Op::Tilde3 | Op::Not | Op::Plus | Op::Minus => 200,
            _ => return None,
        })
    }

    /// Precedence and right-associativity of a binary operator at `k`
    /// (tree-sitter-elixir's `PREC` table).
    fn binary(&self, k: usize) -> Option<(u8, bool)> {
        use Op::*;
        Some(match self.toks[k].op()? {
            LArrow | Default => (10, false),
            When => (20, true),
            Type => (30, true),
            Bar => (40, true),
            Assoc => (50, true),
            Match => (70, true),
            OrOr | OrOrOr | Or => (80, false),
            AndAnd | AndAndAnd | And => (90, false),
            Eq | Neq | TextMatch | StrictEq | StrictNeq => (100, false),
            Lt | Gt | Le | Ge => (110, false),
            Pipe | LShift3 | RShift3 | LShiftTilde | TildeRShift | LTilde | TildeR | LTildeR
            | LBarR => (120, false),
            In | NotIn => (130, false),
            Xor3 => (140, false),
            SlashSlash => (150, true),
            PlusPlus | MinusMinus | Plus3 | Minus3 | Concat | Range => (160, true),
            Plus | Minus => (170, false),
            Star | Slash => (180, false),
            Pow => (190, false),
            _ => return None,
        })
    }

    /// End (exclusive) of the operand starting at `i`: a literal, name or group, with `.`,
    /// call and access suffixes.
    fn primary_end(&self, i: usize, b: usize) -> Option<usize> {
        let t = self.toks[i];
        let mut k = match t.kind {
            T::Ident | T::Alias | T::Atom | T::Num | T::Char | T::Sigil => i + 1,
            T::Str if t.flags & KW == 0 => i + 1,
            T::StrOpen if t.flags & KW == 0 => self.group_end(i) + 1,
            T::Open | T::SigilOpen | T::Fn => self.group_end(i) + 1,
            T::Op if t.is_op(Op::Range) => i + 1,
            T::Op if t.is_op(Op::Percent) => {
                // `%{…}` or `%Name{…}`.
                let mut k = i + 1;
                if k < b && !(self.toks[k].kind == T::Open && self.toks[k].sub == Br::Brace as u8) {
                    k = self.primary_end(k, b)?;
                    // The struct name's suffix loop stops before `{`; a `%name{}` brace
                    // directly after the name belongs to the map.
                }
                if k < b && self.toks[k].kind == T::Open && self.toks[k].sub == Br::Brace as u8 {
                    self.group_end(k) + 1
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        while k < b {
            let u = self.toks[k];
            if u.is_op(Op::Dot) {
                k += 1;
                if k >= b {
                    return None;
                }
                let v = self.toks[k];
                match v.kind {
                    T::Ident | T::Alias | T::Str | T::StrOpen | T::Open => {
                        k = self.group_end(k) + 1;
                    }
                    T::Op | T::Do | T::End | T::Fn | T::BlockKw => k += 1,
                    _ => return None,
                }
                continue;
            }
            if u.kind == T::Open
                && !u.sp()
                && (u.sub == Br::Paren as u8 || u.sub == Br::Bracket as u8)
            {
                k = self.group_end(k) + 1;
                continue;
            }
            break;
        }
        Some(k)
    }

    /// Precedence-climbing parse of `i..b`; returns where it stopped and the root.
    fn expr(&self, i: usize, b: usize, min_prec: u8, depth: u32) -> Option<(usize, Root)> {
        if i >= b || depth > MAX_DEPTH {
            return None;
        }
        let op_ident = self.toks[i].kind == T::Op
            && self.toks.get(i + 1).is_some_and(|u| u.is_op(Op::Slash))
            && i + 1 < b;
        let (mut k, mut root) = match self.prefix_prec(i) {
            // `&>=/2`, `&+/2`: an operator name with arity is an operand.
            Some(_) if op_ident => (i + 1, Root::Primary(i, i + 1)),
            Some(p) => (self.expr(i + 1, b, p, depth + 1)?.0, Root::Unary(i)),
            None if op_ident => (i + 1, Root::Primary(i, i + 1)),
            None => {
                let j = self.primary_end(i, b)?;
                // `is_map body`: a call without parentheses takes the rest of the range.
                let named = self.toks[j - 1].kind == T::Ident
                    && self.toks[j - 1].kw() != Kw::Literal
                    && (j == i + 1 || self.toks[j - 2].is_op(Op::Dot));
                if named && j < b && self.toks[j].sp() && !self.toks[j].nl() && self.arg_start(j) {
                    return Some((b, Root::Primary(i, b)));
                }
                (j, Root::Primary(i, j))
            }
        };
        while k < b {
            let (p, right) = self.binary(k)?;
            if p < min_prec {
                break;
            }
            // `when` and `|` take a keyword list on the right (`… when a: term`).
            let after = if matches!(self.toks[k].op(), Some(Op::When | Op::Bar))
                && k + 1 < b
                && self.is_kw_piece(k + 1)
            {
                b
            } else {
                self.expr(k + 1, b, if right { p } else { p + 1 }, depth + 1)?
                    .0
            };
            root = Root::Binary(k);
            k = after;
        }
        Some((k, root))
    }

    /// Root of the whole range `a..b`, if it parses as one expression.
    fn root(&self, a: usize, b: usize) -> Option<Root> {
        match self.expr(a, b, 0, 0)? {
            (k, r) if k == b => Some(r),
            _ => None,
        }
    }

    /// (arity, defaults) of the arguments `a..b` of a call head (tree-sitter `call_arity`).
    fn call_arity(&self, a: usize, b: usize) -> (u8, u8) {
        let mut arity = 0u8;
        let mut defaults = 0u8;
        let mut kw = false;
        let mut k = a;
        while let Some((pa, pb)) = self.next_piece(&mut k, b) {
            if self.is_kw_piece(pa) {
                // All pairs form one `keywords` argument.
                if !kw {
                    kw = true;
                    arity = arity.saturating_add(1);
                }
                continue;
            }
            arity = arity.saturating_add(1);
            if let Some(Root::Binary(op)) = self.root(pa, pb)
                && self.toks[op].is_op(Op::Default)
            {
                defaults = defaults.saturating_add(1);
            }
        }
        (arity, defaults)
    }

    /// `name` or `name(args)` with an identifier target: (name token, arity, defaults).
    fn named_head(&self, root: Root, allow_unquote: bool) -> Option<(usize, u8, u8)> {
        let Root::Primary(s, e) = root else {
            return None;
        };
        let t = self.toks[s];
        if t.kind != T::Ident || t.kw() == Kw::Literal {
            return None;
        }
        if e == s + 1 {
            return Some((s, 0, 0));
        }
        let o = self.toks.get(s + 1)?;
        if o.kind == T::Open && o.sub == Br::Paren as u8 && !o.sp() {
            let close = self.group_end(s + 1);
            if close + 1 == e {
                if !allow_unquote && t.kw() == Kw::Unquote {
                    return None;
                }
                let (a, d) = self.call_arity(s + 2, close);
                return Some((s, a, d));
            }
        }
        None
    }

    /// Whether the definition head at `a..b` is a named call without parentheses
    /// (`foo a, b`, `foo (x)`, `foo -1`), the rare style tree-sitter parses as a nested
    /// call taking the rest of the arguments.
    fn no_parens_head(&self, a: usize, b: usize) -> bool {
        let t = self.toks[a];
        t.kind == T::Ident
            && !matches!(t.kw(), Kw::Literal | Kw::Unquote)
            && a + 1 < b
            && self.toks[a + 1].sp()
            && self.arg_start(a + 1)
    }

    // ---- constructs ---------------------------------------------------------------------

    /// Handles a special identifier at `i`; returns the next token to look at.
    fn special(&mut self, i: usize) -> usize {
        let kw = self.toks[i].kw();
        let top = self.top();
        match kw {
            Kw::Defmodule | Kw::Defprotocol | Kw::Defimpl => {
                if matches!(top, Some(FK::DefBody | FK::Quote)) {
                    return i + 1;
                }
                let Some(c) = self.call(i) else {
                    return i + 1;
                };
                let Some((a, b)) = c.args else {
                    return i + 1;
                };
                let kind = match kw {
                    Kw::Defmodule => ModuleKind::Module,
                    Kw::Defprotocol => ModuleKind::Protocol,
                    _ => ModuleKind::Impl,
                };
                let m = self.module(i, kind, c, a, b);
                self.frames.push(Frame {
                    end: c.last as u32,
                    kind: FK::Module(m),
                });
            }
            Kw::Def
            | Kw::Defp
            | Kw::Defmacro
            | Kw::Defmacrop
            | Kw::Defguard
            | Kw::Defguardp
            | Kw::Defdelegate => {
                let Some(c) = self.call(i) else {
                    return i + 1;
                };
                if let Some(FK::Module(m)) = top
                    && let Some((a, b)) = c.args
                {
                    let kind = match kw {
                        Kw::Def => DefKind::Def,
                        Kw::Defp => DefKind::Defp,
                        Kw::Defmacro => DefKind::Defmacro,
                        Kw::Defmacrop => DefKind::Defmacrop,
                        Kw::Defguard => DefKind::Defguard,
                        Kw::Defguardp => DefKind::Defguardp,
                        _ => DefKind::Defdelegate,
                    };
                    self.def(i, kind, m, c, a, b);
                }
                // Bodies define nothing; only `~H` regions are looked for inside.
                self.frames.push(Frame {
                    end: c.last as u32,
                    kind: FK::DefBody,
                });
            }
            Kw::Describe => {
                if matches!(top, Some(FK::Module(_))) {
                    self.test(i, TestKind::Describe, NONE);
                }
            }
            Kw::Test => match top {
                Some(FK::Module(_)) => self.test(i, TestKind::Test, NONE),
                Some(FK::Describe(d)) => self.test(i, TestKind::Test, d),
                _ => {}
            },
            Kw::Quote => {
                // Also the keyword forms (`quote do: …`): generated code is not a definition.
                if let Some(c) = self.call(i) {
                    self.frames.push(Frame {
                        end: c.last as u32,
                        kind: FK::Quote,
                    });
                }
            }
            Kw::Use => {
                if let Some(FK::Module(m)) = top
                    && let Some(c) = self.call(i)
                {
                    if let Some((a, b)) = c.args
                        && let Some((pa, pb)) = self.first_piece(a, b)
                        && pb == pa + 1
                        && self.toks[pa].kind == T::Alias
                        && self.text(self.toks[pa]) == b"Mix.Project"
                    {
                        self.uses_mix[m as usize] = true;
                    }
                    // Not descended (tree-sitter extractor).
                    return c.last + 1;
                }
            }
            Kw::Alias | Kw::Import | Kw::Require => {
                if let Some(c) = self.call(i) {
                    return c.last + 1;
                }
            }
            Kw::None | Kw::Literal | Kw::Unquote => {}
        }
        i + 1
    }

    fn module(&mut self, i: usize, kind: ModuleKind, c: Call, a: usize, b: usize) -> u32 {
        let mut name = None;
        let mut impl_for = None;
        let mut in_kw = false;
        let mut k = a;
        while let Some((pa, pb)) = self.next_piece(&mut k, b) {
            in_kw |= self.is_kw_piece(pa);
            if in_kw {
                if self.key_starts_with(pa, b"for:") && pb > pa + 1 {
                    impl_for = Some(self.range_span(pa + 1, pb - 1));
                }
            } else if name.is_none()
                && pb == pa + 1
                && matches!(self.toks[pa].kind, T::Alias | T::Atom)
            {
                name = Some(self.tok_span(pa));
            }
        }
        // A missing name (mid-edit `defmodule do`) still yields a module.
        let name = name.unwrap_or_else(|| self.span(c.args_start, c.args_start));
        let idx = self.out.modules.len() as u32;
        let span = self.range_span(i, c.last);
        self.out.modules.push(ModuleDef {
            kind,
            name,
            impl_for,
            parent: self.current_module(),
            span,
        });
        self.uses_mix.push(false);
        idx
    }

    fn def(&mut self, i: usize, kind: DefKind, m: u32, c: Call, a: usize, b: usize) {
        let (name, arity, defaults, has_guard, do_kw) = if self.no_parens_head(a, b) {
            // `def foo a, b do`, `def foo (x)`: the head is a call without parentheses,
            // which takes every remaining argument of `def` (keywords and `when` included,
            // as tree-sitter nests them), so `def` itself has no `do:` and no guard.
            let (arity, defaults) = self.call_arity(a + 1, b);
            (a, arity, defaults, false, false)
        } else {
            let Some((pa, pb)) = self.first_piece(a, b) else {
                return;
            };
            if self.is_kw_piece(pa) {
                return;
            }
            let Some(mut root) = self.root(pa, pb) else {
                return;
            };
            let mut has_guard = false;
            if let Root::Binary(op) = root
                && self.toks[op].is_op(Op::When)
            {
                has_guard = true;
                let Some(left) = self.root(pa, op) else {
                    return;
                };
                root = left;
            }
            let (name, arity, defaults) = match root {
                Root::Binary(op) => (op, 2, 0),
                Root::Unary(op) => (op, 1, 0),
                Root::Primary(..) => match self.named_head(root, false) {
                    Some(h) => h,
                    None => return,
                },
            };
            (
                name,
                arity,
                defaults,
                has_guard,
                self.do_keyword(a, b).is_some(),
            )
        };
        let has_body = match kind {
            // A guard's body is its `when` expression; a delegate is a complete definition.
            DefKind::Defguard | DefKind::Defguardp => has_guard,
            DefKind::Defdelegate => true,
            _ => c.do_tok.is_some() || do_kw,
        };
        let span = self.range_span(i, c.last);
        let name_span = self.tok_span(name);
        let clause = Clause {
            span,
            name: name_span,
            has_guard,
            has_body,
            arity,
            defaults,
        };
        let arity_min = arity - defaults;
        let src = self.src;
        let name_text = &src[name_span.bytes()];
        let grouped = match self.out.functions.last_mut() {
            Some(f)
                if f.module == m
                    && f.kind == kind
                    && f.arity_max == arity
                    && &src[f.name.bytes()] == name_text =>
            {
                f.clause_count += 1;
                f.span = Span::join(f.span, span);
                f.arity_min = f.arity_min.min(arity_min);
                true
            }
            _ => false,
        };
        if !grouped {
            self.out.functions.push(FunctionDef {
                module: m,
                kind,
                name: name_span,
                arity_min,
                arity_max: arity,
                first_clause: self.out.clauses.len() as u32,
                clause_count: 1,
                span,
            });
        }
        self.out.clauses.push(clause);
        let is_deps =
            arity == 0 && name_text == b"deps" && matches!(kind, DefKind::Def | DefKind::Defp);
        if is_deps && self.uses_mix[m as usize] && matches!(self.out.deps_decl, DepsDecl::Absent) {
            self.deps(span, c, a, b);
        }
    }

    fn deps(&mut self, function: Span, c: Call, a: usize, b: usize) {
        // Body: `do … end` block, or `, do: expr`.
        let body = match c.do_tok {
            Some(d) => {
                let e = self.group_end(d);
                let end = if self.toks[e].kind == T::End {
                    e
                } else {
                    e + 1
                };
                Some((d + 1, end))
            }
            None => self.do_keyword(a, b),
        };
        let list = body.and_then(|(ba, bb)| {
            let t = self.toks.get(ba)?;
            (bb > ba
                && t.kind == T::Open
                && t.sub == Br::Bracket as u8
                && self.group_end(ba) + 1 == bb)
                .then_some(ba)
        });
        let Some(open) = list else {
            self.out.deps_decl = DepsDecl::NotLiteral { function };
            return;
        };
        let close = self.group_end(open);
        self.out.deps_decl = DepsDecl::Literal {
            function,
            list: self.range_span(open, close),
        };
        let content_end = if self.toks[close].kind == T::Close {
            close
        } else {
            close + 1
        };
        let mut kw: Option<(usize, usize)> = None;
        let mut k = open + 1;
        while let Some((pa, pb)) = self.next_piece(&mut k, content_end) {
            if self.is_kw_piece(pa) {
                // All pairs form one `keywords` element.
                kw = Some((kw.map_or(pa, |(s, _)| s), pb));
                continue;
            }
            let t = self.toks[pa];
            let name =
                if t.kind == T::Open && t.sub == Br::Brace as u8 && self.group_end(pa) + 1 == pb {
                    let tuple_end = self.group_end(pa);
                    self.first_piece(pa + 1, tuple_end)
                        .filter(|&(ta, tb)| tb == ta + 1 && self.toks[ta].kind == T::Atom)
                        .map(|(ta, _)| {
                            let a = self.toks[ta];
                            // Without the leading `:`.
                            self.span(a.start + 1, a.end)
                        })
                } else {
                    None
                };
            self.out.deps.push(DepElement {
                span: self.range_span(pa, pb - 1),
                name,
            });
        }
        if let Some((s, e)) = kw {
            self.out.deps.push(DepElement {
                span: self.range_span(s, e - 1),
                name: None,
            });
        }
    }

    fn test(&mut self, i: usize, kind: TestKind, parent: u32) {
        let Some(c) = self.call(i) else {
            return;
        };
        let Some((a, b)) = c.args else {
            return;
        };
        let Some((pa, pb)) = self.first_piece(a, b) else {
            return;
        };
        if self.is_kw_piece(pa) {
            return;
        }
        let t = self.toks[pa];
        if !matches!(t.kind, T::Str | T::StrOpen) || t.quoted() != Q::String {
            return;
        }
        let (name, interpolated) = if t.kind == T::Str {
            if pb != pa + 1 {
                return;
            }
            let content = if t.flags & UNTERM != 0 {
                self.span(t.start + u32::from(t.sub), self.src.len() as u32)
            } else {
                self.span(t.start + u32::from(t.sub), t.link)
            };
            (content, t.flags & ESC != 0)
        } else {
            let close = self.group_end(pa);
            if close + 1 != pb {
                return;
            }
            let end = if self.toks[close].kind == T::StrClose {
                self.toks[close].start
            } else {
                self.src.len() as u32
            };
            (self.span(t.end, end.max(t.end)), true)
        };
        let has_body = c.do_tok.is_some() || self.do_keyword(a, b).is_some();
        let idx = self.out.tests.len() as u32;
        let span = self.range_span(i, c.last);
        self.out.tests.push(TestBlock {
            kind,
            module: self.current_module(),
            parent,
            name,
            interpolated,
            has_body,
            span,
        });
        self.frames.push(Frame {
            end: c.last as u32,
            kind: match kind {
                TestKind::Describe => FK::Describe(idx),
                TestKind::Test => FK::Test,
            },
        });
    }

    /// `@name …` at `i`: records typespec-like declarations; the operand is never walked.
    fn attribute(&mut self, i: usize) -> usize {
        let j = i + 1;
        let Some(&nt) = self.toks.get(j) else {
            return j;
        };
        if nt.kind != T::Ident {
            return j;
        }
        let Some(c) = self.call(j) else {
            return j + 1;
        };
        if let Some(FK::Module(m)) = self.top()
            && let Some((a, b)) = c.args
        {
            let kind = match self.text(nt) {
                b"spec" => Some(AttrKind::Spec),
                b"callback" => Some(AttrKind::Callback),
                b"macrocallback" => Some(AttrKind::Macrocallback),
                b"type" => Some(AttrKind::Type),
                b"typep" => Some(AttrKind::Typep),
                b"opaque" => Some(AttrKind::Opaque),
                _ => None,
            };
            if let Some(kind) = kind
                && let Some((pa, pb)) = self.first_piece(a, b)
                && !self.is_kw_piece(pa)
                && let Some(mut root) = self.root(pa, pb)
            {
                // `name(args) :: t when …` → strip `when`, then `::`.
                for op in [Op::When, Op::Type] {
                    if let Root::Binary(o) = root
                        && self.toks[o].is_op(op)
                        && let Some(left) = self.root(pa, o)
                    {
                        root = left;
                    }
                }
                if let Some((name, arity, _)) = self.named_head(root, true) {
                    let decl = AttributeDecl {
                        module: m,
                        kind,
                        name: self.tok_span(name),
                        arity,
                        span: self.range_span(i, c.last),
                    };
                    self.out.attributes.push(decl);
                }
            }
        }
        c.last + 1
    }

    fn heex(&mut self, t: Tok) {
        let span = self.span(t.start, t.end);
        let content_start = t.start + u32::from(t.sub);
        let content_end = if t.flags & UNTERM != 0 {
            self.src.len() as u32
        } else {
            t.link
        };
        let content = self.span(content_start, content_end.max(content_start));
        self.out.heex.push(HeexRegion { span, content });
    }
}

#[cfg(test)]
mod tests;
