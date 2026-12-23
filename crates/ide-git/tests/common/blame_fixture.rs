//! The `blame-10k` fixture (C-09b; ADR 0815): a repository built with the installed `git`
//! whose one file is the `large-file-10k` text (fixtures/support/elixir_gen.rs) after
//! `commits` commits by five test authors. Each commit edits 25 lines spread over the file;
//! every tenth inserts 5 and deletes 3; the commit at the middle renames the file.
//! Identities, dates and contents are fixed, so the commit ids are the same on every run.

#![allow(dead_code)]
#![allow(clippy::disallowed_macros)] // HOT-OK: fixture builder, tests and examples only

#[allow(unused_imports)]
#[path = "../../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the file ends up.
pub const FILE: &str = "lib/big/large_file.ex";
/// Where it starts (renamed at the middle commit).
pub const FIRST_NAME: &str = "lib/large_file_10k.ex";

/// Isolated git environment: an empty global config in `scratch`, no system config.
pub fn env(scratch: &Path) -> Vec<(String, String)> {
    let global = scratch.join("global.gitconfig");
    if !global.exists() {
        std::fs::write(&global, "").unwrap();
    }
    vec![
        (
            "GIT_CONFIG_GLOBAL".to_owned(),
            global.to_string_lossy().into_owned(),
        ),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
    ]
}

fn git(dir: &Path, scratch: &Path, args: &[&str], date: Option<i64>, who: Option<usize>) {
    let mut c = Command::new("git");
    c.current_dir(dir).args(args);
    for (k, v) in env(scratch) {
        c.env(k, v);
    }
    if let Some(d) = date {
        let s = format!("{d} +0000");
        c.env("GIT_AUTHOR_DATE", &s).env("GIT_COMMITTER_DATE", &s);
    }
    if let Some(w) = who {
        let name = format!("Iridis Test {}", w + 1);
        let mail = format!("test{}@example.invalid", w + 1);
        c.env("GIT_AUTHOR_NAME", &name)
            .env("GIT_AUTHOR_EMAIL", &mail)
            .env("GIT_COMMITTER_NAME", &name)
            .env("GIT_COMMITTER_EMAIL", &mail);
    }
    let out = c.output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The base text (`lines` = 10,000 gives `large-file-10k`).
pub fn base_text(lines: usize) -> String {
    if lines == 10_000 {
        elixir_gen::generate(&elixir_gen::spec("large-file-10k").unwrap())
    } else {
        elixir_gen::generate_lines(lines as u64, lines)
    }
}

/// Builds the repository in `dir` (created) with `commits` commits on top of the base.
/// Returns the working tree.
pub fn build(dir: &Path, scratch: &Path, lines: usize, commits: usize) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, scratch, &["init", "-q", "-b", "main"], None, None);
    git(
        dir,
        scratch,
        &["config", "user.name", "Iridis Test"],
        None,
        None,
    );
    git(
        dir,
        scratch,
        &["config", "user.email", "test@example.invalid"],
        None,
        None,
    );
    git(
        dir,
        scratch,
        &["config", "core.autocrlf", "false"],
        None,
        None,
    );
    let mut text: Vec<String> = base_text(lines).lines().map(str::to_owned).collect();
    let mut path = FIRST_NAME.to_owned();
    let write = |path: &str, text: &[String]| {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut s = text.join("\n");
        s.push('\n');
        std::fs::write(p, s).unwrap();
    };
    write(&path, &text);
    let t0 = 1_798_000_000i64;
    git(dir, scratch, &["add", "-A"], None, None);
    git(
        dir,
        scratch,
        &["commit", "-q", "-m", "Generated"],
        Some(t0),
        Some(0),
    );
    for k in 1..=commits {
        if k == commits / 2 {
            std::fs::create_dir_all(dir.join("lib/big")).unwrap();
            git(dir, scratch, &["mv", &path, FILE], None, None);
            path = FILE.to_owned();
        }
        let n = text.len();
        for j in 0..25usize {
            let at = (k * 7919 + j * 104_729) % n;
            let line = format!("{}  # edit {k}.{j}", text[at].trim_end());
            text[at] = line;
        }
        if k % 10 == 0 {
            let at = (k * 31_337) % text.len();
            for i in 0..5 {
                text.insert(at, format!("  # inserted in {k} ({i})"));
            }
            let at = (k * 4_099) % text.len();
            text.drain(at..(at + 3).min(text.len()));
        }
        write(&path, &text);
        git(dir, scratch, &["add", "-A"], None, None);
        git(
            dir,
            scratch,
            &["commit", "-q", "-m", &format!("Commit {k}")],
            Some(t0 + k as i64 * 3_600),
            Some(k % 5),
        );
    }
    dir.to_path_buf()
}

/// The committed text with 20 lines changed (the "buffer" blamed with `--contents`).
pub fn edited_buffer(dir: &Path) -> String {
    let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let n = lines.len();
    for k in 0..20 {
        let at = n * (2 * k + 1) / 41;
        lines[at].push_str("  # unsaved");
    }
    let mut s = lines.join("\n");
    s.push('\n');
    s
}
