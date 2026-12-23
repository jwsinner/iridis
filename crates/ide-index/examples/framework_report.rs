//! Framework facts build cost (C-23): cold build, then a rebuild with nothing changed, on a
//! project directory. Prints counts and timings; `--routes` lists the static routes.
//!
//! Usage: `cargo run --release -p ide-index --example framework_report -- <project> [--routes] [--check FILE] [--runs N]`
//!
//! With `IRIDIS_PERF_SAMPLES=<file>` it also writes every timing there as
//! `{"metrics": {"framework.build": [ms, …], "framework.rebuild": [ms, …]}}`: the
//! `framework-phoenix` perf-e2e scenario's samples (ADR 0930; budgets `framework.build`
//! and `framework.rebuild` on phoenix-with-deps).

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::path::PathBuf;
use std::time::Instant;

use ide_index::framework::FrameworkFacts;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("usage: framework_report <project>"));
    let rest: Vec<String> = args.collect();
    let list = rest.iter().any(|a| a == "--routes");
    let runs: usize = rest
        .iter()
        .position(|a| a == "--runs")
        .and_then(|i| rest.get(i + 1))
        .and_then(|n| n.parse().ok())
        .unwrap_or(10);
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    let mut last = None;
    for _ in 0..runs {
        let t = Instant::now();
        let f = FrameworkFacts::build(&root, None);
        cold.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        let g = FrameworkFacts::build(&root, Some(&f));
        warm.push(t.elapsed().as_secs_f64() * 1000.0);
        last = Some(g);
    }
    let f = last.unwrap();
    if let Some(out) = std::env::var_os("IRIDIS_PERF_SAMPLES").filter(|v| !v.is_empty()) {
        let list = |v: &[f64]| {
            v.iter()
                .map(|x| format!("{x:.4}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let json = format!(
            "{{\"metrics\":{{\"framework.build\":[{}],\"framework.rebuild\":[{}]}}}}\n",
            list(&cold),
            list(&warm)
        );
        std::fs::write(&out, json).expect("writable samples file");
    }
    cold.sort_by(f64::total_cmp);
    warm.sort_by(f64::total_cmp);
    let routes: usize = f.routers().iter().map(|(_, r)| r.routes.len()).sum();
    let unsure = f
        .routers()
        .iter()
        .flat_map(|(_, r)| r.routes.iter())
        .filter(|r| r.unsure.is_some() || r.in_dev != Some(true))
        .count();
    let components: usize = f
        .files
        .iter()
        .flat_map(|x| x.modules.iter())
        .map(|m| m.components.len())
        .sum();
    println!(
        "{}: adapters {:?}\n  files {} parsed {} | routers {} routes {} (unsure or conditional {}) sockets {} | components {} schemas {} migrations {} ~p uses {}",
        root.display(),
        f.adapters,
        f.stats.files,
        f.files.iter().filter(|x| x.parsed).count(),
        f.routers().len(),
        routes,
        unsure,
        f.sockets().len(),
        components,
        f.schemas().len(),
        f.migrations().len(),
        f.verified_uses().count(),
    );
    let med = |v: &[f64]| v[v.len() / 2];
    let p95 = |v: &[f64]| v[((v.len() as f64 - 1.0) * 0.95).round() as usize];
    println!(
        "  cold build: median {:.2} ms, p95 {:.2}, min {:.2}, max {:.2} ({} runs)\n  unchanged rebuild: median {:.2} ms, p95 {:.2}, min {:.2}, max {:.2}",
        med(&cold),
        p95(&cold),
        cold[0],
        cold[cold.len() - 1],
        runs,
        med(&warm),
        p95(&warm),
        warm[0],
        warm[warm.len() - 1]
    );
    if list {
        for (_, r) in f.routers() {
            for x in &r.routes {
                println!(
                    "  {:7} {:50} {} {}{}",
                    x.verb,
                    x.path,
                    x.label(),
                    x.condition.as_deref().unwrap_or(""),
                    x.unsure
                        .as_deref()
                        .map(|u| format!(" [{u}]"))
                        .unwrap_or_default()
                );
            }
        }
    }
    if let Some(file) = rest
        .iter()
        .position(|a| a == "--check")
        .and_then(|i| rest.get(i + 1))
    {
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).expect("readable file");
        let lines: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        for p in f.check_heex(&path, &text) {
            let line = lines.partition_point(|&s| s <= p.range.0 as usize);
            println!("  {file}:{line}: {} ({})", p.message, p.code);
        }
    }
}
