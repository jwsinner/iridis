//! Dependency index cache (ticket P-01): cold vs cached `index.cold` on the fetched
//! fixtures, and a check that the cached table equals a fresh scan.
//!
//! ```text
//! cargo run --release -p ide-index --example depcache_report -- [runs] [path...]
//! ```
//!
//! Without paths, every fetched project fixture (`cargo xtask fixtures fetch`) is used. The
//! cache lives in a fresh temporary directory per fixture. Reported per fixture (median,
//! min–max of `runs`, default 15):
//!
//! - `fresh`: `index_workspace` (no cache);
//! - `cold`: `index_workspace_cached` with an empty cache (scans everything, encodes the
//!   entries), until it returns, and until its background writes are on disk;
//! - `warm`: `index_workspace_cached` with every entry present (scans project files only);
//! - `warm + project`: the same with `DepCache::with_project_cache` and its project entry
//!   present (P-03: project files `lstat`ed, not read).

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::path::{Path, PathBuf};
use std::time::Instant;

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use ide_index::{DepCache, IndexOptions, SymbolTable, index_workspace, index_workspace_cached};

fn stats(mut v: Vec<f64>) -> String {
    v.sort_by(f64::total_cmp);
    format!(
        "{:7.2} ms ({:.2}–{:.2})",
        v[v.len() / 2] * 1e3,
        v[0] * 1e3,
        v[v.len() - 1] * 1e3
    )
}

fn same(a: &SymbolTable, b: &SymbolTable) -> bool {
    a.candidates() == b.candidates()
        && a.names().len() == b.names().len()
        && a.names().iter().all(|(id, s)| b.names().resolve(id) == s)
        && a.files().len() == b.files().len()
        && a.files().iter().zip(b.files()).all(|(x, y)| {
            x.path == y.path
                && x.is_dependency == y.is_dependency
                && x.bytes == y.bytes
                && x.error_nodes == y.error_nodes
                && x.live == y.live
        })
}

fn report(root: &Path, runs: usize) {
    // DEPCACHE_REPORT_THREADS limits the worker threads (default: all cores).
    let opts = IndexOptions {
        threads: std::env::var("DEPCACHE_REPORT_THREADS")
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or(0),
        ..IndexOptions::default()
    };
    // DEPCACHE_REPORT_DIR keeps the cache (warm entries) for inspection afterwards.
    let keep = std::env::var_os("DEPCACHE_REPORT_DIR").map(PathBuf::from);
    let dir = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("iridis-depcache-report-{}", std::process::id()))
    });
    let cache = DepCache::new(Some(dir.clone()));
    let fresh = index_workspace(root, &opts).expect("index");

    let mut t_fresh = Vec::new();
    let mut t_cold = Vec::new();
    let mut t_cold_write = Vec::new();
    let mut t_warm = Vec::new();
    let mut t_lookup = Vec::new();
    let mut t_project = Vec::new();
    let mut last = None;
    let mut last_project = None;
    let mut pdir = dir.clone().into_os_string();
    pdir.push("-project");
    let pdir = PathBuf::from(pdir);
    let pcache = DepCache::new(Some(pdir.clone())).with_project_cache(true);
    index_workspace_cached(root, &opts, &pcache)
        .expect("index")
        .wait_for_writes();
    for _ in 0..runs {
        let t = Instant::now();
        let w = index_workspace(root, &opts).expect("index");
        t_fresh.push(t.elapsed().as_secs_f64());
        drop(w);

        let _ = std::fs::remove_dir_all(&dir);
        let t = Instant::now();
        let mut c = index_workspace_cached(root, &opts, &cache).expect("index");
        t_cold.push(t.elapsed().as_secs_f64());
        c.wait_for_writes();
        t_cold_write.push(t.elapsed().as_secs_f64());
        assert!(same(&fresh.table, &c.index.table), "cold differs");

        let t = Instant::now();
        let c = index_workspace_cached(root, &opts, &cache).expect("index");
        t_warm.push(t.elapsed().as_secs_f64());
        t_lookup.push(c.cache.lookup.as_secs_f64());
        assert!(same(&fresh.table, &c.index.table), "warm differs");
        last = Some(c);

        let t = Instant::now();
        let p = index_workspace_cached(root, &opts, &pcache).expect("index");
        t_project.push(t.elapsed().as_secs_f64());
        assert!(same(&fresh.table, &p.index.table), "warm + project differs");
        last_project = Some(p);
    }
    let p = last_project.expect("runs > 0");
    let c = last.expect("runs > 0");
    let bytes: u64 = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0);
    println!("{}", root.display());
    println!(
        "  {} files ({} under deps/), {} rows; {} deps: {} locked hits, {} stat hits, {} misses",
        fresh.stats.files,
        fresh.stats.dep_files,
        fresh.stats.rows,
        c.cache.deps,
        c.cache.locked_hits,
        c.cache.stat_hits,
        c.cache.misses
    );
    println!(
        "  warm: {} files scanned, {} from the cache; cache dir {} KB",
        c.cache.scanned_files,
        c.cache.cached_files,
        bytes / 1024
    );
    println!("  fresh index_workspace    {}", stats(t_fresh));
    println!("  cached, cold (returned)  {}", stats(t_cold));
    println!("  cached, cold (written)   {}", stats(t_cold_write));
    println!("  cached, warm             {}", stats(t_warm));
    println!("  warm lookup (walker)     {}", stats(t_lookup));
    println!(
        "  warm + project           {}  ({} project files cached, {} scanned)",
        stats(t_project),
        p.cache.project_hits,
        p.cache.project_misses
    );
    if std::env::var_os("DEPCACHE_REPORT_STATS").is_some() {
        println!("  warm stats: {:?}", c.index.stats);
        println!("  warm + project stats: {:?}", p.index.stats);
    }
    println!("  results identical to a fresh scan: yes ({runs} cold + {runs} warm)");
    if keep.is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    let _ = std::fs::remove_dir_all(&pdir);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let runs = args
        .next()
        .and_then(|a| a.parse().ok())
        .unwrap_or(15usize)
        .max(1);
    let mut roots: Vec<PathBuf> = args.map(PathBuf::from).collect();
    if roots.is_empty() {
        roots = fixture_paths::fetched_names()
            .into_iter()
            .filter_map(fixture_paths::project_or_skip)
            .collect();
    }
    for r in roots {
        report(&r, runs);
    }
}
