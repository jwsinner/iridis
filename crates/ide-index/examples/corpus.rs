//! Parse-conformance corpus run and cold-index measurement (tickets A-10, A-10b).
//!
//! Usage (release build for meaningful numbers):
//!
//! ```text
//! IRIDIS_CORPUS=/path/to/elixir-src cargo run --release -p ide-index --example corpus
//! cargo run --release -p ide-index --example corpus -- /path/to/elixir-src [--threads N] [--runs N]
//! cargo run --release -p ide-index --example corpus     # the fetched A-03 fixtures
//! ```
//!
//! With no path and no `IRIDIS_CORPUS`, every fetched project fixture of
//! `fixtures/manifest.toml` (`cargo xtask fixtures fetch`) is reported, deps included;
//! missing ones are skipped with a message.
//!
//! Reports, for every `.ex`/`.exs` file under the path:
//!
//! 1. floors: a raw `read_dir` walk (serial), and reading every file + one byte scan on all
//!    cores (A-10's floor); their sum is the A-10b floor (docs/perf/a-10b-scanner.md);
//! 2. single-thread throughput of the tree-sitter path and of the scanner on preloaded
//!    text (and the scanner's tokenizer alone);
//! 3. `index_workspace` with each engine, best of N, with its phase split;
//! 4. achieved ÷ floor for both floor definitions.

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use ide_index::{
    FileIndexer, IndexEngine, IndexOptions, IndexStats, Scanner, index_workspace, list_sources,
};

fn best<F: FnMut()>(runs: usize, mut f: F) -> f64 {
    let mut b = f64::MAX;
    for _ in 0..runs {
        let t = Instant::now();
        f();
        b = b.min(t.elapsed().as_secs_f64());
    }
    b
}

/// Directory walk with no filtering, sorting or path collection: the syscall floor.
fn raw_walk(root: &Path) -> usize {
    let mut stack = vec![root.to_path_buf()];
    let mut n = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(ft) if ft.is_dir() => stack.push(e.path()),
                Ok(_) => n += 1,
                Err(_) => {}
            }
        }
    }
    n
}

/// Reads every file into a reused buffer and scans each byte once (newline count), on
/// `ncpu` threads: the "touch every byte once" bound with a warm page cache.
fn read_scan(files: &[(PathBuf, bool)], ncpu: usize) -> u64 {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..ncpu)
            .map(|_| {
                s.spawn(|| {
                    let mut buf = Vec::with_capacity(1 << 20);
                    let mut n = 0u64;
                    let mut lines = 0usize;
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((p, _)) = files.get(i) else { break };
                        buf.clear();
                        if let Ok(mut f) = std::fs::File::open(p) {
                            let _ = f.read_to_end(&mut buf);
                        }
                        lines += memchr::memchr_iter(b'\n', &buf).count();
                        n += buf.len() as u64;
                    }
                    std::hint::black_box(lines);
                    n
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).sum()
    })
}

fn cold(root: &Path, engine: IndexEngine, threads: usize, runs: usize) -> (f64, IndexStats) {
    let mut best = f64::MAX;
    let mut stats = None;
    for _ in 0..runs {
        let w = index_workspace(
            root,
            &IndexOptions {
                include_deps: true,
                threads,
                engine,
            },
        )
        .expect("index");
        let secs = w.stats.total.as_secs_f64();
        if secs < best {
            best = secs;
            stats = Some(w.stats);
        }
    }
    (best, stats.expect("at least one run"))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root: Option<PathBuf> = std::env::var_os("IRIDIS_CORPUS").map(PathBuf::from);
    let mut threads = 0usize;
    let mut runs = 20usize;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--threads" => threads = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--runs" => runs = args.next().and_then(|v| v.parse().ok()).unwrap_or(20),
            _ => root = Some(PathBuf::from(a)),
        }
    }
    let roots: Vec<PathBuf> = match root {
        Some(r) => vec![r],
        None => fixture_paths::fetched_names()
            .into_iter()
            .filter_map(fixture_paths::project_or_skip)
            .collect(),
    };
    for root in roots {
        report(&root, threads, runs);
        println!();
    }
}

fn report(root: &Path, threads: usize, runs: usize) {
    let root = root.to_path_buf();
    let files = list_sources(&root, true).expect("walk corpus");
    let ncpu = std::thread::available_parallelism().map_or(1, |n| n.get());

    // (1) Floors.
    let walk_floor = best(runs, || {
        std::hint::black_box(raw_walk(&root));
    });
    let mut total_bytes = 0;
    let read_floor = best(runs, || total_bytes = read_scan(&files, ncpu));
    let floor = walk_floor + read_floor;

    // (2) Single-thread throughput on preloaded text, plus conformance counts.
    let texts: Vec<Vec<u8>> = files
        .iter()
        .map(|(p, _)| std::fs::read(p).expect("read"))
        .collect();
    let mut ix = FileIndexer::new();
    let mut error_files = Vec::new();
    let (mut modules, mut functions, mut tests, mut error_nodes) = (0, 0, 0, 0u64);
    let ts_single = best(1, || {
        for (t, (p, _)) in texts.iter().zip(&files) {
            let s = ix.index(t);
            modules += s.modules.len();
            functions += s.functions.len();
            tests += s.tests.len();
            if s.error_nodes > 0 || s.missing_nodes > 0 {
                error_nodes += u64::from(s.error_nodes);
                error_files.push((p.clone(), s.error_nodes, s.missing_nodes));
            }
        }
    });
    let mut sc = Scanner::new();
    let scan_single = best(runs, || {
        for t in &texts {
            std::hint::black_box(sc.scan(t).functions.len());
        }
    });
    let mut tokens = 0;
    let lex_single = best(runs, || {
        tokens = texts.iter().map(|t| sc.bench_lex(t)).sum();
    });

    // (3) Cold index, both engines.
    let (scan_cold, scan_stats) = cold(&root, IndexEngine::Scanner, threads, runs);
    let (ts_cold, ts_stats) = cold(&root, IndexEngine::TreeSitter, threads, runs.min(5));

    let mb = total_bytes as f64 / 1e6;
    let ms = |s: f64| s * 1e3;
    println!("corpus: {}", root.display());
    println!(
        "files: {}  bytes: {total_bytes} ({mb:.2} MB)  tokens: {tokens}",
        files.len()
    );
    println!("modules: {modules}  functions: {functions}  tests: {tests}");
    println!(
        "files with tree-sitter error/missing nodes: {} (error nodes: {error_nodes})",
        error_files.len()
    );
    for (p, e, m) in error_files.iter().take(20) {
        println!("  {} errors={e} missing={m}", p.display());
    }
    println!("floors (best of {runs}, {ncpu} threads where parallel):");
    println!("  raw walk (serial read_dir): {:.3} ms", ms(walk_floor));
    println!(
        "  read + 1 byte scan:         {:.3} ms ({:.0} MB/s)  [A-10 floor]",
        ms(read_floor),
        mb / read_floor
    );
    println!(
        "  walk + read + scan:         {:.3} ms  [A-10b floor]",
        ms(floor)
    );
    println!("single thread, preloaded text:");
    println!(
        "  tree-sitter parse+extract: {:.1} ms ({:.1} MB/s)",
        ms(ts_single),
        mb / ts_single
    );
    println!(
        "  scanner:                   {:.2} ms ({:.0} MB/s)",
        ms(scan_single),
        mb / scan_single
    );
    println!(
        "  scanner tokenizer only:    {:.2} ms ({:.0} MB/s, {:.1} ns/token)",
        ms(lex_single),
        mb / lex_single,
        lex_single * 1e9 / tokens as f64
    );
    for (name, secs, st) in [
        ("scanner", scan_cold, &scan_stats),
        ("tree-sitter", ts_cold, &ts_stats),
    ] {
        println!(
            "index_workspace [{name}] ({} threads): total {:.2} ms (walk {:.2}, parse {:.2}, merge {:.2}); rows {}",
            st.threads,
            ms(secs),
            ms(st.walk.as_secs_f64()),
            ms(st.parse.as_secs_f64()),
            ms(st.merge.as_secs_f64()),
            st.rows
        );
        println!(
            "  achieved / A-10b floor: {:.2}x   achieved / A-10 floor: {:.2}x",
            secs / floor,
            secs / read_floor
        );
    }
}
