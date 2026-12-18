//! The marker benchmark's setup, shared by `benches/instr_git.rs` and `tests/allocs.rs`:
//! the `large-file-10k` fixture text (fixtures/support/elixir_gen.rs) as the base, and a
//! buffer with 20 scattered changes already made (so the gutter has hunks), plus the
//! keystrokes measured.

#![allow(dead_code)]

#[allow(unused_imports)] // its test module, compiled into benches too
#[path = "../../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use std::sync::Arc;

use ide_doc::Rope;
use ide_doc::ropey::LineType;
use ide_git::{BaseLines, ByteChange, LineMarkers};

pub fn base_text() -> String {
    elixir_gen::generate(&elixir_gen::spec("large-file-10k").unwrap())
}

/// Base, buffer (20 edits: changed, inserted and deleted lines) and its markers.
pub fn setup() -> (Arc<BaseLines>, Rope, LineMarkers) {
    let text = base_text();
    let base = Arc::new(BaseLines::new(Arc::from(text.as_bytes())));
    let mut rope = Rope::from_str(&text);
    let lines = rope.len_lines(LineType::LF);
    for k in 0..20 {
        let line = lines * (2 * k + 1) / 41;
        let at = rope.line_to_byte_idx(line, LineType::LF);
        match k % 3 {
            0 => rope.insert(at, "  # changed\n"),
            1 => {
                let end = rope.line_to_byte_idx(line + 1, LineType::LF);
                rope.remove(at..end);
            }
            _ => rope.insert(at, "x"),
        }
    }
    let m = LineMarkers::new(base.clone(), &rope);
    (base, rope, m)
}

/// A byte offset in the middle of row `row`, away from the line's ends.
pub fn mid_row(rope: &Rope, row: usize) -> usize {
    let s = rope.line_to_byte_idx(row, LineType::LF);
    let e = rope.line_to_byte_idx(row + 1, LineType::LF);
    s + (e - s) / 2
}

/// One edit applied to the rope and the markers.
pub fn edit(m: &mut LineMarkers, rope: &mut Rope, start: usize, end: usize, ins: &str) {
    let old = rope.len();
    if end > start {
        rope.remove(start..end);
    }
    if !ins.is_empty() {
        rope.insert(start, ins);
    }
    m.update(rope, ByteChange::from_edits(old, [(start, end, ins.len())]));
}

/// A row in an unchanged stretch in the middle of the file.
pub fn quiet_row(m: &LineMarkers) -> usize {
    let mid = m.rows() / 2;
    let h = m.hunks();
    let i = h.partition_point(|h| h.row_end < mid);
    let start = if i > 0 { h[i - 1].row_end } else { 0 };
    let end = h.get(i).map_or(m.rows(), |h| h.row_start);
    ((start + end) / 2) as usize
}
