//! Instruction counts for ide-fs (budget `fs.walk`; docs/perf/b-03-walk.md). Run with
//! `cargo xtask bench instr --package ide-fs`. Callgrind counts user-space instructions
//! only, so the walk's number is the CPU work the walk adds on top of the kernel's
//! (sorting, ignore matching, arena building), which is what this crate controls.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/fixture.rs"]
mod fixture;

use std::hint::black_box;
use std::path::PathBuf;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_fs::ignore::IgnoreFile;
use ide_fs::session::{Session, SessionDoc};
use ide_fs::{DirtyDir, ProjectTree, Refresh, WalkOptions, walk};

fn phoenix() -> PathBuf {
    fixture::phoenix(&fixture::fixture_dir(), 660)
}

fn tree() -> (ProjectTree, DirtyDir) {
    let root = phoenix();
    let t = walk(&root, &WalkOptions::default()).unwrap();
    let ctl = t.find(&root.join("lib/app_web/controllers")).unwrap();
    let d = DirtyDir {
        dir: t.entry(ctl).id,
        mode: Refresh::Shallow,
    };
    (t, d)
}

#[library_benchmark]
#[bench::phoenix_10k(setup = phoenix)]
fn walk_phoenix(root: PathBuf) -> ProjectTree {
    walk(black_box(&root), &WalkOptions::default()).unwrap()
}

#[library_benchmark]
#[bench::phoenix_10k(setup = tree)]
fn refresh_one_dir((t, d): (ProjectTree, DirtyDir)) -> (ProjectTree, ProjectTree) {
    let n = t.refresh(black_box(&[d])).unwrap();
    (t, n)
}

/// A tree with one file created in a four-entry leaf directory since it was walked
/// (ticket P-04: the refresh must cost the same at 10k and 100k entries).
fn leaf(root: PathBuf, leaf: &str) -> (ProjectTree, DirtyDir) {
    let t = walk(&root, &WalkOptions::default()).unwrap();
    let dir = root.join(leaf);
    let d = DirtyDir {
        dir: t.entry(t.find(&dir).unwrap()).id,
        mode: Refresh::Shallow,
    };
    let new = dir.join("zz_new.ex");
    let _ = std::fs::remove_file(&new);
    let t = t.refresh(&[d]).unwrap();
    std::fs::write(&new, "x").unwrap();
    (t, d)
}

fn leaf_10k() -> (ProjectTree, DirtyDir) {
    leaf(phoenix(), "lib/app_web/controllers/res_0007_html")
}

fn leaf_100k() -> (ProjectTree, DirtyDir) {
    leaf(
        fixture::umbrella(&fixture::fixture_dir(), 10, 660),
        "apps/app_05/lib/app_05_web/controllers/res_0007_html",
    )
}

#[library_benchmark]
#[bench::phoenix_10k(setup = leaf_10k)]
#[bench::umbrella_100k(setup = leaf_100k)]
fn refresh_one_file((t, d): (ProjectTree, DirtyDir)) -> (ProjectTree, ProjectTree) {
    let n = t.refresh(black_box(&[d])).unwrap();
    (t, n)
}

fn paths() -> (IgnoreFile, Vec<String>) {
    let f = IgnoreFile::parse("", fixture::PHOENIX_GITIGNORE.as_bytes());
    let mut v = Vec::new();
    for i in 0..1000 {
        v.push(format!(
            "lib/app_web/controllers/res_{i:04}_html/index.html.heex"
        ));
    }
    (f, v)
}

// The Phoenix `.gitignore` against 1,000 typical paths.
#[library_benchmark]
#[bench::phoenix_gitignore_1k(setup = paths)]
fn ignore_match((f, v): (IgnoreFile, Vec<String>)) -> usize {
    let mut n = 0;
    for p in &v {
        let name = p.rfind('/').map_or(0, |i| i + 1);
        n += usize::from(f.matched(black_box(p.as_bytes()), name, false, false) == Some(true));
    }
    n
}

fn crate_paths() -> (ignore::gitignore::Gitignore, Vec<String>) {
    let mut b = ignore::gitignore::GitignoreBuilder::new("/p");
    for line in fixture::PHOENIX_GITIGNORE.lines() {
        b.add_line(None, line).unwrap();
    }
    (b.build().unwrap(), paths().1)
}

// Comparator for ADR 0140: the same match with the `ignore` crate's matcher (the fallback).
#[library_benchmark]
#[bench::phoenix_gitignore_1k(setup = crate_paths)]
fn ignore_match_ignore_crate((g, v): (ignore::gitignore::Gitignore, Vec<String>)) -> usize {
    let mut n = 0;
    for p in &v {
        n += usize::from(g.matched(black_box(p.as_str()), false).is_ignore());
    }
    n
}

fn session_bytes() -> Vec<u8> {
    let mut s = Session::new("/home/u/proj");
    for i in 0..50 {
        s.documents.push(SessionDoc {
            path: format!("/home/u/proj/lib/app/m_{i}.ex").into(),
            view: "{\"cursor\":[120,4],\"scroll\":2400.5}".into(),
            stamp: None,
        });
    }
    serde_json::to_vec(&s).unwrap()
}

#[library_benchmark]
#[bench::docs_50(setup = session_bytes)]
fn session_parse(bytes: Vec<u8>) -> Option<Session> {
    ide_fs::session::parse(black_box(&bytes))
}

library_benchmark_group!(
    name = fs_group,
    benchmarks = [
        walk_phoenix,
        refresh_one_dir,
        refresh_one_file,
        ignore_match,
        ignore_match_ignore_crate,
        session_parse
    ]
);
main!(library_benchmark_groups = fs_group);
