//! The reserved-`end` lexer patch (ADR 0200) must not change any tree of valid code: every
//! file the unpatched tree-sitter-elixir parses without errors gets the identical tree (node
//! kinds, fields and byte ranges) from [`ide_index::elixir_language`].
//!
//! Always runs on `fixtures/` and on the generated large files; the downloaded fixtures or
//! another corpus are opt-in:
//!
//! ```text
//! IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
//!     cargo test --release -p ide-index --test reserved_end -- --ignored --nocapture
//! ```

// HOT-OK: test code formats failure messages; not a hot path.
#![allow(clippy::disallowed_macros)]

#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use std::path::{Path, PathBuf};

use ide_index::{elixir_language, elixir_language_is_patched, list_sources, testgen};
use tree_sitter::{Parser, Tree, TreeCursor};

/// Pre-order (kind id, field id, start, end, is_missing) of every node.
fn shape(tree: &Tree, out: &mut Vec<(u16, u16, usize, usize, bool)>) {
    out.clear();
    let mut c: TreeCursor<'_> = tree.walk();
    loop {
        let n = c.node();
        out.push((
            n.kind_id(),
            c.field_id().map_or(0, |f| f.get()),
            n.start_byte(),
            n.end_byte(),
            n.is_missing(),
        ));
        if c.goto_first_child() {
            continue;
        }
        loop {
            if c.goto_next_sibling() {
                break;
            }
            if !c.goto_parent() {
                return;
            }
        }
    }
}

#[derive(Default)]
struct Report {
    files: usize,
    bytes: usize,
    /// Valid under the unpatched grammar but a different tree with the patch.
    changed: Vec<String>,
    /// Files with syntax errors under the unpatched grammar (error recovery may differ).
    with_errors: usize,
    /// Of those, how many the patch parses with errors too.
    still_errors: usize,
}

struct Pair {
    raw: Parser,
    patched: Parser,
    a: Vec<(u16, u16, usize, usize, bool)>,
    b: Vec<(u16, u16, usize, usize, bool)>,
}

impl Pair {
    fn new() -> Self {
        let mut raw = Parser::new();
        raw.set_language(&tree_sitter_elixir::LANGUAGE.into())
            .expect("grammar");
        let mut patched = Parser::new();
        patched.set_language(&elixir_language()).expect("grammar");
        Self {
            raw,
            patched,
            a: Vec::new(),
            b: Vec::new(),
        }
    }

    fn check(&mut self, name: &str, src: &[u8], r: &mut Report) {
        r.files += 1;
        r.bytes += src.len();
        let ta = self.raw.parse(src, None).expect("tree");
        let tb = self.patched.parse(src, None).expect("tree");
        if ta.root_node().has_error() {
            r.with_errors += 1;
            r.still_errors += usize::from(tb.root_node().has_error());
            return;
        }
        shape(&ta, &mut self.a);
        shape(&tb, &mut self.b);
        if self.a != self.b {
            let at = self
                .a
                .iter()
                .zip(&self.b)
                .position(|(x, y)| x != y)
                .unwrap_or(self.a.len().min(self.b.len()));
            let byte = self.a.get(at).or(self.b.get(at)).map_or(0, |n| n.2);
            r.changed
                .push(format!("{name}: first difference at byte {byte}"));
        }
    }
}

fn print(r: &Report) {
    println!(
        "reserved_end: {} files, {} bytes, {} valid files changed; {} with syntax errors \
         unpatched, {} of them still with errors",
        r.files,
        r.bytes,
        r.changed.len(),
        r.with_errors,
        r.still_errors
    );
    for c in r.changed.iter().take(40) {
        println!("  {c}");
    }
}

fn walk(roots: &[PathBuf], pair: &mut Pair, r: &mut Report) {
    for root in roots {
        for (p, _) in list_sources(root, true).expect("walk") {
            let src = std::fs::read(&p).expect("read");
            pair.check(&p.display().to_string(), &src, r);
        }
    }
}

#[test]
fn patch_is_applied() {
    assert!(
        elixir_language_is_patched(),
        "tree-sitter-elixir's layout changed: revisit ADR 0200 (src/grammar/reserved_end.rs)"
    );
}

#[test]
fn fixtures_and_generated_unchanged() {
    let mut pair = Pair::new();
    let mut r = Report::default();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    walk(&[root], &mut pair, &mut r);
    for spec in [elixir_gen::PARSE_3K, elixir_gen::LARGE_FILE_10K] {
        pair.check(spec.name, elixir_gen::generate(&spec).as_bytes(), &mut r);
    }
    for seed in 0..40 {
        let text = elixir_gen::generate_lines(seed, 300);
        pair.check(&format!("elixir_gen seed {seed}"), text.as_bytes(), &mut r);
    }
    pair.check("testgen 3k", testgen::large_file(3_000).as_bytes(), &mut r);
    // Snippets where `end` follows a dot (the grammar accepts the keyword there), sits in
    // keys, atoms and strings, or ends a clause body.
    for src in [
        "x.end\nx.end()\nFoo.end(1)\nf(x).end 1\n",
        "[end: 1]\n%{end: 2}\nf(end: 3)\n:end\n:\"end\"\n\"end\"\n~w(end)\n",
        "case x do\n  a -> a\n  b ->\n    b\n    c\nend\n",
        "fn\n  a -> a\n  b -> b\nend\n",
        "receive do\n  {:a, x} -> x\nafter\n  10 -> :timeout\nend\n",
        "end?(x)\nend!(x)\nendx = 1\n",
    ] {
        pair.check(src, src.as_bytes(), &mut r);
    }
    print(&r);
    assert!(r.files > 60);
    assert!(r.changed.is_empty(), "the patch changed valid trees");
}

#[test]
#[ignore = "needs IRIDIS_CORPUS pointing at Elixir sources (e.g. the fetched fixtures)"]
fn corpus_unchanged() {
    let Some(var) = std::env::var_os("IRIDIS_CORPUS") else {
        panic!("set IRIDIS_CORPUS to one or more directories of Elixir sources");
    };
    let roots: Vec<PathBuf> = std::env::split_paths(&var).collect();
    let mut pair = Pair::new();
    let mut r = Report::default();
    walk(&roots, &mut pair, &mut r);
    print(&r);
    assert!(r.changed.is_empty(), "the patch changed valid trees");
}
