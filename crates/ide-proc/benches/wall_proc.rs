//! Wall clock for spawning and stopping owned trees, children included (criterion;
//! authoritative only on the reserved-core runner, perf/machines.md). Unix only.
//! Measurements: `docs/perf/a-07-setsid.md`.

#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use ide_proc::{CommandSpec, StdioMode, StopOptions, Supervisor};

fn quiet(spec: CommandSpec) -> CommandSpec {
    spec.stdin(StdioMode::Null)
        .stdout(StdioMode::Null)
        .stderr(StdioMode::Null)
}

fn bench(c: &mut Criterion) {
    let sup = Supervisor::new();
    let exit_now = quiet(CommandSpec::new("/bin/sh").args(["-c", "exit 0"]));
    let tree = quiet(CommandSpec::new("/bin/sh").args(["-c", "sleep 100 & sleep 100 & wait"]));
    // Warm: one-time start-up work (if any) is not measured.
    sup.spawn(&exit_now).unwrap().wait().unwrap();

    let mut g = c.benchmark_group("proc");
    g.measurement_time(Duration::from_secs(5));
    // Spawn, root exits, stop observes the exit: the cost of one short job.
    g.bench_function("spawn_wait_stop", |b| {
        b.iter(|| {
            let mut p = sup.spawn(black_box(&exit_now)).unwrap();
            p.wait().unwrap();
            black_box(p.stop(StopOptions::default()).unwrap())
        })
    });
    // Graceful stop of a live three-process tree (SIGTERM, all exit at once).
    g.bench_function("spawn_stop_tree", |b| {
        b.iter(|| {
            let mut p = sup.spawn(black_box(&tree)).unwrap();
            while p.live_processes().unwrap().len() < 3 {
                std::thread::sleep(Duration::from_micros(200));
            }
            black_box(p.stop(StopOptions::default()).unwrap())
        })
    });
    // One leak check on a live three-process tree.
    let p = sup.spawn(&tree).unwrap();
    while p.live_processes().unwrap().len() < 3 {
        std::thread::sleep(Duration::from_millis(5));
    }
    g.bench_function("live_processes", |b| {
        b.iter(|| black_box(p.live_processes().unwrap()))
    });
    g.finish();
    drop(p);
}

criterion_group!(benches, bench);
criterion_main!(benches);
