//! Instruction counts for ide-exunit (Phase D; docs/perf/d-exunit.md). Run with
//! `cargo xtask bench instr --package ide-exunit`: static discovery of one test file, the
//! per-event model and catalog update for a 1,000-test module, and the assertion diff.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_exunit::event::{
    Assertion, DeclaredTest, Event, ModuleInfo, SuiteInfo, TestId, TestResult, TestState,
};
use ide_exunit::{AppEntry, Catalog, Discoverer, RunReason, RunRequest, RunSeq, TestRun};

const DIR: &str = "/nonexistent/iridis-bench";

/// A 100-test file: 10 describes of 10 tests, tags, a doctest.
fn source() -> (Discoverer, Vec<u8>) {
    let mut s = String::from(
        "defmodule BenchTest do\n  use ExUnit.Case, async: true\n  @moduletag :bench\n  doctest Bench\n",
    );
    for d in 0..10 {
        s.push_str(&format!("  describe \"group {d}\" do\n"));
        for t in 0..10 {
            if t % 3 == 0 {
                s.push_str("    @tag timeout: 1_000\n");
            }
            s.push_str(&format!(
                "    test \"case {t} of {d}\" do\n      assert {t} + {d} == {d} + {t}\n    end\n"
            ));
        }
        s.push_str("  end\n");
    }
    s.push_str("end\n");
    let mut d = Discoverer::new();
    d.discover(s.as_bytes()); // warm the scanner's buffers
    (d, s.into_bytes())
}

#[library_benchmark]
#[bench::file_100_tests(setup = source)]
fn discover_file((mut d, src): (Discoverer, Vec<u8>)) -> usize {
    d.discover(black_box(&src)).tests.len()
}

struct Stream {
    catalog: Catalog,
    run: TestRun,
    seq: RunSeq,
    events: Vec<Event>,
}

/// A catalog and run with a 1,000-test module announced; the started/finished events of
/// every test, 1 in 20 failing with an assertion.
fn stream() -> Stream {
    let n = 1000u32;
    let dir = Path::new(DIR);
    let file: PathBuf = dir.join("test/a_test.exs");
    let mut src = String::from("defmodule ATest do\n  use ExUnit.Case\n");
    for i in 0..n {
        src.push_str(&format!("  test \"t{i}\", do: :ok\n"));
    }
    src.push_str("end\n");
    let mut catalog = Catalog::new(
        dir,
        false,
        vec![AppEntry {
            name: "a".into(),
            dir: dir.to_owned(),
            test_dirs: vec![],
        }],
    );
    catalog.discover_file(&mut Discoverer::new(), &file, src.as_bytes());
    let req = RunRequest::new(dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let seq = catalog.begin_run(1, &req, RunReason::User);
    let setup = [
        Event::SuiteStarted(SuiteInfo {
            seed: 1,
            max_cases: None,
            max_failures: None,
            include: vec![],
            exclude: vec![],
            only_test_ids: None,
            trace: false,
            timeout: None,
            cwd: Some(dir.to_owned()),
            app: Some("a".into()),
            test_location_relative_path: None,
            at_us: 0,
        }),
        Event::ModuleStarted(ModuleInfo {
            module: "ATest".into(),
            file: Some(file.clone()),
            setup_all: false,
            test_count: n,
            tests: (0..n)
                .map(|i| DeclaredTest {
                    name: format!("test t{i}"),
                    line: Some(3 + i),
                    describe: None,
                })
                .collect(),
            truncated: false,
            at_us: 0,
        }),
    ];
    for e in &setup {
        run.apply(e);
        catalog.apply(seq, &run, e);
    }
    let mut events = Vec::with_capacity(2 * n as usize);
    for i in 0..n {
        let id = TestId {
            module: "ATest".into(),
            name: format!("test t{i}"),
            description: None,
            describe: None,
            file: Some(file.clone()),
            line: Some(3 + i),
            test_type: Some("test".into()),
            async_: false,
            at_us: 0,
        };
        let state = if i % 20 == 0 {
            TestState::Failed
        } else {
            TestState::Passed
        };
        events.push(Event::TestStarted(id.clone()));
        events.push(Event::TestFinished(Arc::new(TestResult {
            id,
            state,
            time_us: 5,
            tags: vec![],
            logs: String::new(),
            failures: vec![],
            formatted: None,
            truncated: vec![],
        })));
    }
    Stream {
        catalog,
        run,
        seq,
        events,
    }
}

// 2,000 events: TestRun::apply + Catalog::apply each.
#[library_benchmark]
#[bench::module_1000_tests(setup = stream)]
fn apply_events(mut s: Stream) -> u32 {
    for e in &s.events {
        s.run.apply(black_box(e));
        s.catalog.apply(s.seq, &s.run, e);
    }
    s.run.counts().failed
}

fn assertion() -> Assertion {
    let side = |memo: &str| {
        format!(
            "%Ledger.Entry{{kind: :deposit, amount: 5, memo: \"{memo}\", tags: [:a, :b, :c], at: ~U[2026-01-01 00:00:00Z]}}"
        )
    };
    Assertion {
        message: Some("Assertion with == failed".into()),
        expr: Some("assert left == right".into()),
        left: Some(side("rent")),
        right: Some(side("food")),
        doctest: None,
        context: Some("==".into()),
    }
}

#[library_benchmark]
#[bench::struct_one_field(setup = assertion)]
fn value_diff(a: Assertion) -> usize {
    let d = ide_exunit::cockpit::value_diff(black_box(&a), &[], 4096);
    d.left.len() + d.right.len()
}

library_benchmark_group!(
    name = exunit_group,
    benchmarks = [discover_file, apply_events, value_diff]
);
main!(library_benchmark_groups = exunit_group);
