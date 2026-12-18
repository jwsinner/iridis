//! Dependency index cache (P-01, ADR 0260): a cached index equals a fresh scan, and every
//! change that should invalidate an entry does.
//!
//! The fetched fixtures (`cargo xtask fixtures fetch`) are compared when present and
//! skipped with a message otherwise; the synthetic projects always run.

// HOT-OK: test code formats paths and messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use ide_index::{
    CachedIndex, DepCache, FACTS_REVISION, IndexOptions, SymbolTable, index_workspace,
    index_workspace_cached,
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "ide-index-depcache-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Same files, names and rows, in the same order: the tables are interchangeable.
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

fn cached(root: &Path, cache: &DepCache) -> CachedIndex {
    let mut c = index_workspace_cached(root, &IndexOptions::default(), cache).unwrap();
    c.wait_for_writes();
    c
}

/// Fresh, cold-cached and warm-cached tables are identical; returns the warm run.
fn check(root: &Path, cache: &DepCache, what: &str) -> CachedIndex {
    let fresh = index_workspace(root, &IndexOptions::default()).unwrap();
    let cold = cached(root, cache);
    assert_same(
        &fresh.table,
        &cold.index.table,
        &format!("{what}, first open"),
    );
    let warm = cached(root, cache);
    assert_same(
        &fresh.table,
        &warm.index.table,
        &format!("{what}, second open"),
    );
    for threads in [1, 3] {
        let opts = IndexOptions {
            threads,
            ..IndexOptions::default()
        };
        let w = index_workspace_cached(root, &opts, cache).unwrap();
        assert_same(&fresh.table, &w.index.table, &format!("{what}, x{threads}"));
    }
    assert_eq!(warm.index.stats.files, fresh.stats.files);
    assert_eq!(warm.index.stats.rows, fresh.stats.rows);
    warm
}

fn set_old_mtime(p: &Path) {
    let t = SystemTime::now() - Duration::from_secs(3600);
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
            set_old_mtime(&t);
        }
    }
}

const SUM_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SUM_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn lock_text(lib_version: &str, lib_sum: &str) -> String {
    format!(
        r#"%{{
  "lib_dep": {{:hex, :lib_dep, "{lib_version}", "{SUM_A}", [:mix], [], "hexpm", "{lib_sum}"}},
  "parse_dep": {{:hex, :parse_dep, "0.1.0", "{SUM_A}", [:mix], [], "hexpm", "{SUM_A}"}},
  "erl_dep": {{:hex, :erl_dep, "2.0.0", "{SUM_A}", [:rebar3], [], "hexpm", "{SUM_A}"}},
  "git_dep": {{:git, "https://example.invalid/git_dep.git", "0123456789abcdef", []}},
}}
"#
    )
}

/// A project with Hex deps (with markers), a git dep, an unlocked dep and an Erlang dep
/// without Elixir sources, built from the committed fixtures.
fn synthetic(tag: &str) -> PathBuf {
    let root = scratch(tag);
    let fx = repo().join("fixtures");
    copy_tree(&fx.join("library/lib"), &root.join("lib"));
    copy_tree(&fx.join("library/test"), &root.join("test"));
    fs::write(root.join("mix.lock"), lock_text("1.0.0", SUM_B)).unwrap();
    let deps = root.join("deps");
    copy_tree(&fx.join("library"), &deps.join("lib_dep"));
    fs::write(
        deps.join("lib_dep/.hex"),
        format!("{{hex,lib_dep,{SUM_B}}}"),
    )
    .unwrap();
    copy_tree(&fx.join("parse"), &deps.join("parse_dep"));
    fs::write(deps.join("parse_dep/.hex"), SUM_A).unwrap();
    fs::create_dir_all(deps.join("erl_dep/src")).unwrap();
    fs::write(deps.join("erl_dep/src/erl_dep.erl"), "-module(erl_dep).\n").unwrap();
    fs::write(deps.join("erl_dep/.hex"), SUM_A).unwrap();
    copy_tree(&fx.join("otp/lib"), &deps.join("git_dep/lib"));
    copy_tree(&fx.join("distributed/lib"), &deps.join("unlocked/lib"));
    root
}

#[test]
fn synthetic_project_cached_equals_fresh() {
    let root = synthetic("eq");
    let cache = DepCache::new(Some(scratch("eq-cache")));
    let first = cached(&root, &cache);
    assert_eq!(first.cache.deps, 5);
    assert_eq!(first.cache.misses, 5);
    assert_eq!(first.cache.written, 5, "{:?}", first.cache);
    let warm = check(&root, &cache, "synthetic");
    let s = &warm.cache;
    assert_eq!((s.locked_hits, s.stat_hits, s.misses), (3, 2, 0), "{s:?}");
    assert_eq!(s.cached_files, warm.index.stats.dep_files);
    assert_eq!(s.scanned_files, warm.index.stats.files - s.cached_files);
    assert!(s.scanned_files > 0);
}

#[test]
fn changed_lock_entry_invalidates_only_that_dependency() {
    let root = synthetic("lock");
    let cache = DepCache::new(Some(scratch("lock-cache")));
    cached(&root, &cache);
    // New version and checksum, installed (marker updated) and with changed source.
    fs::write(root.join("mix.lock"), lock_text("1.1.0", SUM_A)).unwrap();
    fs::write(root.join("deps/lib_dep/.hex"), SUM_A).unwrap();
    fs::write(
        root.join("deps/lib_dep/lib/added.ex"),
        "defmodule Added do\n  def new_in_1_1, do: :ok\nend\n",
    )
    .unwrap();
    let warm = check(&root, &cache, "lock change");
    // `check` ran the cache twice before this run; the first of them missed.
    assert_eq!(warm.cache.locked_hits, 3);
    let t = &warm.index.table;
    assert_eq!(t.lookup("Added", "new_in_1_1", 0).len(), 1);
}

#[test]
fn marker_that_disagrees_with_the_lock_is_not_trusted() {
    let root = synthetic("marker");
    let cache = DepCache::new(Some(scratch("marker-cache")));
    cached(&root, &cache);
    // The lock moved on but `mix deps.get` has not run: the installed source is what
    // counts, so the dependency is validated by stat instead.
    fs::write(root.join("mix.lock"), lock_text("9.9.9", SUM_A)).unwrap();
    let c = cached(&root, &cache);
    assert_eq!(c.cache.locked_hits, 2, "{:?}", c.cache);
    assert_eq!(c.cache.misses, 1);
    let warm = check(&root, &cache, "marker mismatch");
    assert_eq!(warm.cache.stat_hits, 3, "{:?}", warm.cache);
}

#[test]
fn facts_version_bump_invalidates_everything() {
    let root = synthetic("salt");
    let dir = scratch("salt-cache");
    cached(&root, &DepCache::new(Some(dir.clone())));
    let bumped = DepCache::new(Some(dir)).with_salt(1);
    let c = cached(&root, &bumped);
    assert_eq!(c.cache.misses, 5, "{:?}", c.cache);
    assert_eq!(c.cache.locked_hits + c.cache.stat_hits, 0);
    check(&root, &bumped, "after bump");
}

#[test]
fn stat_validated_dependency_edit_is_rescanned() {
    let root = synthetic("stat");
    let cache = DepCache::new(Some(scratch("stat-cache")));
    cached(&root, &cache);
    let f = root.join("deps/git_dep/lib/edited.ex");
    fs::write(&f, "defmodule Edited do\n  def x(a, b), do: a + b\nend\n").unwrap();
    set_old_mtime(&f);
    let c = cached(&root, &cache);
    assert_eq!(c.cache.stat_hits, 1, "unlocked still hits: {:?}", c.cache);
    assert_eq!(c.cache.misses, 1);
    assert_eq!(c.index.table.lookup("Edited", "x", 2).len(), 1);
    check(&root, &cache, "after a git dep edit");
}

#[test]
fn racy_files_are_scanned_but_not_cached() {
    let root = synthetic("racy");
    let cache = DepCache::new(Some(scratch("racy-cache")));
    // Written just now: its mtime may not change on a further write within the timestamp
    // granularity, so the stat fingerprint cannot be trusted yet.
    fs::write(
        root.join("deps/unlocked/lib/now.ex"),
        "defmodule Now do end\n",
    )
    .unwrap();
    let c = cached(&root, &cache);
    assert_eq!(c.cache.not_cacheable, 1, "{:?}", c.cache);
    assert_eq!(c.cache.written, 4);
    let again = cached(&root, &cache);
    assert_eq!(again.cache.misses, 1);
}

#[test]
fn corrupt_or_partial_entries_are_discarded_and_rewritten() {
    let root = synthetic("corrupt");
    let dir = scratch("corrupt-cache");
    let cache = DepCache::new(Some(dir.clone()));
    let fresh = index_workspace(&root, &IndexOptions::default()).unwrap();
    cached(&root, &cache);
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    assert_eq!(entries.len(), 5);
    let originals: Vec<Vec<u8>> = entries.iter().map(|p| fs::read(p).unwrap()).collect();
    type Damage<'a> = &'a dyn Fn(&[u8]) -> Vec<u8>;
    let damage: [Damage; 5] = [
        &|b| b[..b.len() / 2].to_vec(), // partial write
        &|b| b[..10].to_vec(),          // header cut
        &|b| Vec::from(&b[..0]),        // empty
        &|b| {
            let mut c = b.to_vec();
            let i = c.len() - 1;
            c[i] ^= 0xff; // payload bit rot
            c
        },
        &|b| {
            let mut c = b.to_vec();
            c[8] = 99; // other format
            c
        },
    ];
    for (i, d) in damage.iter().enumerate() {
        for (p, orig) in entries.iter().zip(&originals) {
            fs::write(p, d(orig)).unwrap();
        }
        let c = cached(&root, &cache);
        assert_eq!(c.cache.discarded, 5, "damage {i}: {:?}", c.cache);
        assert_eq!(c.cache.written, 5, "damage {i}: rewritten");
        assert_same(&fresh.table, &c.index.table, &format!("damage {i}"));
        let warm = cached(&root, &cache);
        assert_eq!(warm.cache.misses, 0, "damage {i}: warm again");
    }
    // Swapped entries (valid files under the wrong name) are rejected by their key.
    let a = fs::read(&entries[0]).unwrap();
    let b = fs::read(&entries[1]).unwrap();
    fs::write(&entries[0], &b).unwrap();
    fs::write(&entries[1], &a).unwrap();
    let c = cached(&root, &cache);
    assert_eq!(c.cache.discarded, 2, "{:?}", c.cache);
    assert_same(&fresh.table, &c.index.table, "swapped");
}

#[test]
fn pruning_keeps_the_directory_under_its_cap() {
    let dir = scratch("prune-cache");
    // Old entries and a stale temporary file left by a crash.
    for i in 0..20 {
        let p = dir.join(format!("h-{i:032x}.idx"));
        fs::write(&p, vec![0u8; 10_000]).unwrap();
        set_old_mtime(&p);
    }
    let tmp = dir.join("h-0.idx.tmp1.2");
    fs::write(&tmp, b"partial").unwrap();
    fs::File::options()
        .write(true)
        .open(&tmp)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(7200))
        .unwrap();
    let root = synthetic("prune");
    let cache = DepCache::new(Some(dir.clone())).with_max_bytes(100_000);
    let c = cached(&root, &cache);
    assert_eq!(c.cache.written, 5);
    let left: Vec<(String, u64)> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.metadata().unwrap().len(),
            )
        })
        .collect();
    let total: u64 = left.iter().map(|e| e.1).sum();
    assert!(total <= 90_000, "{total} bytes left: {left:?}");
    assert!(!tmp.exists(), "stale temporary file removed");
    // The entries just written are the most recent, so they survive.
    let warm = cached(&root, &cache);
    assert_eq!(warm.cache.misses, 0, "{:?}", warm.cache);
}

#[test]
fn disabled_cache_and_other_engines_scan_everything() {
    let root = synthetic("off");
    let fresh = index_workspace(&root, &IndexOptions::default()).unwrap();
    let off = cached(&root, &DepCache::new(None));
    assert_same(&fresh.table, &off.index.table, "disabled");
    assert_eq!(off.cache.scanned_files, fresh.stats.files);
    let ts = IndexOptions {
        engine: ide_index::IndexEngine::TreeSitter,
        ..IndexOptions::default()
    };
    let dir = scratch("off-cache");
    let c = index_workspace_cached(&root, &ts, &DepCache::new(Some(dir.clone()))).unwrap();
    assert_eq!(c.cache.deps, 0);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn committed_fixtures_cached_equals_fresh() {
    let fx = repo().join("fixtures");
    for name in [
        "library",
        "phoenix",
        "umbrella",
        "otp",
        "distributed",
        "parse",
    ] {
        let cache = DepCache::new(Some(scratch("committed-cache")));
        check(&fx.join(name), &cache, name);
    }
}

#[test]
fn fetched_fixtures_cached_equals_fresh() {
    for name in fixture_paths::fetched_names() {
        let Some(root) = fixture_paths::project_or_skip(name) else {
            continue;
        };
        if !root.join("deps").is_dir() {
            eprintln!("skip: {name} has no deps/");
            continue;
        }
        let cache = DepCache::new(Some(scratch("fetched-cache")));
        let warm = check(&root, &cache, name);
        let s = &warm.cache;
        eprintln!("{name}: {s:?}");
        assert_eq!(s.misses, 0, "{name}: every dependency cached");
        assert_eq!(s.cached_files, warm.index.stats.dep_files, "{name}");
        assert_eq!(s.discarded, 0);
    }
}

/// The cache trusts [`FACTS_REVISION`] to change whenever the facts the cold index
/// produces can change. This hash covers the code that determines them; when it changes,
/// bump `FACTS_REVISION` in `src/depcache/mod.rs` (even for a pure refactor: a spurious
/// bump costs one rescan of every dependency) and update `FACTS_SOURCE_HASH`.
#[test]
fn facts_revision_guard() {
    const FACTS_SOURCE_HASH: u64 = 0xba9a_41cc_a1e9_018e;
    const REVISION_AT_HASH: u32 = 1;
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut text = String::new();
    for f in ["scan/mod.rs", "scan/lex.rs", "extract.rs", "span.rs"] {
        text.push_str(&fs::read_to_string(src.join(f)).unwrap());
    }
    let table = fs::read_to_string(src.join("table.rs")).unwrap();
    let start = table.find("pub(crate) fn add_rows(").expect("add_rows");
    let end = start + table[start..].find("\n    }\n").expect("end of add_rows");
    text.push_str(&table[start..end]);
    let text = text.replace('\r', "");
    let hash = xxhash_rust::xxh3::xxh3_64(text.as_bytes());
    assert!(
        hash == FACTS_SOURCE_HASH && FACTS_REVISION == REVISION_AT_HASH,
        "the cold index's fact code changed (hash {hash:#x}): bump FACTS_REVISION \
         (now {FACTS_REVISION}) in src/depcache/mod.rs, then set FACTS_SOURCE_HASH = \
         {hash:#x} and REVISION_AT_HASH to the new revision in this test"
    );
}
