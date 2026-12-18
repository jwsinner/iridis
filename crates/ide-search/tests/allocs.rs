//! Allocation discipline (tickets §3.4, B-04 acceptance): quick-open keystrokes allocate
//! nothing after warm-up, on the 50k-candidate set; neither do palette queries or
//! highlight positions.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use ide_perf::assert_allocs;
use ide_search::{CandidateKind, Candidates, CommandPalette, QuickOpen};

#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

fn set_50k() -> Candidates {
    let mut c = Candidates::new();
    for s in common::synth::paths(20_000, 1) {
        c.push(CandidateKind::Path, &s);
    }
    for s in common::synth::symbols(30_000, 2) {
        c.push(CandidateKind::Symbol, &s);
    }
    c
}

fn keystrokes(word: &str) -> impl Iterator<Item = &str> {
    (1..=word.len()).map(move |n| &word[..n])
}

#[test]
fn quickopen_keystrokes_allocate_nothing_after_warmup() {
    let c = set_50k();
    let mut qo = QuickOpen::new(200);
    let session = ["accoun", "mapsv", "ectoqb", "livecomp"];
    // Warm-up: one pass over the same typing grows every buffer to its high-water mark.
    let mut pos = Vec::with_capacity(64);
    for w in session {
        for q in keystrokes(w) {
            qo.update(&c, q);
            let first: Vec<u32> = qo.results().iter().take(20).map(|m| m.index).collect();
            for i in first {
                qo.positions(&c, i, &mut pos);
            }
        }
        qo.update(&c, "");
    }
    for w in session {
        for q in keystrokes(w) {
            let n = assert_allocs!(0, || qo.update(&c, q).len());
            assert!(n <= 200);
            // Highlighting the visible rows.
            let first: Vec<u32> = qo.results().iter().take(20).map(|m| m.index).collect();
            for i in first {
                assert_allocs!(0, || qo.positions(&c, i, &mut pos));
            }
        }
        // Backspace all the way, then the empty query.
        for q in keystrokes(w).collect::<Vec<_>>().into_iter().rev() {
            assert_allocs!(0, || qo.update(&c, q).len());
        }
        assert_allocs!(0, || qo.update(&c, "").len());
    }
}

#[test]
fn palette_queries_allocate_nothing_after_warmup() {
    let mut p = CommandPalette::new();
    for i in 0..300 {
        let title = format!("Command number {i}");
        p.add(&title, &["alias one", "console", "repl"]);
    }
    p.add("Open IEx", &["repl", "console"]);
    for q in ["r", "re", "rep", "repl", "", "con"] {
        p.update(q, 50);
    }
    for q in ["r", "re", "rep", "repl", "", "con"] {
        assert_allocs!(0, || p.update(q, 50).len());
    }
}
