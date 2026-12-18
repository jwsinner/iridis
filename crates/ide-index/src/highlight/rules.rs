//! The highlight classifier: tree-sitter-elixir's and tree-sitter-heex's bundled
//! `highlights.scm` written as Rust rules over the syntax tree (ADR 0330).
//!
//! `tree_sitter::Query::new` spends ~90 ms analysing the Elixir query against the grammar's
//! parse tables before the first span can be produced. These rules need no compile: a
//! node-kind table built from the grammar's symbol names (a few µs) and one tree walk per
//! call. They emit the same captures as the query would, tagged with the query's pattern
//! index, so the painter's tie-break (inner node wins, then the later pattern) gives
//! identical spans. `tests/highlight_oracle.rs` checks that against the real queries on every
//! fixture and on `phoenix-with-deps`.
//!
//! Query semantics reproduced here (tree-sitter 0.27 `query.c`):
//! - a pattern is matched at every node of its root kind that intersects the range (all
//!   38 + 10 patterns are rooted), so the result is the whole-file captures clipped to the
//!   range;
//! - child steps match direct children in sibling order, not necessarily adjacent;
//! - a `field: X` step matches a child carrying that field; `_` matches any node but
//!   `ERROR`;
//! - the trailing `.` anchor fails if a named sibling (comments included) follows;
//! - `#match?`/`#any-of?` on node text: the regexes used are `^_`, `^[sS]$` and `^[rR]$`.

use tree_sitter::{Language, Node, TreeCursor};

use super::{Cap, HighlightKind};

// Pattern indices in tree-sitter-elixir 0.3.5 `queries/highlights.scm`, in file order.
const P_PERCENT: u32 = 0;
const P_DELIMITER: u32 = 1;
const P_BRACKET: u32 = 2;
const P_BOOLEAN_NIL: u32 = 3;
const P_NUMBER: u32 = 4;
const P_CHAR: u32 = 5;
const P_IDENTIFIER: u32 = 6;
const P_UNUSED: u32 = 7;
const P_BUILTIN: u32 = 8;
const P_COMMENT: u32 = 9;
const P_INTERPOLATION: u32 = 10;
const P_ESCAPE: u32 = 11;
const P_STRING: u32 = 12;
const P_ATOM: u32 = 13;
const P_SIGIL: u32 = 14;
const P_SIGIL_S: u32 = 15;
const P_SIGIL_R: u32 = 16;
const P_LOCAL_CALL: u32 = 17;
const P_REMOTE_CALL: u32 = 18;
const P_FIELD: u32 = 19;
const P_REMOTE_NO_PARENS: u32 = 20;
const P_DEF_KEYWORD: u32 = 21;
const P_KERNEL_KEYWORD: u32 = 22;
const P_DEF_NAME: u32 = 23;
const P_PIPE_IDENT: u32 = 24;
const P_DEF_PIPE: u32 = 25;
const P_PIPE_FIELD: u32 = 26;
const P_CAPTURE_OPERAND: u32 = 27;
const P_OPERATOR_IDENT: u32 = 28;
const P_UNARY_OP: u32 = 29;
const P_BINARY_OP: u32 = 30;
const P_DOT_OP: u32 = 31;
const P_STAB_OP: u32 = 32;
const P_ATTRIBUTE: u32 = 33;
const P_DOC: u32 = 34;
const P_ALIAS: u32 = 35;
const P_ATOM_MODULE: u32 = 36;
const P_RESERVED: u32 = 37;

/// Patterns in the Elixir query (the oracle test checks the count).
#[cfg(test)]
pub(super) const ELIXIR_PATTERNS: usize = 38;
/// Patterns in the HEEx query.
#[cfg(test)]
pub(super) const HEEX_PATTERNS: usize = 10;

// Pattern indices in tree-sitter-heex 0.8.1 `queries/highlights.scm`.
const H_P_BRACKET: u32 = 0;
const H_P_EQ: u32 = 1;
const H_P_DOCTYPE: u32 = 2;
const H_P_COMMENT: u32 = 3;
// 4 is `(ERROR) @error`, which maps to no kind.
const H_P_TAG: u32 = 5;
const H_P_ATTRIBUTE: u32 = 6;
const H_P_SPECIAL: u32 = 7;
const H_P_STRING: u32 = 8;
const H_P_COMPONENT: u32 = 9;

/// Node classes of the Elixir grammar the rules look at (`0`: none).
mod e {
    pub const OTHER: u8 = 0;
    pub const PERCENT: u8 = 1;
    pub const DELIMITER: u8 = 2;
    pub const BRACKET: u8 = 3;
    pub const RBRACE: u8 = 4;
    pub const INTERP_OPEN: u8 = 5;
    pub const BOOLEAN: u8 = 6;
    pub const NIL: u8 = 7;
    pub const INTEGER: u8 = 8;
    pub const FLOAT: u8 = 9;
    pub const CHAR: u8 = 10;
    pub const IDENTIFIER: u8 = 11;
    pub const COMMENT: u8 = 12;
    pub const INTERPOLATION: u8 = 13;
    pub const ESCAPE: u8 = 14;
    pub const STRING: u8 = 15;
    pub const CHARLIST: u8 = 16;
    pub const ATOM: u8 = 17;
    pub const ATOM_OTHER: u8 = 18;
    pub const SIGIL: u8 = 19;
    pub const SIGIL_NAME: u8 = 20;
    pub const CALL: u8 = 21;
    pub const DOT: u8 = 22;
    pub const BINARY_OPERATOR: u8 = 23;
    pub const UNARY_OPERATOR: u8 = 24;
    pub const OPERATOR_IDENTIFIER: u8 = 25;
    pub const STAB_CLAUSE: u8 = 26;
    pub const ALIAS: u8 = 27;
    pub const ARGUMENTS: u8 = 28;
    pub const RESERVED: u8 = 29;
    pub const WHEN: u8 = 30;
    pub const PIPE: u8 = 31;
    pub const AMP: u8 = 32;
    pub const AT: u8 = 33;
}

/// Node classes of the HEEx grammar.
mod h {
    pub const OTHER: u8 = 0;
    pub const BRACKET: u8 = 1;
    pub const EQ: u8 = 2;
    pub const DOCTYPE: u8 = 3;
    pub const COMMENT: u8 = 4;
    pub const TAG: u8 = 5;
    pub const ATTRIBUTE: u8 = 6;
    pub const SPECIAL: u8 = 7;
    pub const STRING: u8 = 8;
    pub const COMPONENT: u8 = 9;
    pub const MODULE: u8 = 10;
    pub const FUNCTION: u8 = 11;
    pub const DOT: u8 = 12;
}

fn elixir_class(named: bool, name: &str) -> u8 {
    match (named, name) {
        (false, "%") => e::PERCENT,
        (false, "," | ";") => e::DELIMITER,
        (false, "(" | ")" | "[" | "]" | "{" | "<<" | ">>") => e::BRACKET,
        (false, "}") => e::RBRACE,
        (false, "#{") => e::INTERP_OPEN,
        (true, "boolean") => e::BOOLEAN,
        (true, "nil") => e::NIL,
        (true, "integer") => e::INTEGER,
        (true, "float") => e::FLOAT,
        (true, "char") => e::CHAR,
        (true, "identifier") => e::IDENTIFIER,
        (true, "comment") => e::COMMENT,
        (true, "interpolation") => e::INTERPOLATION,
        (true, "escape_sequence") => e::ESCAPE,
        (true, "string") => e::STRING,
        (true, "charlist") => e::CHARLIST,
        (true, "atom") => e::ATOM,
        (true, "quoted_atom" | "keyword" | "quoted_keyword") => e::ATOM_OTHER,
        (true, "sigil") => e::SIGIL,
        (true, "sigil_name") => e::SIGIL_NAME,
        (true, "call") => e::CALL,
        (true, "dot") => e::DOT,
        (true, "binary_operator") => e::BINARY_OPERATOR,
        (true, "unary_operator") => e::UNARY_OPERATOR,
        (true, "operator_identifier") => e::OPERATOR_IDENTIFIER,
        (true, "stab_clause") => e::STAB_CLAUSE,
        (true, "alias") => e::ALIAS,
        (true, "arguments") => e::ARGUMENTS,
        (
            false,
            "and" | "or" | "not" | "in" | "not in" | "fn" | "do" | "end" | "catch" | "rescue"
            | "after" | "else",
        ) => e::RESERVED,
        (false, "when") => e::WHEN,
        (false, "|>") => e::PIPE,
        (false, "&") => e::AMP,
        (false, "@") => e::AT,
        _ => e::OTHER,
    }
}

fn heex_class(named: bool, name: &str) -> u8 {
    match (named, name) {
        (
            false,
            "%>" | "--%>" | "-->" | "/>" | "<!" | "<!--" | "<" | "<%!--" | "<%" | "<%#" | "<%%="
            | "<%=" | "</" | "</:" | "<:" | ">" | "{" | "}",
        ) => h::BRACKET,
        (false, "=") => h::EQ,
        (false, ".") => h::DOT,
        (true, "doctype") => h::DOCTYPE,
        (true, "comment") => h::COMMENT,
        (true, "tag_name" | "slot_name") => h::TAG,
        (true, "attribute_name") => h::ATTRIBUTE,
        (true, "special_attribute_name") => h::SPECIAL,
        (true, "attribute_value" | "quoted_attribute_value") => h::STRING,
        (true, "component_name") => h::COMPONENT,
        (true, "module") => h::MODULE,
        (true, "function") => h::FUNCTION,
        _ => h::OTHER,
    }
}

/// Node-kind class tables and field ids, built from the grammars' symbol names.
pub(super) struct Tables {
    elixir: Box<[u8]>,
    heex: Box<[u8]>,
    f_target: u16,
    f_left: u16,
    f_right: u16,
    f_operator: u16,
    f_operand: u16,
    f_quoted_start: u16,
    f_quoted_end: u16,
}

fn class_table(lang: &Language, class: fn(bool, &str) -> u8) -> Box<[u8]> {
    (0..lang.node_kind_count())
        .map(|id| {
            let id = id as u16;
            match lang.node_kind_for_id(id) {
                Some(name) => class(lang.node_kind_is_named(id), name),
                None => 0,
            }
        })
        .collect()
}

impl Tables {
    /// Builds the tables (a few µs: one pass over each grammar's ~300 symbol names).
    pub(super) fn build(elixir: &Language, heex: &Language) -> Self {
        let field = |name: &str| elixir.field_id_for_name(name).map_or(u16::MAX, |f| f.get());
        Tables {
            elixir: class_table(elixir, elixir_class),
            heex: class_table(heex, heex_class),
            f_target: field("target"),
            f_left: field("left"),
            f_right: field("right"),
            f_operator: field("operator"),
            f_operand: field("operand"),
            f_quoted_start: field("quoted_start"),
            f_quoted_end: field("quoted_end"),
        }
    }

    #[inline]
    fn el(&self, n: Node<'_>) -> u8 {
        // `ERROR` (id 65535) is outside the table: class OTHER.
        self.elixir.get(n.kind_id() as usize).copied().unwrap_or(0)
    }

    #[inline]
    fn hx(&self, n: Node<'_>) -> u8 {
        self.heex.get(n.kind_id() as usize).copied().unwrap_or(0)
    }
}

/// Collects captures into `caps`, clipped to `r0..r1`.
struct Sink<'a> {
    caps: &'a mut Vec<Cap>,
    r0: usize,
    r1: usize,
}

impl Sink<'_> {
    #[inline]
    fn push(&mut self, n: Node<'_>, pattern: u32, kind: HighlightKind) {
        let (ns, ne) = (n.start_byte(), n.end_byte());
        let (s, e) = (ns.max(self.r0), ne.min(self.r1));
        if s < e {
            self.caps.push(Cap {
                node_start: ns as u32,
                node_end: ne as u32,
                pattern,
                start: s as u32,
                end: e as u32,
                kind: kind as u8,
            });
        }
    }
}

#[inline]
fn field(c: &TreeCursor<'_>) -> u16 {
    c.field_id().map_or(0, |f| f.get())
}

#[inline]
fn text<'s>(n: Node<'_>, src: &'s [u8]) -> &'s [u8] {
    src.get(n.start_byte()..n.end_byte()).unwrap_or(&[])
}

const BUILTINS: &[&[u8]] = &[
    b"__MODULE__",
    b"__DIR__",
    b"__ENV__",
    b"__CALLER__",
    b"__STACKTRACE__",
];
const DEF_KEYWORDS: &[&[u8]] = &[
    b"def",
    b"defdelegate",
    b"defexception",
    b"defguard",
    b"defguardp",
    b"defimpl",
    b"defmacro",
    b"defmacrop",
    b"defmodule",
    b"defn",
    b"defnp",
    b"defoverridable",
    b"defp",
    b"defprotocol",
    b"defstruct",
];
const KERNEL_KEYWORDS: &[&[u8]] = &[
    b"alias",
    b"case",
    b"cond",
    b"for",
    b"if",
    b"import",
    b"quote",
    b"raise",
    b"receive",
    b"require",
    b"reraise",
    b"super",
    b"throw",
    b"try",
    b"unless",
    b"unquote",
    b"unquote_splicing",
    b"use",
    b"with",
];
const DEF_FUNCTIONS: &[&[u8]] = &[
    b"def",
    b"defdelegate",
    b"defguard",
    b"defguardp",
    b"defmacro",
    b"defmacrop",
    b"defn",
    b"defnp",
    b"defp",
];
const DOC_ATTRIBUTES: &[&[u8]] = &[b"moduledoc", b"typedoc", b"doc"];

/// Walks every node of the cursor's tree that intersects `r0..r1` in pre-order, calling
/// `visit` with the cursor on it (`visit` must leave the cursor where it found it).
fn walk<'t>(
    c: &mut TreeCursor<'t>,
    r0: usize,
    r1: usize,
    mut visit: impl FnMut(&mut TreeCursor<'t>),
) {
    let root = c.node();
    if root.end_byte() <= r0 || root.start_byte() >= r1 {
        return;
    }
    'node: loop {
        visit(c);
        // Descend to the first child ending after r0 (earlier ones lie before the range).
        if c.goto_first_child_for_byte(r0).is_some() {
            if c.node().start_byte() < r1 {
                continue 'node;
            }
            c.goto_parent();
        }
        // The next sibling if it starts before r1; else up (later siblings start later still).
        loop {
            if c.goto_next_sibling() && c.node().start_byte() < r1 {
                continue 'node;
            }
            if !c.goto_parent() {
                return;
            }
        }
    }
}

/// Runs `f` on each child of the cursor's node, then returns the cursor to the node.
#[inline]
fn children<'t>(c: &mut TreeCursor<'t>, mut f: impl FnMut(&mut TreeCursor<'t>)) {
    if c.goto_first_child() {
        loop {
            f(c);
            if !c.goto_next_sibling() {
                break;
            }
        }
        c.goto_parent();
    }
}

/// The Elixir captures of `tree` in `r0..r1`. When `sigils` is given, also every `sigil` node
/// intersecting the range, in source order (for the `~H` layer).
pub(super) fn collect_elixir<'t>(
    t: &Tables,
    c: &mut TreeCursor<'t>,
    src: &[u8],
    r0: usize,
    r1: usize,
    caps: &mut Vec<Cap>,
    mut sigils: Option<&mut dyn FnMut(Node<'_>)>,
) {
    let mut out = Sink { caps, r0, r1 };
    walk(c, r0, r1, |c| {
        let n = c.node();
        match t.el(n) {
            e::OTHER => {}
            e::PERCENT => out.push(n, P_PERCENT, HighlightKind::Punctuation),
            e::DELIMITER => out.push(n, P_DELIMITER, HighlightKind::Punctuation),
            e::BRACKET | e::RBRACE => out.push(n, P_BRACKET, HighlightKind::Punctuation),
            e::BOOLEAN | e::NIL => out.push(n, P_BOOLEAN_NIL, HighlightKind::Constant),
            e::INTEGER | e::FLOAT => out.push(n, P_NUMBER, HighlightKind::Number),
            e::CHAR => out.push(n, P_CHAR, HighlightKind::Constant),
            e::IDENTIFIER => {
                out.push(n, P_IDENTIFIER, HighlightKind::Variable);
                let s = text(n, src);
                if s.first() == Some(&b'_') {
                    out.push(n, P_UNUSED, HighlightKind::UnusedVariable);
                }
                if BUILTINS.contains(&s) {
                    out.push(n, P_BUILTIN, HighlightKind::Constant);
                }
            }
            e::COMMENT => out.push(n, P_COMMENT, HighlightKind::Comment),
            e::INTERPOLATION => interpolation(t, c, &mut out),
            e::ESCAPE => out.push(n, P_ESCAPE, HighlightKind::StringEscape),
            e::STRING | e::CHARLIST => out.push(n, P_STRING, HighlightKind::String),
            e::ATOM | e::ATOM_OTHER => out.push(n, P_ATOM, HighlightKind::Atom),
            e::SIGIL => {
                sigil(t, c, src, &mut out);
                if let Some(f) = sigils.as_mut() {
                    f(n);
                }
            }
            e::CALL => call(t, c, src, &mut out),
            e::BINARY_OPERATOR => binary_operator(t, c, &mut out),
            e::UNARY_OPERATOR => unary_operator(t, c, src, &mut out),
            e::OPERATOR_IDENTIFIER => out.push(n, P_OPERATOR_IDENT, HighlightKind::Operator),
            e::DOT => {
                if let Some(op) = n.child_by_field_id(t.f_operator)
                    && !op.is_error()
                {
                    out.push(op, P_DOT_OP, HighlightKind::Operator);
                }
            }
            e::STAB_CLAUSE => {
                if let Some(op) = n.child_by_field_id(t.f_operator)
                    && !op.is_error()
                {
                    out.push(op, P_STAB_OP, HighlightKind::Operator);
                }
            }
            e::ALIAS => out.push(n, P_ALIAS, HighlightKind::Module),
            e::RESERVED | e::WHEN => out.push(n, P_RESERVED, HighlightKind::Keyword),
            _ => {}
        }
    });
}

/// `(interpolation "#{" @punctuation.special "}" @punctuation.special) @embedded`
fn interpolation(t: &Tables, c: &mut TreeCursor<'_>, out: &mut Sink<'_>) {
    let n = c.node();
    // A `#{` matches with any later `}`, and the other way round.
    let (mut i, mut first_open, mut last_close) = (0usize, usize::MAX, None);
    children(c, |c| {
        match t.el(c.node()) {
            e::INTERP_OPEN if first_open == usize::MAX => first_open = i,
            e::RBRACE => last_close = Some(i),
            _ => {}
        }
        i += 1;
    });
    let Some(last_close) = last_close.filter(|&l| l > first_open && first_open != usize::MAX)
    else {
        return;
    };
    out.push(n, P_INTERPOLATION, HighlightKind::Plain);
    i = 0;
    children(c, |c| {
        let k = t.el(c.node());
        if (k == e::INTERP_OPEN && i < last_close) || (k == e::RBRACE && i > first_open) {
            out.push(c.node(), P_INTERPOLATION, HighlightKind::Interpolation);
        }
        i += 1;
    });
}

/// The `quoted_start` and `quoted_end` children of a sigil, in that order (`_`: not
/// `ERROR`), and whether a `sigil_name` comes before the start.
fn sigil_parts<'t>(
    t: &Tables,
    c: &mut TreeCursor<'t>,
) -> (Option<Node<'t>>, Option<Node<'t>>, Option<Node<'t>>) {
    let (mut name, mut qs, mut qe) = (None, None, None);
    let mut name_before_start = false;
    children(c, |c| {
        let n = c.node();
        let f = field(c);
        if qs.is_none() {
            if f == t.f_quoted_start && !n.is_error() {
                qs = Some(n);
                name_before_start = name.is_some();
            } else if name.is_none() && t.el(n) == e::SIGIL_NAME {
                name = Some(n);
            }
        } else if qe.is_none() && f == t.f_quoted_end && !n.is_error() {
            qe = Some(n);
        }
    });
    (name.filter(|_| name_before_start), qs, qe)
}

/// Patterns 14–16: sigil delimiters and the sigil, by name.
fn sigil(t: &Tables, c: &mut TreeCursor<'_>, src: &[u8], out: &mut Sink<'_>) {
    let n = c.node();
    let (Some(name), Some(qs), Some(qe)) = sigil_parts(t, c) else {
        return;
    };
    let mut paint = |p, k| {
        out.push(n, p, k);
        out.push(qs, p, k);
        out.push(qe, p, k);
    };
    paint(P_SIGIL, HighlightKind::Sigil);
    match text(name, src) {
        b"s" | b"S" => paint(P_SIGIL_S, HighlightKind::String),
        b"r" | b"R" => paint(P_SIGIL_R, HighlightKind::Regex),
        _ => {}
    }
}

/// Patterns 17–23, 25 and 36, rooted at `call`.
fn call(t: &Tables, c: &mut TreeCursor<'_>, src: &[u8], out: &mut Sink<'_>) {
    let mut target = None;
    let mut named_after_target = false;
    let mut def_fn = false;
    let (mut def_name, mut def_pipe) = (false, false);
    children(c, |c| {
        let n = c.node();
        match target {
            None => {
                if field(c) == t.f_target {
                    target = Some(n);
                    def_fn = t.el(n) == e::IDENTIFIER && DEF_FUNCTIONS.contains(&text(n, src));
                }
            }
            Some(_) => {
                named_after_target |= n.is_named();
                if def_fn && t.el(n) == e::ARGUMENTS {
                    let (a, b) = def_arguments(t, c, out);
                    def_name |= a;
                    def_pipe |= b;
                }
            }
        }
    });
    let Some(target) = target else {
        return;
    };
    match t.el(target) {
        e::IDENTIFIER => {
            out.push(target, P_LOCAL_CALL, HighlightKind::Function);
            let s = text(target, src);
            if DEF_KEYWORDS.contains(&s) {
                out.push(target, P_DEF_KEYWORD, HighlightKind::Keyword);
            }
            if KERNEL_KEYWORDS.contains(&s) {
                out.push(target, P_KERNEL_KEYWORD, HighlightKind::Keyword);
            }
            if def_name {
                out.push(target, P_DEF_NAME, HighlightKind::Keyword);
            }
            if def_pipe {
                out.push(target, P_DEF_PIPE, HighlightKind::Keyword);
            }
        }
        e::DOT => {
            let left = target.child_by_field_id(t.f_left);
            let right = target.child_by_field_id(t.f_right);
            if let Some(r) = right.filter(|r| t.el(*r) == e::IDENTIFIER) {
                out.push(r, P_REMOTE_CALL, HighlightKind::Function);
                if !named_after_target {
                    out.push(r, P_FIELD, HighlightKind::Property);
                    if let Some(l) = left
                        && matches!(t.el(l), e::ALIAS | e::ATOM)
                        && l.start_byte() <= r.start_byte()
                        && l.id() != r.id()
                    {
                        out.push(r, P_REMOTE_NO_PARENS, HighlightKind::Function);
                    }
                }
            }
            if let Some(l) = left.filter(|l| t.el(*l) == e::ATOM) {
                out.push(l, P_ATOM_MODULE, HighlightKind::Module);
            }
        }
        _ => {}
    }
}

/// Patterns 23 and 25 inside the `arguments` of a `def`-like call: captures the names and
/// returns whether each pattern matched (the call's target is then captured too).
fn def_arguments(t: &Tables, c: &mut TreeCursor<'_>, out: &mut Sink<'_>) -> (bool, bool) {
    let (mut name, mut pipe) = (false, false);
    children(c, |c| {
        let n = c.node();
        match t.el(n) {
            e::IDENTIFIER => {
                out.push(n, P_DEF_NAME, HighlightKind::Function);
                name = true;
            }
            e::BINARY_OPERATOR => {
                let p = binary_parts(t, c);
                if let (Some(l), Some(op)) = (p.left, p.op)
                    && p.left_before_op
                    && t.el(l) == e::IDENTIFIER
                    && t.el(op) == e::WHEN
                {
                    out.push(l, P_DEF_NAME, HighlightKind::Function);
                    name = true;
                }
                if let (Some(op), Some(r)) = (p.op, p.right)
                    && p.op_before_right
                    && t.el(op) == e::PIPE
                    && t.el(r) == e::IDENTIFIER
                {
                    out.push(r, P_DEF_PIPE, HighlightKind::Variable);
                    pipe = true;
                }
            }
            _ => {}
        }
    });
    (name, pipe)
}

/// The `left`, `operator` and `right` children of a binary operator (each unique).
struct BinaryParts<'t> {
    left: Option<Node<'t>>,
    op: Option<Node<'t>>,
    right: Option<Node<'t>>,
    left_before_op: bool,
    op_before_right: bool,
}

fn binary_parts<'t>(t: &Tables, c: &mut TreeCursor<'t>) -> BinaryParts<'t> {
    let mut p = BinaryParts {
        left: None,
        op: None,
        right: None,
        left_before_op: false,
        op_before_right: false,
    };
    children(c, |c| {
        let f = field(c);
        let n = c.node();
        if f == t.f_left && p.left.is_none() {
            p.left = Some(n);
        } else if f == t.f_operator && p.op.is_none() {
            p.op = Some(n);
            p.left_before_op = p.left.is_some();
        } else if f == t.f_right && p.right.is_none() {
            p.right = Some(n);
            p.op_before_right = p.op.is_some();
        }
    });
    p
}

/// Patterns 24, 26 and 30, rooted at `binary_operator`.
fn binary_operator(t: &Tables, c: &mut TreeCursor<'_>, out: &mut Sink<'_>) {
    let p = binary_parts(t, c);
    let Some(op) = p.op else {
        return;
    };
    if !op.is_error() {
        out.push(op, P_BINARY_OP, HighlightKind::Operator);
    }
    if t.el(op) != e::PIPE || !p.op_before_right {
        return;
    }
    let Some(r) = p.right else {
        return;
    };
    match t.el(r) {
        e::IDENTIFIER => out.push(r, P_PIPE_IDENT, HighlightKind::Function),
        e::CALL => {
            if let Some(d) = r.child_by_field_id(t.f_target)
                && t.el(d) == e::DOT
                && let Some(i) = d.child_by_field_id(t.f_right)
                && t.el(i) == e::IDENTIFIER
            {
                out.push(i, P_PIPE_FIELD, HighlightKind::Function);
            }
        }
        _ => {}
    }
}

/// Patterns 27, 29, 33 and 34, rooted at `unary_operator`.
fn unary_operator(t: &Tables, c: &mut TreeCursor<'_>, src: &[u8], out: &mut Sink<'_>) {
    let mut op: Option<Node<'_>> = None;
    let (mut attribute, mut doc) = (false, false);
    children(c, |c| {
        let n = c.node();
        let f = field(c);
        let Some(o) = op else {
            if f == t.f_operator {
                op = Some(n);
            }
            return;
        };
        if f != t.f_operand {
            return;
        }
        match (t.el(o), t.el(n)) {
            (e::AMP, e::INTEGER) => out.push(n, P_CAPTURE_OPERAND, HighlightKind::Operator),
            (e::AT, e::IDENTIFIER | e::BOOLEAN | e::NIL) => {
                out.push(n, P_ATTRIBUTE, HighlightKind::Attribute);
                attribute = true;
            }
            (e::AT, e::CALL) => {
                let (a, d) = attribute_call(t, c, src, out);
                attribute |= a;
                doc |= d;
            }
            _ => {}
        }
    });
    let Some(op) = op else {
        return;
    };
    if !op.is_error() {
        out.push(op, P_UNARY_OP, HighlightKind::Operator);
    }
    if attribute {
        out.push(op, P_ATTRIBUTE, HighlightKind::Attribute);
    }
    if doc {
        out.push(op, P_DOC, HighlightKind::DocComment);
    }
}

/// The operand `call` of `@`: pattern 33's `(call target: (identifier) @attribute)` and
/// pattern 34's doc arguments. Returns whether each matched.
fn attribute_call(
    t: &Tables,
    c: &mut TreeCursor<'_>,
    src: &[u8],
    out: &mut Sink<'_>,
) -> (bool, bool) {
    let mut target = None;
    let (mut attribute, mut doc) = (false, false);
    children(c, |c| {
        let n = c.node();
        match target {
            None => {
                if field(c) == t.f_target {
                    target = Some(n);
                    if t.el(n) == e::IDENTIFIER {
                        out.push(n, P_ATTRIBUTE, HighlightKind::Attribute);
                        attribute = true;
                    }
                }
            }
            Some(tn) => {
                if t.el(n) == e::ARGUMENTS
                    && t.el(tn) == e::IDENTIFIER
                    && DOC_ATTRIBUTES.contains(&text(tn, src))
                {
                    doc |= doc_arguments(t, c, out);
                }
            }
        }
    });
    (attribute, doc)
}

/// Pattern 34's `(arguments [(string) (charlist) (sigil …) (boolean)])`.
fn doc_arguments(t: &Tables, c: &mut TreeCursor<'_>, out: &mut Sink<'_>) -> bool {
    let mut matched = false;
    children(c, |c| {
        let n = c.node();
        match t.el(n) {
            e::STRING | e::CHARLIST | e::BOOLEAN => {
                out.push(n, P_DOC, HighlightKind::DocComment);
                matched = true;
            }
            e::SIGIL => {
                if let (_, Some(qs), Some(qe)) = sigil_parts(t, c) {
                    out.push(n, P_DOC, HighlightKind::DocComment);
                    out.push(qs, P_DOC, HighlightKind::DocComment);
                    out.push(qe, P_DOC, HighlightKind::DocComment);
                    matched = true;
                }
            }
            _ => {}
        }
    });
    matched
}

/// The HEEx captures of a template tree in `r0..r1`.
pub(super) fn collect_heex(
    t: &Tables,
    c: &mut TreeCursor<'_>,
    r0: usize,
    r1: usize,
    caps: &mut Vec<Cap>,
) {
    let mut out = Sink { caps, r0, r1 };
    walk(c, r0, r1, |c| {
        let n = c.node();
        match t.hx(n) {
            h::OTHER => {}
            h::BRACKET => out.push(n, H_P_BRACKET, HighlightKind::Punctuation),
            h::EQ => out.push(n, H_P_EQ, HighlightKind::Operator),
            h::DOCTYPE => out.push(n, H_P_DOCTYPE, HighlightKind::Constant),
            h::COMMENT => out.push(n, H_P_COMMENT, HighlightKind::Comment),
            h::TAG => out.push(n, H_P_TAG, HighlightKind::Tag),
            h::ATTRIBUTE => out.push(n, H_P_ATTRIBUTE, HighlightKind::Attribute),
            h::SPECIAL => out.push(n, H_P_SPECIAL, HighlightKind::Keyword),
            h::STRING => out.push(n, H_P_STRING, HighlightKind::String),
            h::COMPONENT => children(c, |c| {
                let k = c.node();
                match t.hx(k) {
                    h::MODULE => out.push(k, H_P_COMPONENT, HighlightKind::Module),
                    h::FUNCTION => out.push(k, H_P_COMPONENT, HighlightKind::Function),
                    h::DOT => out.push(k, H_P_COMPONENT, HighlightKind::Punctuation),
                    _ => {}
                }
            }),
            _ => {}
        }
    });
}
