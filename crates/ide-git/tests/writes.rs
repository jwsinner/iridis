//! C-09b: stage, unstage, discard, commit, amend, blame, branches and the untrusted-folder
//! overrides, against temporary repositories made with the installed `git`.
//!
//! Isolation: every repository has its own test identity in its config
//! (`Iridis Test <test@example.invalid>`); every git process (the helpers' and ide-git's)
//! runs with `GIT_CONFIG_GLOBAL` pointing at an empty file of the test's own,
//! `GIT_CONFIG_NOSYSTEM=1` and an empty `GNUPGHOME`, so the user's config, keys and
//! signing never take part. Remotes are local bare repositories; nothing uses a network.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::{TempDir, git_available};
use ide_git::blame::blame;
use ide_git::commit::commit;
use ide_git::write::{self, LineSelection};
use ide_git::{
    BaseRead, BaseSide, Cancel, CommitRequest, Discovery, ErrorKind, Git, GitCli, LineMarkers,
    NewSide, OpenOptions, Refresh, Repo, RunOptions, StatusEngine, StatusOptions, diff_file,
};

/// A sandbox: a scratch folder with the isolated global config, an empty GNUPGHOME and the
/// empty hooks folder, and repositories inside it.
struct Sandbox {
    dir: TempDir,
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        let dir = TempDir::new(tag);
        std::fs::write(dir.path().join("global.gitconfig"), "").unwrap();
        let gnupg = dir.path().join("gnupg");
        std::fs::create_dir_all(&gnupg).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&gnupg, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Sandbox { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![
            (
                "GIT_CONFIG_GLOBAL".into(),
                self.path().join("global.gitconfig").into_os_string(),
            ),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            (
                "GNUPGHOME".into(),
                self.path().join("gnupg").into_os_string(),
            ),
        ]
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = self.git_raw(dir, args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn git_raw(&self, dir: &Path, args: &[&str]) -> std::process::Output {
        let mut c = Command::new("git");
        c.args(args).current_dir(dir);
        for (k, v) in self.env() {
            c.env(k, v);
        }
        c.env_remove("GIT_DIR").env_remove("GIT_WORK_TREE");
        c.output().unwrap()
    }

    /// A repository `name` with the test identity and `files` committed.
    fn repo(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let p = self.path().join(name);
        std::fs::create_dir_all(&p).unwrap();
        self.git(&p, &["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "Iridis Test"),
            ("user.email", "test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            self.git(&p, &["config", k, v]);
        }
        for (f, c) in files {
            write_file(&p, f, c);
        }
        if !files.is_empty() {
            self.git(&p, &["add", "-A"]);
            self.git(&p, &["commit", "-q", "-m", "init"]);
        }
        p
    }

    fn cli(&self, repo: &Repo, trusted: bool) -> GitCli {
        let sup = ide_proc::Supervisor::new();
        let git = Git::open(&sup, None, &self.env()).unwrap();
        GitCli::new(
            git,
            sup,
            repo,
            RunOptions {
                trusted,
                no_hooks_dir: Some(self.path().join("no-hooks")),
                env: self.env(),
            },
        )
    }
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn open(p: &Path) -> Repo {
    match Repo::discover(p, &OpenOptions::default()).unwrap() {
        Discovery::Found(r) => r,
        other => panic!("{other:?}"),
    }
}

fn status(repo: &Repo) -> Vec<(String, String)> {
    let mut eng = StatusEngine::new(repo, StatusOptions::default());
    let st = eng.refresh(&Refresh::all()).unwrap();
    st.entries()
        .map(|e| {
            (
                String::from_utf8_lossy(e.path).into_owned(),
                String::from_utf8_lossy(&e.xy()).into_owned(),
            )
        })
        .collect()
}

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

#[cfg(unix)]
fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Acceptance: stage a hunk, commit, and see the status clear.
#[test]
fn stage_a_hunk_commit_and_the_status_clears() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-hunk");
    let p = sb.repo("r", &[("lib/a.ex", &lines(30))]);
    let changed = lines(30)
        .replace("line 3\n", "line three\n")
        .replace("line 25\n", "line twenty-five\n");
    write_file(&p, "lib/a.ex", &changed);
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let abs = p.join("lib/a.ex");
    let diff = diff_file(
        &repo,
        &abs,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    assert_eq!(diff.hunks().len(), 2);
    let cancel = Cancel::new();
    write::stage_selection(
        &cli,
        &repo,
        &abs,
        &diff,
        &LineSelection::hunks(&diff, &[0]),
        &cancel,
    )
    .unwrap();
    assert_eq!(status(&repo), [("lib/a.ex".into(), "MM".into())]);
    let staged = sb.git(&p, &["diff", "--cached"]);
    assert!(staged.contains("+line three") && !staged.contains("twenty-five"));
    let c = commit(&cli, &CommitRequest::new("Change line three"), &cancel).unwrap();
    assert_eq!(c.summary, "Change line three");
    assert_eq!(sb.git(&p, &["rev-parse", "HEAD"]).trim(), c.id);
    // What is left is the second hunk, unstaged.
    assert_eq!(status(&repo), [("lib/a.ex".into(), ".M".into())]);
    write::stage_paths(&cli, &["lib/a.ex".into()], &cancel).unwrap();
    commit(&cli, &CommitRequest::new("The rest"), &cancel).unwrap();
    assert!(status(&repo).is_empty(), "{:?}", status(&repo));
    assert_eq!(std::fs::read_to_string(&abs).unwrap(), changed);
}

#[test]
fn lines_stage_unstage_and_discard() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-lines");
    let p = sb.repo("r", &[("a.txt", "a\nb\nc\nd\n")]);
    write_file(&p, "a.txt", "a\nB\nc\nD\ne\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, true);
    let abs = p.join("a.txt");
    let cancel = Cancel::new();
    let diff = diff_file(
        &repo,
        &abs,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    // Stage only the added "e" (new line 5).
    let mut sel = LineSelection::new();
    sel.add_new(5);
    write::stage_selection(&cli, &repo, &abs, &diff, &sel, &cancel).unwrap();
    assert_eq!(sb.git(&p, &["show", ":a.txt"]), "a\nb\nc\nd\ne\n");
    // The same diff again is stale now: the index changed.
    let e = write::stage_selection(&cli, &repo, &abs, &diff, &sel, &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Stale);
    // Unstage it again from the staged diff.
    let staged = diff_file(
        &repo,
        &abs,
        BaseSide::Head,
        NewSide::Index,
        Default::default(),
    )
    .unwrap();
    write::unstage_selection(
        &cli,
        &repo,
        &abs,
        &staged,
        &LineSelection::all(&staged),
        &cancel,
    )
    .unwrap();
    assert_eq!(sb.git(&p, &["show", ":a.txt"]), "a\nb\nc\nd\n");
    // Discard the B change only; the file keeps D and e.
    let diff = diff_file(
        &repo,
        &abs,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    let mut sel = LineSelection::new();
    sel.add_old(2);
    sel.add_new(2);
    write::discard_selection(&repo, &abs, &diff, &sel).unwrap();
    assert_eq!(std::fs::read_to_string(&abs).unwrap(), "a\nb\nc\nD\ne\n");
    // A file changed since the diff refuses.
    write_file(&p, "a.txt", "zzz\n");
    let e = write::discard_selection(&repo, &abs, &diff, &sel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Stale);
}

#[test]
fn crlf_bom_and_new_files_stage_by_line() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-eol");
    let p = sb.repo("r", &[("w.txt", "\u{feff}one\r\ntwo\r\n")]);
    sb.git(&p, &["config", "core.autocrlf", "false"]);
    write_file(&p, "w.txt", "\u{feff}one\r\nTWO\r\nthree\r\n");
    write_file(&p, "new.txt", "x\ny\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    let abs = p.join("w.txt");
    let diff = diff_file(
        &repo,
        &abs,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    let mut sel = LineSelection::new();
    sel.add_new(3);
    write::stage_selection(&cli, &repo, &abs, &diff, &sel, &cancel).unwrap();
    let staged = sb.git(&p, &["show", ":w.txt"]);
    assert_eq!(staged, "\u{feff}one\r\ntwo\r\nthree\r\n");
    // A new file, partly.
    let abs = p.join("new.txt");
    let diff = diff_file(
        &repo,
        &abs,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    let mut sel = LineSelection::new();
    sel.add_new(1);
    write::stage_selection(&cli, &repo, &abs, &diff, &sel, &cancel).unwrap();
    assert_eq!(sb.git(&p, &["show", ":new.txt"]), "x\n");
    assert!(
        sb.git(&p, &["ls-files", "-s", "new.txt"])
            .starts_with("100644 ")
    );
    // Unstaging all of a new file's lines unstages the file.
    let staged = diff_file(
        &repo,
        &abs,
        BaseSide::Head,
        NewSide::Index,
        Default::default(),
    )
    .unwrap();
    write::unstage_selection(
        &cli,
        &repo,
        &abs,
        &staged,
        &LineSelection::all(&staged),
        &cancel,
    )
    .unwrap();
    assert!(sb.git(&p, &["ls-files", "new.txt"]).is_empty());
}

#[test]
fn whole_files_stage_unstage_and_discard() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-files");
    let p = sb.repo(
        "r",
        &[("keep.txt", "k\n"), ("gone.txt", "g\n"), ("mod.txt", "m\n")],
    );
    std::fs::remove_file(p.join("gone.txt")).unwrap();
    write_file(&p, "mod.txt", "M\n");
    write_file(&p, "dir/new file*.txt", "n\n");
    write_file(&p, "dir/other.txt", "o\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    let paths: Vec<_> = ["gone.txt", "mod.txt", "dir/new file*.txt"]
        .iter()
        .map(|s| (*s).into())
        .collect();
    write::stage_paths(&cli, &paths, &cancel).unwrap();
    let st = status(&repo);
    assert!(st.contains(&("gone.txt".into(), "D.".into())), "{st:?}");
    assert!(
        st.contains(&("dir/new file*.txt".into(), "A.".into())),
        "{st:?}"
    );
    // The literal pathspec did not pick up dir/other.txt.
    assert!(
        st.contains(&("dir/other.txt".into(), "??".into())),
        "{st:?}"
    );
    write::unstage_paths(&cli, &repo, &paths, &cancel).unwrap();
    let st = status(&repo);
    assert!(st.contains(&("mod.txt".into(), ".M".into())), "{st:?}");
    write::discard_paths(
        &cli,
        &["mod.txt".into(), "gone.txt".into()],
        &["dir/".into()],
        &cancel,
    )
    .unwrap();
    assert!(status(&repo).is_empty(), "{:?}", status(&repo));
    assert!(!p.join("dir").exists());
}

/// ADR 1173: Stage All passes the paths of the last status, and a file in it can be gone
/// by then (an untracked file made and removed again, as a refactoring undone does). The
/// other paths still stage, and a tracked file that is gone has its deletion staged. On
/// main, `git add` refused the whole command: "pathspec 'made.ex' did not match any files".
#[test]
fn paths_gone_since_the_status_still_stage_the_rest() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("hp-vanished");
    let p = sb.repo("r", &[("gone.txt", "g\n"), ("mod.txt", "m\n")]);
    write_file(&p, "lib/made.ex", "x\n");
    std::fs::remove_file(p.join("lib/made.ex")).unwrap();
    std::fs::remove_file(p.join("gone.txt")).unwrap();
    write_file(&p, "mod.txt", "M\n");
    write_file(&p, "new.txt", "n\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    let paths: Vec<_> = ["lib/made.ex", "gone.txt", "mod.txt", "new.txt"]
        .iter()
        .map(|s| (*s).into())
        .collect();
    write::stage_paths(&cli, &paths, &cancel).unwrap();
    let st = status(&repo);
    assert!(st.contains(&("gone.txt".into(), "D.".into())), "{st:?}");
    assert!(st.contains(&("mod.txt".into(), "M.".into())), "{st:?}");
    assert!(st.contains(&("new.txt".into(), "A.".into())), "{st:?}");
    assert_eq!(st.len(), 3, "{st:?}");
    // Only vanished paths: nothing to do, and no error.
    write::stage_paths(&cli, &["lib/made.ex".into()], &cancel).unwrap();
    assert_eq!(status(&repo).len(), 3);
}

/// A file in a folder made unreadable since the status (a container chowned it, a chmod) is
/// not gone: Stage must not stage its deletion, or the next commit deletes it from the repo.
/// `git add` stages nothing for it, as before batch P's split of vanished paths.
#[cfg(unix)]
#[test]
fn a_path_that_cannot_be_looked_at_is_not_staged_as_deleted() {
    use std::os::unix::fs::PermissionsExt as _;
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("lead-unreadable");
    let p = sb.repo("r", &[("d/f.txt", "f\n")]);
    write_file(&p, "d/f.txt", "changed\n");
    let d = p.join("d");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o000)).unwrap();
    let blocked = p.join("d/f.txt").symlink_metadata().is_err();
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let r = write::stage_paths(&cli, &["d/f.txt".into()], &Cancel::new());
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !blocked {
        return; // running as root: permissions don't apply
    }
    let _ = r;
    let st = status(&repo);
    assert!(
        !st.iter()
            .any(|(path, xy)| path == "d/f.txt" && xy.starts_with('D')),
        "a file still on disk was staged as deleted: {st:?}"
    );
}

/// VSC-19 (ADR 1093): discarding untracked work moves it to the trash, exactly what `git
/// clean -f -d` would have removed, and it can be restored. A scratch trash, never the
/// user's.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn discard_moves_untracked_work_to_the_trash() {
    use ide_fs::delete::{RestoreTo, Trash};
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("vsc19-trash");
    let p = sb.repo("r", &[(".gitignore", "*.log\n"), ("mod.txt", "m\n")]);
    write_file(&p, "mod.txt", "M\n");
    write_file(&p, "new \"q\".txt", "q\n");
    write_file(&p, "wip/a.ex", "a\n");
    write_file(&p, "wip/deep/b.ex", "b\n");
    write_file(&p, "mixed/c.ex", "c\n");
    write_file(&p, "mixed/keep.log", "ignored\n");
    // A nested repository: git clean -d leaves it alone, so the trash does too.
    write_file(&p, "nested/f.txt", "f\n");
    sb.git(&p.join("nested"), &["init", "-q"]);
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    let trash = Trash::at(sb.path().join("xdg-data/Trash"));
    let out = write::discard_paths_to_trash(
        &cli,
        &["mod.txt".into()],
        &[
            "new \"q\".txt".into(),
            "wip/".into(),
            "mixed/".into(),
            "nested/".into(),
        ],
        &trash,
        &cancel,
    )
    .unwrap();
    assert!(out.not_trashed.is_empty(), "{:?}", out.not_trashed);
    let mut went: Vec<PathBuf> = out
        .trashed
        .iter()
        .map(|i| i.original.strip_prefix(&p).unwrap().to_path_buf())
        .collect();
    went.sort();
    assert_eq!(
        went,
        [
            PathBuf::from("mixed/c.ex"),
            PathBuf::from("new \"q\".txt"),
            PathBuf::from("wip"),
        ]
    );
    assert_eq!(std::fs::read_to_string(p.join("mod.txt")).unwrap(), "m\n");
    assert!(!p.join("wip").exists());
    assert!(p.join("mixed/keep.log").exists(), "ignored files stay");
    assert!(p.join("nested/f.txt").exists(), "nested repositories stay");
    for item in &out.trashed {
        trash.restore(item, RestoreTo::Original).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(p.join("wip/deep/b.ex")).unwrap(),
        "b\n"
    );
    assert_eq!(
        std::fs::read_to_string(p.join("new \"q\".txt")).unwrap(),
        "q\n"
    );
}

#[test]
fn unstage_before_the_first_commit() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-unborn");
    let p = sb.repo("r", &[]);
    write_file(&p, "a.txt", "a\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, true);
    let cancel = Cancel::new();
    write::stage_paths(&cli, &["a.txt".into()], &cancel).unwrap();
    assert_eq!(status(&repo), [("a.txt".into(), "A.".into())]);
    write::unstage_paths(&cli, &repo, &["a.txt".into()], &cancel).unwrap();
    assert_eq!(status(&repo), [("a.txt".into(), "??".into())]);
}

/// Acceptance: amend works.
#[test]
fn amend_replaces_the_last_commit() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-amend");
    let p = sb.repo("r", &[("a.txt", "a\n")]);
    let parent = sb.git(&p, &["rev-parse", "HEAD"]);
    write_file(&p, "a.txt", "b\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, true);
    let cancel = Cancel::new();
    write::stage_paths(&cli, &["a.txt".into()], &cancel).unwrap();
    let first = commit(&cli, &CommitRequest::new("Frist"), &cancel).unwrap();
    assert_eq!(repo.head_message().as_deref(), Some("Frist\n"));
    let mut req = CommitRequest::new("First\n\nWith a body.");
    req.amend = true;
    let amended = commit(&cli, &req, &cancel).unwrap();
    assert_ne!(first.id, amended.id);
    assert_eq!(
        sb.git(&p, &["rev-parse", "HEAD^"]),
        parent,
        "amend kept the parent"
    );
    assert_eq!(
        sb.git(&p, &["log", "-1", "--format=%B"]),
        "First\n\nWith a body.\n\n"
    );
    assert_eq!(sb.git(&p, &["rev-list", "--count", "HEAD"]).trim(), "2");
    // Nothing staged: a clear error, no commit.
    let e = commit(&cli, &CommitRequest::new("Empty"), &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NothingToCommit, "{e}");
}

/// Acceptance: a commit in an untrusted folder runs no hooks (and the repository's
/// program-valued config runs nothing); trusted, the same hooks run.
#[cfg(unix)]
#[test]
fn untrusted_commits_run_no_hooks_and_no_repository_programs() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-hooks");
    let p = sb.repo(
        "r",
        &[("a.txt", "a\n"), (".gitattributes", "*.txt filter=evil\n")],
    );
    let marks = sb.path().join("marks");
    std::fs::create_dir_all(&marks).unwrap();
    let hooks = p.join(".git/hooks");
    for h in ["pre-commit", "commit-msg", "post-commit"] {
        script(&hooks.join(h), &format!("touch '{}/{h}'", marks.display()));
    }
    for (name, key) in [
        ("fsmonitor", "core.fsmonitor"),
        ("clean", "filter.evil.clean"),
        ("smudge", "filter.evil.smudge"),
        ("gpg", "gpg.program"),
    ] {
        let s = sb.path().join(format!("evil-{name}"));
        script(&s, &format!("touch '{}/{name}'; cat", marks.display()));
        sb.git(&p, &["config", key, s.to_str().unwrap()]);
    }
    sb.git(&p, &["config", "filter.evil.required", "true"]);
    write_file(&p, "a.txt", "b\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    write::stage_paths(&cli, &["a.txt".into()], &cancel).unwrap();
    let c = commit(&cli, &CommitRequest::new("Untrusted"), &cancel).unwrap();
    assert_eq!(c.skipped_hooks, ["commit-msg", "post-commit", "pre-commit"]);
    let ran: Vec<_> = std::fs::read_dir(&marks).unwrap().flatten().collect();
    assert!(ran.is_empty(), "ran: {ran:?}");
    // Signing a repository asked for: git's own gpg, which has no key here, not the
    // repository's program.
    sb.git(&p, &["config", "commit.gpgsign", "true"]);
    write_file(&p, "a.txt", "c\n");
    write::stage_paths(&cli, &["a.txt".into()], &cancel).unwrap();
    let e = commit(&cli, &CommitRequest::new("Signed?"), &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Signing, "{e}");
    assert!(!marks.join("gpg").exists());
    sb.git(&p, &["config", "--unset", "commit.gpgsign"]);
    // (The fsmonitor stand-in reads stdin, which would take the commit message.)
    sb.git(&p, &["config", "--unset", "core.fsmonitor"]);
    // Trusted: the hooks and the filter run.
    let trusted = sb.cli(&repo, true);
    commit(&trusted, &CommitRequest::new("Trusted"), &cancel).unwrap();
    for m in ["pre-commit", "commit-msg", "post-commit"] {
        assert!(marks.join(m).exists(), "{m} did not run when trusted");
    }
}

/// Signing that fails says so; signing that hangs is stopped by the timeout and by
/// cancel, never waits for ever.
#[cfg(unix)]
#[test]
fn signing_failures_and_hangs_are_reported() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-sign");
    let p = sb.repo("r", &[("a.txt", "a\n")]);
    let fail = sb.path().join("sign-fail");
    script(&fail, "echo 'gpg: signing failed: No pinentry' >&2; exit 2");
    let hang = sb.path().join("sign-hang");
    script(&hang, "sleep 30");
    sb.git(&p, &["config", "commit.gpgsign", "true"]);
    sb.git(&p, &["config", "user.signingkey", "TEST"]);
    let repo = open(&p);
    let cli = sb.cli(&repo, true);
    let cancel = Cancel::new();
    write_file(&p, "a.txt", "b\n");
    write::stage_paths(&cli, &["a.txt".into()], &cancel).unwrap();
    sb.git(&p, &["config", "gpg.program", fail.to_str().unwrap()]);
    let e = commit(&cli, &CommitRequest::new("x"), &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Signing, "{e}");
    assert!(e.message().contains("No pinentry"), "{e}");
    sb.git(&p, &["config", "gpg.program", hang.to_str().unwrap()]);
    let mut req = CommitRequest::new("x");
    req.timeout = Duration::from_secs(1);
    let t0 = Instant::now();
    let e = commit(&cli, &req, &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}");
    assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
    let cancel2 = Cancel::new();
    let c2 = cancel2.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        c2.cancel();
    });
    let t0 = Instant::now();
    let e = commit(&cli, &CommitRequest::new("x"), &cancel2).unwrap_err();
    t.join().unwrap();
    assert_eq!(e.kind(), ErrorKind::Cancelled, "{e}");
    assert!(t0.elapsed() < Duration::from_secs(10));
    assert_eq!(sb.git(&p, &["rev-list", "--count", "HEAD"]).trim(), "1");
}

/// Per-line facts from `git blame --line-porcelain` (every header repeated per line): an
/// independent reading of git's answer.
fn line_porcelain(sb: &Sandbox, p: &Path, file: &str, contents: Option<&str>) -> Vec<String> {
    let mut c = Command::new("git");
    c.current_dir(p)
        .args(["blame", "--line-porcelain", "--no-textconv"]);
    if contents.is_some() {
        c.args(["--contents", "-"]);
    }
    c.args(["--", file]);
    for (k, v) in sb.env() {
        c.env(k, v);
    }
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().unwrap();
        if let Some(t) = contents {
            stdin.write_all(t.as_bytes()).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let mut v = Vec::new();
    let mut cur = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix('\t') {
            let _ = rest;
            v.push(format!("{} {} {} {} {}", cur.0, cur.1, cur.2, cur.3, cur.4));
        } else if let Some(x) = l.strip_prefix("author ") {
            cur.2 = x.to_owned();
        } else if let Some(x) = l.strip_prefix("summary ") {
            cur.3 = x.to_owned();
        } else if let Some(x) = l.strip_prefix("filename ") {
            cur.4 = x.to_owned();
        } else if l.len() > 40 && l.as_bytes()[40] == b' ' {
            let f: Vec<&str> = l.split(' ').collect();
            cur.0 = f[0].to_owned();
            cur.1 = f[1].to_owned();
        }
    }
    v
}

/// Acceptance: blame matches `git blame --porcelain`, with a rename and uncommitted lines.
#[test]
fn blame_matches_git_with_renames_and_uncommitted_lines() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-blame");
    let p = sb.repo("r", &[("old/name.ex", &lines(40))]);
    let mut text = lines(40);
    for (i, who) in [(5, "Ada"), (17, "Grace"), (33, "Ada")] {
        text = text.replace(&format!("line {i}\n"), &format!("changed {i} by {who}\n"));
        write_file(&p, "old/name.ex", &text);
        sb.git(
            &p,
            &[
                "-c",
                &format!("user.name={who}"),
                "commit",
                "-qam",
                &format!("Change {i}"),
            ],
        );
    }
    std::fs::create_dir_all(p.join("lib")).unwrap();
    sb.git(&p, &["mv", "old/name.ex", "lib/new_name.ex"]);
    sb.git(&p, &["commit", "-qm", "Rename"]);
    let more = text.replace("line 20\n", "line 20\nan unsaved line\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    for contents in [None, Some(more.as_str())] {
        let b = blame(
            &cli,
            b"lib/new_name.ex".into(),
            contents.map(str::as_bytes),
            &cancel,
        )
        .unwrap();
        let want = line_porcelain(&sb, &p, "lib/new_name.ex", contents);
        let got: Vec<String> = b
            .lines
            .iter()
            .map(|l| {
                let c = &b.commits[l.commit as usize];
                format!(
                    "{} {} {} {} {}",
                    c.id, l.orig_line, c.author, c.summary, b.paths[l.path as usize]
                )
            })
            .collect();
        assert_eq!(got, want, "contents: {}", contents.is_some());
        // The rename is followed: old lines name the old path.
        assert!(b.paths.iter().any(|x| x == "old/name.ex"), "{:?}", b.paths);
        if contents.is_some() {
            assert!(b.commit_of(20).unwrap().is_uncommitted());
            assert_eq!(b.lines.len(), 41);
        }
    }
}

#[test]
fn branches_switch_create_log_show_and_a_local_push() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-branches");
    let remote = sb.path().join("remote.git");
    sb.git(
        sb.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    let p = sb.repo("r", &[("a.txt", "a\n")]);
    sb.git(&p, &["remote", "add", "origin", remote.to_str().unwrap()]);
    sb.git(&p, &["push", "-q", "-u", "origin", "main"]);
    write_file(&p, "a.txt", "b\n");
    sb.git(&p, &["commit", "-qam", "Ahead"]);
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    let bs = ide_git::refs::branches(&cli, &cancel).unwrap();
    let main = bs.iter().find(|b| b.name == "main").unwrap();
    assert!(main.current && main.ahead == 1 && main.behind == 0);
    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    assert!(bs.iter().any(|b| b.remote && b.name == "origin/main"));
    assert!(ide_git::refs::check_branch_name(&cli, "bad..name", &cancel).is_err());
    ide_git::refs::create_branch(&cli, "feature/x", true, &cancel).unwrap();
    assert_eq!(
        sb.git(&p, &["branch", "--show-current"]).trim(),
        "feature/x"
    );
    ide_git::refs::switch(&cli, "main", false, &cancel).unwrap();
    assert_eq!(sb.git(&p, &["branch", "--show-current"]).trim(), "main");
    // A dirty file the switch would overwrite: git refuses and says why.
    sb.git(&p, &["switch", "-q", "feature/x"]);
    write_file(&p, "a.txt", "feature\n");
    sb.git(&p, &["commit", "-qam", "On feature"]);
    write_file(&p, "a.txt", "dirty\n");
    let e = ide_git::refs::switch(&cli, "main", false, &cancel).unwrap_err();
    assert!(e.message().contains("a.txt"), "{e}");
    sb.git(&p, &["checkout", "-q", "--", "a.txt"]);
    sb.git(&p, &["switch", "-q", "main"]);
    let log = ide_git::refs::log(&cli, None, 10, &cancel).unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].subject, "Ahead");
    assert_eq!(log[0].author, "Iridis Test");
    let file_log = ide_git::refs::log(&cli, Some(b"a.txt".into()), 10, &cancel).unwrap();
    assert_eq!(file_log.len(), 2);
    let shown = ide_git::refs::show(&cli, &log[0].id, &cancel).unwrap();
    assert_eq!(shown.message, "Ahead");
    assert!(
        shown.patch.starts_with("diff --git a/a.txt b/a.txt"),
        "{}",
        shown.patch
    );
    assert!(shown.patch.contains("-a\n+b\n"));
    // Push, as the terminal would run it (pipe mode here), to the local bare remote.
    let remotes = ide_git::refs::remotes(&cli, &cancel).unwrap();
    assert_eq!(remotes, ["origin"]);
    let args = ide_git::refs::remote_args(ide_git::RemoteOp::Push, Some("main"), &remotes);
    let args: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsStr::new).collect();
    let spec = cli
        .terminal_spec(&args, &cancel)
        .unwrap()
        .stdin(ide_proc::StdioMode::Null);
    let sup = ide_proc::Supervisor::new();
    let mut proc = sup.spawn(&spec).unwrap();
    let exit = proc.wait_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(exit, Some(ide_proc::ExitInfo::Code(0)));
    let bs = ide_git::refs::branches(&cli, &cancel).unwrap();
    assert_eq!(bs.iter().find(|b| b.name == "main").unwrap().ahead, 0);
}

/// An external `git` command still refreshes the status (C-09 behaviour holds): the
/// service sees ide-git's own commands like any other.
#[test]
fn the_service_sees_commands_run_through_ide_git() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("c09b-svc");
    let p = sb.repo("r", &[("a.txt", "a\n")]);
    write_file(&p, "a.txt", "b\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, false);
    let (tx, rx) = std::sync::mpsc::channel();
    let svc = ide_git::GitService::start(repo.clone(), Default::default(), move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    let first = loop {
        if let ide_git::GitUpdate::Status(s) = rx.recv_timeout(Duration::from_secs(60)).unwrap() {
            break s;
        }
    };
    assert_eq!(first.counts().unstaged, 1);
    write::stage_paths(&cli, &["a.txt".into()], &Cancel::new()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(ide_git::GitUpdate::Status(s)) if s.counts().staged == 1 => break,
            Ok(_) => {}
            Err(e) => panic!("no refresh after staging: {e}"),
        }
    }
    drop(svc);
}

/// JB-18: a git killed with SIGKILL leaves `.git/index.lock`; every later write fails.
/// Iridis says so (`ErrorKind::IndexLocked`, the lock's path), and removes the lock only
/// when no git runs on the machine (checked by `ide_git::lock`'s unit tests with an
/// injected process list; here only when the machine really has no git running).
#[test]
fn a_stale_index_lock_is_reported_and_removable() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("jb18-lock");
    let p = sb.repo("r", &[("lib/a.ex", "a\n")]);
    write_file(&p, "lib/a.ex", "b\n");
    let lock = p.join(".git/index.lock");
    let f = std::fs::File::create(&lock).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    drop(f);
    let repo = open(&p);
    let cli = sb.cli(&repo, true);
    let cancel = Cancel::new();
    let e = write::stage_paths(&cli, &["lib/a.ex".into()], &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::IndexLocked, "{e}");
    assert!(e.message().contains("index.lock"), "{e}");
    let e = commit(&cli, &CommitRequest::new("x"), &cancel).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::IndexLocked, "{e}");
    let l = cli.index_lock().expect("the lock is seen");
    assert_eq!(l.path, lock);
    // Other tests run git in parallel: the removal may see one and keep the lock.
    match ide_git::remove_stale_index_lock(repo.info().git_dir.as_path()) {
        Ok(removed) => {
            assert_eq!(removed, Some(lock.clone()));
            write::stage_paths(&cli, &["lib/a.ex".into()], &cancel).unwrap();
            commit(&cli, &CommitRequest::new("after the lock"), &cancel).unwrap();
        }
        Err(e) => {
            assert_eq!(e.kind(), ErrorKind::IndexLocked);
            eprintln!("a git process ran meanwhile: the lock was kept ({e})");
            assert!(lock.exists());
        }
    }
}

/// JB-24: staging one hunk changes one line in the index, whatever git's end-of-line
/// settings: `core.autocrlf` false, true or input, × `.gitattributes` none, `* text=auto`
/// or `*.ex eol=crlf`, × a file with LF or CRLF endings. Plus the repositories that trip
/// IDEs most: CRLF blobs committed before `autocrlf` or `text=auto` was turned on (git
/// itself does not renormalise a file whose index blob has CRLF; neither may a hunk).
#[test]
fn one_hunk_stages_one_line_under_every_eol_setting() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("jb24-eol");
    let cancel = Cancel::new();
    let body = |eol: &str, edit: bool| -> String {
        (1..=30)
            .map(|i| {
                let t = match (edit, i) {
                    (true, 3) => "line three".to_owned(),
                    (true, 25) => "line twenty-five".to_owned(),
                    _ => format!("line {i}"),
                };
                format!("{t}{eol}")
            })
            .collect()
    };
    let mut cells = Vec::new();
    for autocrlf in ["false", "true", "input"] {
        for attrs in ["", "* text=auto\n", "*.ex eol=crlf\n"] {
            for eol in ["\n", "\r\n"] {
                cells.push((autocrlf, attrs, eol, false));
            }
        }
    }
    for late in ["true", "text=auto"] {
        cells.push((late, "", "\r\n", true));
    }
    let mut failures = Vec::new();
    for (n, (autocrlf, attrs, eol, late)) in cells.into_iter().enumerate() {
        let p = sb.repo(&format!("r{n}"), &[]);
        if late {
            // CRLF blobs first, the setting after.
            write_file(&p, "lib/a.ex", &body(eol, false));
            sb.git(&p, &["add", "-A"]);
            sb.git(&p, &["commit", "-q", "-m", "init"]);
            if autocrlf == "text=auto" {
                write_file(&p, ".gitattributes", "* text=auto\n");
            } else {
                sb.git(&p, &["config", "core.autocrlf", autocrlf]);
            }
        } else {
            sb.git(&p, &["config", "core.autocrlf", autocrlf]);
            if !attrs.is_empty() {
                write_file(&p, ".gitattributes", attrs);
            }
            write_file(&p, "lib/a.ex", &body(eol, false));
            sb.git(&p, &["add", "-A"]);
            sb.git(&p, &["commit", "-q", "-m", "init"]);
        }
        write_file(&p, "lib/a.ex", &body(eol, true));
        let repo = open(&p);
        let cli = sb.cli(&repo, true);
        let abs = p.join("lib/a.ex");
        let diff = diff_file(
            &repo,
            &abs,
            BaseSide::Index,
            NewSide::Worktree,
            Default::default(),
        )
        .unwrap();
        let cell = format!(
            "autocrlf={autocrlf} attrs={:?} eol={:?} late={late}",
            attrs.trim(),
            eol
        );
        if diff.hunks().len() != 2 {
            failures.push(format!("{cell}: {} hunks in the diff", diff.hunks().len()));
            continue;
        }
        write::stage_selection(
            &cli,
            &repo,
            &abs,
            &diff,
            &LineSelection::hunks(&diff, &[0]),
            &cancel,
        )
        .unwrap();
        let stat = sb.git(&p, &["diff", "--cached", "--numstat", "--", "lib/a.ex"]);
        if stat.trim() != "1\t1\tlib/a.ex" {
            failures.push(format!("{cell}: staged {:?}", stat.trim()));
            continue;
        }
        // Discarding the other hunk undoes one line, in the file's own endings.
        let diff = diff_file(
            &repo,
            &abs,
            BaseSide::Index,
            NewSide::Worktree,
            Default::default(),
        )
        .unwrap();
        if let Err(e) = write::discard_selection(&repo, &abs, &diff, &LineSelection::all(&diff)) {
            failures.push(format!("{cell}: discard: {e}"));
            continue;
        }
        let want = body(eol, true).replace("line twenty-five", "line 25");
        if std::fs::read_to_string(&abs).unwrap() != want {
            failures.push(format!(
                "{cell}: discard wrote {:?}",
                std::fs::read_to_string(&abs).unwrap()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Batch L's open item (ADR 1120), K2 (ADR 1138): the gutter's change markers count the
/// lines `git diff` counts, under every end-of-line setting, for a file whose endings
/// match the checkout form and for one a tool rewrote with the other endings (`mix format`
/// writing LF into a Windows CRLF checkout).
#[test]
fn gutter_markers_agree_with_git_diff_under_every_eol_setting() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("hk2-eol-marks");
    let body = |eol: &str, edit: bool| -> String {
        (1..=30)
            .map(|i| {
                let t = match (edit, i) {
                    (true, 3) => "line three".to_owned(),
                    (true, 25) => "line twenty-five".to_owned(),
                    _ => format!("line {i}"),
                };
                format!("{t}{eol}")
            })
            .collect()
    };
    let flip = |eol: &str| if eol == "\n" { "\r\n" } else { "\n" };
    let mut cells = Vec::new();
    for autocrlf in ["false", "true", "input"] {
        for attrs in ["", "* text=auto\n", "*.ex eol=crlf\n", "*.ex -text\n"] {
            for eol in ["\n", "\r\n"] {
                for flipped in [false, true] {
                    cells.push((autocrlf, attrs, eol, flipped, false));
                }
            }
        }
    }
    for late in ["true", "text=auto"] {
        for flipped in [false, true] {
            cells.push((late, "", "\r\n", flipped, true));
        }
    }
    let mut failures = Vec::new();
    for (n, (autocrlf, attrs, eol, flipped, late)) in cells.into_iter().enumerate() {
        let p = sb.repo(&format!("r{n}"), &[]);
        if late {
            write_file(&p, "lib/a.ex", &body(eol, false));
            sb.git(&p, &["add", "-A"]);
            sb.git(&p, &["commit", "-q", "-m", "init"]);
            if autocrlf == "text=auto" {
                write_file(&p, ".gitattributes", "* text=auto\n");
                sb.git(&p, &["add", ".gitattributes"]);
                sb.git(&p, &["commit", "-q", "-m", "attrs"]);
            } else {
                sb.git(&p, &["config", "core.autocrlf", autocrlf]);
            }
        } else {
            sb.git(&p, &["config", "core.autocrlf", autocrlf]);
            if !attrs.is_empty() {
                write_file(&p, ".gitattributes", attrs);
            }
            write_file(&p, "lib/a.ex", &body(eol, false));
            sb.git(&p, &["add", "-A"]);
            sb.git(&p, &["commit", "-q", "-m", "init"]);
        }
        let on_disk = body(if flipped { flip(eol) } else { eol }, true);
        write_file(&p, "lib/a.ex", &on_disk);
        let cell = format!(
            "autocrlf={autocrlf} attrs={:?} eol={eol:?} flipped={flipped} late={late}",
            attrs.trim()
        );
        // git's count of changed lines, worktree against the index.
        let stat = sb.git(&p, &["diff", "--numstat", "--", "lib/a.ex"]);
        let mut nums = stat.split_whitespace();
        let mut num = || nums.next().and_then(|x| x.parse::<u32>().ok()).unwrap_or(0);
        let want = (num(), num());
        let repo = open(&p);
        let base = match repo
            .read_base(&p.join("lib/a.ex"), BaseSide::Index)
            .unwrap()
        {
            BaseRead::Text(b) => b,
            other => panic!("{cell}: {other:?}"),
        };
        let m = LineMarkers::new(base.lines.clone(), &ide_doc::Rope::from_str(&on_disk));
        let got = m.hunks().iter().fold((0, 0), |(a, d), h| {
            (a + h.row_end - h.row_start, d + h.base_end - h.base_start)
        });
        if got != want {
            failures.push(format!(
                "{cell}: markers +{} -{} in {} hunks, git diff +{} -{}",
                got.0,
                got.1,
                m.hunks().len(),
                want.0,
                want.1
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// VSC-18 and ZED-30: a repository whose folder ends in a space, a file with non-ASCII and
/// a space in its name under `core.quotepath=true` (git's default, which quotes such names
/// in plain output), opened at a subfolder (an umbrella app's `apps/web`). Status, the
/// diff, staging one line, blame and an amend whose message keeps its paragraphs and `#`
/// lines all see the real name. The repository's own locale may be `C`: names are bytes.
#[test]
fn odd_names_and_a_project_below_the_root_work_end_to_end() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("hl-odd");
    let name = "apps/web/lib/naïve café.ex";
    let p = sb.repo("repo ends in space ", &[(name, "one\ntwo\nthree\n")]);
    sb.git(&p, &["config", "core.quotepath", "true"]);
    write_file(&p, name, "one\nTWO\nthree\nfour\n");
    let repo = open(&p.join("apps").join("web"));
    assert_eq!(
        repo.info().workdir.canonicalize().unwrap(),
        p.canonicalize().unwrap()
    );
    assert_eq!(status(&repo), vec![(name.to_owned(), ".M".to_owned())]);
    let cli = sb.cli(&repo, false);
    let cancel = Cancel::new();
    let abs = p.join(name);
    let diff = diff_file(
        &repo,
        &abs,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    assert!(!diff.hunks().is_empty(), "the diff is not empty");
    let mut sel = LineSelection::new();
    sel.add_new(4);
    write::stage_selection(&cli, &repo, &abs, &diff, &sel, &cancel).unwrap();
    assert_eq!(
        sb.git(&p, &["show", &format!(":{name}")]),
        "one\ntwo\nthree\nfour\n"
    );
    let b = blame(&cli, name.as_bytes().into(), None, &cancel).unwrap();
    assert_eq!(b.lines.len(), 4);
    commit(&cli, &CommitRequest::new("Add four"), &cancel).unwrap();
    let msg = "Subject\n\n# not a comment: kept\n\n\nbody after blank lines\n";
    let mut req = CommitRequest::new(msg);
    req.amend = true;
    commit(&cli, &req, &cancel).unwrap();
    // `-F` means git's `whitespace` cleanup unless `commit.cleanup` says otherwise (ADR
    // 0814): `#` lines stay, runs of blank lines become one, as from the command line.
    assert_eq!(
        sb.git(&p, &["log", "-1", "--format=%B"]),
        "Subject\n\n# not a comment: kept\n\nbody after blank lines\n\n"
    );
    assert_eq!(status(&repo), vec![(name.to_owned(), ".M".to_owned())]);
}

/// ZED-30: the diff of an untracked 512 MB file (sparse, so the test writes nothing) is
/// "binary" and the file is not read: peak memory rises by less than 64 MB.
#[test]
fn a_huge_untracked_file_is_not_read_for_its_diff() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("hl-huge");
    let p = sb.repo("r", &[("a.txt", "a\n")]);
    let big = p.join("dump.bin");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(512 << 20)
        .unwrap();
    let repo = open(&p);
    let peak = || -> Option<u64> {
        let s = std::fs::read_to_string("/proc/self/status").ok()?;
        let l = s.lines().find(|l| l.starts_with("VmHWM:"))?;
        l.split_whitespace().nth(1)?.parse().ok()
    };
    let before = peak();
    let t0 = Instant::now();
    let d = diff_file(
        &repo,
        &big,
        BaseSide::Index,
        NewSide::Worktree,
        Default::default(),
    )
    .unwrap();
    assert!(d.is_binary());
    eprintln!("diffed in {:?}", t0.elapsed());
    // Status lists it without reading it either.
    assert!(
        status(&repo).iter().any(|(path, _)| path == "dump.bin"),
        "{:?}",
        status(&repo)
    );
    if let (Some(a), Some(b)) = (before, peak()) {
        assert!(b.saturating_sub(a) < 64 << 10, "peak rose by {} kB", b - a);
    }
}

/// JB-23: in a trusted folder a pre-commit hook that `git add`s a generated file has it in
/// the commit (Iridis commits the index, no pathspec), and a case-only rename staged as
/// its two paths commits as a rename. On a case-insensitive file system git (with
/// `core.ignorecase`, set by `git init` there) does not see a case-only rename at all;
/// that part is the founder's Mac step.
#[cfg(unix)]
#[test]
fn hooks_that_stage_files_and_case_only_renames_commit() {
    if !git_available() {
        return;
    }
    let sb = Sandbox::new("hl-hooks");
    let p = sb.repo(
        "r",
        &[("a.txt", "a\n"), ("Foo.ex", "defmodule Foo do\nend\n")],
    );
    script(
        &p.join(".git/hooks/pre-commit"),
        "echo generated > generated.txt && git add generated.txt",
    );
    write_file(&p, "a.txt", "b\n");
    let repo = open(&p);
    let cli = sb.cli(&repo, true);
    let cancel = Cancel::new();
    write::stage_paths(&cli, &["a.txt".into()], &cancel).unwrap();
    commit(&cli, &CommitRequest::new("With the hook"), &cancel).unwrap();
    let files = sb.git(&p, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files, "a.txt\ngenerated.txt\n");

    let ignorecase = sb
        .git_raw(&p, &["config", "--bool", "core.ignorecase"])
        .stdout;
    if String::from_utf8_lossy(&ignorecase).trim() == "true" {
        eprintln!("case-insensitive file system: the rename part is the founder's Mac step");
        return;
    }
    std::fs::remove_file(p.join(".git/hooks/pre-commit")).unwrap();
    std::fs::rename(p.join("Foo.ex"), p.join("foo.ex")).unwrap();
    let st = status(&repo);
    assert!(st.iter().any(|(path, _)| path == "Foo.ex"), "{st:?}");
    assert!(st.iter().any(|(path, _)| path == "foo.ex"), "{st:?}");
    write::stage_paths(&cli, &["Foo.ex".into(), "foo.ex".into()], &cancel).unwrap();
    commit(&cli, &CommitRequest::new("Rename"), &cancel).unwrap();
    let changed = sb.git(&p, &["show", "-M", "--name-status", "--format=", "HEAD"]);
    assert_eq!(changed, "R100\tFoo.ex\tfoo.ex\n");
}
