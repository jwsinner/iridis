//! Wall-clock comparison of ide-git status with `git status` (ADR 0220,
//! docs/perf/c-09-git.md). Usage:
//!
//! ```text
//! cargo run --release -p ide-git --example status_vs_git -- <repo> [runs]
//! ```
//!
//! Prints min / median / max over `runs` for: discovery, a full status (first and
//! repeated), the first status with untracked files from ide-fs's tree (P-02; the tree
//! walk itself timed separately, since the file tree pays for it anyway), a refresh after
//! an index rewrite with unchanged entries, the first status with the last session's
//! saved stat data (P-03), a one-path worktree refresh, and
//! `git --no-optional-locks status --porcelain=v2` (the comparator;
//! `--no-optional-locks` keeps git from rewriting the index).

#![allow(clippy::disallowed_macros)] // HOT-OK: example output only

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use ide_git::{Discovery, OpenOptions, Refresh, Repo, StatusEngine, StatusOptions};

fn stats(mut v: Vec<Duration>) -> String {
    v.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    format!(
        "min {:8.3} ms  median {:8.3} ms  max {:8.3} ms  (n={})",
        ms(v[0]),
        ms(v[v.len() / 2]),
        ms(v[v.len() - 1]),
        v.len()
    )
}

fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> (Vec<Duration>, T) {
    let mut out = Vec::new();
    let mut last = None;
    for _ in 0..runs {
        let t = Instant::now();
        last = Some(f());
        out.push(t.elapsed());
    }
    (out, last.unwrap())
}

fn rss_kib() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let l = s.lines().find(|l| l.starts_with("VmHWM:"))?;
    l.split_whitespace().nth(1)?.parse().ok()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("repo path"));
    let runs: usize = args.next().map_or(15, |s| s.parse().unwrap());
    let mode = args.next();
    let options = || {
        let mut o = StatusOptions::default();
        match mode.as_deref() {
            Some("uno") => o.untracked = ide_git::Untracked::None,
            Some("uall") => o.untracked = ide_git::Untracked::Files,
            Some(t) if t.starts_with("threads=") => o.threads = Some(t[8..].parse().unwrap()),
            _ => {}
        }
        o
    };
    let rss0 = rss_kib();

    let (t_disc, repo) = time(runs, || {
        match Repo::discover(&root, &OpenOptions::default()).unwrap() {
            Discovery::Found(r) => r,
            other => panic!("no repo: {other:?}"),
        }
    });
    println!("discover            {}", stats(t_disc));

    let mut first = Vec::new();
    let mut full = Vec::new();
    let mut entries = 0;
    for _ in 0..runs {
        let mut eng = StatusEngine::new(&repo, options());
        let t = Instant::now();
        let st = eng.refresh(&Refresh::all()).unwrap();
        first.push(t.elapsed());
        entries = st.len();
        let t = Instant::now();
        let _ = eng.refresh(&Refresh::all()).unwrap();
        full.push(t.elapsed());
    }
    println!("status first        {}  entries {}", stats(first), entries);
    println!("status again (all)  {}  {:?}", stats(full), {
        let mut e = StatusEngine::new(&repo, options());
        e.refresh(&Refresh::all()).unwrap();
        e.last_stats()
    });

    // P-02: untracked files from the project tree.
    let mut walks = Vec::new();
    let mut tree_first = Vec::new();
    let mut tree_stats = None;
    for _ in 0..runs {
        let t = Instant::now();
        let tree = ide_fs::walk(&repo.info().workdir, &ide_fs::WalkOptions::default()).unwrap();
        walks.push(t.elapsed());
        let mut eng = StatusEngine::new(&repo, options());
        let t = Instant::now();
        let st = eng.refresh_with_tree(&Refresh::all(), &tree).unwrap();
        tree_first.push(t.elapsed());
        let full = StatusEngine::new(&repo, options())
            .refresh(&Refresh::all())
            .unwrap();
        assert_eq!(st.len(), full.len(), "tree status has the same entries");
        tree_stats = Some(eng.last_stats());
    }
    println!("ide-fs walk         {}", stats(walks));
    println!(
        "status first, tree  {}  {:?}",
        stats(tree_first),
        tree_stats
    );

    // P-03: the first status of a session started with the last session's stat data.
    let cache = std::env::temp_dir().join(format!("iridis-statcache-{}", std::process::id()));
    {
        let mut e = StatusEngine::new(&repo, options());
        e.refresh(&Refresh::all()).unwrap();
        e.save_stats(&cache).unwrap();
    }
    let mut warm = Vec::new();
    let mut warm_stats = None;
    for _ in 0..runs {
        let t = Instant::now();
        let mut eng = StatusEngine::new(&repo, options());
        eng.load_stats(&cache);
        let st = eng.refresh(&Refresh::all()).unwrap();
        warm.push(t.elapsed());
        assert_eq!(st.len(), entries, "saved stats give the same entries");
        warm_stats = Some(eng.last_stats());
    }
    let _ = std::fs::remove_dir_all(&cache);
    println!(
        "status first, saved {}  {:?}",
        stats(warm),
        warm_stats
    );

    let mut eng = StatusEngine::new(&repo, options());
    let st = eng.refresh(&Refresh::all()).unwrap();
    let idx = Refresh {
        index: true,
        ..Default::default()
    };
    let (t_idx, _) = time(runs, || eng.refresh(&idx).unwrap());
    println!(
        "index rewrite, same {}  ({:?})",
        stats(t_idx),
        eng.last_stats()
    );
    let some = st
        .entries()
        .next()
        .map(|e| e.path.to_owned())
        .unwrap_or_else(|| "README.md".into());
    let one = Refresh {
        paths: vec![some],
        ..Default::default()
    };
    let (t_one, _) = time(runs, || eng.refresh(&one).unwrap());
    println!(
        "one path            {}  ({:?})",
        stats(t_one),
        eng.last_stats()
    );
    let head = Refresh {
        head: true,
        refs: true,
        ..Default::default()
    };
    let (t_head, _) = time(runs, || eng.refresh(&head).unwrap());
    println!("head/refs           {}", stats(t_head));

    let (t_git, out) = time(runs, || {
        Command::new("git")
            .args(["--no-optional-locks", "status", "--porcelain=v2", "-z"])
            .current_dir(&root)
            .output()
            .unwrap()
    });
    let git_entries = out
        .stdout
        .split(|&b| b == 0)
        .filter(|l| !l.is_empty() && !l.starts_with(b"#"))
        .count();
    println!(
        "git status v2       {}  entries {} (renames count twice)",
        stats(t_git),
        git_entries
    );
    let (t_spawn, _) = time(runs, || {
        Command::new("git").arg("--version").output().unwrap()
    });
    println!("git --version       {}", stats(t_spawn));
    println!("peak RSS KiB: before {:?}, after {:?}", rss0, rss_kib());
}
