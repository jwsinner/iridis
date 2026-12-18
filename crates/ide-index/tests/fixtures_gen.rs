//! The generated large-file fixtures (`fixtures/support/elixir_gen.rs`, ticket A-03,
//! ADR 0182) parse without a single error or missing node in tree-sitter-elixir, and the
//! cold scanner extracts exactly what the tree-sitter path extracts from them.

// HOT-OK: test code formats failure messages; not a hot path.
#![allow(clippy::disallowed_macros)]

#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use ide_index::{FileIndexer, Scanner, dump};

fn check(name: &str, text: &str) {
    let mut ts = FileIndexer::new();
    let a = ts.index(text.as_bytes()).clone();
    assert_eq!(
        (a.error_nodes, a.missing_nodes),
        (0, 0),
        "{name}: tree-sitter-elixir reports syntax errors"
    );
    assert!(
        !a.modules.is_empty() && !a.functions.is_empty(),
        "{name}: nothing extracted"
    );
    let mut sc = Scanner::new();
    let b = sc.scan(text.as_bytes());
    if &a != b {
        let (da, db) = (dump(text, &a), dump(text, b));
        let first = da
            .lines()
            .zip(db.lines())
            .find(|(x, y)| x != y)
            .map(|(x, y)| format!("ts: {x}\nsc: {y}"))
            .unwrap_or_else(|| "dumps equal; fields outside the dump differ".into());
        panic!("{name}: scanner differs from tree-sitter\n{first}");
    }
}

#[test]
fn small_fixtures_parse_cleanly() {
    for spec in [elixir_gen::PARSE_3K, elixir_gen::LARGE_FILE_10K] {
        let text = elixir_gen::generate(&spec);
        assert!(text.lines().count() >= spec.min_lines);
        check(spec.name, &text);
    }
}

#[test]
fn every_seed_shape_parses_cleanly() {
    // Many short files: each module shape at many seeds, so a template bug that only one
    // branch of the generator emits is caught without generating 200k lines.
    for seed in 0..40 {
        check("seeded", &elixir_gen::generate_lines(seed, 400));
    }
}

#[test]
fn large_fixtures_parse_cleanly() {
    // 50k and 200k lines: ~7 MB through both engines, ≈ 1–2 s in a debug build.
    for spec in [elixir_gen::LARGE_FILE, elixir_gen::LARGE_FILE_200K] {
        let text = elixir_gen::generate(&spec);
        assert!(text.lines().count() >= spec.min_lines);
        check(spec.name, &text);
    }
}
