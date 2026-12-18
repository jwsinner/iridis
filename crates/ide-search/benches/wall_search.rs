//! Wall-clock benchmarks (criterion; `cargo xtask bench wall`, authoritative only on the
//! reserved-core runner, perf/machines.md): quick-open first results on the 50k set
//! (`search.quickopen`) and project search over files on disk (`search.project`; the
//! ripgrep comparison itself is `examples/search_report.rs`).

#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/synth.rs"]
mod synth;

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use ide_search::{CancelToken, CandidateKind, Candidates, ProjectSearch, QuickOpen, SearchQuery};

fn quickopen(c: &mut Criterion) {
    let mut set = Candidates::new();
    for s in synth::paths(20_000, 1) {
        set.push(CandidateKind::Path, &s);
    }
    for s in synth::symbols(30_000, 2) {
        set.push(CandidateKind::Symbol, &s);
    }
    let mut qo = QuickOpen::new(200);
    c.bench_function("quickopen/first_key_50k", |b| {
        b.iter(|| {
            qo.update(&set, "");
            black_box(qo.update(&set, black_box("a")).len())
        })
    });
    c.bench_function("quickopen/typing_accoun_50k", |b| {
        b.iter(|| {
            qo.update(&set, "");
            for n in 1..=6 {
                black_box(qo.update(&set, &"accoun"[..n]).len());
            }
        })
    });
}

fn project(c: &mut Criterion) {
    let dir = std::env::temp_dir().join(format!("ide-search-wall-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut r = synth::Rng::new(3);
    let mut files: Vec<PathBuf> = Vec::new();
    for (i, p) in synth::paths(2_000, 5).iter().enumerate() {
        let path = dir.join(format!("{i}_{}", p.replace('/', "_")));
        let mut body = String::new();
        for _ in 0..200 {
            body.push_str("  def ");
            body.push_str(r.word());
            body.push_str("(x), do: ");
            body.push_str(r.word());
            body.push_str("(x)\n");
        }
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, body).unwrap();
        files.push(path);
    }
    let q = SearchQuery::literal("registration").compile().unwrap();
    c.bench_function("project/literal_2000_files", |b| {
        b.iter(|| ProjectSearch::new(&q, &files).run(&CancelToken::new(), |b| drop(black_box(b))))
    });
    let _ = std::fs::remove_dir_all(&dir);
}

criterion_group!(benches, quickopen, project);
criterion_main!(benches);
