//! Timing harness for the structural index (ticket A-10; interim until A-02's harness, see
//! ADR 0012). Run in release:
//!
//! ```text
//! cargo run --release -p ide-index --example bench_index              # testgen 3k, 50k
//! cargo run --release -p ide-index --example bench_index -- 400 --fixtures
//! ```
//!
//! `--fixtures` uses the A-03 fixtures instead (`fixtures/support/elixir_gen.rs`:
//! `parse-3k`, `large-file-10k`, `large-file`, `large-file-200k`; generated in memory,
//! byte-identical to `cargo xtask fixtures fetch`).
//!
//! Reports p50/p95/p99 per operation on generated 3k- and 50k-line files:
//! single-character edit + incremental reparse + symbols (budget `index.reparse` p95 ≤ 2 ms
//! on the 3k-line file), reparse alone, the editor's whole keystroke path (ADR 0150), the
//! typing-pause refresh (edit-local, ADR 0201) and the full extraction, a 60-line highlight
//! window, and `tree-sitter-highlight` on the same file for comparison.

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::time::{Duration, Instant};

#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use ide_index::{HighlightSpan, Highlighter, ParsedFile, testgen};

fn stats(name: &str, mut samples: Vec<Duration>, budget_ms: Option<f64>) {
    samples.sort_unstable();
    let pct = |p: f64| {
        let i = ((samples.len() as f64 - 1.0) * p).round() as usize;
        samples[i].as_secs_f64() * 1e3
    };
    let (p50, p95, p99) = (pct(0.50), pct(0.95), pct(0.99));
    let budget = budget_ms.map_or(String::new(), |b| {
        format!(
            "  budget p95 ≤ {b} ms: {}",
            if p95 <= b { "PASS" } else { "FAIL" }
        )
    });
    println!(
        "{name:<74} n={:<5} p50 {p50:>8.3} ms  p95 {p95:>8.3} ms  p99 {p99:>8.3} ms{budget}",
        samples.len()
    );
}

fn time<F: FnMut()>(iters: usize, mut f: F) -> Vec<Duration> {
    for _ in 0..iters.min(20) {
        f();
    }
    (0..iters)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect()
}

/// Byte offset of a plain identifier character near `frac` of the file (inside a
/// function body, not a string), so the edit is a typical keystroke.
fn edit_site(text: &str, frac: f64) -> usize {
    let target = (text.len() as f64 * frac) as usize;
    // testgen: inside `map`; elixir_gen: two bytes into the function after a pipe.
    match text[..target].rfind("    |> map(") {
        Some(from) => from + "    |> ma".len(),
        None => {
            text[..target]
                .rfind("    |> ")
                .expect("generated text has pipelines")
                + "    |> ".len()
                + 2
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let iters = args.iter().find_map(|s| s.parse().ok()).unwrap_or(400usize);
    let files: Vec<(String, String)> = if args.iter().any(|a| a == "--fixtures") {
        elixir_gen::ALL
            .iter()
            .map(|s| (s.name.to_string(), elixir_gen::generate(s)))
            .collect()
    } else {
        [3_000usize, 50_000]
            .iter()
            .map(|&n| (format!("testgen {n}"), testgen::large_file(n)))
            .collect()
    };
    for (name, text) in files {
        let nlines = text.lines().count();
        let lines = if nlines < 3_500 { 3_000 } else { nlines };
        // Keystroke reparses on the 50k/200k fixtures take 0.1–1 s each (docs/perf/
        // a-03-fixtures.md): fewer iterations there.
        let iters = match nlines {
            0..20_000 => iters,
            20_000..100_000 => iters.min(40),
            _ => iters.min(10),
        };
        println!("\n== {name}: {nlines} lines, {} bytes", text.len());

        let samples = time(iters.min(if nlines > 100_000 { 10 } else { 50 }), || {
            std::hint::black_box(ParsedFile::new(text.clone()));
        });
        stats("cold parse + extract (ParsedFile::new)", samples, None);

        let budget = (lines == 3_000).then_some(2.0);
        for (label, frac) in [("start", 0.02), ("middle", 0.5), ("end", 0.98)] {
            let mut f = ParsedFile::new(text.clone());
            let at = edit_site(&text, frac);
            let mut inserted = false;
            let samples = time(iters, || {
                if inserted {
                    f.edit(at, at + 1, "");
                } else {
                    f.edit(at, at, "x");
                }
                inserted = !inserted;
            });
            stats(
                &format!("edit 1 char @{label}: reparse + re-extract"),
                samples,
                budget,
            );
        }

        let mut f = ParsedFile::new(text.clone());
        let at = edit_site(&text, 0.5);
        let mut inserted = false;
        let samples = time(iters, || {
            if inserted {
                f.edit_deferred(at, at + 1, "");
            } else {
                f.edit_deferred(at, at, "x");
            }
            inserted = !inserted;
        });
        stats(
            "edit 1 char @middle: incremental reparse only",
            samples,
            None,
        );

        // The editor's keystroke path (B-02, ADR 0150; ide-ui `editor/syntax.rs`): reparse
        // the tree only, folds for the edited lines, the visible window's highlighting, the
        // bracket pair and auto-pair context at the cursor. Symbols wait for a pause.
        let mut f = ParsedFile::new(text.clone());
        let mut h = Highlighter::new();
        let mut out: Vec<HighlightSpan> = Vec::new();
        let mut folds = Vec::new();
        let mut inserted = false;
        let samples = time(iters, || {
            if inserted {
                f.edit_deferred(at, at + 1, "");
            } else {
                f.edit_deferred(at, at, "x");
            }
            inserted = !inserted;
            let line = f.pos(at).line;
            f.folds_into(line..=line, &mut folds);
            let first = line.saturating_sub(30);
            let r0 = f.lines().line_start(first).unwrap() as usize;
            let r1 = f
                .lines()
                .line_start(first + 60)
                .map_or(f.text().len(), |b| b as usize);
            h.highlight(&f, r0..r1, &mut out);
            std::hint::black_box((f.matching_pair(at), f.context_at(at), out.len()));
        });
        stats(
            "keystroke, editor path (reparse, folds, 60-line highlight, pair, context)",
            samples,
            None,
        );

        // Typing paused: the editor refreshes symbols and the outline. After keystrokes in a
        // body the refresh is edit-local (ADR 0201); the full extraction is the fallback.
        let mut rows = Vec::new();
        let samples: Vec<Duration> = (0..iters)
            .map(|i| {
                if i % 2 == 0 {
                    f.edit_deferred(at, at, "x");
                } else {
                    f.edit_deferred(at, at + 1, "");
                }
                let t = Instant::now();
                f.refresh_symbols();
                f.outline_into(&mut rows);
                t.elapsed()
            })
            .collect();
        stats(
            "pause: refresh_symbols + outline (after a body edit)",
            samples,
            None,
        );
        let samples = time(iters, || {
            f.bench_reextract();
            f.outline_into(&mut rows);
        });
        stats(
            "full symbol extraction + outline (open, reload, fallback)",
            samples,
            None,
        );

        let f = ParsedFile::new(text.clone());
        let mut h = Highlighter::new();
        let mut out: Vec<HighlightSpan> = Vec::new();
        let start_line = (nlines / 2) as u32;
        let r0 = f.lines().line_start(start_line).unwrap() as usize;
        let r1 = f.lines().line_start(start_line + 60).unwrap() as usize;
        let samples = time(iters, || {
            h.highlight(&f, r0..r1, &mut out);
            std::hint::black_box(&out);
        });
        stats(
            &format!("highlight 60-line window ({} bytes)", r1 - r0),
            samples,
            None,
        );
        println!("    spans in window: {}", out.len());

        if lines == 3_000 {
            use tree_sitter_highlight::{HighlightConfiguration, Highlighter as TsHighlighter};
            let names: Vec<String> = [
                "keyword",
                "function",
                "module",
                "string",
                "comment",
                "number",
                "constant",
                "operator",
                "variable",
                "attribute",
                "property",
                "punctuation",
                "embedded",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            let mut cfg = HighlightConfiguration::new(
                ide_index::elixir_language(),
                "elixir",
                tree_sitter_elixir::HIGHLIGHTS_QUERY,
                "",
                "",
            )
            .unwrap();
            cfg.configure(&names);
            let mut th = TsHighlighter::new();
            let samples = time(iters.min(50), || {
                let evs = th
                    .highlight(&cfg, text.as_bytes(), None, None, |_| None)
                    .unwrap();
                let n = evs.filter(|e| e.is_ok()).count();
                std::hint::black_box(n);
            });
            stats(
                "tree-sitter-highlight, whole file (no range API)",
                samples,
                None,
            );
        }
    }
}
