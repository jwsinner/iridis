//! Project files cached across opens (P-03, ADR 0303): with
//! `DepCache::with_project_cache`, a warm index equals a fresh scan after files were
//! edited, added and removed while "closed", reading only those files.

// HOT-OK: test code formats paths and messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use ide_index::{
    CachedIndex, DepCache, IndexOptions, SymbolTable, index_workspace, index_workspace_cached,
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "ide-index-project-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn assert_same(a: &SymbolTable, b: &SymbolTable, what: &str) {
    assert_eq!(a.files().len(), b.files().len(), "{what}: file count");
    for (i, (x, y)) in a.files().iter().zip(b.files()).enumerate() {
        assert_eq!(
            (&x.path, x.is_dependency, x.bytes, x.error_nodes, x.live),
            (&y.path, y.is_dependency, y.bytes, y.error_nodes, y.live),
            "{what}: file {i}"
        );
    }
    assert_eq!(a.names().len(), b.names().len(), "{what}: name count");
    for (id, s) in a.names().iter() {
        assert_eq!(b.names().resolve(id), s, "{what}: name {id:?}");
    }
    assert_eq!(a.candidates().len(), b.candidates().len(), "{what}: rows");
    for (i, (x, y)) in a.candidates().iter().zip(b.candidates()).enumerate() {
        assert_eq!(x, y, "{what}: row {i}");
    }
}

fn open(root: &Path, cache: &DepCache, threads: usize) -> CachedIndex {
    let opts = IndexOptions {
        threads,
        ..IndexOptions::default()
    };
    let mut c = index_workspace_cached(root, &opts, cache).unwrap();
    c.wait_for_writes();
    c
}

/// Opens warm three times (all threads, 1, 3) and compares each with a fresh scan;
/// returns the first and last opens.
fn same_as_fresh(root: &Path, cache: &DepCache, what: &str) -> (CachedIndex, CachedIndex) {
    let fresh = index_workspace(root, &IndexOptions::default()).unwrap();
    let mut v: Vec<CachedIndex> = [0, 1, 3]
        .into_iter()
        .map(|threads| {
            let w = open(root, cache, threads);
            assert_same(&fresh.table, &w.index.table, &format!("{what}, x{threads}"));
            w
        })
        .collect();
    let last = v.pop().unwrap();
    (v.swap_remove(0), last)
}

fn age(p: &Path, secs: u64) {
    let t = SystemTime::now() - Duration::from_secs(secs);
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &t);
        } else {
            fs::copy(e.path(), &t).unwrap();
            age(&t, 3600);
        }
    }
}

fn project_files(c: &CachedIndex) -> usize {
    c.index.stats.files - c.index.stats.dep_files
}

#[test]
fn edits_while_closed_match_fresh() {
    let root = scratch("edit");
    let fx = repo().join("fixtures");
    copy_tree(&fx.join("library/lib"), &root.join("lib"));
    copy_tree(&fx.join("library/test"), &root.join("test"));
    copy_tree(&fx.join("otp/lib"), &root.join("deps/otp_dep/lib"));
    let cache = DepCache::new(Some(scratch("edit-cache"))).with_project_cache(true);

    let first = open(&root, &cache, 0);
    let n = project_files(&first);
    assert!(n >= 4, "{n} project files");
    assert_eq!(
        (first.cache.project_hits, first.cache.project_misses),
        (0, n)
    );
    let (warm, _) = same_as_fresh(&root, &cache, "unchanged");
    assert_eq!(
        (warm.cache.project_hits, warm.cache.project_misses),
        (n, 0),
        "{:?}",
        warm.cache
    );
    assert_eq!(warm.cache.scanned_files, 0, "nothing read");

    // One file edited (aged, so not racy), one added, one removed.
    let mut lib: Vec<PathBuf> = first
        .index
        .table
        .files()
        .iter()
        .filter(|f| !f.is_dependency)
        .map(|f| f.path.clone())
        .collect();
    lib.sort();
    let edited = &lib[0];
    let mut text = fs::read_to_string(edited).unwrap();
    text.push_str("\ndefmodule AddedWhileClosed do\n  def hello(a, b), do: a + b\nend\n");
    fs::write(edited, text).unwrap();
    age(edited, 1800);
    fs::write(
        root.join("lib/zz_new.ex"),
        "defmodule NewWhileClosed do\n  def x, do: 1\nend\n",
    )
    .unwrap();
    age(&root.join("lib/zz_new.ex"), 1800);
    fs::remove_file(&lib[1]).unwrap();
    let (after, last) = same_as_fresh(&root, &cache, "edited");
    // The first open scans the edited and the new file and rewrites the entry; the last
    // one hits everything.
    let s = &after.cache;
    assert_eq!((s.project_hits, s.project_misses), (n - 2, 2), "{s:?}");
    let s = &last.cache;
    assert_eq!((s.project_hits, s.project_misses), (n, 0), "{s:?}");

    // A racy file is scanned every time until it is old enough.
    fs::write(root.join("lib/racy.ex"), "defmodule Racy do\nend\n").unwrap();
    let (_, r) = same_as_fresh(&root, &cache, "racy");
    assert_eq!(r.cache.project_misses, 1, "{:?}", r.cache);

    // A damaged entry is discarded and rewritten.
    let dir = cache.dir().unwrap();
    for e in fs::read_dir(dir).unwrap().flatten() {
        let name = e.file_name();
        if name.to_string_lossy().starts_with("p-") {
            let mut b = fs::read(e.path()).unwrap();
            let i = b.len() - 20;
            b[i] ^= 0x55;
            fs::write(e.path(), b).unwrap();
        }
    }
    let d = open(&root, &cache, 0);
    assert_eq!(d.cache.discarded, 1, "{:?}", d.cache);
    assert_eq!(d.cache.project_hits, 0);
    same_as_fresh(&root, &cache, "after discard");
}

#[test]
fn off_by_default() {
    let root = repo().join("fixtures/library");
    let cache = DepCache::new(Some(scratch("off-cache")));
    let a = open(&root, &cache, 0);
    let b = open(&root, &cache, 0);
    assert_eq!(b.cache.project_hits, 0);
    assert_eq!(b.cache.project_misses, 0);
    assert_same(&a.index.table, &b.index.table, "off");
}

#[test]
fn fixtures_warm_equal_fresh() {
    let fx = repo().join("fixtures");
    let mut roots: Vec<(String, PathBuf)> = ["library", "phoenix", "umbrella", "otp", "parse"]
        .iter()
        .map(|n| ((*n).to_owned(), fx.join(n)))
        .collect();
    for name in fixture_paths::fetched_names() {
        if let Some(root) = fixture_paths::project_or_skip(name) {
            roots.push((name.to_owned(), root));
        }
    }
    for (name, root) in roots {
        let cache = DepCache::new(Some(scratch("fx-cache"))).with_project_cache(true);
        open(&root, &cache, 0);
        let (warm, _) = same_as_fresh(&root, &cache, &name);
        let s = &warm.cache;
        eprintln!("{name}: {s:?}");
        assert_eq!(s.project_misses, 0, "{name}: every project file cached");
        assert_eq!(s.project_hits, project_files(&warm), "{name}");
    }
}
