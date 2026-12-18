//! Parse-conformance corpus run and cold-index measurement (ticket A-10).
//!
//! Usage (release build for meaningful numbers):
//!
//! ```text
//! IRIDIS_CORPUS=/path/to/elixir-src cargo run --release -p ide-index --example corpus
//! cargo run --release -p ide-index --example corpus -- /path/to/elixir-src [--threads N]
//! ```
//!
//! Reports, for every `.ex`/`.exs` file under the path: parse without panics, files with
//! error nodes, and timings for (1) the read-only floor (read every file + one byte scan),
//! (2) single-thread parse + extract, (3) `index_workspace` with N threads, and
//! achieved ÷ floor.

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::io::Read;
use std::path::PathBuf;
use std::time::Instant;

use ide_index::{FileIndexer, IndexOptions, index_workspace, list_sources};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root: Option<PathBuf> = std::env::var_os("IRIDIS_CORPUS").map(PathBuf::from);
    let mut threads = 0usize;
    let mut runs = 5usize;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--threads" => threads = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--runs" => runs = args.next().and_then(|v| v.parse().ok()).unwrap_or(5),
            _ => root = Some(PathBuf::from(a)),
        }
    }
    let root = root.expect("pass a corpus path or set IRIDIS_CORPUS");
    let files = list_sources(&root, true).expect("walk corpus");
    let ncpu = std::thread::available_parallelism().map_or(1, |n| n.get());

    // (1) Floor: read every file into a reused buffer and scan each byte once (newline
    // count), on all cores. This is the "touch every byte once" lower bound for any
    // indexer on this machine with a warm page cache.
    let mut best_floor = f64::MAX;
    let mut total_bytes = 0u64;
    for _ in 0..runs {
        let t = Instant::now();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let bytes: u64 = std::thread::scope(|s| {
            let hs: Vec<_> = (0..ncpu)
                .map(|_| {
                    s.spawn(|| {
                        let mut buf = Vec::with_capacity(1 << 20);
                        let mut n = 0u64;
                        let mut lines = 0usize;
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((p, _)) = files.get(i) else { break };
                            buf.clear();
                            if let Ok(mut f) = std::fs::File::open(p) {
                                let _ = f.read_to_end(&mut buf);
                            }
                            lines += buf.iter().filter(|&&b| b == b'\n').count();
                            n += buf.len() as u64;
                        }
                        std::hint::black_box(lines);
                        n
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).sum()
        });
        total_bytes = bytes;
        best_floor = best_floor.min(t.elapsed().as_secs_f64());
    }

    // (2) Single-thread parse + extract; conformance checks.
    let mut ix = FileIndexer::new();
    let mut buf = Vec::new();
    let mut error_files = Vec::new();
    let mut error_nodes = 0u64;
    let mut functions = 0usize;
    let mut modules = 0usize;
    let mut tests = 0usize;
    let t = Instant::now();
    for (p, _) in &files {
        buf.clear();
        std::fs::File::open(p)
            .and_then(|mut f| f.read_to_end(&mut buf))
            .expect("read");
        let s = ix.index(&buf);
        modules += s.modules.len();
        functions += s.functions.len();
        tests += s.tests.len();
        if s.error_nodes > 0 || s.missing_nodes > 0 {
            error_nodes += s.error_nodes as u64;
            error_files.push((p.clone(), s.error_nodes, s.missing_nodes));
        }
    }
    let single = t.elapsed().as_secs_f64();

    // (3) Parallel cold index (best of N).
    let mut best_par = f64::MAX;
    let mut stats = None;
    for _ in 0..runs {
        let w = index_workspace(
            &root,
            &IndexOptions {
                include_deps: true,
                threads,
                ..IndexOptions::default()
            },
        )
        .expect("index");
        let secs = w.stats.total.as_secs_f64();
        if secs < best_par {
            best_par = secs;
            stats = Some(w.stats);
        }
    }
    let stats = stats.expect("at least one run");

    let mb = total_bytes as f64 / 1e6;
    println!("corpus: {}", root.display());
    println!(
        "files: {}  bytes: {} ({mb:.2} MB)",
        files.len(),
        total_bytes
    );
    println!("modules: {modules}  functions: {functions}  tests: {tests}");
    println!(
        "files with error/missing nodes: {} (error nodes: {error_nodes})",
        error_files.len()
    );
    for (p, e, m) in error_files.iter().take(20) {
        println!("  {} errors={e} missing={m}", p.display());
    }
    println!(
        "floor (read + 1 byte scan, {ncpu} threads, best of {runs}): {:.2} ms  ({:.0} MB/s)",
        best_floor * 1e3,
        mb / best_floor
    );
    println!(
        "single-thread parse+extract: {:.1} ms  ({:.1} MB/s)",
        single * 1e3,
        mb / single
    );
    println!(
        "index_workspace ({} threads, best of {runs}): total {:.1} ms (walk {:.1}, parse {:.1}, merge {:.1}); rows {}",
        stats.threads,
        best_par * 1e3,
        stats.walk.as_secs_f64() * 1e3,
        stats.parse.as_secs_f64() * 1e3,
        stats.merge.as_secs_f64() * 1e3,
        stats.rows
    );
    println!("achieved / floor: {:.1}x", best_par / best_floor);
}
