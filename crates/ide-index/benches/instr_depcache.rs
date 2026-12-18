//! Instruction counts for the dependency index cache (ticket P-01, ADR 0260): opening a
//! project whose `deps/` dominate (eight Hex deps, each a copy of the sample library, and
//! the library itself as the project) with a fresh scan and with a warm cache. One worker
//! thread, so the counts are the total work. Run with
//! `cargo xtask bench instr --package ide-index`.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;
use std::path::{Path, PathBuf};

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_index::{DepCache, IndexOptions, index_workspace, index_workspace_cached};

/// The sample library: `(relative path, source)`.
const LIBRARY: &[(&str, &str)] = &[
    (
        "lib/sample_bank.ex",
        include_str!("../../../fixtures/library/lib/sample_bank.ex"),
    ),
    (
        "lib/sample_bank/account.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/account.ex"),
    ),
    (
        "lib/sample_bank/account_supervisor.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/account_supervisor.ex"),
    ),
    (
        "lib/sample_bank/application.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/application.ex"),
    ),
    (
        "lib/sample_bank/formattable.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/formattable.ex"),
    ),
    (
        "lib/sample_bank/interest_scheduler.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/interest_scheduler.ex"),
    ),
    (
        "lib/sample_bank/ledger.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/ledger.ex"),
    ),
    (
        "lib/sample_bank/macros.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/macros.ex"),
    ),
    (
        "lib/sample_bank/money.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/money.ex"),
    ),
    (
        "lib/sample_bank/notifier.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/notifier.ex"),
    ),
    (
        "lib/sample_bank/statement.ex",
        include_str!("../../../fixtures/library/lib/sample_bank/statement.ex"),
    ),
    (
        "test/sample_bank_test.exs",
        include_str!("../../../fixtures/library/test/sample_bank_test.exs"),
    ),
    (
        "test/sample_bank/account_test.exs",
        include_str!("../../../fixtures/library/test/sample_bank/account_test.exs"),
    ),
    (
        "test/sample_bank/money_test.exs",
        include_str!("../../../fixtures/library/test/sample_bank/money_test.exs"),
    ),
    (
        "test/sample_bank/statement_test.exs",
        include_str!("../../../fixtures/library/test/sample_bank/statement_test.exs"),
    ),
    ("mix.exs", include_str!("../../../fixtures/library/mix.exs")),
];

const DEPS: usize = 8;

fn write_library(dir: &Path) {
    for (rel, src) in LIBRARY {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, src).unwrap();
    }
}

/// The project (fresh per process) and its warm cache.
fn project() -> (PathBuf, DepCache) {
    let root =
        std::env::temp_dir().join(format!("ide-index-instr-depcache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write_library(&root);
    let mut lock = String::from("%{\n");
    for d in 0..DEPS {
        let sum = format!("{d:064x}");
        let dir = root.join(format!("deps/dep_{d}"));
        write_library(&dir);
        std::fs::write(dir.join(".hex"), &sum).unwrap();
        lock.push_str(&format!(
            "  \"dep_{d}\": {{:hex, :dep_{d}, \"1.0.{d}\", \"{sum}\", [:mix], [], \"hexpm\", \"{sum}\"}},\n"
        ));
    }
    lock.push_str("}\n");
    std::fs::write(root.join("mix.lock"), lock).unwrap();
    let cache = DepCache::new(Some(root.join("_build/depcache")));
    let mut c = index_workspace_cached(&root, &opts(), &cache).unwrap();
    c.wait_for_writes();
    assert_eq!(c.cache.written, DEPS);
    (root, cache)
}

fn opts() -> IndexOptions {
    IndexOptions {
        threads: 1,
        ..IndexOptions::default()
    }
}

#[library_benchmark]
#[bench::library_plus_8_deps(setup = project)]
fn open_fresh((root, _cache): (PathBuf, DepCache)) -> usize {
    black_box(
        index_workspace(black_box(&root), &opts())
            .unwrap()
            .table
            .len(),
    )
}

#[library_benchmark]
#[bench::library_plus_8_deps(setup = project)]
fn open_cached((root, cache): (PathBuf, DepCache)) -> usize {
    let c = index_workspace_cached(black_box(&root), &opts(), &cache).unwrap();
    assert_eq!(c.cache.locked_hits, DEPS);
    black_box(c.index.table.len())
}

library_benchmark_group!(name = depcache, benchmarks = [open_fresh, open_cached]);
main!(library_benchmark_groups = depcache);
