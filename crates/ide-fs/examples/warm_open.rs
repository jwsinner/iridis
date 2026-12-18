//! Warm open vs cold walk (P-03, ADR 0301/0304): wall-clock medians on the fetched and
//! generated fixtures, with the page cache warm in both cases.
//!
//! ```text
//! cargo run --release -p ide-fs --example warm_open            # fixtures
//! cargo run --release -p ide-fs --example warm_open -- <root>  # any folder
//! ```
//!
//! Columns: the cold walk (`walk`, with stamps); the warm open (`TreeCache::open` with
//! [`Restat`], nothing changed) and its parts (read and decode the file, re-read the ignore
//! files included; `stat` every walked directory); a warm open with one directory changed;
//! the saved file's size. The fixture is not modified: the changed directory is a copy's.

#![allow(clippy::disallowed_macros)] // HOT-OK: example output only

#[path = "../tests/common/fixture.rs"]
mod fixture;
#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ide_fs::snapshot::{ChangeSource, Restat, TreeCache, discover_rules};
use ide_fs::{EntryFlags, WalkOptions, walk};

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn time<T>(mut f: impl FnMut() -> T) -> Duration {
    for _ in 0..3 {
        std::hint::black_box(f());
    }
    median(
        (0..15)
            .map(|_| {
                let t = Instant::now();
                std::hint::black_box(f());
                t.elapsed()
            })
            .collect(),
    )
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let roots = if args.is_empty() {
        let mut roots: Vec<PathBuf> = fixture_paths::fetched_names()
            .into_iter()
            .filter_map(fixture_paths::project_or_skip)
            .collect();
        let d = fixture::fixture_dir();
        eprintln!("generating fixtures in {} (once)…", d.display());
        roots.extend([fixture::phoenix(&d, 660), fixture::umbrella(&d, 10, 660)]);
        roots
    } else {
        args
    };
    let cache_dir = std::env::temp_dir().join(format!("iridis-warm-open-{}", std::process::id()));
    let cache = TreeCache::new(Some(cache_dir.clone()));
    let opts = WalkOptions {
        dir_stamps: true,
        ..WalkOptions::default()
    };
    // Stamps taken within 2 s of a directory's change are not trusted.
    std::thread::sleep(Duration::from_millis(2_100));
    println!(
        "| tree | entries | walked dirs | cold walk ms | warm open ms | warm ÷ cold | load ms | re-stat ms | warm, 1 dir changed ms | file KiB |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for root in roots {
        let tree = walk(&root, &opts).unwrap();
        let dirs = tree
            .iter()
            .filter(|(_, e)| e.is_dir && !e.flags.contains(EntryFlags::UNLOADED))
            .count()
            + 1;
        cache.save(&tree, None).unwrap();
        let size = std::fs::metadata(cache.file(&root).unwrap()).unwrap().len();
        let cold = time(|| walk(&root, &opts).unwrap().len());
        let warm = time(|| cache.open(&root, &opts, &mut Restat).unwrap().0.len());
        let repo = discover_rules(&root, &opts);
        let load = time(|| cache.load(&root, &opts, repo.clone()).unwrap().tree.len());
        let saved = cache.load(&root, &opts, repo.clone()).unwrap();
        let restat = time(|| Restat.changes(&saved.tree, None));
        // One directory changed: its stamp no longer matches, so it is re-listed.
        let lib = tree
            .find_rel("lib")
            .or_else(|| tree.find_rel("apps"))
            .unwrap_or(0);
        let dirty = time(|| {
            let s = cache.load(&root, &opts, repo.clone()).unwrap();
            let d = [ide_fs::DirtyDir {
                dir: s.tree.entry(lib).id,
                mode: ide_fs::Refresh::Shallow,
            }];
            s.tree.refresh(&d).unwrap().len()
        }) + restat;
        println!(
            "| {} | {} | {dirs} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} | {} |",
            root.file_name().unwrap_or_default().to_string_lossy(),
            tree.len(),
            ms(cold),
            ms(warm),
            warm.as_secs_f64() / cold.as_secs_f64(),
            ms(load),
            ms(restat),
            ms(dirty),
            size / 1024,
        );
    }
    let _ = std::fs::remove_dir_all(cache_dir);
}
