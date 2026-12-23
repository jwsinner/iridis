//! Blame of the `blame-10k` fixture (C-09b; ADR 0815, docs/perf/c-09b-git.md): the whole
//! request as the GUI makes it off the UI thread, `git blame --porcelain` (with the
//! untrusted folder's config read first, or not) plus parsing, for the file on disk and
//! for an edited buffer (`--contents -`).
//!
//! ```text
//! cargo run --release -p ide-git --example blame_timing -- [runs] [commits] [dir]
//! ```
//!
//! With `dir`, the fixture is built there and kept (to time `git blame` by hand).

#![allow(clippy::disallowed_macros)] // HOT-OK: example output only

#[path = "../tests/common/blame_fixture.rs"]
mod blame_fixture;

use std::time::{Duration, Instant};

use ide_git::{Cancel, Discovery, Git, GitCli, OpenOptions, Repo, RunOptions};

fn report(name: &str, mut v: Vec<Duration>) {
    v.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    println!(
        "{name:<34} p50 {:7.1} ms  p95 {:7.1} ms  max {:7.1} ms  (n={})",
        ms(at(0.5)),
        ms(at(0.95)),
        ms(v[v.len() - 1]),
        v.len()
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let runs: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(30);
    let commits: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(120);
    let keep = args.next().map(std::path::PathBuf::from);
    let scratch = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("ide-git-blame-timing-{}", std::process::id()))
    });
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let t0 = Instant::now();
    let dir = blame_fixture::build(&scratch.join("repo"), &scratch, 10_000, commits);
    println!(
        "fixture: {commits} commits on large-file-10k built in {:.1} s",
        t0.elapsed().as_secs_f64()
    );
    let repo = match Repo::discover(&dir, &OpenOptions::default()).unwrap() {
        Discovery::Found(r) => r,
        other => panic!("{other:?}"),
    };
    let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = blame_fixture::env(&scratch)
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let sup = ide_proc::Supervisor::new();
    let git = Git::open(&sup, None, &env).unwrap();
    println!("git {}", git.version());
    let buffer = blame_fixture::edited_buffer(&dir);
    for trusted in [true, false] {
        let cli = GitCli::new(
            git.clone(),
            sup.clone(),
            &repo,
            RunOptions {
                trusted,
                no_hooks_dir: Some(scratch.join("no-hooks")),
                env: env.clone(),
            },
        );
        let cancel = Cancel::new();
        for contents in [None, Some(buffer.as_bytes())] {
            // Warm the page cache and git's pack index once.
            let b =
                ide_git::blame::blame(&cli, blame_fixture::FILE.into(), contents, &cancel).unwrap();
            let lines = b.lines.len();
            let mut v = Vec::with_capacity(runs);
            let mut parse = Vec::with_capacity(runs);
            for _ in 0..runs {
                let t = Instant::now();
                let b = ide_git::blame::blame(&cli, blame_fixture::FILE.into(), contents, &cancel)
                    .unwrap();
                v.push(t.elapsed());
                assert_eq!(b.lines.len(), lines);
            }
            // Parsing alone, on git's output of the same request.
            let out = std::process::Command::new(git.program())
                .current_dir(&dir)
                .envs(env.iter().map(|(k, v)| (k, v)))
                .args([
                    "blame",
                    "--porcelain",
                    "--no-textconv",
                    "--",
                    blame_fixture::FILE,
                ])
                .output()
                .unwrap();
            for _ in 0..runs {
                let t = Instant::now();
                std::hint::black_box(ide_git::blame::parse_porcelain(&out.stdout).unwrap());
                parse.push(t.elapsed());
            }
            let name = format!(
                "blame {} {}",
                if trusted { "trusted" } else { "untrusted" },
                if contents.is_some() { "buffer" } else { "file" }
            );
            println!(
                "{name}: {lines} lines, {} commits, {} paths",
                b.commits.len(),
                b.paths.len()
            );
            report(&name, v);
            report("  parse only", parse);
        }
    }
    if keep.is_none() {
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
