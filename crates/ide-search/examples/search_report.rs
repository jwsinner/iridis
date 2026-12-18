//! Measurements for docs/perf/b-04-quickopen.md and docs/perf/b-05-search.md (wall clock,
//! informational on a shared machine; the gates are `cargo xtask bench instr|wall`).
//!
//! ```text
//! cargo run --release -p ide-search --example search_report -- quickopen [--no-pad] [DIR...]
//! cargo run --release -p ide-search --example search_report -- project [--rg PATH] [--all] DIR...
//! ```
//!
//! With no DIR, the budget fixture `phoenix-with-deps` (`cargo xtask fixtures fetch`) is
//! used, or the run is skipped with a message. `--no-pad`: only the real candidates.
//! `--all`: search every file including `deps/` and other git-ignored files (`.git`
//! excluded), for both ide-search and ripgrep (`rg --no-ignore --hidden -g '!.git'`).
//!
//! `quickopen`: 50k candidates (paths and `ide_index` symbol labels of DIRs, padded with the
//! synthetic set), per-keystroke p50/p95/max over typing sessions. `project`: the file list
//! is `rg --files` of DIRs (exactly the files ripgrep searches), then each pattern is searched
//! by `ProjectSearch` and by the `rg` CLI (end to end, and given the same file list).

#![allow(clippy::disallowed_macros)] // HOT-OK: measurement tool, not a hot path

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;
#[path = "../tests/common/synth.rs"]
mod synth;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use ide_search::{
    CancelToken, CandidateKind, Candidates, Case, ProjectSearch, QuickOpen, SearchOptions,
    SearchQuery,
};

fn pct(mut v: Vec<f64>) -> (f64, f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    (at(0.5), at(0.95), *v.last().unwrap())
}

fn walk(d: &Path, out: &mut Vec<String>, root: &Path) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        if name == ".git" || name == "_build" || name == "deps" {
            continue;
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            walk(&p, out, root);
        } else {
            out.push(
                p.strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
}

/// Peak resident set (Linux `VmHWM`), MiB.
fn peak_rss_mib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: f64 = s
        .lines()
        .find(|l| l.starts_with("VmHWM:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    Some(kb / 1024.0)
}

fn quickopen(dirs: &[PathBuf], pad: bool) {
    let mut c = Candidates::new();
    let mut label = String::new();
    let (mut paths, mut syms) = (0, 0);
    for d in dirs {
        let mut ps = Vec::new();
        walk(d, &mut ps, d.parent().unwrap_or(d));
        for p in &ps {
            c.push(CandidateKind::Path, p);
        }
        paths += ps.len();
        let w = ide_index::index_workspace(d, &ide_index::IndexOptions::default()).unwrap();
        for cand in w.table.candidates() {
            w.table.label_into(cand, &mut label);
            c.push(CandidateKind::Symbol, &label);
            syms += 1;
        }
    }
    let real = c.len();
    if pad {
        let pad = 50_000usize.saturating_sub(real);
        for s in synth::paths(pad * 2 / 5, 11) {
            c.push(CandidateKind::Path, &s);
        }
        for s in synth::symbols(50_000usize.saturating_sub(c.len()), 12) {
            c.push(CandidateKind::Symbol, &s);
        }
    }
    println!(
        "candidates: {} ({paths} real paths, {syms} real symbols, {} synthetic)",
        c.len(),
        c.len() - real
    );
    let sessions = [
        "genserver",
        "enummap",
        "account",
        "conncase",
        "router",
        "ectoquery",
        "livecomp",
        "kernel.def",
        "mixtasks",
        "sbad",
        "plugconn",
        "phoenixsocket",
    ];
    let mut first = Vec::new();
    let mut later = Vec::new();
    let mut backspace = Vec::new();
    let mut qo = QuickOpen::new(200);
    for round in 0..30 {
        for s in sessions {
            qo.update(&c, "");
            for n in 1..=s.len() {
                let t = Instant::now();
                std::hint::black_box(qo.update(&c, &s[..n]).len());
                let ms = t.elapsed().as_secs_f64() * 1e3;
                if round > 0 {
                    if n == 1 {
                        first.push(ms)
                    } else {
                        later.push(ms)
                    }
                }
            }
            for n in (1..s.len()).rev() {
                let t = Instant::now();
                std::hint::black_box(qo.update(&c, &s[..n]).len());
                if round > 0 {
                    backspace.push(t.elapsed().as_secs_f64() * 1e3);
                }
            }
        }
    }
    let all: Vec<f64> = first
        .iter()
        .chain(&later)
        .chain(&backspace)
        .copied()
        .collect();
    for (name, v) in [
        ("first keystroke", first),
        ("typing (narrowing)", later),
        ("backspace", backspace),
        ("all", all),
    ] {
        let (p50, p95, max) = pct(v);
        println!("  {name:<20} p50 {p50:.3} ms  p95 {p95:.3} ms  max {max:.3} ms");
    }
    if let Some(m) = peak_rss_mib() {
        println!("  peak RSS (index + candidates + harness): {m:.1} MiB");
    }
}

/// ripgrep flags that make it list (and search) every file but `.git`.
const RG_ALL: [&str; 4] = ["--no-ignore", "--hidden", "-g", "!.git"];

fn rg_files(rg: &str, dirs: &[PathBuf], all: bool) -> Vec<PathBuf> {
    let out = Command::new(rg)
        .arg("--files")
        .arg("--no-config")
        .args(if all { &RG_ALL[..] } else { &[] })
        .args(dirs)
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(PathBuf::from)
        .collect()
}

fn time_cmd(mut cmd: Command, runs: usize) -> (f64, usize) {
    let sink = std::env::temp_dir().join(format!("ide-search-rg-{}.out", std::process::id()));
    let mut v = Vec::new();
    let mut lines = 0;
    for i in 0..runs + 2 {
        let f = std::fs::File::create(&sink).unwrap();
        let t = Instant::now();
        cmd.stdout(Stdio::from(f)).status().unwrap();
        if i >= 2 {
            v.push(t.elapsed().as_secs_f64() * 1e3);
        }
        lines = std::fs::read_to_string(&sink)
            .unwrap_or_default()
            .lines()
            .count();
    }
    let _ = std::fs::remove_file(&sink);
    (pct(v).0, lines)
}

fn project(rg: &str, dirs: &[PathBuf], all: bool) {
    let files = rg_files(rg, dirs, all);
    let bytes: u64 = files
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok())
        .map(|m| m.len())
        .sum();
    println!(
        "files: {} ({:.1} MB), from `rg --files`",
        files.len(),
        bytes as f64 / 1e6
    );
    let runs: usize = std::env::var("RUNS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let cases: [(&str, SearchQuery, Vec<&str>); 5] = [
        (
            "literal, rare",
            SearchQuery::literal("transaction_isolation").case(Case::Sensitive),
            vec!["-s", "-F", "transaction_isolation"],
        ),
        (
            "literal, common",
            SearchQuery::literal("defmodule").case(Case::Sensitive),
            vec!["-s", "-F", "defmodule"],
        ),
        (
            "literal, -i",
            SearchQuery::literal("genserver").case(Case::Insensitive),
            vec!["-i", "-F", "genserver"],
        ),
        (
            "regex",
            SearchQuery::regex(r"def \w+_\w+\(").case(Case::Sensitive),
            vec!["-s", r"def \w+_\w+\("],
        ),
        (
            "regex, word, -i",
            SearchQuery::regex(r"repo\.(get|insert)!?")
                .case(Case::Insensitive)
                .whole_word(true),
            vec!["-i", "-w", r"repo\.(get|insert)!?"],
        ),
    ];
    println!(
        "| Pattern | matches | ide-search p50 | rg CLI (walk) p50 | rg CLI (file list) p50 | ÷ rg walk | ÷ rg list |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for (name, q, rg_args) in cases {
        let cq = q.compile().unwrap();
        let opts = SearchOptions {
            max_matches: usize::MAX,
            ..SearchOptions::default()
        };
        let mut times = Vec::new();
        let mut matches = 0;
        for i in 0..runs + 2 {
            let t = Instant::now();
            let s = ProjectSearch::new(&cq, &files)
                .options(opts.clone())
                .run(&CancelToken::new(), |b| drop(std::hint::black_box(b)));
            if i >= 2 {
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            matches = s.matches;
        }
        let ours = pct(times).0;
        let mut walk = Command::new(rg);
        walk.arg("--no-config")
            .arg("-n")
            .args(if all { &RG_ALL[..] } else { &[] })
            .args(&rg_args)
            .args(dirs);
        let (rg_walk, rg_lines) = time_cmd(walk, runs);
        // The file-list variant only fits the OS argument limit for small projects.
        let rg_list = if files.len() <= 5_000 {
            let mut list = Command::new(rg);
            list.arg("--no-config")
                .arg("-n")
                .args(if all { &RG_ALL[..] } else { &[] })
                .args(&rg_args)
                .args(&files);
            time_cmd(list, runs).0
        } else {
            f64::NAN
        };
        println!(
            "| {name} | {matches} ({rg_lines} rg lines) | {ours:.2} ms | {rg_walk:.2} ms | {rg_list:.2} ms | {:.2} | {:.2} |",
            ours / rg_walk,
            ours / rg_list
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("quickopen");
    let mut rg = "rg".to_string();
    let mut dirs = Vec::new();
    let (mut pad, mut all) = (true, false);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--rg" => rg = it.next().unwrap().clone(),
            "--no-pad" => pad = false,
            "--all" => all = true,
            _ => dirs.push(PathBuf::from(a)),
        }
    }
    if dirs.is_empty() {
        match fixture_paths::project_or_skip("phoenix-with-deps") {
            Some(d) => dirs.push(d),
            None => return,
        }
    }
    match mode {
        "quickopen" => quickopen(&dirs, pad),
        "project" => project(&rg, &dirs, all),
        m => eprintln!("unknown mode {m}"),
    }
}
