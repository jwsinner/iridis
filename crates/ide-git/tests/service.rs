//! C-09 acceptance "status refresh after external git commands": the service notices
//! `git add`, `git commit`, `git checkout -b`, `git stash`, `git reset`, remote-tracking
//! updates and a `git status` run by another tool, through its own watch on the git
//! directory, and refreshes only what changed.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::*;
use ide_git::{GitService, GitUpdate, Head, ServiceConfig, Status};

fn start(repo: ide_git::Repo) -> (GitService, Receiver<GitUpdate>) {
    let (tx, rx) = channel();
    let svc = GitService::start(repo, ServiceConfig::default(), move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    (svc, rx)
}

/// Waits until a published status satisfies `ok` (5 s timeout); returns it and the time.
fn wait(
    rx: &Receiver<GitUpdate>,
    what: &str,
    ok: impl Fn(&Status) -> bool,
) -> (Arc<Status>, Duration) {
    let t = Instant::now();
    loop {
        let left = Duration::from_secs(5).saturating_sub(t.elapsed());
        match rx.recv_timeout(left) {
            Ok(GitUpdate::Status(s)) if ok(&s) => return (s, t.elapsed()),
            Ok(GitUpdate::WatchUnavailable(e)) => panic!("watch unavailable: {e}"),
            Ok(_) => {}
            Err(_) => panic!("timed out waiting for: {what}"),
        }
    }
}

#[test]
fn external_git_commands_refresh_status() {
    if !git_available() {
        return;
    }
    let up = repo_with("svc-up", &[("a.ex", "a\n")]);
    let d = TempDir::new("svc");
    git(d.path(), &["clone", "-q", up.path().to_str().unwrap(), "c"]);
    let p = d.path().join("c");
    let (svc, rx) = start(open(&p));
    wait(&rx, "first status", |s| s.is_empty());

    // An edit the GUI's project watcher reports.
    write(&p, "a.ex", "a2\n");
    svc.paths_changed(vec![p.join("a.ex")]);
    let (s, _) = wait(&rx, "a.ex modified", |s| {
        s.get(b"a.ex").is_some_and(|e| e.unstaged.is_some())
    });
    assert!(!s.bases_changed);

    // `git add` rewrites the index: noticed without help from the GUI.
    git(&p, &["add", "a.ex"]);
    let (s, dt) = wait(&rx, "a.ex staged", |s| {
        s.get(b"a.ex")
            .is_some_and(|e| e.staged.is_some() && e.unstaged.is_none())
    });
    assert!(s.bases_changed);
    eprintln!("git add noticed after {dt:?}");

    git(&p, &["commit", "-q", "-m", "c"]);
    let (s, _) = wait(&rx, "commit", |s| s.is_empty());
    assert_eq!(
        s.upstream.as_ref().and_then(|u| u.ahead_behind),
        Some((1, 0))
    );

    git(&p, &["checkout", "-q", "-b", "feature/x"]);
    wait(&rx, "branch switch", |s| {
        s.head.branch() == Some("feature/x")
    });

    write(&p, "a.ex", "stash me\n");
    svc.paths_changed(vec![p.join("a.ex")]);
    wait(&rx, "dirty again", |s| !s.is_empty());
    git(&p, &["stash", "-q"]);
    wait(&rx, "stashed", |s| s.is_empty());

    git(&p, &["checkout", "-q", "main"]);
    git(&p, &["reset", "-q", "--hard", "HEAD~1"]);
    wait(&rx, "reset", |s| {
        s.head.branch() == Some("main")
            && s.upstream.as_ref().and_then(|u| u.ahead_behind) == Some((0, 0))
    });

    // A new commit upstream, fetched: only ahead/behind changes.
    write(up.path(), "b.ex", "b\n");
    git(up.path(), &["add", "-A"]);
    git(up.path(), &["commit", "-q", "-m", "up"]);
    git(&p, &["fetch", "-q"]);
    wait(&rx, "behind by one", |s| {
        s.upstream.as_ref().and_then(|u| u.ahead_behind) == Some((0, 1))
    });
    git(&p, &["merge", "-q", "--ff-only", "origin/main"]);
    wait(&rx, "fast-forwarded", |s| {
        s.upstream.as_ref().and_then(|u| u.ahead_behind) == Some((0, 0)) && s.is_empty()
    });

    // Another tool's `git status` rewrites the index with refreshed stat data: the
    // service re-reads the index and nothing else.
    write(&p, "a.ex", "a\n"); // same bytes as committed: stat-dirty only
    svc.paths_changed(vec![p.join("a.ex")]);
    let (before, _) = wait(&rx, "still clean", |s| s.is_empty());
    git(&p, &["status", "--porcelain"]);
    let (after, _) = wait(&rx, "index rewrite seen", |s| {
        s.generation > before.generation
    });
    assert!(after.is_empty());
    assert!(!after.bases_changed, "entries unchanged: bases unchanged");
    match &after.head {
        Head::Branch { name, .. } => assert_eq!(name, "main"),
        h => panic!("{h:?}"),
    }
}

#[test]
fn linked_worktree_is_watched_too() {
    if !git_available() {
        return;
    }
    let d = repo_with("svc-wt", &[("a.ex", "a\n")]);
    let wt = TempDir::new("svc-wt-linked");
    let wt_path = wt.path().join("w");
    git(
        d.path(),
        &[
            "worktree",
            "add",
            "-q",
            wt_path.to_str().unwrap(),
            "-b",
            "side",
        ],
    );
    let repo = open(&wt_path);
    assert_eq!(repo.info().kind, ide_git::RepoKind::LinkedWorktree);
    let (_svc, rx) = start(repo);
    wait(&rx, "first", |s| s.head.branch() == Some("side"));
    write(&wt_path, "n.ex", "n\n");
    git(&wt_path, &["add", "n.ex"]);
    wait(&rx, "staged in linked worktree", |s| {
        s.get(b"n.ex").is_some_and(|e| e.staged.is_some())
    });
    git(&wt_path, &["commit", "-q", "-m", "x"]);
    wait(&rx, "committed in linked worktree", |s| s.is_empty());
}

/// P-02: with the project tree, the service's whole-worktree passes take untracked files
/// from it and agree with git, also after an ignore-rule change.
#[test]
fn service_with_the_project_tree() {
    if !git_available() {
        return;
    }
    let d = repo_with("svc-tree", &[("a.ex", "a\n"), (".gitignore", "*.log\n")]);
    let p = d.path().to_path_buf();
    write(&p, "new.ex", "n\n");
    write(&p, "x.log", "l\n");
    write(&p, "fresh/dir/f.ex", "f\n");
    let walk = || Arc::new(ide_fs::walk(&p, &ide_fs::WalkOptions::default()).unwrap());
    let (tx, rx) = channel();
    let svc = GitService::start_with_tree(open(&p), ServiceConfig::default(), walk(), move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    let (s, _) = wait(&rx, "first status", |_| true);
    assert_eq!(our_status(&s), git_status(&p, &[]));
    // Stop ignoring *.log: ide-fs walks again, the GUI forwards the tree, then the batch.
    write(&p, ".gitignore", "*.tmp\n");
    svc.tree_changed(walk());
    svc.paths_changed(vec![p.join(".gitignore")]);
    let (s, _) = wait(&rx, "x.log untracked", |s| s.get(b"x.log").is_some());
    assert_eq!(our_status(&s), git_status(&p, &[]));
}
