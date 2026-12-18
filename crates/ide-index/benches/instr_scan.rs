//! Instruction counts for the cold-index scanner (ticket A-10b, budget `index.cold`).
//! Run with `cargo xtask bench instr --package ide-index`. The scanner is warmed on the
//! same input in setup, so the measured call is the steady state: no allocation, buffers
//! reused.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_index::{Scanner, testgen};

/// The sample library's sources: hand-written, idiomatic Elixir (docs, specs, tests).
const LIBRARY: &[&str] = &[
    include_str!("../../../fixtures/library/lib/sample_bank.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/account.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/account_supervisor.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/application.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/formattable.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/interest_scheduler.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/ledger.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/macros.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/money.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/notifier.ex"),
    include_str!("../../../fixtures/library/lib/sample_bank/statement.ex"),
    include_str!("../../../fixtures/library/test/sample_bank_test.exs"),
    include_str!("../../../fixtures/library/test/sample_bank/account_test.exs"),
    include_str!("../../../fixtures/library/test/sample_bank/money_test.exs"),
    include_str!("../../../fixtures/library/test/sample_bank/statement_test.exs"),
    include_str!("../../../fixtures/library/mix.exs"),
];

fn warm_3k() -> (Scanner, String) {
    let text = testgen::large_file(3_000);
    let mut s = Scanner::new();
    s.scan(text.as_bytes());
    (s, text)
}

fn warm_library() -> Scanner {
    let mut s = Scanner::new();
    for f in LIBRARY {
        s.scan(f.as_bytes());
    }
    s
}

#[library_benchmark]
#[bench::generated_3k(setup = warm_3k)]
fn scan_file((mut s, text): (Scanner, String)) -> usize {
    black_box(s.scan(black_box(text.as_bytes())).functions.len())
}

#[library_benchmark]
#[bench::generated_3k(setup = warm_3k)]
fn tokenize_file((mut s, text): (Scanner, String)) -> usize {
    black_box(s.bench_lex(black_box(text.as_bytes())))
}

#[library_benchmark]
#[bench::sample_library(setup = warm_library)]
fn scan_library(mut s: Scanner) -> usize {
    let mut n = 0;
    for f in LIBRARY {
        n += s.scan(black_box(f.as_bytes())).functions.len();
    }
    black_box(n)
}

library_benchmark_group!(
    name = scan,
    benchmarks = [scan_file, tokenize_file, scan_library]
);
main!(library_benchmark_groups = scan);
