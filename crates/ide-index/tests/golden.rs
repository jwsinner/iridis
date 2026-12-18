//! Golden tests: extraction on `fixtures/library` and `fixtures/parse` compared to
//! hand-verified dumps in `tests/golden/` (see `ide_index::dump` for the format).
//!
//! To regenerate after an intended change: `UPDATE_GOLDEN=1 cargo test -p ide-index --test
//! golden`, then review every diff by hand before committing.

// HOT-OK: test code formats failure messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::path::{Path, PathBuf};

use ide_index::{IndexOptions, ParsedFile, index_workspace, list_sources};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crate lives in crates/<name>")
        .to_path_buf()
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn fixture_files() -> Vec<PathBuf> {
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["fixtures/library", "fixtures/parse"] {
        for (p, _) in list_sources(&root.join(dir), true).expect("fixture dir exists") {
            files.push(p.strip_prefix(&root).expect("under root").to_path_buf());
        }
    }
    files.sort();
    files
}

fn golden_name(rel: &Path) -> String {
    let s = rel.to_string_lossy().replace(['/', '\\'], "__");
    s + ".txt"
}

fn check(name: &str, actual: &str, failures: &mut Vec<String>) {
    let path = golden_dir().join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(golden_dir()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing golden file {}", path.display()))
        .replace("\r\n", "\n");
    if expected != actual {
        failures.push(format!(
            "{name}:\n--- expected\n{expected}\n--- actual\n{actual}"
        ));
    }
}

#[test]
fn extraction_matches_golden_files() {
    let root = repo_root();
    let files = fixture_files();
    assert!(files.len() >= 20, "fixtures missing: {files:?}");
    let mut failures = Vec::new();
    for rel in &files {
        let text = std::fs::read_to_string(root.join(rel)).unwrap();
        assert!(
            !text.contains('\r'),
            "{} has CRLF line endings; fixtures must be LF (see fixtures/.gitattributes)",
            rel.display()
        );
        let file = ParsedFile::new(text);
        check(&golden_name(rel), &file.dump(), &mut failures);
        // Skipping function bodies must not change the result.
        let mut full = ide_index::FileIndexer::new();
        full.set_exhaustive(true);
        let exhaustive = ide_index::dump(file.text(), full.index(file.text().as_bytes()));
        assert_eq!(
            file.dump(),
            exhaustive,
            "{}: pruned vs exhaustive",
            rel.display()
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn library_workspace_symbols_match_golden() {
    let root = repo_root().join("fixtures/library");
    let w = index_workspace(&root, &IndexOptions::default()).unwrap();
    let t = &w.table;
    let mut out = String::new();
    let mut label = String::new();
    for c in t.candidates() {
        t.label_into(c, &mut label);
        let file = t.file(c.file).path.strip_prefix(&root).unwrap();
        out.push_str(&format!(
            "{:?} {label} {}:{}\n",
            c.kind,
            file.to_string_lossy().replace('\\', "/"),
            c.line + 1
        ));
    }
    let mut failures = Vec::new();
    check("workspace__library.txt", &out, &mut failures);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));

    // Lookups the GUI and LS-01 rely on.
    assert_eq!(t.lookup("SampleBank.Money", "new", 1).len(), 1);
    assert_eq!(t.lookup("SampleBank.Money", "new", 2).len(), 1);
    assert!(t.lookup("SampleBank.Money", "new", 3).is_empty());
    assert_eq!(t.lookup("SampleBank", "transfer", 3).len(), 1);
    assert_eq!(t.lookup("SampleBank.Notifier.Log", "notify", 2).len(), 1);
    assert_eq!(
        t.lookup("SampleBank", "balance", 1)[0].kind,
        ide_index::CandidateKind::Delegate
    );
    assert!(!t.module("SampleBank.Formattable.Tuple").is_empty());
    assert!(!t.module("String.Chars.SampleBank.Money").is_empty());
    assert!(!t.module("SampleBank.InterestScheduler.State").is_empty());
    let prefixed = t.with_module_prefix("SampleBank.Notifier");
    assert!(
        prefixed
            .iter()
            .all(|c| t.name(c.module).starts_with("SampleBank.Notifier"))
    );
    assert!(prefixed.len() >= 3 + 4 + 2);
    assert_eq!(w.stats.files, 18);
    assert_eq!(w.stats.files_with_errors, 0);
}
