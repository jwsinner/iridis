//! Steady-state allocation counts (tickets §3.4, D-01 acceptance): folding a test's
//! started/finished events into the run model and the catalog allocates nothing once the
//! test is known (announced by `module_started` or discovered from source).

#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

use std::path::Path;
use std::sync::Arc;

use ide_exunit::event::{
    DeclaredTest, Event, ModuleInfo, SuiteInfo, TestId, TestResult, TestState,
};
use ide_exunit::{AppEntry, Catalog, Discoverer, RunReason, RunRequest, TestRun};

#[test]
fn known_test_events_allocate_nothing() {
    let dir = Path::new("/nonexistent/iridis-allocs");
    let file = dir.join("test/a_test.exs");
    let n = 200;
    let mut src = String::from("defmodule ATest do\n  use ExUnit.Case\n");
    for i in 0..n {
        src.push_str(&format!("  test \"t{i}\", do: :ok\n"));
    }
    src.push_str("end\n");
    let mut c = Catalog::new(
        dir,
        false,
        vec![AppEntry {
            name: "a".into(),
            dir: dir.to_owned(),
            test_dirs: vec![],
        }],
    );
    let mut d = Discoverer::new();
    c.discover_file(&mut d, &file, src.as_bytes());

    let req = RunRequest::new(dir, Vec::<String>::new());
    let mut run = TestRun::new(1, req.clone());
    let seq = c.begin_run(1, &req, RunReason::User);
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
        c.apply(seq, &run, e);
    }
    let events: Vec<(Event, Event)> = (0..n)
        .map(|i| {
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
            let state = if i % 7 == 0 {
                TestState::Failed
            } else {
                TestState::Passed
            };
            (
                Event::TestStarted(id.clone()),
                Event::TestFinished(Arc::new(TestResult {
                    id,
                    state,
                    time_us: 5,
                    tags: vec![],
                    logs: String::new(),
                    failures: vec![],
                    formatted: None,
                    truncated: vec![],
                })),
            )
        })
        .collect();
    // Warm the run's small working vectors with the first test, then count the rest.
    for e in [&events[0].0, &events[0].1] {
        run.apply(e);
        c.apply(seq, &run, e);
    }
    ide_perf::assert_allocs!(0, || {
        for (started, finished) in &events[1..] {
            run.apply(started);
            c.apply(seq, &run, started);
            run.apply(finished);
            c.apply(seq, &run, finished);
        }
    });
    assert_eq!(run.counts().passed + run.counts().failed, n);
    assert_eq!(c.failures().count(), (0..n).filter(|i| i % 7 == 0).count());
}
