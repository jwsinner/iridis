//! Edit-local symbol refresh (ADR 0201): when every edit since the last extraction lies inside
//! one `do … end` body that holds no facts — a function, test or `quote` body the extractor
//! skips, or another block (`case`, a DSL macro such as `rule :x do`) with nothing in it the
//! extractor records — the facts are the old ones with their byte ranges and positions
//! shifted, so no tree walk is needed.
//!
//! The fast path holds only when a fresh extraction would produce exactly the shifted facts:
//!
//! 1. the edited bytes and every range whose syntax changed (`Tree::changed_ranges` between the
//!    tree the facts came from, edited along, and the new tree) lie strictly inside the
//!    `do … end` of the outermost `def`-family, `test` or `quote` call around the edit, with
//!    the same call and `do_block` boundaries in both trees;
//! 2. the body yields no facts in either tree: no syntax error in the call; in the new text,
//!    for a skipped body no `~H` (and, for a test, no `defmodule`/`defprotocol`/`defimpl`),
//!    for any other block none of `def`, `test`, `describe`, `@`, `~H`, `Mix.Project`; and no
//!    old fact starts or ends inside the body;
//! 3. the call is not the `deps/0` clause whose body `deps_decl` describes.
//!
//! Otherwise [`refresh`] returns false and the caller extracts from scratch.
//! `tests/incremental.rs` checks the result against fresh parses after random edits.

use tree_sitter::{Node, Tree};

use crate::extract::{DepsDecl, FileSymbols, child_of_kind};
use crate::grammar::{Grammar, K};
use crate::span::{LineIndex, Pos, Span};

/// Bytes `old_lo..old_hi` of the text the symbols were extracted from became
/// `new_lo..new_hi` of the current text; all other bytes are unchanged (shifted after it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dirty {
    pub old_lo: u32,
    pub old_hi: u32,
    pub new_lo: u32,
    pub new_hi: u32,
}

impl Dirty {
    /// Adds the edit `start..old_end` → `new_len` bytes (current-text offsets before the edit).
    pub fn add(prev: Option<Dirty>, start: u32, old_end: u32, new_len: u32) -> Dirty {
        let d = prev.unwrap_or(Dirty {
            old_lo: start,
            old_hi: old_end,
            new_lo: start,
            new_hi: old_end,
        });
        let lo = d.new_lo.min(start);
        let hi = d.new_hi.max(old_end);
        Dirty {
            // Bytes before `new_lo` and after `new_hi` are the same in both texts.
            old_lo: d.old_lo - (d.new_lo - lo),
            old_hi: d.old_hi + (hi - d.new_hi),
            new_lo: lo,
            new_hi: hi - (old_end - start) + new_len,
        }
    }
}

/// Updates `syms` in place for the edits summarised by `d`, if the fast path applies.
/// `old_tree` is the tree `syms` was extracted from, edited with every edit since;
/// `old_line_count` is the line count of that text. Returns false (leaving `syms` untouched)
/// when a full extraction is needed.
pub(crate) fn refresh(
    old_tree: &Tree,
    new_tree: &Tree,
    src: &[u8],
    lines: &LineIndex,
    old_line_count: u32,
    d: Dirty,
    syms: &mut FileSymbols,
) -> bool {
    let g = Grammar::get();
    let (lo, hi) = (d.new_lo as usize, d.new_hi as usize);
    let Some((a1, body1)) = factless_body(g, new_tree.root_node(), src, lo, hi) else {
        return false;
    };
    let Some((a0, body0)) = same_call(g, old_tree, a1) else {
        return false;
    };
    if a0.has_error() || a1.has_error() || body0 != body1 {
        return false;
    }
    let (in_lo, in_hi) = body1;
    // Rule 1: nothing outside the body changed structure.
    for r in old_tree.changed_ranges(new_tree) {
        if r.start_byte < in_lo || r.end_byte > in_hi {
            return false;
        }
    }
    // Rule 3.
    if let DepsDecl::Literal { function, .. } | DepsDecl::NotLiteral { function } = syms.deps_decl
        && function.start_byte as usize == a1.start_byte()
    {
        return false;
    }
    // Rule 2, old facts: none inside the old body. The body's end moved by `delta`.
    let delta = i64::from(d.new_hi) - i64::from(d.old_hi);
    let old_in_lo = in_lo as i64;
    let old_in_hi = in_hi as i64 - delta;
    let inside = |b: u32| old_in_lo < i64::from(b) && i64::from(b) < old_in_hi;
    if any_endpoint(syms, inside) {
        return false;
    }
    let shift = Shift::new(d, lines, old_line_count);
    remap(syms, &shift);
    true
}

/// The outermost call around `lo..hi` whose `do … end` body yields no facts in the new tree
/// (rule 2), with `lo..hi` strictly inside that body. Walking down from the root, the first
/// `def`-family, `test` or `quote` call decides: the extractor stops there. Before it, any
/// other call with a `do` block qualifies if its body holds no fact markers. Returns the call
/// and the body's interior (`do`'s end, `end`'s start).
fn factless_body<'t>(
    g: &Grammar,
    root: Node<'t>,
    src: &[u8],
    lo: usize,
    hi: usize,
) -> Option<(Node<'t>, (usize, usize))> {
    let target = root.descendant_for_byte_range(lo, hi)?;
    let mut n = root;
    loop {
        if g.kind(n) == K::Call {
            let skipped = skipped_kind(g, n, src);
            let body = interior(g, n).filter(|b| b.0 < lo && hi < b.1);
            if skipped {
                return body.filter(|_| !body_may_matter(g, n, src)).map(|b| (n, b));
            }
            if let Some(b) = body
                && !has_fact_markers(&src[b.0..b.1])
            {
                return Some((n, b));
            }
        }
        if n.id() == target.id() {
            return None;
        }
        n = n.child_with_descendant(target)?;
    }
}

/// Text the extractor could record a fact from when it walks a block: definitions, tests,
/// attributes (`@spec` and friends), `~H`, and `use Mix.Project`.
fn has_fact_markers(body: &[u8]) -> bool {
    use memchr::memmem::find;
    memchr::memchr(b'@', body).is_some()
        || [&b"def"[..], b"test", b"describe", b"~H", b"Mix.Project"]
            .iter()
            .any(|k| find(body, k).is_some())
}

/// `def`/`defp`/`defmacro`/`defmacrop`/`defguard`/`defguardp`/`defdelegate`, `test` or
/// `quote`: calls whose bodies the extractor skips unless they may hold facts.
fn skipped_kind(g: &Grammar, call: Node<'_>, src: &[u8]) -> bool {
    let Some(t) = call.child_by_field_id(g.f_target) else {
        return false;
    };
    g.kind(t) == K::Identifier
        && matches!(
            &src[t.byte_range()],
            b"def"
                | b"defp"
                | b"defmacro"
                | b"defmacrop"
                | b"defguard"
                | b"defguardp"
                | b"defdelegate"
                | b"test"
                | b"quote"
        )
}

/// `do`'s end and `end`'s start of the call's `do_block`.
fn interior(g: &Grammar, call: Node<'_>) -> Option<(usize, usize)> {
    let block = child_of_kind(call, g, K::DoBlock)?;
    let first = block.child(0)?;
    let last = block.child(block.child_count().checked_sub(1)?)?;
    if first.kind() != "do" || last.kind() != "end" || last.is_missing() {
        return None;
    }
    Some((first.end_byte(), last.start_byte()))
}

/// The node of `old` with `a`'s byte range and kind (the old tree is edited, so unchanged
/// nodes have the new coordinates), and its body interior.
fn same_call<'t>(g: &Grammar, old: &'t Tree, a: Node<'_>) -> Option<(Node<'t>, (usize, usize))> {
    let range = a.byte_range();
    let mut n = old
        .root_node()
        .descendant_for_byte_range(range.start, range.end)?;
    while n.byte_range() == range {
        if n.kind_id() == a.kind_id() {
            return Some((n, interior(g, n)?));
        }
        n = n.parent()?;
    }
    None
}

/// The extractor's `body_may_matter` for a skipped-kind call (errors are checked by the
/// caller).
fn body_may_matter(g: &Grammar, call: Node<'_>, src: &[u8]) -> bool {
    let bytes = &src[call.byte_range()];
    if memchr::memmem::find(bytes, b"~H").is_some() {
        return true;
    }
    let is_test = call
        .child_by_field_id(g.f_target)
        .is_some_and(|t| &src[t.byte_range()] == b"test");
    is_test
        && [&b"defmodule"[..], b"defprotocol", b"defimpl"]
            .iter()
            .any(|k| memchr::memmem::find(bytes, k).is_some())
}

/// Whether any fact's start or end byte satisfies `f`.
fn any_endpoint(s: &FileSymbols, f: impl Fn(u32) -> bool) -> bool {
    let sp = |x: &Span| f(x.start_byte) || f(x.end_byte);
    s.modules
        .iter()
        .any(|m| sp(&m.name) || sp(&m.span) || m.impl_for.as_ref().is_some_and(sp))
        || s.functions.iter().any(|x| sp(&x.name) || sp(&x.span))
        || s.clauses.iter().any(|x| sp(&x.name) || sp(&x.span))
        || s.attributes.iter().any(|x| sp(&x.name) || sp(&x.span))
        || s.tests.iter().any(|x| sp(&x.name) || sp(&x.span))
        || s.heex.iter().any(|x| sp(&x.span) || sp(&x.content))
        || s.deps
            .iter()
            .any(|x| sp(&x.span) || x.name.as_ref().is_some_and(sp))
        || match &s.deps_decl {
            DepsDecl::Absent => false,
            DepsDecl::Literal { function, list } => sp(function) || sp(list),
            DepsDecl::NotLiteral { function } => sp(function),
        }
}

/// Maps a position of the old text to the new one, for positions outside the dirty range.
struct Shift<'a> {
    old_hi: u32,
    bytes: i64,
    lines: i64,
    /// Line (in the old text) of `old_hi`: positions on it get their column recomputed.
    old_hi_line: u32,
    index: &'a LineIndex,
}

impl<'a> Shift<'a> {
    fn new(d: Dirty, index: &'a LineIndex, old_line_count: u32) -> Self {
        let lines = index.line_count() as i64 - i64::from(old_line_count);
        let new_hi_line = i64::from(index.pos(d.new_hi).line);
        Shift {
            old_hi: d.old_hi,
            bytes: i64::from(d.new_hi) - i64::from(d.old_hi),
            lines,
            old_hi_line: (new_hi_line - lines) as u32,
            index,
        }
    }

    fn at(&self, byte: &mut u32, pos: &mut Pos) {
        if *byte < self.old_hi {
            return;
        }
        let b = (i64::from(*byte) + self.bytes) as u32;
        *byte = b;
        if pos.line == self.old_hi_line {
            *pos = self.index.pos(b);
        } else {
            pos.line = (i64::from(pos.line) + self.lines) as u32;
        }
    }

    fn span(&self, s: &mut Span) {
        self.at(&mut s.start_byte, &mut s.start);
        self.at(&mut s.end_byte, &mut s.end);
    }
}

fn remap(s: &mut FileSymbols, sh: &Shift<'_>) {
    for m in &mut s.modules {
        sh.span(&mut m.name);
        sh.span(&mut m.span);
        if let Some(f) = &mut m.impl_for {
            sh.span(f);
        }
    }
    for f in &mut s.functions {
        sh.span(&mut f.name);
        sh.span(&mut f.span);
    }
    for c in &mut s.clauses {
        sh.span(&mut c.name);
        sh.span(&mut c.span);
    }
    for a in &mut s.attributes {
        sh.span(&mut a.name);
        sh.span(&mut a.span);
    }
    for t in &mut s.tests {
        sh.span(&mut t.name);
        sh.span(&mut t.span);
    }
    for h in &mut s.heex {
        sh.span(&mut h.span);
        sh.span(&mut h.content);
    }
    for e in &mut s.deps {
        sh.span(&mut e.span);
        if let Some(n) = &mut e.name {
            sh.span(n);
        }
    }
    match &mut s.deps_decl {
        DepsDecl::Absent => {}
        DepsDecl::Literal { function, list } => {
            sh.span(function);
            sh.span(list);
        }
        DepsDecl::NotLiteral { function } => sh.span(function),
    }
}

#[cfg(test)]
mod tests {
    use super::Dirty;

    #[test]
    fn dirty_ranges_compose() {
        // Insert 3 bytes at 10, then delete 2 bytes at 20..22 (after it), then insert 1 at 5.
        let d = Dirty::add(None, 10, 10, 3);
        assert_eq!(
            d,
            Dirty {
                old_lo: 10,
                old_hi: 10,
                new_lo: 10,
                new_hi: 13
            }
        );
        let d = Dirty::add(Some(d), 20, 22, 0);
        assert_eq!(
            d,
            Dirty {
                old_lo: 10,
                old_hi: 19,
                new_lo: 10,
                new_hi: 20
            }
        );
        let d = Dirty::add(Some(d), 5, 5, 1);
        assert_eq!(
            d,
            Dirty {
                old_lo: 5,
                old_hi: 19,
                new_lo: 5,
                new_hi: 21
            }
        );
        // An edit inside the range only changes the new end.
        let d = Dirty::add(Some(d), 8, 12, 0);
        assert_eq!(d.new_hi, 17);
        assert_eq!((d.old_lo, d.old_hi), (5, 19));
    }
}
