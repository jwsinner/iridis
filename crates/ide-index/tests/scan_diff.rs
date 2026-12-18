//! Differential test (A-10b): the cold scanner ([`Scanner`]) must extract exactly the facts
//! the tree-sitter path ([`FileIndexer`]) extracts, file by file.
//!
//! Always runs on `fixtures/`; the conformance corpus is opt-in (downloaded, not committed):
//!
//! ```text
//! IRIDIS_CORPUS=/path/to/elixir-src:/path/to/more cargo test -p ide-index --release \
//!     --test scan_diff -- --ignored --nocapture
//! ```
//!
//! Files where tree-sitter reports syntax errors are compared too but only reported: error
//! recovery differs by design (ADR 0071).

// HOT-OK: test code formats failure messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::io::Read;
use std::path::{Path, PathBuf};

use ide_index::{FileIndexer, Scanner, dump, list_sources};

struct Report {
    files: usize,
    bytes: usize,
    differing: Vec<(PathBuf, String)>,
    error_files_differing: Vec<PathBuf>,
}

fn diff_dirs(roots: &[PathBuf]) -> Report {
    let mut ts = FileIndexer::new();
    let mut sc = Scanner::new();
    let mut buf = Vec::new();
    let mut r = Report {
        files: 0,
        bytes: 0,
        differing: Vec::new(),
        error_files_differing: Vec::new(),
    };
    for root in roots {
        for (p, _) in list_sources(root, true).expect("walk") {
            buf.clear();
            std::fs::File::open(&p)
                .and_then(|mut f| f.read_to_end(&mut buf))
                .expect("read");
            r.files += 1;
            r.bytes += buf.len();
            let a = ts.index(&buf).clone();
            let b = sc.scan(&buf);
            if &a == b {
                continue;
            }
            if a.error_nodes + a.missing_nodes > 0 {
                r.error_files_differing.push(p);
                continue;
            }
            let text = String::from_utf8_lossy(&buf);
            let (da, db) = (dump(&text, &a), dump(&text, b));
            let mut msg = String::new();
            if da == db {
                msg.push_str("  (dumps equal; fields outside the dump differ)\n");
            }
            for (la, lb) in da.lines().zip(db.lines()).filter(|(x, y)| x != y).take(6) {
                msg.push_str(&format!("  ts: {la}\n  sc: {lb}\n"));
            }
            if da.lines().count() != db.lines().count() {
                msg.push_str(&format!(
                    "  line counts: ts {} sc {}\n",
                    da.lines().count(),
                    db.lines().count()
                ));
            }
            r.differing.push((p, msg));
        }
    }
    r
}

fn print(r: &Report) {
    println!(
        "scan_diff: {} files, {} bytes, {} differing, {} differing with tree-sitter errors",
        r.files,
        r.bytes,
        r.differing.len(),
        r.error_files_differing.len()
    );
    for (p, m) in r.differing.iter().take(40) {
        println!("{}:\n{m}", p.display());
    }
    for p in &r.error_files_differing {
        println!("  (syntax errors) {}", p.display());
    }
}

#[test]
fn fixtures_identical() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let r = diff_dirs(&[root]);
    print(&r);
    assert!(r.files > 20);
    assert!(r.differing.is_empty(), "scanner differs from tree-sitter");
}

#[test]
#[ignore = "needs IRIDIS_CORPUS pointing at downloaded Elixir sources"]
fn corpus_identical() {
    let Some(var) = std::env::var_os("IRIDIS_CORPUS") else {
        panic!("set IRIDIS_CORPUS to one or more directories of Elixir sources");
    };
    let roots: Vec<PathBuf> = std::env::split_paths(&var).collect();
    let r = diff_dirs(&roots);
    print(&r);
    assert!(r.differing.is_empty(), "scanner differs from tree-sitter");
}
