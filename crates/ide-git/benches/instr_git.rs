//! Instruction counts for the keystroke path: updating gutter change markers after one
//! edit in the `large-file-10k` fixture (10,000+ lines) with 20 hunks already present
//! (docs/perf/c-09-git.md, ADR 0221). Run with `cargo xtask bench instr --package ide-git`.
//!
//! Each benchmark measures `LineMarkers::update` only: the rope edit happens in setup
//! (ide-doc's benchmarks count that), as it does in the editor before the markers run.
//! `recompute_whole_file` and `base_lines_10k` are the one-off costs (opening a file, the
//! base changing) for comparison.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/markers_fixture.rs"]
mod markers_fixture;

use std::hint::black_box;
use std::sync::Arc;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_doc::Rope;
use ide_git::{BaseLines, ByteChange, LineMarkers};
use markers_fixture::*;

type Case = (LineMarkers, Rope, ByteChange);

/// Applies `f`'s edit to the rope only; the update is what gets measured.
fn case(f: impl FnOnce(&LineMarkers, &Rope) -> (usize, usize, &'static str)) -> Case {
    let (_b, mut rope, mut m) = setup();
    // Warm the reused buffers the way a typing session has.
    let row = quiet_row(&m);
    let at = mid_row(&rope, row);
    edit(&mut m, &mut rope, at, at, "w\n");
    edit(&mut m, &mut rope, at, at + 2, "");
    let (s, e, ins) = f(&m, &rope);
    let old = rope.len();
    if e > s {
        rope.remove(s..e);
    }
    rope.insert(s, ins);
    (m, rope, ByteChange::from_edits(old, [(s, e, ins.len())]))
}

fn char_in_unchanged_line() -> Case {
    case(|m, r| {
        let at = mid_row(r, quiet_row(m));
        (at, at, "x")
    })
}

fn char_in_changed_line() -> Case {
    case(|m, r| {
        let h = m.hunks()[m.hunks().len() / 2];
        let row = if h.row_end > h.row_start {
            h.row_start
        } else {
            h.row_start.saturating_sub(1)
        };
        let at = mid_row(r, row as usize);
        (at, at, "x")
    })
}

fn enter_mid_line() -> Case {
    case(|m, r| {
        let at = mid_row(r, quiet_row(m));
        (at, at, "\n")
    })
}

fn join_lines() -> Case {
    case(|m, r| {
        let row = quiet_row(m);
        let at = r.line_to_byte_idx(row + 1, ide_doc::ropey::LineType::LF) - 1;
        (at, at + 1, "")
    })
}

const PASTE: &str = "  def pasted(x) do\n    x\n  end\n\n  def more(y), do: y * 2\n";

fn paste_50_lines() -> Case {
    case(|m, r| {
        let at = mid_row(r, quiet_row(m));
        let s: &'static str = Box::leak(PASTE.repeat(10).into_boxed_str());
        (at, at, s)
    })
}

#[library_benchmark]
#[bench::char_in_unchanged_line(setup = char_in_unchanged_line)]
#[bench::char_in_changed_line(setup = char_in_changed_line)]
#[bench::enter_mid_line(setup = enter_mid_line)]
#[bench::join_lines(setup = join_lines)]
#[bench::paste_50_lines(setup = paste_50_lines)]
fn keystroke((mut m, rope, c): Case) -> (LineMarkers, Rope) {
    m.update(black_box(&rope), black_box(c));
    // Returned, not dropped: freeing the rope is not part of the update.
    (m, rope)
}

fn visible() -> LineMarkers {
    setup().2
}

// Painting 60 visible rows of the gutter.
#[library_benchmark]
#[bench::rows_60(setup = visible)]
fn paint_rows(m: LineMarkers) -> usize {
    let mid = m.rows() / 2;
    m.markers(black_box(mid..mid + 60)).count()
}

fn whole() -> (LineMarkers, Rope) {
    let (_b, rope, m) = setup();
    (m, rope)
}

#[library_benchmark]
#[bench::large_file_10k(setup = whole)]
fn recompute_whole_file((mut m, rope): (LineMarkers, Rope)) -> (LineMarkers, Rope) {
    m.recompute(black_box(&rope));
    (m, rope)
}

fn base_bytes() -> Arc<[u8]> {
    Arc::from(base_text().as_bytes())
}

#[library_benchmark]
#[bench::large_file_10k(setup = base_bytes)]
fn base_lines_10k(b: Arc<[u8]>) -> BaseLines {
    BaseLines::new(black_box(b))
}

library_benchmark_group!(
    name = git_group,
    benchmarks = [keystroke, paint_rows, recompute_whole_file, base_lines_10k]
);
main!(library_benchmark_groups = git_group);
