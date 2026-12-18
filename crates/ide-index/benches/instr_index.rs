//! Instruction counts for the steady-state structural-index operations (budget
//! `index.reparse`; ADR 0012 hands these scenarios to the A-02 harness). Run with
//! `cargo xtask bench instr --package ide-index`. Parsing the file happens in setup and is not
//! counted.
//!
//! Inputs: `ide_index::testgen` (A-10's 3k-line file, few `case` blocks), and the A-03
//! generator (`fixtures/support/elixir_gen.rs`, deterministic): the `parse-3k` and
//! `large-file-10k` fixtures and the case-heavy stress shape whose reparse was superlinear
//! before ADR 0200.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

// Its `#[cfg(test)]` module imports unused items when built without the test harness.
#[allow(unused_imports)]
#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use std::hint::black_box;
use std::ops::Range;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_index::{Fold, HighlightSpan, Highlighter, ParsedFile, TextContext, TextEdit, testgen};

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

/// A generated fixture, parsed, with a keystroke site two bytes into the function called
/// after a pipe in the middle of the file (as `examples/bench_index.rs --fixtures` edits).
fn parsed_fixture(spec: &elixir_gen::Spec) -> (ParsedFile, usize) {
    let text = elixir_gen::generate(spec);
    let at = text[..text.len() / 2]
        .rfind("    |> ")
        .expect("generated text has pipelines")
        + "    |> ".len()
        + 2;
    (ParsedFile::new(text), at)
}

fn fixture_3k() -> (ParsedFile, usize) {
    parsed_fixture(&elixir_gen::PARSE_3K)
}

fn fixture_10k() -> (ParsedFile, usize) {
    parsed_fixture(&elixir_gen::LARGE_FILE_10K)
}

/// 1,000 `def … do case … end end` functions (6k lines); the keystroke renames the middle one.
fn case_heavy_1000() -> (ParsedFile, usize) {
    let text = elixir_gen::case_heavy(1_000);
    let at = text
        .match_indices("  def f")
        .nth(500)
        .expect("1000 functions")
        .0
        + "  def f".len();
    (ParsedFile::new(text), at)
}

#[library_benchmark]
#[bench::middle_3k(setup = parsed_3k)]
#[bench::fixture_parse_3k(setup = fixture_3k)]
fn reparse_one_char((mut f, at): (ParsedFile, usize)) -> ParsedFile {
    f.edit(at, at, "x");
    black_box(f)
}

#[library_benchmark]
#[bench::middle_3k(setup = parsed_3k)]
#[bench::fixture_parse_3k(setup = fixture_3k)]
#[bench::fixture_large_file_10k(setup = fixture_10k)]
#[bench::case_heavy_1000(setup = case_heavy_1000)]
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

/// The first 60 lines of `f`.
fn first_screen(f: &ParsedFile) -> Range<usize> {
    0..f.lines()
        .line_start(60)
        .map_or(f.text().len(), |b| b as usize)
}

/// The `~H`-heavy LiveView component fixture, whole, highlighter warm (HEEx trees cached).
fn heex_setup() -> HighlightInput {
    let f = ParsedFile::new(include_str!("../../../fixtures/parse/heex_component.ex"));
    let range = 0..f.text().len();
    let mut h = Highlighter::new();
    let mut out = Vec::new();
    h.highlight(&f, range.clone(), &mut out);
    (f, range, h, out)
}

#[library_benchmark]
#[bench::window_60_lines(setup = highlight_setup)]
#[bench::heex_component(setup = heex_setup)]
fn highlight((f, range, mut h, mut out): HighlightInput) -> HighlightInput {
    h.highlight(&f, range.clone(), &mut out);
    // Returned, so dropping the parsed file is not counted.
    black_box((f, range, h, out))
}

/// Parsed in setup (the grammar is loaded); nothing of the highlighter exists yet.
fn cold_setup() -> ParsedFile {
    fixture_3k().0
}

// Startup (ticket P-05): the first highlight in a process, from nothing: whatever the
// highlighter prepares once per process, plus the first screen of `parse-3k`.
#[library_benchmark]
#[bench::first_screen_3k(setup = cold_setup)]
fn highlight_cold(f: ParsedFile) -> (ParsedFile, Highlighter, Vec<HighlightSpan>) {
    let mut h = Highlighter::new();
    let mut out = Vec::new();
    h.highlight(&f, first_screen(&f), &mut out);
    black_box((f, h, out))
}

type KeystrokeInput = (
    ParsedFile,
    usize,
    Highlighter,
    Vec<HighlightSpan>,
    Vec<Fold>,
);

/// The editor's per-keystroke work (ide-ui `editor/syntax.rs`, ADR 0150) on `parse-3k`, with
/// the highlighter's and the folds' buffers warm.
fn keystroke_setup() -> KeystrokeInput {
    let (f, at) = fixture_3k();
    let mut h = Highlighter::new();
    let mut spans = Vec::new();
    let mut folds = Vec::new();
    let line = f.pos(at).line;
    f.folds_into(line..=line, &mut folds);
    h.highlight(&f, window(&f, line), &mut spans);
    (f, at, h, spans, folds)
}

/// The 60 lines around `line`.
fn window(f: &ParsedFile, line: u32) -> Range<usize> {
    let first = line.saturating_sub(30);
    let r0 = f.lines().line_start(first).unwrap_or(0) as usize;
    let r1 = f
        .lines()
        .line_start(first + 60)
        .map_or(f.text().len(), |b| b as usize);
    r0..r1
}

#[library_benchmark]
#[bench::fixture_parse_3k(setup = keystroke_setup)]
fn keystroke_editor_path(
    (mut f, at, mut h, mut spans, mut folds): KeystrokeInput,
) -> (usize, usize, bool, TextContext) {
    f.edit_deferred(at, at, "x");
    let line = f.pos(at).line;
    f.folds_into(line..=line, &mut folds);
    h.highlight(&f, window(&f, line), &mut spans);
    let pair = f.matching_pair(at + 1).is_some();
    black_box((spans.len(), folds.len(), pair, f.context_at(at + 1)))
}

/// A whole-file reformat of `large-file-10k` (P-08, ADR 0431): the file with a third of its
/// lines disturbed (indentation removed on five lines in fifteen, `", "` doubled on two, as
/// `ide-lsp`'s `format_overhead` example), and the edits that restore it, one per changed
/// line, sorted, in the disturbed text's coordinates.
type BulkInput = (ParsedFile, Vec<(usize, usize, String)>);

fn bulk_setup() -> BulkInput {
    let formatted = elixir_gen::generate(&elixir_gen::LARGE_FILE_10K);
    let mut disturbed = String::with_capacity(formatted.len());
    let mut edits = Vec::new();
    for (i, line) in formatted.split_inclusive('\n').enumerate() {
        let changed = match i % 15 {
            0 | 3 | 6 | 9 | 12 if line.starts_with(' ') => Some(line.trim_start().to_owned()),
            5 | 10 if line.contains(", ") => Some(line.replace(", ", ",  ")),
            _ => None,
        };
        let at = disturbed.len();
        match changed {
            Some(c) => {
                disturbed.push_str(&c);
                edits.push((at, disturbed.len(), line.to_owned()));
            }
            None => disturbed.push_str(line),
        }
    }
    (ParsedFile::new(disturbed), edits)
}

fn text_edits(edits: &[(usize, usize, String)]) -> Vec<TextEdit<'_>> {
    edits
        .iter()
        .map(|(s, e, t)| TextEdit {
            start: *s,
            old_end: *e,
            new_text: t,
        })
        .collect()
}

/// The UI thread's share of a bulk edit since ADR 0431: text, line index and tree moved in
/// one pass, no parse (that runs on a worker).
#[library_benchmark]
#[bench::reformat_10k(setup = bulk_setup)]
fn bulk_detached((mut f, edits): BulkInput) -> (ParsedFile, ide_index::Reparse) {
    // The visible lines: 60 around the middle (as the editor's last highlighted range).
    let focus = window(&f, f.lines().line_count() as u32 / 2);
    let job = f.edit_disjoint_detached(&text_edits(&edits), Some(focus));
    black_box((f, job))
}

/// The same edits applied in one pass and reparsed once on this thread.
#[library_benchmark]
#[bench::reformat_10k(setup = bulk_setup)]
fn bulk_disjoint_deferred((mut f, edits): BulkInput) -> ParsedFile {
    f.edit_disjoint_deferred(&text_edits(&edits));
    black_box(f)
}

/// The path before ADR 0431 (ADR 0361's split): each edit moves the rest of the text, last
/// first, then one reparse.
#[library_benchmark]
#[bench::reformat_10k(setup = bulk_setup)]
fn bulk_many_deferred((mut f, edits): BulkInput) -> ParsedFile {
    let mut e = text_edits(&edits);
    e.reverse();
    f.edit_many_deferred(&e);
    black_box(f)
}

library_benchmark_group!(
    name = index,
    benchmarks = [
        reparse_one_char,
        reparse_deferred_one_char,
        extract,
        highlight,
        highlight_cold,
        keystroke_editor_path,
        bulk_detached,
        bulk_disjoint_deferred,
        bulk_many_deferred
    ]
);
main!(library_benchmark_groups = index);
