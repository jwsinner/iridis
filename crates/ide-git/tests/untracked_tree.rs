//! Untracked files from ide-fs's tree (P-02, ADR 0263) against gix's full walk and the git
//! CLI, on randomized repositories: nested ignore rules with negation, tracked files in
//! ignored directories, deleted tracked directories refilled with new files, empty and
//! ignored-only directories, nested repositories, another VCS's directory, symlinks, and
//! directories ide-fs does not load (`deps/`, `_build/`, `node_modules/`), in the default
//! and `-uall` modes. `P02_CASES=n` runs more seeds (default 40). Skips without git.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::path::Path;

use common::*;
use ide_git::{Refresh, StatusEngine, StatusOptions, Untracked};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len())]
    }
}

const DIRS: &[&str] = &[
    "lib", "test", "a", "b", "web", "build", "cache", "tmp", "x.d",
];
const FILES: &[&str] = &[
    "m.ex",
    "n.exs",
    "o.log",
    "keep.log",
    "p.beam",
    "q.txt",
    "R.ex",
    "tmp_s",
    "sp ace.ex",
];
const RULES: &[&str] = &[
    "*.log",
    "!keep.log",
    "build/",
    "/tmp",
    "tmp_*",
    "**/cache",
    "*.beam",
    "x.d/",
    "/a/b",
    "!/a/b/keep.log",
    "q.txt",
];

fn random_path(r: &mut Rng, depth: usize) -> String {
    let mut p = String::new();
    for _ in 0..r.below(depth + 1) {
        p.push_str(r.pick(DIRS));
        p.push('/');
    }
    p.push_str(r.pick(FILES));
    p
}

fn build(seed: u64) -> TempDir {
    let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let d = TempDir::new("p02");
    let p = d.path();
    git(p, &["init", "-q"]);
    // Ignore files at the root and in a few directories.
    let mut root_rules = vec!["/_build", "node_modules/"];
    if r.chance(60) {
        root_rules.push("/deps");
    }
    for _ in 0..r.below(4) {
        root_rules.push(r.pick(RULES));
    }
    write(p, ".gitignore", &(root_rules.join("\n") + "\n"));
    for _ in 0..r.below(3) {
        let dir = r.pick(DIRS);
        let rules: Vec<&str> = (0..1 + r.below(3)).map(|_| r.pick(RULES)).collect();
        write(p, &format!("{dir}/.gitignore"), &(rules.join("\n") + "\n"));
    }
    // Tracked files (`add -f` for some inside ignored places).
    for _ in 0..10 + r.below(30) {
        write(p, &random_path(&mut r, 3), "tracked\n");
    }
    git(p, &["add", "-A"]);
    for _ in 0..r.below(3) {
        let f = random_path(&mut r, 2);
        write(p, &f, "forced\n");
        let _ = git_raw(p, &["add", "-f", &f]);
    }
    git(p, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let tracked: Vec<String> = git(p, &["ls-files", "-z"])
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    // Worktree changes.
    for _ in 0..r.below(6) {
        if let Some(f) = tracked.get(r.below(tracked.len().max(1))) {
            let _ = std::fs::remove_file(p.join(f));
        }
    }
    if r.chance(40)
        && let Some(f) = tracked.iter().find(|f| f.contains('/'))
    {
        // A tracked directory removed and refilled with new files.
        let dir = &f[..f.rfind('/').unwrap()];
        let _ = std::fs::remove_dir_all(p.join(dir));
        write(p, &format!("{dir}/new/{}", r.pick(FILES)), "new\n");
    }
    for _ in 0..r.below(12) {
        let f = random_path(&mut r, 4);
        // Never turn a tracked file into a directory (both git and gix report the path
        // twice there, in an order that is not stable).
        if tracked.iter().any(|t| f.starts_with(&format!("{t}/"))) {
            continue;
        }
        if tracked.iter().any(|t| t.starts_with(&format!("{f}/"))) {
            continue;
        }
        write(p, &f, "untracked\n");
    }
    if r.chance(40) {
        std::fs::create_dir_all(p.join("empty/deeper")).unwrap();
    }
    if r.chance(40) {
        write(p, "only_ignored/x.beam", "b\n");
        write(p, "only_ignored/y.log", "l\n");
    }
    if r.chance(30) {
        let n = repo_with("p02-nested", &[("inner.ex", "i\n")]);
        let dst = p.join("nested_repo");
        copy_dir(n.path(), &dst);
    }
    if r.chance(20) {
        write(p, "vendor_hg/.hg/store", "h\n");
        write(p, "vendor_hg/src.ex", "s\n");
    }
    if r.chance(30) {
        write(p, "deps/plug/lib/plug.ex", "defmodule Plug do end\n");
    }
    if r.chance(30) {
        write(p, "_build/dev/lib/a.beam", "b\n");
    }
    if r.chance(30) {
        write(p, "assets/node_modules/pkg/index.js", "j\n");
    }
    // Symlinks on Unix only (Windows needs a privilege for them); the draws happen
    // everywhere so a seed builds the same repository otherwise.
    if r.chance(30) {
        #[cfg(unix)]
        std::os::unix::fs::symlink("lib", p.join("link_to_dir")).unwrap();
    }
    if r.chance(30) {
        #[cfg(unix)]
        std::os::unix::fs::symlink("nowhere", p.join("dangling")).unwrap();
    }
    // Some staged changes too.
    if r.chance(50) {
        write(p, "staged_new.ex", "s\n");
        git(p, &["add", "staged_new.ex"]);
    }
    d
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

fn check(seed: u64) {
    let d = build(seed);
    let p = d.path();
    if std::env::var_os("P02_KEEP").is_some() {
        eprintln!("seed {seed}: {}", p.display());
        let keep = p.to_path_buf();
        std::mem::forget(d);
        return check_at(seed, &keep);
    }
    check_at(seed, p);
}

fn check_at(seed: u64, p: &Path) {
    let repo = open(p);
    for (mode, flags) in [
        (Untracked::Collapsed, &["--ignore-submodules=dirty"][..]),
        (
            Untracked::Files,
            &["--ignore-submodules=dirty", "-uall"][..],
        ),
    ] {
        let options = StatusOptions {
            untracked: mode,
            ..StatusOptions::default()
        };
        let full = StatusEngine::new(&repo, options.clone())
            .refresh(&Refresh::all())
            .unwrap();
        let (tree, used) = tree_status(&repo, options);
        let theirs = git_status(p, flags);
        let listing = || git(p, &["status", "--porcelain=v1", "-uall", "--ignored"]);
        assert!(used, "seed {seed} {mode:?}: the tree was not used");
        // git is the oracle. Where gix's own walk disagrees with git (a gix difference,
        // recorded in ADR 0263), the tree must still agree with git.
        assert_eq!(
            our_status(&tree),
            theirs,
            "seed {seed} {mode:?}: tree vs git\n{}",
            listing()
        );
        if our_status(&full) != theirs {
            eprintln!(
                "seed {seed} {mode:?}: gix's walk differs from git (the tree matches git):\n  \
                 gix {:?}\n  git {:?}",
                our_status(&full),
                theirs
            );
            GIX_DIFFERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            continue;
        }
        assert_eq!(our_status(&tree), our_status(&full), "seed {seed} {mode:?}");
    }
}

static GIX_DIFFERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[test]
fn randomized_repositories_match_gix_and_git() {
    if !git_available() {
        return;
    }
    let cases: u64 = std::env::var("P02_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    let from: u64 = std::env::var("P02_FROM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    for seed in from..from + cases {
        check(seed);
    }
    eprintln!(
        "{cases} seeds x 2 modes; gix's walk differed from git in {}",
        GIX_DIFFERS.load(std::sync::atomic::Ordering::Relaxed)
    );
}

#[test]
fn dot_ignore_files_fall_back_to_the_walk() {
    if !git_available() {
        return;
    }
    // ide-fs honours `.ignore` (ripgrep's convention); git does not.
    let d = repo_with("p02-dotignore", &[("a.ex", "a\n")]);
    let p = d.path();
    write(p, ".ignore", "hidden.ex\n");
    write(p, "hidden.ex", "h\n");
    let repo = open(p);
    let (st, used) = tree_status(&repo, StatusOptions::default());
    assert!(!used);
    assert_eq!(our_status(&st), git_status(p, &[]));
    assert!(st.get(b"hidden.ex").is_some());
}

#[test]
fn a_tree_of_another_root_is_not_used() {
    if !git_available() {
        return;
    }
    let d = repo_with("p02-root", &[("sub/a.ex", "a\n")]);
    let p = d.path();
    write(p, "new.ex", "n\n");
    let repo = open(p);
    let tree = ide_fs::walk(&p.join("sub"), &ide_fs::WalkOptions::default()).unwrap();
    let mut e = StatusEngine::new(&repo, StatusOptions::default());
    let st = e.refresh_with_tree(&Refresh::all(), &tree).unwrap();
    assert!(!e.last_stats().untracked_from_tree);
    assert_eq!(our_status(&st), git_status(p, &[]));
}
