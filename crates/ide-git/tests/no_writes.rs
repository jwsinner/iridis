//! C-09 acceptance "no repository writes": everything ide-git does leaves the repository
//! and the working tree byte-for-byte and timestamp-for-timestamp unchanged, and creates
//! no file even briefly (no `index.lock`). The repository is set up so that `git status`
//! itself *would* write (stat-dirty and racily clean entries), and the test first proves
//! that its snapshot detects that write.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, SystemTime};

use common::*;
use ide_git::{
    BaseSide, ByteChange, GitService, GitUpdate, LineMarkers, NewSide, Refresh, ServiceConfig,
    StatusEngine, StatusOptions, diff_file,
};
use notify::Watcher;

/// `git` for the read commands, with the global config isolated and an empty hooks folder
/// outside the repository.
fn read_cli(repo: &ide_git::Repo, trusted: bool, scratch: &Path) -> ide_git::GitCli {
    let global = scratch.join("global.gitconfig");
    std::fs::write(&global, "").unwrap();
    let env = vec![
        ("GIT_CONFIG_GLOBAL".into(), global.into_os_string()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
    ];
    let sup = ide_proc::Supervisor::new();
    let git = ide_git::Git::open(&sup, None, &env).unwrap();
    ide_git::GitCli::new(
        git,
        sup,
        repo,
        ide_git::RunOptions {
            trusted,
            no_hooks_dir: Some(scratch.join("no-hooks")),
            env,
        },
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Meta {
    dir: bool,
    len: u64,
    mtime: Option<SystemTime>,
    hash: u64,
}

/// Every file and directory under `root`: kind, length, modification time, content hash.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Meta> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            let dir = m.is_dir();
            let hash = if m.is_file() {
                xxhash_rust::xxh3::xxh3_64(&std::fs::read(&p).unwrap())
            } else {
                0
            };
            out.insert(
                p.strip_prefix(root).unwrap().to_path_buf(),
                Meta {
                    dir,
                    len: if dir { 0 } else { m.len() },
                    mtime: m.modified().ok(),
                    hash,
                },
            );
            if dir {
                stack.push(p);
            }
        }
    }
    out
}

/// A repository in the state where `git status` refreshes (rewrites) the index: files
/// rewritten with identical content (stat-dirty), a file changed after being staged with
/// its old modification time kept and the index stamped in that same second (racy).
///
/// Every timestamp the outcome depends on is set explicitly, in whole seconds far apart
/// (Q-01): with times from how fast the machine wrote the files, a clock-second boundary
/// falling between the writes under load left the rewritten files' stat data matching the
/// index (git and gix compare whole seconds here), so neither git nor ide-git saw them as
/// stat-dirty.
fn racy_repo(tag: &str) -> TempDir {
    let base = secs_ago(1_000);
    let d = repo_with_mtime(
        tag,
        &[
            ("lib/a.ex", "defmodule A do\nend\n"),
            ("lib/b.ex", "defmodule B do\nend\n"),
            ("lib/c.ex", "c\n"),
            ("mix.exs", "defmodule Mix do\nend\n"),
            (".gitignore", "/_build\n"),
        ],
        Some(base),
    );
    let p = d.path();
    // Stat-dirty, same bytes: modified 10 s after the time the index recorded.
    let dirty = base + Duration::from_secs(10);
    for (f, c) in [("lib/a.ex", "defmodule A do\nend\n"), ("lib/c.ex", "c\n")] {
        write(p, f, c);
        set_mtime(&p.join(f), dirty);
    }
    // Modified, same size, with the modification time it was staged with, in the same
    // second as the index timestamp (racy: only the content tells).
    let racy = base + Duration::from_secs(20);
    write(p, "mix.exs", "defmodule Mix do\nend\n");
    set_mtime(&p.join("mix.exs"), racy);
    git(p, &["add", "mix.exs"]);
    write(p, "mix.exs", "defmodule Mox do\nend\n");
    set_mtime(&p.join("mix.exs"), racy);
    set_mtime(&p.join(".git/index"), racy);
    // Plain changes.
    write(p, "lib/b.ex", "defmodule B do\n  # edited\nend\n");
    write(p, "new.ex", "new\n");
    write(p, "_build/x.beam", "b\n");
    d
}

#[test]
fn git_status_itself_writes_the_index_and_the_snapshot_sees_it() {
    if !git_available() {
        return;
    }
    let d = racy_repo("sensitivity");
    let before = snapshot(d.path());
    // Plain `git status` (no --no-optional-locks) refreshes the index.
    git(d.path(), &["status", "--porcelain"]);
    let after = snapshot(d.path());
    assert_ne!(
        before.get(Path::new(".git/index")),
        after.get(Path::new(".git/index")),
        "git status was expected to rewrite the index"
    );
}

#[test]
fn nothing_ide_git_does_writes() {
    if !git_available() {
        return;
    }
    let d = racy_repo("nowrite");
    let p = d.path();
    let before = snapshot(p);

    // Record every file system event in the repository while ide-git runs (catches files
    // created and removed again, such as lock files).
    let (etx, erx) = channel::<notify::Event>();
    let mut w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        if let Ok(e) = e {
            let _ = etx.send(e);
        }
    })
    .unwrap();
    w.watch(p, notify::RecursiveMode::Recursive).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    while erx.try_recv().is_ok() {}

    let repo = open(p);
    // P-02: untracked files from ide-fs's tree (its walk only reads, too).
    let tree = std::sync::Arc::new(ide_fs::walk(p, &ide_fs::WalkOptions::default()).unwrap());
    for untracked in [
        ide_git::Untracked::Collapsed,
        ide_git::Untracked::Files,
        ide_git::Untracked::None,
    ] {
        let mut eng = StatusEngine::new(
            &repo,
            StatusOptions {
                untracked,
                submodules: ide_git::Submodules::Full,
                ..Default::default()
            },
        );
        let st = eng.refresh(&Refresh::all()).unwrap();
        assert!(st.get(b"lib/b.ex").is_some());
        assert!(
            st.get(b"lib/a.ex").is_none(),
            "stat-dirty, same bytes: clean"
        );
        assert!(
            eng.last_stats().stat_updates > 0,
            "git would have written these"
        );
        eng.refresh(&Refresh {
            index: true,
            head: true,
            refs: true,
            ..Default::default()
        })
        .unwrap();
        eng.refresh(&Refresh {
            paths: vec!["lib/a.ex".into(), "mix.exs".into(), "lib".into()],
            ..Default::default()
        })
        .unwrap();
        eng.refresh(&Refresh::all()).unwrap();
        let mut eng = StatusEngine::new(
            &repo,
            StatusOptions {
                untracked,
                submodules: ide_git::Submodules::Full,
                ..Default::default()
            },
        );
        let st = eng.refresh_with_tree(&Refresh::all(), &tree).unwrap();
        assert!(st.get(b"lib/b.ex").is_some());
        assert_eq!(
            eng.last_stats().untracked_from_tree,
            untracked != ide_git::Untracked::None,
            "{untracked:?}: the tree path ran"
        );
        eng.refresh_with_tree(
            &Refresh {
                worktree: true,
                ..Default::default()
            },
            &tree,
        )
        .unwrap();
    }
    for side in [BaseSide::Index, BaseSide::Head] {
        for f in ["lib/a.ex", "lib/b.ex", "mix.exs", "new.ex", "_build/x.beam"] {
            let abs = p.join(f);
            let base = repo.read_base(&abs, side).unwrap();
            if let ide_git::BaseRead::Text(b) = base {
                let mut text = ide_doc::Rope::from_str(&std::fs::read_to_string(&abs).unwrap());
                let mut m = LineMarkers::new(b.lines.clone(), &text);
                let old = text.len();
                text.insert(0, "x");
                m.update(&text, ByteChange::from_edits(old, [(0, 0, 1)]));
                let _ = m.hunks();
            }
            for new in [NewSide::Worktree, NewSide::Index] {
                diff_file(&repo, &abs, side, new, Default::default()).unwrap();
            }
        }
    }
    // The service: watcher on .git, refreshes on worktree changes and on request.
    let (tx, rx) = channel();
    let svc = GitService::start(repo.clone(), ServiceConfig::default(), move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    let first = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    assert!(matches!(first, GitUpdate::Status(_)), "{first:?}");
    svc.paths_changed(vec![p.join("lib/a.ex"), p.join("lib")]);
    let _ = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    svc.refresh();
    let _ = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    drop(svc);
    // The service with the project tree (P-02).
    let (tx, rx) = channel();
    let svc = GitService::start_with_tree(
        repo.clone(),
        ServiceConfig::default(),
        tree.clone(),
        move |u| {
            let _ = tx.send(u);
        },
    )
    .unwrap();
    let first = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    assert!(matches!(first, GitUpdate::Status(_)), "{first:?}");
    svc.tree_changed(tree.clone());
    svc.worktree_rescan();
    let _ = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    svc.tree_changed(tree.clone());
    svc.paths_changed(vec![p.join(".gitignore")]);
    let _ = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    drop(svc);
    // C-09b's read commands run `git` (blame, log, branches, show) and write nothing either,
    // in both trust modes (the untrusted one reads the config first).
    let scratch = TempDir::new("nowrite-cli");
    for trusted in [false, true] {
        let cli = read_cli(&repo, trusted, scratch.path());
        let cancel = ide_git::Cancel::new();
        ide_git::blame::blame(&cli, b"lib/b.ex".into(), None, &cancel).unwrap();
        ide_git::blame::blame(&cli, b"lib/b.ex".into(), Some(b"x\n"), &cancel).unwrap();
        let log = ide_git::refs::log(&cli, None, 10, &cancel).unwrap();
        ide_git::refs::log(&cli, Some(b"lib/b.ex".into()), 10, &cancel).unwrap();
        ide_git::refs::show(&cli, &log[0].id, &cancel).unwrap();
        ide_git::refs::branches(&cli, &cancel).unwrap();
        ide_git::refs::remotes(&cli, &cancel).unwrap();
        ide_git::refs::check_branch_name(&cli, "feature/x", &cancel).unwrap();
        let _ = cli.hooks_present(&cancel);
    }
    std::thread::sleep(Duration::from_millis(300));

    let events: Vec<notify::Event> = erx.try_iter().collect();
    let writes: Vec<_> = events
        .iter()
        .filter(|e| !matches!(e.kind, notify::EventKind::Access(_)))
        .collect();
    assert!(
        writes.is_empty(),
        "file system changes during the run: {writes:#?}"
    );
    let after = snapshot(p);
    assert_eq!(before, after, "repository or worktree changed");
    // The recorder works: a real write is seen.
    write(&p.join(".git"), "probe.lock", "x");
    let seen = erx.recv_timeout(Duration::from_secs(30));
    assert!(seen.is_ok(), "the event recorder saw nothing");
}
