//! `edit.open` core share on the A-03 large-file fixtures (docs/perf/a-03-fixtures.md):
//! read from the page cache, decode, stamp and build the rope (`open_headless`), or adopt
//! the editor's rope (`open_viewed`), against a raw `fs::read` floor. Wall clock,
//! informational on a shared machine; the gates are `instr_doc` and `wall_doc`.
//!
//! ```text
//! cargo run --release -p ide-doc --example open_report [-- RUNS]
//! ```
//!
//! Uses `large-file-10k` (the `edit.open` budget fixture), `large-file` (50k) and
//! `large-file-200k` from the fixture cache when fetched (`cargo xtask fixtures fetch`),
//! otherwise writes the same bytes (`fixtures/support/elixir_gen.rs`) to a temp file.

#![allow(clippy::disallowed_macros)] // HOT-OK: measurement tool, not a hot path

#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;
#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::path::PathBuf;
use std::time::Instant;

use ide_doc::{DocStore, LoadedFile, Rope};

fn pct(mut v: Vec<f64>) -> (f64, f64, f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    (at(0.5), at(0.95), v[0], *v.last().unwrap())
}

fn time(runs: usize, mut f: impl FnMut()) -> (f64, f64, f64, f64) {
    for _ in 0..runs.min(10) {
        f();
    }
    pct((0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect())
}

fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);
    let tmp = std::env::temp_dir().join(format!("ide-doc-open-{}", std::process::id()));
    println!("| fixture | lines | bytes | source | op | p50 ms | p95 ms | min ms | max ms |");
    println!("|---|---:|---:|---|---|---:|---:|---:|---:|");
    for spec in [
        elixir_gen::LARGE_FILE_10K,
        elixir_gen::LARGE_FILE,
        elixir_gen::LARGE_FILE_200K,
    ] {
        let cached = fixture_paths::cache_dir().join(spec.name).join(spec.file);
        let text = elixir_gen::generate(&spec);
        let (file, source): (PathBuf, &str) =
            if std::fs::read(&cached).is_ok_and(|b| b == text.as_bytes()) {
                (cached, "fixture cache")
            } else {
                std::fs::create_dir_all(&tmp).unwrap();
                let p = tmp.join(spec.file);
                std::fs::write(&p, &text).unwrap();
                (p, "temp (generated)")
            };
        let view = Rope::from_str(&text);
        let n = if text.len() > 4_000_000 {
            runs / 4
        } else {
            runs
        }
        .max(10);
        let rows = [
            (
                "floor: fs::read",
                time(n, || {
                    drop(std::hint::black_box(std::fs::read(&file).unwrap()))
                }),
            ),
            (
                "open_headless",
                time(n, || {
                    let mut s = DocStore::new();
                    let f = LoadedFile::read(&file).unwrap();
                    std::hint::black_box(s.open_file(f));
                }),
            ),
            (
                "open_viewed",
                time(n, || {
                    let mut s = DocStore::new();
                    let f = LoadedFile::read(&file).unwrap();
                    std::hint::black_box(s.open_viewed(f, &view).unwrap());
                }),
            ),
            (
                "rope_build_editor_side",
                time(n, || drop(std::hint::black_box(Rope::from_str(&text)))),
            ),
        ];
        for (op, (p50, p95, min, max)) in rows {
            println!(
                "| {} | {} | {} | {source} | {op} | {p50:.3} | {p95:.3} | {min:.3} | {max:.3} |",
                spec.name,
                text.lines().count(),
                text.len()
            );
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
