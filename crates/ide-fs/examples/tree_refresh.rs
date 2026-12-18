//! Cost of publishing a refreshed tree after a one-file change, and of the GUI's tree
//! accesses, on trees of 10k and 100k entries (ticket P-04, docs/perf/p-03-p-04.md):
//!
//! ```text
//! cargo run --release -p ide-fs --example tree_refresh
//! ```
//!
//! Per tree (generated `phoenix-660`, `umbrella-10x660`; warm page cache, medians of 41
//! runs after 5 warm-ups):
//! - `refresh`: `ProjectTree::refresh` of one small directory in which one file was created
//!   (or removed: the runs alternate), including the directory's listing;
//! - `publish`: what the workspace thread does after it: `same_content` against the previous
//!   tree (the watcher follows `ProjectTree::delta`, empty here);
//! - GUI: rebuilding the visible rows with everything expanded and with only the top level,
//!   one 40-row window (entry and name per row), `find` of a deep path, `index_of`.

#![allow(clippy::disallowed_macros)] // HOT-OK: example output only

#[path = "../tests/common/fixture.rs"]
mod fixture;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_fs::{DirtyDir, Entry, EntryId, ProjectTree, Refresh, WalkOptions, walk};

fn ent(t: &ProjectTree, ix: u32) -> Entry {
    t.entry(ix)
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn us(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> Duration {
    for _ in 0..5 {
        std::hint::black_box(f());
    }
    median(
        (0..runs)
            .map(|_| {
                let t = Instant::now();
                std::hint::black_box(f());
                t.elapsed()
            })
            .collect(),
    )
}

/// Visible rows with `open(ix)` deciding which directories are expanded (the GUI's
/// `rebuild_rows`).
fn rows(t: &ProjectTree, out: &mut Vec<u32>, open: impl Fn(&Entry) -> bool) {
    out.clear();
    t.visit(|ix, e| {
        out.push(ix);
        open(e)
    });
}

fn dir_id(t: &ProjectTree, p: &Path) -> EntryId {
    ent(t, t.find(p).expect("fixture directory")).id
}

fn main() {
    let d = fixture::fixture_dir();
    eprintln!("generating fixtures in {} (once)…", d.display());
    let trees: [(PathBuf, &str); 2] = [
        (
            fixture::phoenix(&d, 660),
            "lib/app_web/controllers/res_0007_html",
        ),
        (
            fixture::umbrella(&d, 10, 660),
            "apps/app_05/lib/app_05_web/controllers/res_0007_html",
        ),
    ];
    println!(
        "| tree | entries | refresh µs | publish µs | rows all µs | rows top µs | window 40 µs | find µs | index_of ns |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|");
    for (root, leaf) in trees {
        let opts = WalkOptions::default();
        let mut tree = walk(&root, &opts).unwrap();
        let leaf = root.join(leaf);
        let id = dir_id(&tree, &leaf);
        let dirty = [DirtyDir {
            dir: id,
            mode: Refresh::Shallow,
        }];
        let new_file = leaf.join("zz_new.ex");
        let _ = std::fs::remove_file(&new_file);
        tree = tree.refresh(&dirty).unwrap();
        let mut refresh = Vec::new();
        let mut publish = Vec::new();
        for i in 0..46 {
            if i % 2 == 0 {
                std::fs::write(&new_file, "x").unwrap();
            } else {
                std::fs::remove_file(&new_file).unwrap();
            }
            let t0 = Instant::now();
            let next = tree.refresh(&dirty).unwrap();
            let t1 = Instant::now();
            let changed = !next.same_content(&tree);
            // The watcher follows `delta()` (one directory at most here), no longer the
            // whole directory list.
            let delta = next.delta().added_dirs.len() + next.delta().removed_dirs.len();
            let t2 = Instant::now();
            assert!(changed);
            assert_eq!(delta, 0);
            if i >= 5 {
                refresh.push(t1 - t0);
                publish.push(t2 - t1);
            }
            tree = next;
        }
        let _ = std::fs::remove_file(&new_file);
        let mut out = Vec::new();
        let all = time(41, || rows(&tree, &mut out, |_| true));
        let top = time(41, || rows(&tree, &mut out, |_| false));
        rows(&tree, &mut out, |_| true);
        let start = out.len() / 2;
        let window = time(41, || {
            let mut n = 0usize;
            for &ix in &out[start..start + 40] {
                let e = ent(&tree, ix);
                n += e.depth as usize + tree.name(ix).len();
            }
            n
        });
        let deep = leaf.join("index.html.heex");
        let find = time(41, || tree.find(&deep));
        let probe = ent(&tree, tree.find(&deep).unwrap()).id;
        let index_of = time(41, || {
            let mut n = 0u64;
            for _ in 0..1000 {
                n += u64::from(tree.index_of(std::hint::black_box(probe)).unwrap_or(0));
            }
            n
        });
        println!(
            "| {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.2} | {:.2} | {:.1} |",
            root.file_name().unwrap_or_default().to_string_lossy(),
            tree.len(),
            us(median(refresh)),
            us(median(publish)),
            us(all),
            us(top),
            us(window),
            us(find),
            index_of.as_secs_f64() * 1e9 / 1000.0,
        );
    }
}
