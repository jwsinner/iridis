//! The cold index's parallel shard merge (ADR 0072) must produce the same table whatever
//! the thread count and engine, and the same rows as the serial `add_file` + `finish` path.
//!
//! The corpus variant is opt-in: `IRIDIS_CORPUS=/path cargo test -p ide-index --release
//! --test workspace_merge -- --ignored`.

// HOT-OK: test code formats failure messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::path::{Path, PathBuf};

use ide_index::{
    Candidate, FileIndexer, IndexEngine, IndexOptions, Scanner, SymbolTable, index_workspace,
    list_sources,
};

/// Rows as comparable text-free tuples plus resolved names.
fn rows(t: &SymbolTable) -> Vec<(String, String, Candidate)> {
    t.candidates()
        .iter()
        .map(|c| (t.name(c.module).to_owned(), t.name(c.name).to_owned(), *c))
        .collect()
}

fn serial_reference(root: &Path, engine: IndexEngine) -> SymbolTable {
    let mut t = SymbolTable::new();
    let mut ix = FileIndexer::new();
    let mut sc = Scanner::new();
    for (p, dep) in list_sources(root, true).unwrap() {
        let src = std::fs::read(&p).unwrap();
        let syms = match engine {
            IndexEngine::Scanner => sc.scan(&src).clone(),
            IndexEngine::TreeSitter => ix.index(&src).clone(),
        };
        t.add_file(p, dep, &src, &syms);
    }
    t.finish();
    t
}

fn check(root: &Path) {
    for engine in [IndexEngine::Scanner, IndexEngine::TreeSitter] {
        let reference = serial_reference(root, engine);
        let want: Vec<_> = rows(&reference)
            .into_iter()
            .map(|(m, n, c)| {
                (
                    m,
                    n,
                    c.file,
                    c.line,
                    c.col,
                    c.kind,
                    c.arity_min,
                    c.arity_max,
                )
            })
            .collect();
        let mut first: Option<SymbolTable> = None;
        for threads in [1, 2, 3, 7, 16] {
            let w = index_workspace(
                root,
                &IndexOptions {
                    include_deps: true,
                    threads,
                    engine,
                },
            )
            .unwrap();
            let got: Vec<_> = rows(&w.table)
                .into_iter()
                .map(|(m, n, c)| {
                    (
                        m,
                        n,
                        c.file,
                        c.line,
                        c.col,
                        c.kind,
                        c.arity_min,
                        c.arity_max,
                    )
                })
                .collect();
            assert_eq!(got.len(), want.len(), "{engine:?} x{threads}: row count");
            for (i, (g, r)) in got.iter().zip(&want).enumerate() {
                assert_eq!(g, r, "{engine:?} x{threads}: row {i}");
            }
            // Name IDs are string ranks: identical tables, not just equal rows.
            match &first {
                None => first = Some(w.table),
                Some(f) => {
                    assert_eq!(
                        f.candidates(),
                        w.table.candidates(),
                        "{engine:?} x{threads}"
                    );
                    assert_eq!(f.names().len(), w.table.names().len());
                    for (id, s) in f.names().iter() {
                        assert_eq!(w.table.names().resolve(id), s);
                    }
                }
            }
        }
        // Lookups work on the merged table.
        let t = first.unwrap();
        for (m, n, c) in rows(&t) {
            if !c.kind.is_module() && c.module.is_some() && c.name.is_some() {
                assert!(
                    t.members(&m, &n).iter().any(|r| r == &c),
                    "members({m}, {n})"
                );
            }
            if c.module.is_some() {
                assert!(!t.module(&m).is_empty(), "module({m})");
            }
        }
    }
}

#[test]
fn library_fixture_merges_identically() {
    check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/library"));
}

#[test]
fn parse_fixtures_merge_identically() {
    check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures"));
}

#[test]
#[ignore = "needs IRIDIS_CORPUS pointing at downloaded Elixir sources"]
fn corpus_merges_identically() {
    let var = std::env::var_os("IRIDIS_CORPUS").expect("set IRIDIS_CORPUS");
    for root in std::env::split_paths(&var).collect::<Vec<PathBuf>>() {
        check(&root);
    }
}
