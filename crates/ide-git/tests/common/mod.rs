//! Temporary repositories built with the `git` CLI (a black box: tests compare ide-git's
//! answers with git's own).

#![allow(dead_code)]
#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn git_available() -> bool {
    Command::new("git").arg("--version").output().is_ok()
}

/// A temporary directory, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "ide-git-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs git in `dir` with a fixed identity and no signing; panics on failure.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_raw(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn git_raw(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap()
}

pub fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// A fresh repository with one commit of `files`.
pub fn repo_with(tag: &str, files: &[(&str, &str)]) -> TempDir {
    repo_with_mtime(tag, files, None)
}

/// [`repo_with`], with every file's modification time set to `mtime` before it is staged
/// (so the index records it), when given.
pub fn repo_with_mtime(tag: &str, files: &[(&str, &str)], mtime: Option<SystemTime>) -> TempDir {
    let d = TempDir::new(tag);
    git(d.path(), &["init", "-q"]);
    for (p, c) in files {
        write(d.path(), p, c);
        if let Some(t) = mtime {
            set_mtime(&d.path().join(p), t);
        }
    }
    if !files.is_empty() {
        git(d.path(), &["add", "-A"]);
        git(d.path(), &["commit", "-q", "-m", "init"]);
    }
    d
}

/// Sets a file's modification time (Q-01: tests that depend on how timestamps compare set
/// them explicitly instead of sleeping, so they hold at any machine load). The change time
/// becomes "now"; it cannot be set.
pub fn set_mtime(path: &Path, t: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap_or_else(|e| panic!("{path:?}: {e}"))
        .set_modified(t)
        .unwrap();
}

/// A whole-second time `secs` seconds before now. Git and gix compare index timestamps in
/// whole seconds (no `core.checkStat`/nanosecond option is set in these tests), so test
/// times are whole seconds far enough apart that no clock tick can merge or split them.
pub fn secs_ago(secs: u64) -> SystemTime {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    UNIX_EPOCH + Duration::from_secs(now - secs)
}

/// `git status --porcelain=v2` entries as `(XY, path, orig_path)`; untracked as `??`,
/// collapsed directories without their trailing `/`.
pub fn git_status(dir: &Path, extra: &[&str]) -> Vec<(String, String, Option<String>)> {
    let mut args = vec!["--no-optional-locks", "status", "--porcelain=v2", "-z"];
    args.extend_from_slice(extra);
    let out = git_raw(dir, &args);
    assert!(out.status.success());
    let mut items = out
        .stdout
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned());
    let mut v = Vec::new();
    while let Some(line) = items.next() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let kind = &line[..1];
        match kind {
            "1" => {
                let f: Vec<&str> = line.splitn(9, ' ').collect();
                v.push((f[1].to_owned(), f[8].to_owned(), None));
            }
            "2" => {
                let f: Vec<&str> = line.splitn(10, ' ').collect();
                let orig = items.next().unwrap();
                v.push((f[1].to_owned(), f[9].to_owned(), Some(orig)));
            }
            "u" => {
                let f: Vec<&str> = line.splitn(11, ' ').collect();
                v.push((f[1].to_owned(), f[10].to_owned(), None));
            }
            "?" => {
                let p = line[2..].trim_end_matches('/').to_owned();
                v.push(("??".to_owned(), p, None));
            }
            _ => {}
        }
    }
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

/// ide-git's status in the same shape as [`git_status`].
pub fn our_status(st: &ide_git::Status) -> Vec<(String, String, Option<String>)> {
    let mut v: Vec<_> = st
        .entries()
        .map(|e| {
            (
                String::from_utf8_lossy(&e.xy()).into_owned(),
                e.path.to_string(),
                e.orig_path.map(|p| p.to_string()),
            )
        })
        .collect();
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

pub fn open(dir: &Path) -> ide_git::Repo {
    match ide_git::Repo::discover(dir, &ide_git::OpenOptions::default()).unwrap() {
        ide_git::Discovery::Found(r) => r,
        other => panic!("expected a repository at {dir:?}, got {other:?}"),
    }
}

/// The full status. Also computes it with untracked files from ide-fs's tree (P-02) and
/// asserts both agree.
pub fn status(repo: &ide_git::Repo) -> ide_git::Status {
    status_with(repo, ide_git::StatusOptions::default())
}

/// [`status`] with options.
pub fn status_with(repo: &ide_git::Repo, options: ide_git::StatusOptions) -> ide_git::Status {
    let mut e = ide_git::StatusEngine::new(repo, options.clone());
    let full = e.refresh(&ide_git::Refresh::all()).unwrap();
    let (from_tree, used) = tree_status(repo, options);
    assert_eq!(
        our_status(&from_tree),
        our_status(&full),
        "untracked from the project tree (used: {used}) differs from gix's walk"
    );
    full
}

/// The status of a fresh engine with untracked files from a fresh ide-fs walk (default
/// options), and whether the tree was used.
pub fn tree_status(
    repo: &ide_git::Repo,
    options: ide_git::StatusOptions,
) -> (ide_git::Status, bool) {
    let tree = ide_fs::walk(&repo.info().workdir, &ide_fs::WalkOptions::default()).unwrap();
    let mut e = ide_git::StatusEngine::new(repo, options);
    let st = e
        .refresh_with_tree(&ide_git::Refresh::all(), &tree)
        .unwrap();
    let used = e.last_stats().untracked_from_tree;
    if std::env::var_os("IDE_GIT_TREE_DEBUG").is_some() {
        eprintln!("tree status: used {used}, {:?}", e.last_stats());
    }
    (st, used)
}
