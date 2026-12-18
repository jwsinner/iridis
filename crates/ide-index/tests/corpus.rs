//! Parse-conformance corpus (spec §8.3): every `.ex`/`.exs` file under `$IRIDIS_CORPUS`
//! parses without panics and its extraction satisfies the `FileSymbols` invariants.
//!
//! Ignored by default (the corpus is downloaded, not committed):
//!
//! ```text
//! IRIDIS_CORPUS=/path/to/elixir-1.20.5 cargo test -p ide-index --release --test corpus -- --ignored --nocapture
//! ```

use std::io::Read;

use ide_index::{FileIndexer, FileSymbols, NONE, dump, list_sources};

fn check_invariants(s: &FileSymbols, len: u32) -> Result<(), &'static str> {
    for (i, m) in s.modules.iter().enumerate() {
        if m.parent != NONE && m.parent as usize >= i {
            return Err("module parent after child");
        }
        if m.span.end_byte > len || m.name.start_byte < m.span.start_byte {
            return Err("module span");
        }
    }
    for f in &s.functions {
        if f.arity_min > f.arity_max || f.clause_count == 0 {
            return Err("function arity/clauses");
        }
        if f.clause_range().end > s.clauses.len() || f.module as usize >= s.modules.len() {
            return Err("function indices");
        }
        for c in s.clauses_of(f) {
            if !(c.span.start_byte <= c.name.start_byte && c.name.end_byte <= c.span.end_byte) {
                return Err("clause name outside clause");
            }
            if c.span.start_byte < f.span.start_byte || c.span.end_byte > f.span.end_byte {
                return Err("clause outside function span");
            }
        }
    }
    for w in s.functions.windows(2) {
        if w[0].span.start_byte > w[1].span.start_byte {
            return Err("functions out of source order");
        }
    }
    for (i, t) in s.tests.iter().enumerate() {
        if t.parent != NONE && t.parent as usize >= i {
            return Err("test parent after child");
        }
    }
    for h in &s.heex {
        if h.content.start_byte < h.span.start_byte || h.content.end_byte > h.span.end_byte {
            return Err("heex content outside sigil");
        }
    }
    Ok(())
}

#[test]
#[ignore = "needs IRIDIS_CORPUS pointing at downloaded Elixir sources"]
fn corpus_parses_and_extracts() {
    let Some(root) = std::env::var_os("IRIDIS_CORPUS") else {
        panic!("set IRIDIS_CORPUS to a directory of Elixir sources");
    };
    let files = list_sources(std::path::Path::new(&root), true).unwrap();
    assert!(!files.is_empty());
    let mut ix = FileIndexer::new();
    let mut full = FileIndexer::new();
    full.set_exhaustive(true);
    let mut pruned_dump = String::new();
    let mut buf = Vec::new();
    let mut bytes = 0usize;
    let mut with_errors = 0usize;
    let mut error_nodes = 0u64;
    let t = std::time::Instant::now();
    for (p, _) in &files {
        buf.clear();
        std::fs::File::open(p)
            .unwrap()
            .read_to_end(&mut buf)
            .unwrap();
        bytes += buf.len();
        let s = ix.index(&buf);
        if let Err(e) = check_invariants(s, buf.len() as u32) {
            panic!("{}: {e}", p.display());
        }
        // Skipping bodies must not change the result.
        let text = String::from_utf8_lossy(&buf).into_owned();
        pruned_dump.clear();
        pruned_dump.push_str(&dump(&text, s));
        let (e, m) = (s.error_nodes, s.missing_nodes);
        assert_eq!(
            pruned_dump,
            dump(&text, full.index(&buf)),
            "{}: pruned walk differs from exhaustive walk",
            p.display()
        );
        if e + m > 0 {
            with_errors += 1;
            error_nodes += u64::from(e);
            println!("{}: errors={e} missing={m}", p.display());
        }
    }
    println!(
        "corpus: {} files, {bytes} bytes, {with_errors} with error nodes ({error_nodes} total), {:.1} ms",
        files.len(),
        t.elapsed().as_secs_f64() * 1e3
    );
}
