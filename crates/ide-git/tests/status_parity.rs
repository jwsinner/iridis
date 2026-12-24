//! Status parity with `git status --porcelain=v2` as a black box (C-09 acceptance: dirty
//! files exactly as git reports them, `.gitignore` honoured as git does). Skips when git is
//! not installed.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use common::*;
use ide_git::{Head, Refresh, StatusEngine, StatusOptions};

fn assert_parity(dir: &std::path::Path, what: &str) {
    let repo = open(dir);
    let ours = our_status(&status(&repo));
    let theirs = git_status(dir, &["--ignore-submodules=dirty"]);
    assert_eq!(ours, theirs, "{what}");
}

#[test]
fn worktree_and_index_changes() {
    if !git_available() {
        return;
    }
    let d = repo_with(
        "parity",
        &[
            ("a.ex", "a\n"),
            ("b.ex", "b\n"),
            ("c.ex", "c\n"),
            ("lib/d.ex", "d\n"),
            ("lib/e.ex", "e\n"),
            (
                "mv/old_name.ex",
                "some content that is long enough to be a rename\nline 2\nline 3\n",
            ),
            ("both.ex", "1\n"),
            ("[glob]?.ex", "g\n"),
            ("sp ace.ex", "s\n"),
            ("ünï.ex", "u\n"),
        ],
    );
    let p = d.path();
    write(p, "a.ex", "a changed\n");
    std::fs::remove_file(p.join("b.ex")).unwrap();
    write(p, "new.ex", "n\n");
    write(p, "newdir/sub/x.ex", "x\n");
    write(p, "lib/new_in_tracked_dir.ex", "y\n");
    write(p, "staged_new.ex", "s\n");
    git(p, &["add", "staged_new.ex"]);
    write(p, "lib/d.ex", "d staged\n");
    git(p, &["add", "lib/d.ex"]);
    git(p, &["rm", "-q", "lib/e.ex"]);
    git(p, &["mv", "mv/old_name.ex", "mv/new_name.ex"]);
    write(p, "both.ex", "2\n");
    git(p, &["add", "both.ex"]);
    write(p, "both.ex", "3\n");
    write(p, "[glob]?.ex", "g2\n");
    write(p, "sp ace.ex", "s2\n");
    write(p, "ünï.ex", "u2\n");
    write(p, "ita.ex", "intent\n");
    git(p, &["add", "-N", "ita.ex"]);
    // Same content, new stat data: clean for git and for us.
    write(p, "c.ex", "c\n");
    assert_parity(p, "mixed changes");
    let st = status(&open(p));
    assert!(matches!(&st.head, Head::Branch { name, .. } if name == "main"));
    assert_eq!(
        st.get(b"mv/new_name.ex")
            .and_then(|e| e.orig_path)
            .map(|p| p.to_vec()),
        Some(b"mv/old_name.ex".to_vec())
    );
}

#[test]
fn ignore_rules() {
    if !git_available() {
        return;
    }
    let d = repo_with(
        "ignore",
        &[
            (
                ".gitignore",
                "/_build\n/deps\n*.beam\n!keep.beam\nlogs/\n**/node_modules\n/doc/*\n!/doc/keep\n",
            ),
            ("lib/a.ex", "a\n"),
            ("sub/.gitignore", "local_only\n/anchored\n"),
            ("sub/x.ex", "x\n"),
        ],
    );
    let p = d.path();
    for f in [
        "_build/dev/a.beam",
        "deps/phoenix/mix.exs",
        "lib/a.beam",
        "lib/keep.beam",
        "logs/today.log",
        "sub/logs/x",
        "assets/node_modules/x/index.js",
        "doc/gen.html",
        "doc/keep",
        "sub/local_only",
        "sub/deeper/local_only",
        "sub/anchored",
        "sub/deeper/anchored",
        "excluded_by_info.txt",
        "only_ignored/a.beam",
    ] {
        write(p, f, "z\n");
    }
    write(&p.join(".git/info"), "exclude", "excluded_by_info.txt\n");
    // A tracked file inside an ignored directory stays tracked.
    write(p, "logs/tracked.log", "t\n");
    git(p, &["add", "-f", "logs/tracked.log"]);
    git(p, &["commit", "-q", "-m", "tracked"]);
    write(p, "logs/tracked.log", "t2\n");
    assert_parity(p, "ignore rules");
    // `-uall` lists every file.
    let repo = open(p);
    let ours = our_status(&status_with(
        &repo,
        StatusOptions {
            untracked: ide_git::Untracked::Files,
            ..Default::default()
        },
    ));
    assert_eq!(ours, git_status(p, &["-uall"]), "-uall");
}

#[test]
fn conflicts_detached_and_unborn() {
    if !git_available() {
        return;
    }
    let d = repo_with(
        "conflict",
        &[("f.ex", "base\n"), ("g.ex", "base\n"), ("h.ex", "h\n")],
    );
    let p = d.path();
    git(p, &["checkout", "-q", "-b", "other"]);
    write(p, "f.ex", "theirs\n");
    std::fs::remove_file(p.join("g.ex")).unwrap();
    write(p, "added.ex", "theirs\n");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "other"]);
    git(p, &["checkout", "-q", "main"]);
    write(p, "f.ex", "ours\n");
    write(p, "g.ex", "ours\n");
    write(p, "added.ex", "ours\n");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "ours"]);
    let out = git_raw(p, &["merge", "other"]);
    assert!(!out.status.success(), "merge should conflict");
    assert_parity(p, "merge conflicts");
    let st = status(&open(p));
    assert_eq!(st.operation, Some(ide_git::Operation::Merge));
    assert_eq!(st.counts().conflicted, 3);
    git(p, &["merge", "--abort"]);

    let head = git(p, &["rev-parse", "HEAD"]);
    git(p, &["checkout", "-q", "--detach"]);
    let st = status(&open(p));
    assert_eq!(
        st.head.commit().map(|c| c.to_string()),
        Some(head.trim().to_owned())
    );
    assert!(matches!(st.head, Head::Detached { .. }));

    let u = TempDir::new("unborn");
    git(u.path(), &["init", "-q"]);
    write(u.path(), "a.ex", "a\n");
    write(u.path(), "b.ex", "b\n");
    git(u.path(), &["add", "a.ex"]);
    assert_parity(u.path(), "unborn branch");
    assert!(matches!(status(&open(u.path())).head, Head::Unborn { ref name } if name == "main"));
}

#[cfg(unix)]
#[test]
fn modes_symlinks_and_submodules() {
    use std::os::unix::fs::PermissionsExt;
    if !git_available() {
        return;
    }
    let sub = repo_with("subsrc", &[("s.ex", "s\n")]);
    let d = repo_with("modes", &[("run.sh", "#!/bin/sh\n"), ("link_me.ex", "l\n")]);
    let p = d.path();
    git(
        p,
        &[
            "submodule",
            "add",
            "-q",
            sub.path().to_str().unwrap(),
            "vendor/sub",
        ],
    );
    git(p, &["commit", "-q", "-m", "sub"]);
    std::fs::set_permissions(p.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_file(p.join("link_me.ex")).unwrap();
    std::os::unix::fs::symlink("run.sh", p.join("link_me.ex")).unwrap();
    // Dirty submodule contents: hidden with --ignore-submodules=dirty (our default).
    write(&p.join("vendor/sub"), "s.ex", "dirty\n");
    assert_parity(p, "exec bit, type change, dirty submodule");
    // A new commit in the submodule is reported.
    git(&p.join("vendor/sub"), &["commit", "-q", "-am", "x"]);
    assert_parity(p, "submodule at another commit");
}

#[test]
fn partial_refreshes_match_full() {
    if !git_available() {
        return;
    }
    // An engine that only does partial refreshes after the first one agrees with git.
    let d2 = repo_with(
        "partial2",
        &[
            ("lib/a.ex", "a\n"),
            ("lib/b.ex", "b\n"),
            ("test/t.exs", "t\n"),
        ],
    );
    let p = d2.path();
    let repo = open(p);
    let mut eng = StatusEngine::new(&repo, StatusOptions::default());
    let mut latest = eng.refresh(&Refresh::all()).unwrap();
    let steps: Vec<(&str, Vec<&str>)> = vec![
        ("write lib/a.ex", vec!["lib/a.ex"]),
        (
            "write newdir/x/y.ex",
            vec!["newdir", "newdir/x", "newdir/x/y.ex"],
        ),
        ("write newdir/x/z.ex", vec!["newdir/x/z.ex"]),
        ("write lib/new.ex", vec!["lib/new.ex"]),
        ("rm lib/b.ex", vec!["lib/b.ex"]),
        ("revert lib/a.ex", vec!["lib/a.ex"]),
        ("rm newdir/x/y.ex", vec!["newdir/x/y.ex"]),
        ("rmdir newdir", vec!["newdir"]),
        ("rmdir test", vec!["test"]),
        ("write test/again.exs", vec!["test", "test/again.exs"]),
    ];
    for (what, paths) in steps {
        let (op, f) = what.split_once(' ').unwrap();
        match op {
            "write" => write(p, f, "w\n"),
            "revert" => write(p, f, "a\n"),
            "rm" => std::fs::remove_file(p.join(f)).unwrap(),
            "rmdir" => std::fs::remove_dir_all(p.join(f)).unwrap(),
            _ => unreachable!(),
        }
        let abs: Vec<std::path::PathBuf> = paths.iter().map(|s| p.join(s)).collect();
        let r = Refresh {
            paths: ide_git::status::scope_paths(Some(&latest), &repo, &abs),
            ..Default::default()
        };
        latest = eng.refresh(&r).unwrap();
        assert_eq!(our_status(&latest), git_status(p, &[]), "after {what}");
    }
}

#[test]
fn ahead_behind() {
    if !git_available() {
        return;
    }
    let up = repo_with("upstream", &[("a.ex", "a\n")]);
    let d = TempDir::new("clone");
    git(d.path(), &["clone", "-q", up.path().to_str().unwrap(), "c"]);
    let p = d.path().join("c");
    for i in 0..3 {
        write(&p, "a.ex", &format!("local {i}\n"));
        git(&p, &["commit", "-q", "-am", "local"]);
    }
    for i in 0..2 {
        write(up.path(), "b.ex", &format!("remote {i}\n"));
        git(up.path(), &["add", "-A"]);
        git(up.path(), &["commit", "-q", "-m", "remote"]);
    }
    git(&p, &["fetch", "-q"]);
    let st = status(&open(&p));
    let u = st.upstream.expect("upstream");
    assert_eq!(u.name, "origin/main");
    assert_eq!(u.ahead_behind, Some((3, 2)));
    let v = git(
        &p,
        &["rev-list", "--left-right", "--count", "main...origin/main"],
    );
    assert_eq!(v.trim(), "3\t2");
}

/// Hardening O (ADR 1162): an untracked folder that holds a nested repository or a linked
/// worktree is listed as git lists it. git collapses an untracked folder to `dir/` whatever
/// is inside; on main the walk stopped at the nested repository (`.worktrees/b`). Each
/// shape is compared with `git status --porcelain` in both untracked modes, with untracked
/// files from gix's walk and from the project tree.
#[test]
fn folders_holding_only_nested_repositories_collapse_as_git_does() {
    if !git_available() {
        return;
    }
    let d = repo_with(
        "nested",
        &[
            ("README.md", "r\n"),
            ("lib/app.ex", "a\n"),
            ("vendor/keep.txt", "k\n"),
        ],
    );
    let p = d.path();
    let nested = |rel: &str| {
        let dir = p.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        write(&dir, "inner.txt", "i\n");
    };
    // A linked worktree in a hidden folder (the usual `.worktrees/<branch>` setup).
    let w = p.join(".worktrees").join("b");
    git(
        p,
        &["worktree", "add", "-q", "-b", "b", w.to_str().unwrap()],
    );
    // A plain nested repository two folders down, one beside a file, one in a tracked
    // folder (that folder is not collapsed: only the repository is listed).
    nested("outer/deeper/inner");
    nested("mixed/repo");
    write(p, "mixed/notes.txt", "n\n");
    nested("vendor/lib_repo");
    // Two nested repositories side by side.
    nested("pair/one");
    nested("pair/two");
    let repo = open(p);
    for (mode, flag) in [
        (ide_git::Untracked::Collapsed, "-unormal"),
        (ide_git::Untracked::Files, "-uall"),
    ] {
        let options = StatusOptions {
            untracked: mode,
            ..StatusOptions::default()
        };
        let ours = our_status(&status_with(&repo, options));
        let theirs = git_status(p, &["--ignore-submodules=dirty", flag]);
        assert_eq!(ours, theirs, "{flag}");
    }
    let untracked: Vec<String> = our_status(&status(&repo))
        .into_iter()
        .map(|e| e.1)
        .collect();
    assert!(untracked.iter().any(|p| p == ".worktrees"), "{untracked:?}");

    // Watcher-driven partial refreshes: a nested repository appears, gains a file, and
    // goes; another folder's repository goes and leaves a file.
    let mut eng = StatusEngine::new(&repo, StatusOptions::default());
    let mut latest = eng.refresh(&Refresh::all()).unwrap();
    let steps: [(&str, &[&str]); 4] = [
        ("init late/sub/repo", &["late", "late/sub", "late/sub/repo"]),
        ("write late/sub/repo/more.txt", &["late/sub/repo/more.txt"]),
        ("rmdir pair/two", &["pair/two"]),
        ("rmdir late", &["late"]),
    ];
    for (what, paths) in steps {
        let (op, f) = what.split_once(' ').unwrap();
        match op {
            "init" => nested(f),
            "write" => write(p, f, "w\n"),
            "rmdir" => std::fs::remove_dir_all(p.join(f)).unwrap(),
            _ => unreachable!(),
        }
        let abs: Vec<std::path::PathBuf> = paths.iter().map(|s| p.join(s)).collect();
        let r = Refresh {
            paths: ide_git::status::scope_paths(Some(&latest), &repo, &abs),
            ..Default::default()
        };
        latest = eng.refresh(&r).unwrap();
        assert_eq!(
            our_status(&latest),
            git_status(p, &["--ignore-submodules=dirty"]),
            "after {what}"
        );
    }
}
