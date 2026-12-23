//! DBG-04 acceptance on a real Phoenix app: steps (over, into, out, run to cursor, and
//! across processes) through the typed [`ide_debug::session::DebugSession`] against the
//! runtime helper's debug engine, over the real channel.
//!
//! The module under test is `tests/support/stepping.ex`, added to the copy of
//! `fixtures/phoenix` as `lib/shop/stepping.ex`; the lab script runs each scenario in a new
//! process. [`SCENARIOS`] is the table of expected stops: for each scenario a breakpoint,
//! then the steps and where each one stops (which process, function and line). Every other
//! process keeps running while one steps: HTTP requests are answered meanwhile.
//!
//! Ignored by default (no BEAM toolchain in plain test runs):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test stepping_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::path::Path;
use std::time::{Duration, Instant};

use ide_debug::decode::{Status, StopReason};
use ide_debug::model::{CommandError, DebugSnapshot, Paused, ProcessHandle};
use ide_debug::session::{DebugSession, wait_for};
use ide_debug::wire::{ProcId, Scope, StepKind};
use ide_runtime::helper::TermTree;
use phoenix::*;

const STEPPING: &str = "lib/shop/stepping.ex";
const MODULE: &str = "Elixir.Shop.Stepping";

/// The process a row acts on or expects a stop in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum P {
    /// The scenario's process.
    Main,
    /// The process its step into continued in ("continued in process X").
    Other,
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Over,
    Into,
    Out,
    RunTo(u32),
    Continue,
}

#[derive(Clone, Copy, Debug)]
enum Then {
    /// Stopped for the step in that process at `function` (`Counter.f` for a function of
    /// `Shop.Stepping.Counter`) and line.
    At(P, &'static str, u32),
    /// That process exited while stepping.
    Exits(P),
    /// The scenario's process finished: its result starts with this.
    Done(&'static str),
}

use Act::*;
use P::*;
use Then::*;

struct Scenario {
    /// Shown in failures.
    name: &'static str,
    /// The `Shop.Stepping` function and its argument (an Elixir literal).
    run: &'static str,
    arg: &'static str,
    /// The breakpoint's line and the line it stops at.
    bp: u32,
    first: u32,
    rows: &'static [(P, Act, &'static [Then])],
}

const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "recursion: over skips the recursive call",
        run: "recursion",
        arg: "3",
        bp: 26,
        first: 26,
        rows: &[
            (Main, Over, &[At(Main, "recursion", 27)]),
            (Main, Over, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("recursion: 7")]),
        ],
    },
    Scenario {
        name: "recursion: into, deeper, out",
        run: "recursion",
        arg: "3",
        bp: 26,
        first: 26,
        rows: &[
            (Main, Into, &[At(Main, "fact", 20)]),
            (Main, Over, &[At(Main, "fact", 21)]),
            (Main, Into, &[At(Main, "fact", 20)]),
            (Main, Out, &[At(Main, "fact", 22)]),
            (Main, Over, &[At(Main, "recursion", 27)]),
            (Main, Out, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("recursion: 7")]),
        ],
    },
    Scenario {
        name: "case/cond/with, the with's clauses all match",
        run: "branches",
        arg: "5",
        // DBG-06: `case x do` and `cond do` on the line after their `kind =` are where
        // those statements stop (they were 32 and 38, the `=` lines; ADR 0874).
        bp: 33,
        first: 33,
        rows: &[
            (Main, Over, &[At(Main, "branches", 34)]),
            (Main, Over, &[At(Main, "branches", 39)]),
            (Main, Over, &[At(Main, "branches", 40)]),
            (Main, Over, &[At(Main, "branches", 41)]),
            (Main, Over, &[At(Main, "branches", 44)]),
            (Main, Over, &[At(Main, "branches", 45)]),
            (Main, Over, &[At(Main, "branches", 46)]),
            (Main, Over, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("branches: {:int, :small, 6}")]),
        ],
    },
    Scenario {
        name: "case/cond/with, the with's else",
        run: "branches",
        arg: "500",
        bp: 33,
        first: 33,
        rows: &[
            (Main, Over, &[At(Main, "branches", 34)]),
            (Main, Over, &[At(Main, "branches", 39)]),
            (Main, Over, &[At(Main, "branches", 40)]),
            (Main, Over, &[At(Main, "branches", 44)]),
            (Main, Over, &[At(Main, "-branches/1-fun-0-", 48)]),
            (Main, Over, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("branches: {:int, :big, nil}")]),
        ],
    },
    Scenario {
        name: "comprehension: over",
        run: "comprehension",
        arg: "[1, 2, 3]",
        bp: 57,
        first: 57,
        rows: &[
            (Main, Over, &[At(Main, "comprehension", 58)]),
            (Main, Over, &[At(Main, "comprehension", 59)]),
            (Main, Over, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("comprehension: 10")]),
        ],
    },
    Scenario {
        name: "comprehension: into its body, once per element",
        run: "comprehension",
        arg: "[1, 2, 3]",
        bp: 57,
        first: 57,
        rows: &[
            (Main, Into, &[At(Main, "-comprehension/1-fun-0-", 57)]),
            (Main, Over, &[At(Main, "-comprehension/1-fun-0-", 57)]),
            (Main, Over, &[At(Main, "-comprehension/1-fun-0-", 57)]),
            (Main, Over, &[At(Main, "comprehension", 58)]),
            (Main, Continue, &[Done("comprehension: 10")]),
        ],
    },
    Scenario {
        name: "try/rescue: over the raising call lands in the handler",
        run: "rescuing",
        arg: "1",
        bp: 64,
        first: 64,
        rows: &[
            (Main, Over, &[At(Main, "rescuing", 65)]),
            (Main, Over, &[At(Main, "rescuing", 67)]),
            (Main, Over, &[At(Main, "rescuing", 68)]),
            // DBG-06: the handler's last expression, a pair, has its own line (ADR 0874).
            (Main, Over, &[At(Main, "rescuing", 69)]),
            (Main, Over, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("rescuing: {:rescued, \"bad 2\"}")]),
        ],
    },
    Scenario {
        name: "try/rescue: into the callee, the raise unwinds to the caller's handler",
        run: "rescuing",
        arg: "1",
        bp: 64,
        first: 64,
        rows: &[
            (Main, Over, &[At(Main, "rescuing", 65)]),
            (Main, Into, &[At(Main, "risky", 74)]),
            (Main, Over, &[At(Main, "risky", 75)]),
            (Main, Over, &[At(Main, "rescuing", 67)]),
            (Main, Continue, &[Done("rescuing: {:rescued, \"bad 2\"}")]),
        ],
    },
    Scenario {
        name: "dynamic call: into the fun held in a variable",
        run: "dynamic",
        arg: "3",
        bp: 98,
        first: 98,
        rows: &[
            (Main, Over, &[At(Main, "dynamic", 99)]),
            (Main, Into, &[At(Main, "fact", 20)]),
            (Main, Over, &[At(Main, "fact", 21)]),
            (Main, Over, &[At(Main, "fact", 22)]),
            (Main, Out, &[At(Main, "dynamic", 100)]),
            (Main, Continue, &[Done("dynamic: 6")]),
        ],
    },
    Scenario {
        name: "run to cursor: into a deeper frame, then back out",
        run: "recursion",
        arg: "4",
        bp: 26,
        first: 26,
        rows: &[
            (Main, RunTo(22), &[At(Main, "fact", 22)]),
            (Main, RunTo(27), &[At(Main, "recursion", 27)]),
            (Main, Continue, &[Done("recursion: 25")]),
        ],
    },
    Scenario {
        name: "pipeline: into a function whose body is a pipeline (its stages in order since \
               DBG-06; the outer call's line came first before), then over",
        run: "Pipes.caller",
        arg: "[3, 1, 2]",
        bp: 148,
        first: 148,
        rows: &[
            (Main, Into, &[At(Main, "Pipes.sorted", 154)]),
            (Main, Over, &[At(Main, "Pipes.sorted", 155)]),
            (Main, Over, &[At(Main, "Pipes.caller", 149)]),
            (Main, Over, &[At(Main, "Pipes.run", 142)]),
            (Main, Continue, &[Done("caller: {:sorted, [2, 4, 6], 3}")]),
        ],
    },
    Scenario {
        name: "pipeline: into, then out",
        run: "Pipes.caller",
        arg: "[3, 1, 2]",
        bp: 148,
        first: 148,
        rows: &[
            (Main, Into, &[At(Main, "Pipes.sorted", 154)]),
            (Main, Out, &[At(Main, "Pipes.caller", 149)]),
            (Main, Continue, &[Done("caller: {:sorted, [2, 4, 6], 3}")]),
        ],
    },
    Scenario {
        name: "across processes: GenServer.call into a project GenServer",
        run: "via_genserver",
        arg: "2",
        bp: 80,
        first: 80,
        rows: &[
            (Main, Into, &[At(Other, "Counter.handle_call", 131)]),
            (Other, Over, &[At(Other, "Counter.handle_call", 132)]),
            (Other, Continue, &[At(Main, "via_genserver", 81)]),
            (Main, Continue, &[Done("via_genserver: ")]),
        ],
    },
    Scenario {
        name: "across processes: a fun an Agent runs",
        run: "via_agent",
        arg: ":a",
        bp: 86,
        first: 86,
        rows: &[
            (Main, Into, &[At(Other, "-via_agent/1-fun-0-", 86)]),
            (Other, Continue, &[At(Main, "via_agent", 87)]),
            (Main, Continue, &[Done("via_agent: {:agent, :a, 1}")]),
        ],
    },
    Scenario {
        name: "across processes: a Task's fun; the task exits while stepping",
        run: "via_task",
        arg: "3",
        bp: 92,
        first: 92,
        rows: &[
            (
                Main,
                Into,
                &[
                    At(Other, "-via_task/1-fun-0-", 92),
                    At(Main, "via_task", 93),
                ],
            ),
            (Other, Over, &[Exits(Other)]),
            (Main, Over, &[At(Main, "run", 12)]),
            (Main, Continue, &[Done("via_task: 6")]),
        ],
    },
];

// ---------------------------------------------------------------------------------------

fn status(vm: &Vm) -> TermTree {
    let deadline = Instant::now() + W;
    loop {
        if let Ok(b) = std::fs::read(&vm.status)
            && let Ok(s) = TermTree::decode(&b)
        {
            return s;
        }
        assert!(Instant::now() < deadline, "no status");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn runs(t: &TermTree) -> i64 {
    t.map_get(t.root(), "runs")
        .and_then(|n| t.as_int(n))
        .unwrap_or(0)
}

fn last_result(t: &TermTree) -> String {
    let r = t.map_get(t.root(), "results").unwrap();
    String::from_utf8_lossy(t.as_binary(t.list(r)[0]).unwrap()).into_owned()
}

/// Starts `Shop.Stepping.run(run, arg)` in a new process: its pid.
fn spawn_run(vm: &mut Vm, run: &str, arg: &str) -> (u32, u32) {
    let st = vm.cmd(&format!("run {run} {arg}"));
    let p = st
        .as_pid(st.map_get(st.root(), "last_pid").unwrap())
        .unwrap();
    (p.id, p.serial)
}

fn same(a: ProcId, b: (u32, u32)) -> bool {
    (a.id, a.serial) == b
}

/// A stop of `pid` decoded into the model after `after_ns`.
fn stop_of(s: &DebugSession, what: &str, after_ns: i64, pid: impl Fn(ProcId) -> bool) -> Paused {
    let find = |snap: &DebugSnapshot| {
        snap.paused
            .iter()
            .find(|p| pid(p.handle.pid) && !p.resuming && p.timing.model_ns > after_ns)
            .cloned()
    };
    let snap = wait_for(s, W, |snap| find(snap).is_some()).unwrap_or_else(|snap| {
        panic!(
            "{what}: no stop; paused {:?}; stepping {:?}; last error {:?}",
            snap.paused
                .iter()
                .map(|p| (
                    p.handle.pid.id,
                    p.stop.text.get(p.stop.paused.mfa.function).to_owned(),
                    p.stop.paused.line
                ))
                .collect::<Vec<_>>(),
            snap.stepping,
            snap.last_error
        )
    });
    find(&snap).unwrap()
}

fn where_(p: &Paused) -> (String, String, Option<u32>) {
    let t = &p.stop.text;
    (
        t.get(p.stop.paused.mfa.module).to_owned(),
        t.get(p.stop.paused.mfa.function).to_owned(),
        p.stop.paused.line,
    )
}

fn expected(function: &str, line: u32) -> (String, String, Option<u32>) {
    match function.split_once('.') {
        Some((m, f)) => (format!("{MODULE}.{m}"), f.to_owned(), Some(line)),
        None => (MODULE.to_owned(), function.to_owned(), Some(line)),
    }
}

/// Command -> the step's stop in the model, per step kind (ms).
#[derive(Default)]
struct Lat {
    over: Vec<f64>,
    into: Vec<f64>,
    out: Vec<f64>,
    run_to: Vec<f64>,
    follow: Vec<f64>,
}

fn act(s: &DebugSession, h: ProcessHandle, a: Act) {
    match a {
        Over => s.step_over(h),
        Into => s.step_into(h),
        Out => s.step_out(h),
        RunTo(line) => s.run_to(h, &source(STEPPING), line),
        Continue => s.resume(h),
    }
    .unwrap_or_else(|e| panic!("{a:?} on {h:?}: {e:?}"));
}

fn scenario(s: &DebugSession, vm: &mut Vm, sc: &Scenario, lat: &mut Lat) {
    let file = source(STEPPING);
    let module = expected(sc.run, 0).0;
    s.set_breakpoint(&file, sc.bp, &module, Scope::Any).unwrap();
    let (st, line) = resolved(s, STEPPING, sc.bp);
    assert!(
        matches!(st, Status::Verified | Status::Moved) && line == Some(sc.first),
        "{}: breakpoint {}: {st:?} {line:?}",
        sc.name,
        sc.bp
    );
    let runs0 = runs(&status(vm));
    let t0 = now_ns();
    let main = spawn_run(vm, sc.run, sc.arg);
    let p = stop_of(s, sc.name, t0, |p| same(p, main));
    assert_eq!(p.stop.paused.reason, StopReason::Breakpoint, "{}", sc.name);
    assert_eq!(where_(&p).2, Some(sc.first), "{}", sc.name);
    // The steps run without the breakpoint (a breakpoint on the way would end a step).
    s.clear_breakpoint(&file, sc.bp).unwrap();
    let mut handles = [Some(p.handle), None];
    let mut trace = vec![format!("{}:{}", where_(&p).1, sc.first)];

    for (i, &(on, a, thens)) in sc.rows.iter().enumerate() {
        let ctx = format!("{} (row {i}: {on:?} {a:?}; so far {trace:?})", sc.name);
        let h = handles[on as usize].unwrap_or_else(|| panic!("{ctx}: no {on:?} process"));
        let t_cmd = now_ns();
        act(s, h, a);
        for &then in thens {
            match then {
                At(who, function, line) => {
                    let p = match who {
                        Main => stop_of(s, &ctx, t_cmd, |p| same(p, main)),
                        Other => match handles[1] {
                            Some(o) => stop_of(s, &ctx, t_cmd, |p| p == o.pid),
                            None => stop_of(s, &ctx, t_cmd, |p| !same(p, main)),
                        },
                    };
                    let got = where_(&p);
                    trace.push(format!("{:?} {}:{:?}", who, got.1, got.2));
                    assert_eq!(got, expected(function, line), "{ctx}");
                    assert_eq!(p.stop.paused.reason, StopReason::Step, "{ctx}");
                    let info = p.stop.paused.step.unwrap();
                    let ms_ = ms(p.timing.model_ns - t_cmd);
                    if who == Other && on == Main {
                        // "continued in process X": the stop names the stepping process,
                        // and the stepping process names this one while it runs on (a
                        // Task's caller is not blocked and may have stopped already).
                        let from = info.from.unwrap();
                        assert_eq!((from.id, from.serial), main, "{ctx}: {info:?}");
                        let snap = s.snapshot();
                        let h0 = handles[0].unwrap();
                        match snap.stepping(h0) {
                            Some(st) => assert_eq!(st.continued_in, Some(p.handle.pid), "{ctx}"),
                            None => assert!(snap.paused(h0).is_some(), "{ctx}: main gone"),
                        }
                        lat.follow.push(ms_);
                        // Every other process keeps running.
                        assert_eq!(http(vm.port, "/api/products"), 200, "{ctx}");
                    } else if thens.len() == 1 {
                        match a {
                            Over => lat.over.push(ms_),
                            Into => lat.into.push(ms_),
                            Out => lat.out.push(ms_),
                            RunTo(_) => lat.run_to.push(ms_),
                            Continue => {}
                        }
                    }
                    if let Over | Into | Out = a {
                        let k = match a {
                            Over => StepKind::Over,
                            Into => StepKind::Into,
                            _ => StepKind::Out,
                        };
                        if who == on {
                            assert_eq!(info.kind, k, "{ctx}");
                        }
                    }
                    handles[who as usize] = Some(p.handle);
                }
                Exits(who) => {
                    let h = handles[who as usize].unwrap();
                    wait_for(s, W, |snap| {
                        snap.paused(h).is_none() && snap.stepping(h).is_none()
                    })
                    .unwrap_or_else(|snap| panic!("{ctx}: still there: {:?}", snap.stepping));
                    trace.push(format!("{who:?} exited"));
                    handles[who as usize] = None;
                }
                Done(result) => {
                    let deadline = Instant::now() + W;
                    let t = loop {
                        let t = status(vm);
                        if runs(&t) > runs0 {
                            break t;
                        }
                        assert!(Instant::now() < deadline, "{ctx}: the run did not finish");
                        std::thread::sleep(Duration::from_millis(20));
                    };
                    let got = last_result(&t);
                    assert!(got.starts_with(result), "{ctx}: result {got:?}");
                    trace.push("done".into());
                }
            }
        }
    }
    // Nothing is left stepping (cancel what is, then fail).
    let snap = s.snapshot();
    if !snap.stepping.is_empty() {
        for st in snap.stepping.iter() {
            let _ = s.resume(st.handle);
        }
        panic!("{}: left stepping: {:?}", sc.name, snap.stepping);
    }
    eprintln!("ok  {}: {}", sc.name, trace.join(" -> "));
}

fn report(name: &str, v: &[f64]) {
    if !v.is_empty() {
        eprintln!("  {name:<7} {}", summary(v));
    }
}

/// Every scenario of [`SCENARIOS`], then two processes stepping at the same time, then run
/// to cursor on a line that cannot be stopped at.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn step_sequences_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("stepping");
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    attached(&s);
    vm.cmd("stepping_start");
    let mut lat = Lat::default();
    let only = std::env::var("IRIDIS_STEP_SCENARIO").ok();
    for sc in SCENARIOS {
        if only.as_ref().is_some_and(|o| !sc.name.contains(o.as_str())) {
            continue;
        }
        scenario(&s, &mut vm, sc, &mut lat);
    }
    two_processes_step_at_once(&s, &mut vm, &mut lat);
    run_to_an_unbreakable_line(&s, &mut vm);

    let snap = s.snapshot();
    eprintln!(
        "command -> the step's stop in the model (ms), load {}:",
        load()
    );
    report("over", &lat.over);
    report("into", &lat.into);
    report("out", &lat.out);
    report("run_to", &lat.run_to);
    report("follow", &lat.follow);
    eprintln!("stats: {:?}", snap.stats);
    assert_eq!(snap.stats.decode_errors, 0);
    assert!(snap.stepping.is_empty());
}

/// Two processes step through `twice/1` at the same time; each stops only for its own step,
/// and requests are answered meanwhile.
fn two_processes_step_at_once(s: &DebugSession, vm: &mut Vm, lat: &mut Lat) {
    let file = source(STEPPING);
    s.set_breakpoint(&file, 105, MODULE, Scope::Any).unwrap();
    assert_eq!(resolved(s, STEPPING, 105), (Status::Verified, Some(105)));
    let runs0 = runs(&status(vm));
    let t0 = now_ns();
    let a = spawn_run(vm, "twice", "1");
    let b = spawn_run(vm, "twice", "2");
    let mut ha = stop_of(s, "twice a", t0, |p| same(p, a)).handle;
    let mut hb = stop_of(s, "twice b", t0, |p| same(p, b)).handle;
    s.clear_breakpoint(&file, 105).unwrap();
    for line in [106, 107] {
        let t = now_ns();
        s.step_over(ha).unwrap();
        s.step_over(hb).unwrap();
        let pa = stop_of(s, "twice a", t, |p| same(p, a));
        let pb = stop_of(s, "twice b", t, |p| same(p, b));
        for p in [&pa, &pb] {
            assert_eq!(where_(p), expected("twice", line));
            assert_eq!(p.stop.paused.reason, StopReason::Step);
            lat.over.push(ms(p.timing.model_ns - t));
        }
        assert_eq!(http(vm.port, "/api/products"), 200);
        (ha, hb) = (pa.handle, pb.handle);
    }
    s.resume(ha).unwrap();
    s.resume(hb).unwrap();
    let deadline = Instant::now() + W;
    let t = loop {
        let t = status(vm);
        if runs(&t) >= runs0 + 2 {
            break t;
        }
        assert!(Instant::now() < deadline, "the two runs did not finish");
        std::thread::sleep(Duration::from_millis(20));
    };
    let r = t.list(t.map_get(t.root(), "results").unwrap());
    let mut got: Vec<_> = r[..2]
        .iter()
        .map(|&n| String::from_utf8_lossy(t.as_binary(n).unwrap()).into_owned())
        .collect();
    got.sort();
    assert_eq!(got, ["twice: 6", "twice: 9"]);
    eprintln!("ok  two processes stepping at once: twice:105 -> 106 -> 107, each");
}

/// Run to cursor on a line no function covers: refused, the process stays paused.
fn run_to_an_unbreakable_line(s: &DebugSession, vm: &mut Vm) {
    let file = source(STEPPING);
    s.set_breakpoint(&file, 105, MODULE, Scope::Any).unwrap();
    resolved(s, STEPPING, 105);
    let runs0 = runs(&status(vm));
    let t0 = now_ns();
    let me = spawn_run(vm, "twice", "3");
    let h = stop_of(s, "run_to", t0, |p| same(p, me)).handle;
    s.clear_breakpoint(&file, 105).unwrap();
    s.run_to_module(h, Path::new(&file), 3, MODULE).unwrap();
    let snap = wait_for(s, W, |snap| {
        snap.last_error
            .as_ref()
            .is_some_and(|e| matches!(**e, CommandError::Failed { .. }))
    })
    .unwrap_or_else(|snap| panic!("not refused: {:?}", snap.last_error));
    eprintln!(
        "ok  run to line 3 (a comment): {}",
        snap.last_error.as_ref().unwrap()
    );
    let p = snap.paused(h).expect("still paused");
    assert!(!p.resuming);
    assert_eq!(p.stop.paused.line, Some(105));
    s.resume(h).unwrap();
    let deadline = Instant::now() + W;
    while runs(&status(vm)) <= runs0 {
        assert!(Instant::now() < deadline, "the run did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}
