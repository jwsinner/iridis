//! Repository discovery from a project root: ordinary checkouts, a project in a
//! subdirectory, linked worktrees, submodules, a `.git` file pointing at a separate git
//! directory, bare repositories and no repository at all. Plus base texts for markers.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use common::*;
use ide_git::{BaseRead, BaseSide, Discovery, OpenOptions, Repo, RepoKind};

fn discover(p: &std::path::Path) -> Discovery {
    Repo::discover(
        p,
        &OpenOptions {
            ceiling_dirs: vec![std::env::temp_dir()],
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn kinds_of_repositories() {
    if !git_available() {
        return;
    }
    // None.
    let none = TempDir::new("norepo");
    assert!(matches!(discover(none.path()), Discovery::NoRepository));

    // Ordinary, and a project root in a subdirectory.
    let d = repo_with("main", &[("apps/web/mix.exs", "x\n"), ("README.md", "r\n")]);
    let r = open(d.path());
    assert_eq!(r.info().kind, RepoKind::Main);
    assert!(!r.info().gitdir_file);
    assert_eq!(r.info().project_prefix, "");
    let sub = open(&d.path().join("apps/web"));
    assert_eq!(sub.info().workdir, d.path());
    assert_eq!(sub.info().project_prefix, "apps/web/");
    assert_eq!(
        sub.rel_path(&d.path().join("apps/web/mix.exs")).unwrap(),
        "apps/web/mix.exs"
    );

    // Linked worktree: private git dir, shared common dir.
    let wt = TempDir::new("linked");
    let w = wt.path().join("w");
    git(d.path(), &["worktree", "add", "-q", w.to_str().unwrap()]);
    let l = open(&w);
    assert_eq!(l.info().kind, RepoKind::LinkedWorktree);
    assert!(l.info().gitdir_file);
    assert_eq!(
        l.info().common_dir.canonicalize().unwrap(),
        d.path().join(".git")
    );
    assert_ne!(l.info().git_dir, l.info().common_dir);
    assert!(status(&l).is_empty());

    // Submodule.
    let src = repo_with("subsrc", &[("s.ex", "s\n")]);
    git(
        d.path(),
        &[
            "submodule",
            "add",
            "-q",
            src.path().to_str().unwrap(),
            "deps_sub",
        ],
    );
    let s = open(&d.path().join("deps_sub"));
    assert_eq!(s.info().kind, RepoKind::Submodule);
    assert!(s.info().gitdir_file);
    assert!(status(&s).is_empty());

    // A `.git` file pointing at a separate git directory.
    let sep = TempDir::new("sep");
    let (work, store) = (sep.path().join("work"), sep.path().join("store.git"));
    std::fs::create_dir_all(&work).unwrap();
    git(
        &work,
        &["init", "-q", "--separate-git-dir", store.to_str().unwrap()],
    );
    write(&work, "a.ex", "a\n");
    let r = open(&work);
    assert_eq!(r.info().kind, RepoKind::Main);
    assert!(r.info().gitdir_file);
    assert_eq!(r.info().git_dir.canonicalize().unwrap(), store);
    assert_eq!(our_status(&status(&r)), git_status(&work, &[]));

    // Bare.
    let bare = TempDir::new("bare");
    git(bare.path(), &["init", "-q", "--bare", "r.git"]);
    assert!(matches!(
        discover(&bare.path().join("r.git")),
        Discovery::Bare { .. }
    ));
}

#[test]
fn base_texts() {
    if !git_available() {
        return;
    }
    let d = repo_with(
        "base",
        &[
            ("lf.ex", "one\ntwo\n"),
            ("bin.dat", "a\0b"),
            ("bom.ex", "\u{feff}x\n"),
            (".gitattributes", "*.crlf text eol=crlf\n"),
            ("w.crlf", "a\nb\n"),
        ],
    );
    let p = d.path();
    write(p, "lf.ex", "one\nstaged\n");
    git(p, &["add", "lf.ex"]);
    let r = open(p);
    let text = |side, f: &str| match r.read_base(&p.join(f), side).unwrap() {
        BaseRead::Text(b) => b.lines.bytes().to_vec(),
        other => panic!("{f}: {other:?}"),
    };
    assert_eq!(text(BaseSide::Head, "lf.ex"), b"one\ntwo\n");
    assert_eq!(text(BaseSide::Index, "lf.ex"), b"one\nstaged\n");
    assert_eq!(
        text(BaseSide::Head, "bom.ex"),
        b"x\n",
        "BOM stripped like ide-doc"
    );
    // `eol=crlf`: the base is what a checkout writes.
    assert_eq!(text(BaseSide::Index, "w.crlf"), b"a\r\nb\r\n");
    assert!(matches!(
        r.read_base(&p.join("bin.dat"), BaseSide::Head).unwrap(),
        BaseRead::Binary
    ));
    write(p, "untracked.ex", "u\n");
    assert!(matches!(
        r.read_base(&p.join("untracked.ex"), BaseSide::Index)
            .unwrap(),
        BaseRead::Missing
    ));
}

#[test]
fn filter_drivers_do_not_run() {
    if !git_available() {
        return;
    }
    let d = repo_with("filters", &[("a.secret", "plain\n")]);
    let p = d.path();
    write(p, ".gitattributes", "*.secret filter=marker\n");
    let marker = p.join("driver-ran");
    let cmd = format!("touch '{}'; cat", marker.display());
    git(p, &["config", "filter.marker.smudge", &cmd]);
    git(p, &["config", "filter.marker.clean", &cmd]);
    let r = open(p);
    // Stat-dirty file: status must hash it, which would run the clean filter.
    write(p, "a.secret", "plain\n");
    let _ = status(&r);
    let _ = r.read_base(&p.join("a.secret"), BaseSide::Index).unwrap();
    assert!(!marker.exists(), "a filter driver was started");
    // The test is sensitive: with drivers allowed, reading the base runs the smudge filter.
    let allowed = match Repo::discover(
        p,
        &OpenOptions {
            filter_drivers: true,
            ..Default::default()
        },
    )
    .unwrap()
    {
        Discovery::Found(r) => r,
        other => panic!("{other:?}"),
    };
    let _ = allowed
        .read_base(&p.join("a.secret"), BaseSide::Index)
        .unwrap();
    assert!(marker.exists(), "the driver should run when allowed");
}

/// JB-25: a linked worktree kept in a hidden folder of the main checkout
/// (`.worktrees/b`), opened at a subdirectory, is its own worktree, not the main one; and
/// a submodule whose checked-out commit moved shows as modified in the parent, as git says.
#[test]
fn hidden_worktrees_and_edited_submodules() {
    if !git_available() {
        return;
    }
    let d = repo_with(
        "hl-wt",
        &[("apps/web/mix.exs", "x\n"), ("README.md", "r\n")],
    );
    let w = d.path().join(".worktrees").join("b");
    git(
        d.path(),
        &["worktree", "add", "-q", "-b", "b", w.to_str().unwrap()],
    );
    let l = open(&w.join("apps").join("web"));
    assert_eq!(l.info().kind, RepoKind::LinkedWorktree);
    assert_eq!(
        l.info().workdir.canonicalize().unwrap(),
        w.canonicalize().unwrap()
    );
    assert_eq!(l.info().project_prefix, "apps/web/");
    write(&w, "apps/web/mix.exs", "changed\n");
    assert_eq!(our_status(&status(&l)), git_status(&w, &[]));
    assert_eq!(our_status(&status(&l)).len(), 1);
    // The main checkout is not confused by the worktree inside it. Unignored, the folder
    // holding only the worktree is listed as git lists it, `.worktrees/` (ADR 1162; on
    // main the walk stopped at the worktree itself, `.worktrees/b`); the usual setup
    // ignores the folder, as here.
    let m = open(d.path());
    assert_eq!(m.info().kind, RepoKind::Main);
    let untracked: Vec<_> = our_status(&status(&m)).into_iter().map(|e| e.1).collect();
    assert_eq!(untracked, [".worktrees"]);
    assert_eq!(our_status(&status(&m)), git_status(d.path(), &[]));
    std::fs::write(d.path().join(".git/info/exclude"), ".worktrees/\n").unwrap();
    let m = open(d.path());
    assert_eq!(our_status(&status(&m)), git_status(d.path(), &[]));
    assert!(our_status(&status(&m)).is_empty());

    let src = repo_with("hl-subsrc", &[("s.ex", "s\n")]);
    git(
        d.path(),
        &[
            "submodule",
            "add",
            "-q",
            src.path().to_str().unwrap(),
            "deps_sub",
        ],
    );
    git(d.path(), &["commit", "-qm", "Add the submodule"]);
    // Files edited inside it: not shown by design (ADR 0223, `diff.ignoreSubmodules=dirty`:
    // no status run inside every submodule), as git with that setting.
    let sub = d.path().join("deps_sub");
    write(&sub, "s.ex", "edited\n");
    let dirty = ["--ignore-submodules=dirty"];
    assert_eq!(our_status(&status(&m)), git_status(d.path(), &dirty));
    // Its checked-out commit moved (the pointer change): shown, as git shows it.
    git(&sub, &["commit", "-qam", "Edit inside"]);
    let st = our_status(&status(&m));
    assert_eq!(st, git_status(d.path(), &dirty));
    assert_eq!(st, git_status(d.path(), &[]));
    assert!(st.iter().any(|(_, path, _)| path == "deps_sub"), "{st:?}");
}
