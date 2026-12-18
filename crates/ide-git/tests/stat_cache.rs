//! Index stat data kept across refreshes and sessions (P-03, ADR 0302): a whole pass sets
//! the in-memory index timestamp, so files it found clean are not hashed again; the
//! saved stat data is used only for the index it was saved with; results always equal
//! `git status`.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use common::{
    TempDir, git, git_available, git_status, open, our_status, repo_with_mtime, secs_ago,
    set_mtime, write,
};
use ide_git::{Refresh, StatusEngine, StatusOptions};

fn files() -> Vec<(String, String)> {
    (0..40)
        .map(|i| {
            (
                format!("lib/f{i:02}.ex"),
                format!("defmodule F{i} do\nend\n"),
            )
        })
        .collect()
}

/// A repository whose files were modified in the same second as its index was written
/// (racily clean, as after any checkout), that second well in the past so every pass starts
/// in a later one. Set explicitly (Q-01): the files' and the index's timestamps, not how
/// fast the machine wrote them.
fn racy_repo(tag: &str) -> TempDir {
    let f = files();
    let refs: Vec<(&str, &str)> = f.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let t = secs_ago(1_000);
    let d = repo_with_mtime(tag, &refs, Some(t));
    set_mtime(&d.path().join(".git/index"), t);
    d
}

#[test]
fn whole_pass_marks_checked_files_clean() {
    if !git_available() {
        return;
    }
    let d = racy_repo("stamp");
    let repo = open(d.path());
    let mut e = StatusEngine::new(&repo, StatusOptions::default());
    e.refresh(&Refresh::all()).unwrap();
    let first = e.last_stats().stat_updates;
    assert!(first > 0, "racily clean files are hashed once");
    e.refresh(&Refresh::all()).unwrap();
    assert_eq!(e.last_stats().stat_updates, 0, "and not again");
    let worktree = Refresh {
        worktree: true,
        ..Refresh::default()
    };
    e.refresh(&worktree).unwrap();
    assert_eq!(e.last_stats().stat_updates, 0);
    // An edit after a pass (same size) is found: its modification time is not the one the
    // pass recorded.
    write(d.path(), "lib/f03.ex", "defmodule G3 do\nend\n");
    let st = e.refresh(&Refresh::all()).unwrap();
    assert_eq!(our_status(&st), git_status(d.path(), &[]));
    assert!(st.get(b"lib/f03.ex").is_some());
}

#[test]
fn saved_stats_are_used_for_the_same_index_only() {
    if !git_available() {
        return;
    }
    let d = racy_repo("save");
    let cache = TempDir::new("statcache");
    let repo = open(d.path());
    let mut e = StatusEngine::new(&repo, StatusOptions::default());
    assert!(
        !e.save_stats(cache.path()).unwrap(),
        "nothing before a refresh"
    );
    e.refresh(&Refresh::all()).unwrap();
    e.refresh(&Refresh::all()).unwrap();
    assert!(e.save_stats(cache.path()).unwrap());
    drop(e);

    // Changed while closed: same size, new content.
    write(d.path(), "lib/f07.ex", "defmodule H7 do\nend\n");
    write(d.path(), "lib/new.ex", "x");
    let mut warm = StatusEngine::new(&repo, StatusOptions::default());
    assert!(warm.load_stats(cache.path()));
    let st = warm.refresh(&Refresh::all()).unwrap();
    let s = warm.last_stats();
    assert!(s.stats_restored);
    assert_eq!(
        s.stat_updates, 0,
        "nothing the last session checked is hashed"
    );
    assert_eq!(our_status(&st), git_status(d.path(), &[]));
    let mut cold = StatusEngine::new(&repo, StatusOptions::default());
    let cold_st = cold.refresh(&Refresh::all()).unwrap();
    assert!(cold.last_stats().stat_updates > 0, "without it they are");
    assert_eq!(our_status(&st), our_status(&cold_st));
    warm.save_stats(cache.path()).unwrap();

    // The index changed (git add): the saved data is not used.
    git(d.path(), &["add", "lib/new.ex"]);
    let mut e = StatusEngine::new(&repo, StatusOptions::default());
    assert!(e.load_stats(cache.path()));
    let st = e.refresh(&Refresh::all()).unwrap();
    assert!(!e.last_stats().stats_restored);
    assert_eq!(our_status(&st), git_status(d.path(), &[]));

    // A damaged file is deleted and not used.
    e.save_stats(cache.path()).unwrap();
    let file = ide_git::statcache::file(cache.path(), repo.info());
    let mut bytes = std::fs::read(&file).unwrap();
    let n = bytes.len();
    bytes[n - 3] ^= 1;
    std::fs::write(&file, &bytes).unwrap();
    let mut e = StatusEngine::new(&repo, StatusOptions::default());
    assert!(!e.load_stats(cache.path()));
    assert!(!file.exists());
    let st = e.refresh(&Refresh::all()).unwrap();
    assert!(!e.last_stats().stats_restored);
    assert_eq!(our_status(&st), git_status(d.path(), &[]));
}
