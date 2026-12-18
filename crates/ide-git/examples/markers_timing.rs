//! Wall-clock time and heap use of gutter change markers on the `large-file-10k` fixture
//! with 20 hunks (docs/perf/c-09-git.md). The instruction counts live in
//! `benches/instr_git.rs`; this adds the spread a keystroke sees on a real machine.
//!
//! ```text
//! cargo run --release -p ide-git --example markers_timing -- [iterations]
//! ```

#![allow(clippy::disallowed_macros)] // HOT-OK: example output only

#[path = "../tests/common/markers_fixture.rs"]
mod markers_fixture;

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_doc::Rope;
use ide_git::{BaseLines, ByteChange, LineMarkers};
use markers_fixture::*;

#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

fn report(name: &str, mut v: Vec<Duration>) {
    v.sort();
    let us = |d: Duration| d.as_secs_f64() * 1e6;
    let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
    println!(
        "{name:<28} median {:8.2} us  p99 {:8.2} us  max {:8.2} us  (n={})",
        us(at(0.5)),
        us(at(0.99)),
        us(v[v.len() - 1]),
        v.len()
    );
}

/// Times only the marker update after each rope edit.
fn timed(
    m: &mut LineMarkers,
    rope: &mut Rope,
    n: usize,
    mut step: impl FnMut(usize, &Rope) -> (usize, usize, &'static str),
) -> Vec<Duration> {
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (s, e, ins) = step(i, rope);
        let old = rope.len();
        if e > s {
            rope.remove(s..e);
        }
        if !ins.is_empty() {
            rope.insert(s, ins);
        }
        let c = ByteChange::from_edits(old, [(s, e, ins.len())]);
        let t = Instant::now();
        m.update(rope, c);
        out.push(t.elapsed());
    }
    out
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000);
    let text = base_text();
    println!(
        "large-file-10k: {} lines, {} bytes; {n} iterations",
        text.lines().count(),
        text.len()
    );

    let (base, stats) =
        ide_perf::alloc::measure(|| Arc::new(BaseLines::new(Arc::from(text.as_bytes()))));
    println!(
        "BaseLines::new heap: {} KiB in {} allocations (includes the {} KiB text copy)",
        stats.bytes / 1024,
        stats.total(),
        text.len() / 1024
    );
    let (_b, rope, _) = setup();
    let (m, stats) = ide_perf::alloc::measure(|| LineMarkers::new(base.clone(), &rope));
    println!(
        "LineMarkers::new heap: {} KiB requested in {} allocations ({} hunks)",
        stats.bytes / 1024,
        stats.total(),
        m.hunks().len()
    );
    drop(m);

    // Typing in an unchanged stretch: one char at a time, a newline every 40.
    let (_b, mut rope, mut m) = setup();
    let row = quiet_row(&m);
    let mut pos = mid_row(&rope, row);
    let v = timed(&mut m, &mut rope, n, |i, _| {
        let p = pos;
        pos += 1;
        (p, p, if i % 40 == 39 { "\n" } else { "x" })
    });
    report("type (char, newline/40)", v);

    // Backspacing the same text.
    let v = timed(&mut m, &mut rope, n, |_, _| {
        pos -= 1;
        (pos, pos + 1, "")
    });
    report("backspace", v);

    // Pasting and deleting 50 lines at the same place.
    let paste: &'static str = Box::leak("    IO.puts(:pasted)\n".repeat(50).into_boxed_str());
    let at = mid_row(&rope, row);
    let v = timed(&mut m, &mut rope, n.min(5_000), |i, _| {
        if i % 2 == 0 {
            (at, at, paste)
        } else {
            (at, at + paste.len(), "")
        }
    });
    report("paste/delete 50 lines", v);
    assert!(!m.needs_recompute());

    let mut v = Vec::new();
    for _ in 0..200 {
        let t = Instant::now();
        m.recompute(black_box(&rope));
        v.push(t.elapsed());
    }
    report("recompute whole file", v);
}
