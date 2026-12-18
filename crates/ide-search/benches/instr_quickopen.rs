//! Instruction counts per quick-open keystroke on the 50k-candidate set (budget
//! `search.quickopen`; speed-of-light analysis in docs/perf/b-04-quickopen.md). Run with
//! `cargo xtask bench instr --package ide-search`. Setup (building the set, typing the
//! previous keystrokes) is not counted.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/synth.rs"]
mod synth;

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_search::{CandidateKind, Candidates, CommandPalette, QuickOpen};

fn set_50k() -> Candidates {
    let mut c = Candidates::new();
    for s in synth::paths(20_000, 1) {
        c.push(CandidateKind::Path, &s);
    }
    for s in synth::symbols(30_000, 2) {
        c.push(CandidateKind::Symbol, &s);
    }
    c
}

/// The set and a picker that has already seen `prefix` (keystroke by keystroke) and is
/// warm; the measured call is the next keystroke, `next`.
fn typed(prefix: &str, next: &'static str) -> (Candidates, QuickOpen, &'static str) {
    let c = set_50k();
    let mut qo = QuickOpen::new(200);
    // Warm the buffers with a different word first, then type the prefix.
    for q in ["l", "li", "liv", "live", ""] {
        qo.update(&c, q);
    }
    for n in 1..=prefix.len() {
        qo.update(&c, &prefix[..n]);
    }
    (c, qo, next)
}

fn after_acco() -> (Candidates, QuickOpen) {
    let (c, qo, _) = typed("acco", "");
    (c, qo)
}

// First keystrokes score every candidate; later ones narrow the previous level.
#[library_benchmark]
#[bench::first_key_a(args = ("", "a"), setup = typed)]
#[bench::first_key_s(args = ("", "s"), setup = typed)]
#[bench::paste_account(args = ("", "account"), setup = typed)]
#[bench::second_key_ac(args = ("a", "ac"), setup = typed)]
#[bench::narrow_accou(args = ("acco", "accou"), setup = typed)]
#[bench::narrow_ectoq(args = ("ecto", "ectoq"), setup = typed)]
#[bench::backspace_acc(args = ("acco", "acc"), setup = typed)]
fn keystroke(input: (Candidates, QuickOpen, &'static str)) -> (Candidates, QuickOpen) {
    let (c, mut qo, q) = input;
    black_box(qo.update(&c, black_box(q)).len());
    (c, qo)
}

// Highlight positions for the 20 visible rows.
#[library_benchmark]
#[bench::visible_rows(setup = after_acco)]
fn positions_20(input: (Candidates, QuickOpen)) -> (Candidates, QuickOpen) {
    let (c, mut qo) = input;
    let rows: Vec<u32> = qo.results().iter().take(20).map(|m| m.index).collect();
    let mut pos = Vec::with_capacity(32);
    for i in rows {
        black_box(qo.positions(&c, i, &mut pos));
    }
    (c, qo)
}

fn palette() -> CommandPalette {
    let mut p = CommandPalette::new();
    for i in 0..400 {
        p.add(
            &format!("Command {i} do something"),
            &["alias", "other alias"],
        );
    }
    p.add("Open IEx", &["repl", "console"]);
    p.update("rep", 50);
    p
}

// Palette keystroke over 400 commands × 3 texts.
#[library_benchmark]
#[bench::repl(setup = palette)]
fn palette_keystroke(mut p: CommandPalette) -> CommandPalette {
    black_box(p.update(black_box("repl"), 50).len());
    p
}

library_benchmark_group!(
    name = quickopen,
    benchmarks = [keystroke, positions_20, palette_keystroke]
);
main!(library_benchmark_groups = quickopen);
