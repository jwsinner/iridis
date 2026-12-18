//! Achieved ÷ floor for `ide_fs::walk` (docs/perf/b-03-walk.md), runnable on every OS for
//! Tier 3 reference runs:
//!
//! ```text
//! cargo run --release -p ide-fs --example walk_ratio            # generated fixtures
//! cargo run --release -p ide-fs --example walk_ratio -- <dir>…  # any trees
//! ```
//!
//! Warm page cache (three warm-up walks), 15 timed runs each; medians reported.

#![allow(clippy::disallowed_macros)] // HOT-OK: example output only

#[path = "../tests/common/fixture.rs"]
mod fixture;
#[path = "../benches/floor.rs"]
mod floor;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ide_fs::{EntryFlags, WalkOptions, walk};

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn time(mut f: impl FnMut() -> usize) -> (Duration, usize) {
    let mut n = 0;
    for _ in 0..3 {
        n = f();
    }
    let v = (0..15)
        .map(|_| {
            let t = Instant::now();
            n = std::hint::black_box(f());
            t.elapsed()
        })
        .collect();
    (median(v), n)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let roots = if args.is_empty() {
        let d = fixture::fixture_dir();
        eprintln!("generating fixtures in {} (once)…", d.display());
        vec![fixture::phoenix(&d, 660), fixture::umbrella(&d, 10, 660)]
    } else {
        args
    };
    println!(
        "| tree | entries walked | dirs | floor ms | walk ms | walk ÷ floor | walk+deps ms | ignore crate ms |"
    );
    println!("|---|---|---|---|---|---|---|---|");
    for root in roots {
        let opts = WalkOptions::default();
        let tree = walk(&root, &opts).unwrap();
        let dirs = tree
            .entries()
            .iter()
            .filter(|e| e.is_dir && !e.flags.contains(EntryFlags::UNLOADED))
            .count()
            + 1;
        let (floor_t, floor_n) = time(|| floor::floor(&tree));
        let (walk_t, walk_n) = time(|| walk(&root, &opts).unwrap().len());
        let all = WalkOptions {
            lazy_dirs: Vec::new(),
            deps_dir: None,
            build_dir: None,
            ignore_files: false,
            ..WalkOptions::default()
        };
        let (all_t, _) = time(|| walk(&root, &all).unwrap().len());
        let (ign_t, _) = time(|| {
            ignore::WalkBuilder::new(&root)
                .hidden(false)
                .require_git(false)
                .threads(1)
                .build()
                .filter(|e| e.is_ok())
                .count()
        });
        println!(
            "| {} | {walk_n} ({floor_n} listed) | {dirs} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} |",
            root.file_name().unwrap_or_default().to_string_lossy(),
            ms(floor_t),
            ms(walk_t),
            walk_t.as_secs_f64() / floor_t.as_secs_f64(),
            ms(all_t),
            ms(ign_t),
        );
    }
}
