//! Instruction counts for the steady-state structural-index operations on the generated
//! 3k-line file (budget `index.reparse`; ADR 0012 hands these scenarios to the A-02 harness).
//! Run with `cargo xtask bench instr --package ide-index`. Parsing the file happens in setup
//! and is not counted.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;
use std::ops::Range;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_index::{HighlightSpan, Highlighter, ParsedFile, testgen};

/// The parsed 3k-line file and the byte offset of a typical keystroke in the middle.
fn parsed_3k() -> (ParsedFile, usize) {
    let text = testgen::large_file(3_000);
    let target = text.len() / 2;
    let at = text[..target]
        .rfind("    |> map(")
        .expect("generated text has pipelines")
        + "    |> ma".len();
    (ParsedFile::new(text), at)
}

#[library_benchmark]
#[bench::middle_3k(setup = parsed_3k)]
fn reparse_one_char((mut f, at): (ParsedFile, usize)) -> ParsedFile {
    f.edit(at, at, "x");
    black_box(f)
}

#[library_benchmark]
#[bench::middle_3k(setup = parsed_3k)]
fn reparse_deferred_one_char((mut f, at): (ParsedFile, usize)) -> ParsedFile {
    f.edit_deferred(at, at, "x");
    black_box(f)
}

#[library_benchmark]
#[bench::whole_3k(setup = parsed_3k)]
fn extract((mut f, _): (ParsedFile, usize)) -> ParsedFile {
    f.bench_reextract();
    black_box(f)
}

type HighlightInput = (ParsedFile, Range<usize>, Highlighter, Vec<HighlightSpan>);

/// A 60-line window in the middle, with the highlighter's buffers already warm: the steady
/// state is what's measured.
fn highlight_setup() -> HighlightInput {
    let (f, _) = parsed_3k();
    let mid = (f.lines().line_count() / 2) as u32;
    let r0 = f.lines().line_start(mid).unwrap() as usize;
    let r1 = f.lines().line_start(mid + 60).unwrap() as usize;
    let mut h = Highlighter::new();
    let mut out = Vec::new();
    h.highlight(&f, r0..r1, &mut out);
    (f, r0..r1, h, out)
}

#[library_benchmark]
#[bench::window_60_lines(setup = highlight_setup)]
fn highlight((f, range, mut h, mut out): HighlightInput) -> usize {
    h.highlight(&f, range, &mut out);
    black_box(out.len())
}

library_benchmark_group!(
    name = index,
    benchmarks = [
        reparse_one_char,
        reparse_deferred_one_char,
        extract,
        highlight
    ]
);
main!(library_benchmark_groups = index);
