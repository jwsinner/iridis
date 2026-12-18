//! Instruction counts for spawning and stopping owned trees (Callgrind via gungraun; run
//! with `cargo xtask bench instr --package ide-proc`). Unix only: the bodies spawn `/bin/sh`.
//!
//! Callgrind counts user-space instructions of this process only: kernel work (fork/exec,
//! `/proc` reads) and the children are not counted, so these numbers track the code
//! ide-proc adds around the syscalls. The `stop_*` and `live_*` bodies scan the process
//! table, so their counts grow with the number of processes visible (stable inside the
//! benchmark container, which has its own PID namespace). Wall-clock costs, children
//! included: `benches/wall_proc.rs`. Measurements: `docs/perf/a-07-setsid.md`.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

use std::hint::black_box;
use std::time::Duration;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_proc::{CommandSpec, OwnedProcess, StdioMode, StopOptions, Supervisor};

fn quiet(spec: CommandSpec) -> CommandSpec {
    spec.stdin(StdioMode::Null)
        .stdout(StdioMode::Null)
        .stderr(StdioMode::Null)
}

fn exit_now() -> CommandSpec {
    quiet(CommandSpec::new("/bin/sh").args(["-c", "exit 0"]))
}

/// A supervisor that has already spawned once, so one-time start-up work (if any) is not
/// part of the measured spawn.
fn warm() -> (Supervisor, CommandSpec) {
    let sup = Supervisor::new();
    let mut p = sup.spawn(&exit_now()).unwrap();
    p.wait().unwrap();
    drop(p);
    (sup, exit_now())
}

fn reap(p: OwnedProcess) {
    let mut p = p;
    let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
}

#[library_benchmark]
#[bench::sh_exit(setup = warm, teardown = reap)]
fn spawn((sup, spec): (Supervisor, CommandSpec)) -> OwnedProcess {
    let p = sup.spawn(black_box(&spec)).unwrap();
    std::mem::forget(sup);
    p
}

/// A spawned tree whose root has exited (observed through the root only, no scan).
fn exited() -> OwnedProcess {
    let (sup, spec) = warm();
    let mut p = sup.spawn(&spec).unwrap();
    while p.wait_timeout(Duration::from_secs(10)).unwrap().is_none() {}
    p
}

#[library_benchmark]
#[bench::exited_root(setup = exited)]
fn stop_exited(mut p: OwnedProcess) -> OwnedProcess {
    black_box(p.stop(black_box(StopOptions::default())).unwrap());
    p
}

/// A live three-process tree: `sh` and two `sleep`s.
fn live() -> OwnedProcess {
    let (sup, _) = warm();
    let p = sup
        .spawn(&quiet(CommandSpec::new("/bin/sh").args([
            "-c",
            "sleep 100 & sleep 100 & wait",
        ])))
        .unwrap();
    while p.live_processes().unwrap().len() < 3 {
        std::thread::sleep(Duration::from_millis(5));
    }
    p
}

#[library_benchmark]
#[bench::three(setup = live, teardown = reap)]
fn live_processes(p: OwnedProcess) -> OwnedProcess {
    black_box(p.live_processes().unwrap());
    p
}

library_benchmark_group!(
    name = proc_group,
    benchmarks = [spawn, stop_exited, live_processes]
);
main!(library_benchmark_groups = proc_group);
