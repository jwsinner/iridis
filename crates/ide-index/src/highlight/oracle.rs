//! Test-only oracle: the tree-sitter query engine the rules replaced (ADR 0330).
//!
//! Captures come from `tree_sitter::Query` over tree-sitter-elixir's and tree-sitter-heex's
//! bundled `highlights.scm`, exactly as the highlighter produced them before P-05. The
//! comparison tests paint both through the same code and require identical spans.

use std::sync::OnceLock;

use tree_sitter::{Node, Query, QueryCursor, StreamingIterator, Tree};

use super::{Cap, HighlightKind, rules};
use crate::grammar::Grammar;

struct HighlightQuery {
    query: Query,
    kinds: Vec<Option<HighlightKind>>,
}

fn compile(language: &tree_sitter::Language, source: &str, patterns: usize) -> HighlightQuery {
    let query = Query::new(language, source).expect("bundled highlights.scm compiles");
    assert_eq!(
        query.pattern_count(),
        patterns,
        "highlights.scm changed: update highlight/rules.rs"
    );
    let kinds = query
        .capture_names()
        .iter()
        .map(|n| HighlightKind::from_capture(n))
        .collect();
    HighlightQuery { query, kinds }
}

fn elixir_query() -> &'static HighlightQuery {
    static Q: OnceLock<HighlightQuery> = OnceLock::new();
    Q.get_or_init(|| {
        compile(
            &Grammar::get().elixir,
            tree_sitter_elixir::HIGHLIGHTS_QUERY,
            rules::ELIXIR_PATTERNS,
        )
    })
}

fn heex_query() -> &'static HighlightQuery {
    static Q: OnceLock<HighlightQuery> = OnceLock::new();
    Q.get_or_init(|| {
        compile(
            &Grammar::get().heex,
            tree_sitter_heex::HIGHLIGHTS_QUERY,
            rules::HEEX_PATTERNS,
        )
    })
}

fn sigil_query() -> &'static Query {
    static Q: OnceLock<Query> = OnceLock::new();
    Q.get_or_init(|| Query::new(&Grammar::get().elixir, "(sigil) @sigil").expect("valid query"))
}

/// The query engine with its cursor.
pub(super) struct QueryEngine {
    cursor: QueryCursor,
}

impl QueryEngine {
    pub(super) fn new() -> Self {
        elixir_query();
        heex_query();
        sigil_query();
        QueryEngine {
            cursor: QueryCursor::new(),
        }
    }

    fn collect(
        &mut self,
        hq: &HighlightQuery,
        tree: &Tree,
        src: &[u8],
        r0: usize,
        r1: usize,
        caps: &mut Vec<Cap>,
    ) {
        self.cursor.set_byte_range(r0..r1);
        let mut it = self.cursor.captures(&hq.query, tree.root_node(), src);
        while let Some((m, i)) = it.next() {
            let c = m.captures()[*i];
            let Some(kind) = hq.kinds[c.index as usize] else {
                continue;
            };
            let ns = c.node.start_byte();
            let ne = c.node.end_byte();
            let s = ns.max(r0);
            let e = ne.min(r1);
            if s >= e {
                continue;
            }
            caps.push(Cap {
                node_start: ns as u32,
                node_end: ne as u32,
                pattern: m.pattern_index as u32,
                start: s as u32,
                end: e as u32,
                kind: kind as u8,
            });
        }
    }

    pub(super) fn collect_elixir<'t>(
        &mut self,
        tree: &'t Tree,
        src: &[u8],
        r0: usize,
        r1: usize,
        caps: &mut Vec<Cap>,
        sigils: Option<&mut dyn FnMut(Node<'_>)>,
    ) {
        self.collect(elixir_query(), tree, src, r0, r1, caps);
        let Some(f) = sigils else {
            return;
        };
        self.cursor.set_byte_range(r0..r1);
        let mut it = self.cursor.captures(sigil_query(), tree.root_node(), src);
        while let Some((m, i)) = it.next() {
            f(m.captures()[*i].node);
        }
    }

    pub(super) fn collect_heex(
        &mut self,
        tree: &Tree,
        src: &[u8],
        r0: usize,
        r1: usize,
        caps: &mut Vec<Cap>,
    ) {
        self.collect(heex_query(), tree, src, r0, r1, caps);
    }
}
