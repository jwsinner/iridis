//! Ignore-rule parity with git (B-03 acceptance): every path of a temporary repository with
//! tricky ignore files is classified by `ide_fs::walk` and by `git check-ignore --stdin`,
//! and the answers must agree. Skipped (with a message) when `git` is not installed.
//!
//! Unix only: the random patterns produce names Windows cannot create (`*`, `?`, `\\`), and
//! the harness pins `core.ignorecase=false`, which NTFS does not honour. The matching itself
//! is platform-independent (gix-ignore); case folding is covered by the `ignore.rs` unit tests,
//! which run on every OS.

#![cfg(unix)]
#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::TempDir;
use ide_fs::ignore::GlobalExcludes;
use ide_fs::{EntryFlags, NO_PARENT, ProjectTree, WalkOptions, walk};

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("HOME", dir)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    c
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// All paths below `dir` (relative, `/`-separated), excluding `.git`.
fn all_paths(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().into_string().unwrap();
        if name == ".git" {
            continue;
        }
        let p = e.path();
        out.push(
            p.strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/"),
        );
        if e.file_type().unwrap().is_dir() {
            all_paths(root, &p, out);
        }
    }
}

/// git's verdict for each path (relative to `cwd`).
fn git_ignored(repo: &Path, cwd: &Path, global: &Path, paths: &[String]) -> BTreeSet<String> {
    let mut child = git(repo)
        .current_dir(cwd)
        .args([
            "-c",
            &format!("core.excludesFile={}", global.display()),
            "-c",
            "core.ignorecase=false",
        ])
        .args(["check-ignore", "--stdin", "-z", "--no-index"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = Vec::new();
    for p in paths {
        input.extend_from_slice(p.as_bytes());
        input.push(0);
    }
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.code().is_some_and(|c| c <= 1),
        "git check-ignore failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8(s.to_vec()).unwrap())
        .collect()
}

/// Our verdict: listed entries carry `IGNORED`; a path that was not listed must be inside
/// an ignored (unloaded) directory.
fn our_ignored(t: &ProjectTree, paths: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for p in paths {
        let mut cur = NO_PARENT;
        let mut ignored = false;
        for comp in p.split('/') {
            let next = t.children(cur).find(|&c| t.name(c) == comp);
            match next {
                Some(c) => {
                    cur = c;
                    if t.entries()[c as usize].flags.contains(EntryFlags::IGNORED) {
                        ignored = true;
                        break;
                    }
                }
                None => {
                    assert!(cur != NO_PARENT, "{p}: not listed at the top level");
                    let e = t.entries()[cur as usize];
                    assert!(
                        e.flags.contains(EntryFlags::UNLOADED),
                        "{p}: not listed, but its parent {} is walked",
                        t.rel_path(cur)
                    );
                    panic!("{p}: inside an unloaded directory that is not ignored");
                }
            }
        }
        if ignored {
            out.insert(p.clone());
        }
    }
    out
}

fn opts(global: &Path) -> WalkOptions {
    WalkOptions {
        global_excludes: GlobalExcludes::File(global.to_path_buf()),
        case_insensitive: Some(false),
        lazy_dirs: Vec::new(),
        deps_dir: None,
        build_dir: None,
        dot_ignore: false,
        ..WalkOptions::default()
    }
}

fn compare(repo: &Path, root: &Path, global: &Path) -> usize {
    let mut paths = Vec::new();
    all_paths(root, root, &mut paths);
    paths.sort();
    let t = walk(root, &opts(global)).unwrap();
    let ours = our_ignored(&t, &paths);
    let theirs = git_ignored(repo, root, global, &paths);
    let only_ours: Vec<_> = ours.difference(&theirs).collect();
    let only_git: Vec<_> = theirs.difference(&ours).collect();
    assert!(
        only_ours.is_empty() && only_git.is_empty(),
        "ignore mismatch under {}\n  ignored only by us: {only_ours:?}\n  ignored only by git: {only_git:?}",
        root.display()
    );
    eprintln!(
        "{}: {} paths, {} ignored",
        root.display(),
        paths.len(),
        ours.len()
    );
    paths.len()
}

/// Patterns on which gix-glob (our matcher, ADR 0140) and git 2.43 are known to disagree:
/// a run of asterisks directly after a character other than `/` that ends the pattern or is
/// followed by `/`, as in `a**/b` or `/a**`. gitignore(5) says such asterisks are "regular
/// asterisks" (`a**/b` = `a*/b`, `/a**` = `/a*`), and gix does that; git also lets them
/// match across `/` (`/a**` ignores `a/b`, `x**/b` ignores `x/a/b`) and lets `**/` match
/// nothing (`a**/b` ignores `ab`). Real ignore files do not use the form.
fn known_difference(line: &str) -> bool {
    let p = line.strip_prefix('!').unwrap_or(line).as_bytes();
    let mut i = 0;
    while i < p.len() {
        if p[i] != b'*' {
            i += 1;
            continue;
        }
        let start = i;
        while i < p.len() && p[i] == b'*' {
            i += 1;
        }
        let run_after_char = start > 0 && p[start - 1] != b'/' && p[start - 1] != b'\\';
        if i - start >= 2 && run_after_char && (i == p.len() || p[i] == b'/') {
            return true;
        }
    }
    false
}

/// The known differences, pinned: if gix starts agreeing with git, this fails and
/// ADR 0140's list of differences must be updated.
#[test]
fn known_differences_from_git() {
    if !git_available() {
        eprintln!("git not found: skipping");
        return;
    }
    let cases = [
        ("a**/b\n", "ab"),
        ("x**/b\n", "x/a/b"),
        ("a**/*\n", "a.ex"),
        ("/a**\n!a\n", "a/b"),
    ];
    for (gitignore, path) in cases {
        assert!(gitignore.lines().any(known_difference), "{gitignore}");
        let d = TempDir::new();
        let root = d.path();
        assert!(git(root).args(["init", "-q"]).status().unwrap().success());
        write(root, path, "x");
        write(root, ".gitignore", gitignore);
        let global = root.join("no-global");
        std::fs::write(&global, "").unwrap();
        let mut paths = Vec::new();
        all_paths(root, root, &mut paths);
        let t = walk(root, &opts(&global)).unwrap();
        let ours = our_ignored(&t, &paths);
        let theirs = git_ignored(root, root, &global, &paths);
        // gix follows gitignore(5) here. git 2.43 did not; newer git may (the CI runners'
        // git does for `a**/b`), so either git verdict is accepted, but gix's must not move.
        if !theirs.contains(path) {
            eprintln!(
                "{}: this git follows gitignore(5) for {path}",
                gitignore.trim()
            );
        }
        assert!(
            !ours.contains(path),
            "{gitignore}: gix's verdict on {path} changed"
        );
    }
    for same in ["**/b", "a/**/b", "a/**", "a*/b", "a**b", "/**a", "\\**/b"] {
        assert!(!known_difference(same), "{same}");
    }
}

const ROOT_GITIGNORE: &str = "\
# comment line
*.log
!important.log
/build/
doc/
tmp
**/cache/
foo/**/bar
a/*.txt
\\#hash
\\!bang
trailing\\
spaces-trimmed
[Tt]humbs.db
*.sw[op]
/anchored.txt
nested/**
!nested/keep.me
dironly/
space name.txt
ünï.txt
CASE.TXT
x?z
[!a-c]x.dat
**/deep/**/leaf
/deps/
_build
excluded-dir/
!excluded-dir/re-included.txt
crlf-line\r
";

#[test]
fn ignore_rules_match_git_check_ignore() {
    if !git_available() {
        eprintln!("git not found: skipping ignore parity test");
        return;
    }
    let d = TempDir::new();
    let root = d.path();
    assert!(git(root).args(["init", "-q"]).status().unwrap().success());
    write(root, ".gitignore", ROOT_GITIGNORE);
    write(
        root,
        "sub/.gitignore",
        "!*.log\n/local\ndeeper/*.ex\n*.tmp\n!/cache/\n",
    );
    write(root, "sub/deeper/.gitignore", "!keep.tmp\n/x\n");
    write(root, ".git/info/exclude", "excluded-by-info\n*.info\n");
    let global = root.join(".global-ignore");
    write(root, ".global-ignore", "*.global\n!keep.info\n");
    for p in [
        "a.log",
        "important.log",
        "sub/b.log",
        "sub/important.log",
        "build/out.o",
        "sub/build/kept.o",
        "doc/index.html",
        "sub/doc/x.md",
        "tmp",
        "sub/tmp/t.txt",
        "cache/c",
        "sub/cache/c",
        "sub/deeper/cache/c",
        "foo/bar",
        "foo/a/b/bar",
        "foo/bar.txt",
        "a/x.txt",
        "a/b/x.txt",
        "#hash",
        "!bang",
        "trailing ",
        "spaces-trimmed",
        "Thumbs.db",
        "thumbs.db",
        "file.swp",
        "file.swo",
        "file.swx",
        "anchored.txt",
        "sub/anchored.txt",
        "nested/a.txt",
        "nested/keep.me",
        "nested/sub/keep.me",
        "dironly/f",
        "x/dironly",
        "space name.txt",
        "ünï.txt",
        "CASE.TXT",
        "case.txt",
        "xyz",
        "x/z",
        "dx.dat",
        "ax.dat",
        "q/deep/r/s/leaf",
        "q/deep/leaf",
        "deps/dep/mix.exs",
        "sub/deps/dep.ex",
        "_build/dev/lib/x.beam",
        "sub/_build/x",
        "excluded-dir/re-included.txt",
        "excluded-dir/other.txt",
        "excluded-by-info",
        "sub/z.info",
        "keep.info",
        "x.global",
        "sub/local",
        "sub/q/local",
        "sub/deeper/a.ex",
        "sub/deeper/more/a.ex",
        "sub/a.tmp",
        "sub/deeper/keep.tmp",
        "sub/deeper/other.tmp",
        "sub/deeper/x",
        "crlf-line",
        "lib/app.ex",
        "mix.exs",
    ] {
        write(root, p, "x");
    }
    let n = compare(root, root, &global);
    assert!(n > 80, "{n} paths");
    // Opening a subdirectory of the repository: rules above it still apply.
    compare(root, &root.join("sub"), &global);
}

/// Random patterns over a fixed tree, compared with git (a deterministic fuzz). 300 rounds
/// by default; `IDE_FS_PARITY_ROUNDS` and `IDE_FS_PARITY_SEED` run a longer or different one.
#[test]
fn random_patterns_match_git() {
    if !git_available() {
        eprintln!("git not found: skipping ignore parity fuzz");
        return;
    }
    let tokens = [
        "*", "**", "?", "a", "b", "ab", "/", "[ab]", "[!a]", ".ex", "x", "\\*", "-", "[a-c]",
    ];
    let files = [
        "x.ex", "a.ex", "b", "ab", "a/b", "a/x.ex", "a/ab/x", "a/a/b.ex", "c/ab.ex", "c/a", "a-b",
        "*", "c.ex", "x/a/b/c",
    ];
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    let rounds = env("IDE_FS_PARITY_ROUNDS").unwrap_or(300);
    let mut seed: u64 = env("IDE_FS_PARITY_SEED").unwrap_or(0x001D_1D15).max(1);
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut known = 0;
    for _round in 0..rounds {
        let d = TempDir::new();
        let root = d.path();
        assert!(git(root).args(["init", "-q"]).status().unwrap().success());
        for f in files {
            write(root, f, "x");
        }
        let mut gi = String::new();
        for _ in 0..(3 + next() % 6) {
            if next() % 4 == 0 {
                gi.push('!');
            }
            for _ in 0..(1 + next() % 4) {
                gi.push_str(tokens[(next() % tokens.len() as u64) as usize]);
            }
            if next() % 5 == 0 {
                gi.push('/');
            }
            gi.push('\n');
        }
        write(root, ".gitignore", &gi);
        if next() % 2 == 0 {
            let mut sub = String::new();
            for _ in 0..3 {
                if next() % 3 == 0 {
                    sub.push('!');
                }
                sub.push_str(tokens[(next() % tokens.len() as u64) as usize]);
                sub.push_str(tokens[(next() % tokens.len() as u64) as usize]);
                sub.push('\n');
            }
            if root.join("a").is_dir() {
                write(root, "a/.gitignore", &sub);
            }
        }
        let global = root.join("no-global");
        std::fs::write(&global, "").unwrap();
        let r = std::panic::catch_unwind(|| compare(root, root, &global));
        if let Err(e) = r {
            let a = std::fs::read_to_string(root.join("a/.gitignore")).unwrap_or_default();
            if gi.lines().chain(a.lines()).any(known_difference) {
                known += 1;
                continue;
            }
            panic!("patterns:\n{gi}\na/.gitignore:\n{a}\n{e:?}");
        }
    }
    eprintln!("{rounds} rounds, {known} differing only on known differences");
}
