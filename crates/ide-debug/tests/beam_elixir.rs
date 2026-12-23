//! DBG-07 acceptance on a real Phoenix app: the BEAM-only parts of the debugger through the
//! typed [`ide_debug::session::DebugSession`] against the runtime helper's debug engine,
//! over the real channel.
//!
//! - a breakpoint scoped to "this GenServer handling this message" stops only for it; the
//!   callers waiting on the paused server are listed with their time against the 5 s
//!   timeout, the mailbox lists the queued call with its sender, links and monitors; held
//!   callers survive a pause longer than their timeout;
//! - a user `:dbg` session on the same process keeps seeing its own events while the
//!   debugger records the call history (OTP 27+ trace sessions);
//! - the history-recording overhead per call is measured (with the machine's load);
//! - a crashing GenServer produces a crash event with its reason, stack and history;
//! - with break on raise, a raise in a controller pauses at the raise line with the
//!   variables there; a raise in an uninstrumented project module is a notice.
//!
//! The lab is `tests/support/beam_lab.ex` and `beam_lab_controller.ex`, added to the copy
//! of `fixtures/phoenix` (with two `/api/beam_lab` routes). Ignored by default:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test beam_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::time::{Duration, Instant};

use ide_debug::decode::beam::{CallTimeout, HistoryKind, MessageKind, RaiseClass};
use ide_debug::decode::{Status, StopReason};
use ide_debug::features::Feature;
use ide_debug::model::{CommandError, DebugSnapshot, NoticeKind, Paused, ProcessHandle};
use ide_debug::session::{DebugSession, wait_for};
use ide_debug::wire::{
    BeamOptions, BreakpointOptions, HitCount, HitMode, MessageTarget, ProcId, Scope,
};
use ide_runtime::helper::TermTree;
use ide_runtime::helper::live::{
    CallLog, CallResult, StopReason as TraceStop, TraceSpec, TraceState,
};
use phoenix::*;

const LAB: &str = "lib/shop/beam_lab.ex";
const CTRL: &str = "lib/shop_web/controllers/beam_lab_controller.ex";
const CART: &str = "Elixir.Shop.BeamLab.Cart";

/// The line of `rel` marked `# @marker`.
fn line_of(rel: &str, marker: &str) -> u32 {
    let text = std::fs::read_to_string(source(rel)).unwrap();
    let tag = format!("# @{marker}");
    text.lines()
        .position(|l| l.trim_end().ends_with(&tag))
        .unwrap_or_else(|| panic!("{rel}: no {tag}")) as u32
        + 1
}

fn pid_of(t: &TermTree, key: &str) -> (u32, u32) {
    let p = t.as_pid(t.map_get(t.root(), key).unwrap()).unwrap();
    (p.id, p.serial)
}

fn same(a: ProcId, b: (u32, u32)) -> bool {
    (a.id, a.serial) == b
}

fn atom_of(t: &TermTree, key: &str) -> String {
    t.as_atom(t.map_get(t.root(), key).unwrap())
        .unwrap()
        .to_owned()
}

fn until(s: &DebugSession, what: &str, pred: impl Fn(&DebugSnapshot) -> bool) -> DebugSnapshot {
    match wait_for(s, W, pred) {
        Ok(s) => (*s).clone(),
        Err(snap) => panic!(
            "{what}: timed out; last error {:?}; paused {}",
            snap.last_error,
            snap.paused.len()
        ),
    }
}

fn stop_of(s: &DebugSession, what: &str, pid: impl Fn(ProcId) -> bool) -> Paused {
    let snap = until(s, what, |snap| {
        snap.paused.iter().any(|p| pid(p.handle.pid) && !p.resuming)
    });
    snap.paused
        .iter()
        .find(|p| pid(p.handle.pid) && !p.resuming)
        .unwrap()
        .clone()
}

/// The lab's result for a caller's item (`:ok`, `:timeout`, `:pending`).
fn result(vm: &mut Vm, item: &str) -> String {
    atom_of(&vm.cmd(&format!("beam result \"{item}\"")), "result")
}

fn wait_result(vm: &mut Vm, item: &str) -> String {
    let deadline = Instant::now() + W;
    loop {
        let r = result(vm, item);
        if r != "pending" || Instant::now() >= deadline {
            return r;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn dbg_count(vm: &mut Vm) -> i64 {
    let t = vm.cmd("beam dbg_count nil");
    t.as_int(t.map_get(t.root(), "dbg_count").unwrap()).unwrap()
}

/// The user's :dbg count once it reaches `n` (its tracer counts asynchronously), or what it
/// is after a while.
fn dbg_reaches(vm: &mut Vm, n: i64) -> i64 {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let c = dbg_count(vm);
        if c >= n || Instant::now() >= deadline {
            std::thread::sleep(Duration::from_millis(100));
            return dbg_count(vm);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn bench(vm: &mut Vm, n: u32, gap_us: u32) -> Vec<f64> {
    let t = vm.cmd(&format!("beam bench {{{n}, {gap_us}}}"));
    t.list(t.map_get(t.root(), "bench").unwrap())
        .iter()
        .map(|&x| t.as_int(x).unwrap() as f64 / 1000.0)
        .collect()
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn beam_only_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("beam");
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    let snap = attached(&s);
    for f in [
        Feature::Mailbox,
        Feature::Callers,
        Feature::HoldCallers,
        Feature::MessageScope,
        Feature::BreakOnRaise,
        Feature::CrashEvents,
        Feature::CallHistory,
    ] {
        assert!(snap.features.has(f), "{f:?} offered");
    }
    let cart = pid_of(&vm.cmd("beam cart_start nil"), "cart");

    let cart_h = callers_mailbox_and_hold(&s, &mut vm, cart);
    history_beside_user_dbg_and_overhead(&s, &mut vm, cart_h);
    crash_event(&s, &mut vm, cart, cart_h);
    agent_scope(&s, &mut vm);
    raise_in_a_controller(&s, &mut vm);

    let snap = s.snapshot();
    eprintln!("stats: {:?}", snap.stats);
    assert_eq!(snap.stats.decode_errors, 0);
}

/// DBG-14: a C-20 call trace and a DBG-07 hold at the same time, with the raise session
/// on. Two call traces (each its own trace session, in C-20's engine) record the callers'
/// `Cart.add/2` and the cart's `handle_call/3` while the cart is paused and its callers are
/// held past their timeout; stopping one trace leaves the callers held; once the cart
/// resumes, both callers get their reply and the other trace has their returns. Raise
/// notices still come after both traces stop (no session cleared another's patterns).
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn call_trace_beside_held_callers() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("hold-trace");
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    let snap = attached(&s);
    assert!(snap.features.has(Feature::HoldCallers));
    let opts = BeamOptions {
        break_on_raise: true,
        ..BeamOptions::default()
    };
    s.set_beam_options(opts).unwrap();
    until(&s, "options", |snap| snap.beam.applied == Some(opts));
    let cart = pid_of(&vm.cmd("beam cart_start nil"), "cart");

    // Breakpoints first: instrumenting the cart reloads it. A second one, never hit, keeps
    // it instrumented when the scoped one is cleared (no reload under the traces).
    let file = source(LAB);
    let (add_line, keep_line) = (line_of(LAB, "add"), line_of(LAB, "crash"));
    s.set_breakpoint(&file, keep_line, &module_of(LAB, keep_line), Scope::Any)
        .unwrap();
    s.set_breakpoint(
        &file,
        add_line,
        &module_of(LAB, add_line),
        Scope::Message {
            target: MessageTarget::Name(CART.into()),
            pattern: "{:add, \"b\"}".into(),
        },
    )
    .unwrap();
    assert_eq!(
        resolved(&s, LAB, add_line),
        (Status::Verified, Some(add_line))
    );
    assert_eq!(resolved(&s, LAB, keep_line).0, Status::Verified);

    let client = vm.run.client().unwrap();
    let project = &shop().project;
    let trace = |function: &str, arity: u8| {
        let mut spec = TraceSpec::new(CART, Some(function));
        spec.arity = Some(arity);
        spec.max_time = Duration::from_secs(120);
        client.trace_start(project, &spec).unwrap().wait().unwrap()
    };
    let t_add = trace("add", 2);
    let t_call = trace("handle_call", 3);
    let read = |id: u64| {
        let mut log = CallLog::new(id);
        loop {
            let page = client
                .trace_read(id, log.rev, 1000, Duration::ZERO)
                .unwrap()
                .wait()
                .unwrap();
            let more = page.more;
            log.apply(page);
            if !more {
                return log;
            }
        }
    };

    vm.cmd("beam call {\"a\", 5000}");
    assert_eq!(wait_result(&mut vm, "a"), "ok");
    let b = pid_of(&vm.cmd("beam call {\"b\", 5000}"), "caller");
    let p = stop_of(&s, "the cart handling {:add, \"b\"}", |p| same(p, cart));
    let h = p.handle;
    s.clear_breakpoint(&file, add_line).unwrap();
    let c = pid_of(&vm.cmd("beam call {\"c\", 5000}"), "caller");
    s.callers(vec![h]).unwrap();
    until(&s, "b and c call the paused cart", |snap| {
        snap.beam.callers.as_ref().is_some_and(|(m, _)| {
            m.servers
                .first()
                .is_some_and(|sv| m.callers_of(sv).len() >= 2)
        })
    });
    s.hold_callers(h, true).unwrap();
    until(&s, "held", |snap| snap.beam.holds(h.pid));

    // Stopping a call trace while callers are held does not release them.
    let stopped = client.trace_stop(t_call.id).unwrap().wait().unwrap();
    assert_eq!(stopped.state, TraceState::Stopped);
    std::thread::sleep(Duration::from_millis(5500));
    assert_eq!(result(&mut vm, "b"), "pending");
    assert_eq!(result(&mut vm, "c"), "pending");
    s.callers(vec![h]).unwrap();
    let snap = until(&s, "still held", |snap| {
        snap.beam.callers.as_ref().is_some_and(|(m, _)| {
            m.servers.first().is_some_and(|sv| {
                let cs = m.callers_of(sv);
                cs.len() >= 2 && cs.iter().all(|x| x.held)
            })
        })
    });
    assert!(snap.beam.holds(h.pid));
    let t_release = Instant::now();
    s.resume(h).unwrap();
    assert_eq!(wait_result(&mut vm, "b"), "ok", "held b got its reply");
    assert_eq!(wait_result(&mut vm, "c"), "ok", "held c got its reply");
    let release_ms = t_release.elapsed().as_secs_f64() * 1e3;

    // The running trace has a's, b's and c's calls, each returned :ok; b's and c's took
    // their hold.
    let deadline = Instant::now() + W;
    let log = loop {
        let log = read(t_add.id);
        let done = log.entries.len() >= 3
            && log
                .entries
                .iter()
                .all(|e| matches!(e.result, CallResult::Returned(_)));
        if done || Instant::now() >= deadline {
            break log;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let calls: Vec<String> = log
        .entries
        .iter()
        .map(|e| format!("{} {:?} {:?}", e.args, e.result, e.duration))
        .collect();
    assert_eq!(log.entries.len(), 3, "{calls:#?}");
    for (e, who) in log.entries.iter().zip(["a", "b", "c"]) {
        assert!(e.args.contains(&format!("\"{who}\"")), "{calls:#?}");
        assert!(
            matches!(&e.result, CallResult::Returned(r) if r.contains("ok")),
            "{calls:#?}"
        );
    }
    for (e, who) in [(&log.entries[1], b), (&log.entries[2], c)] {
        assert_eq!((e.pid.id, e.pid.serial), who, "{calls:#?}");
        assert!(
            e.duration.is_some_and(|d| d >= Duration::from_secs(5)),
            "held past the timeout: {calls:#?}"
        );
    }
    assert_eq!(log.last.as_ref().unwrap().state, TraceState::Running);
    // The stopped trace kept what it had: a's call, and b's, which it saw begin.
    let calls_log = read(t_call.id);
    let last = calls_log.last.as_ref().unwrap();
    assert_eq!(
        (last.state, last.reason),
        (TraceState::Stopped, Some(TraceStop::Stopped))
    );
    assert_eq!(calls_log.entries.len(), 2, "{:#?}", calls_log.entries);
    assert!(matches!(&calls_log.entries[0].result, CallResult::Returned(r) if r.contains("reply")));
    assert!(calls_log.entries[1].args.contains("\"b\""));
    assert_eq!(calls_log.entries[1].result, CallResult::Pending);
    let snap = s.snapshot();
    assert!(!snap.beam.holds(h.pid));

    // The raise session still has its patterns: a notice from a module it armed.
    client.trace_stop(t_add.id).unwrap().wait().unwrap();
    vm.cmd("beam load_other nil");
    let before = s.snapshot().beam.notices.len();
    vm.cmd("beam other 7");
    until(&s, "a raise notice after the traces stopped", |snap| {
        snap.beam.notices[before.min(snap.beam.notices.len())..]
            .iter()
            .any(|n| matches!(&n.kind, NoticeKind::Raised(r) if r.message.is_some_and(|m| r.text.get(m) == "other 7")))
    });
    eprintln!(
        "ok  call traces beside held callers: both replies {release_ms:.0} ms after resume, \
         b's add/2 took {:?}; load {}",
        log.entries[1].duration.unwrap(),
        load()
    );
    s.set_beam_options(BeamOptions::default()).unwrap();
    s.clear_breakpoint(&file, keep_line).unwrap();
}

/// An Agent's closure on the caller's own line: the message scope stops the Agent handling
/// `{:get, _}` and lets the caller (which runs the same line first) pass.
fn agent_scope(s: &DebugSession, vm: &mut Vm) {
    let line = line_of(LAB, "store");
    let file = source(LAB);
    let store = pid_of(&vm.cmd("beam store_start nil"), "store");
    s.set_breakpoint(
        &file,
        line,
        &module_of(LAB, line),
        Scope::Message {
            target: MessageTarget::Name("Elixir.Shop.BeamLab.Store".into()),
            pattern: "{:get, _}".into(),
        },
    )
    .unwrap();
    assert_eq!(resolved(s, LAB, line), (Status::Verified, Some(line)));
    let caller = pid_of(&vm.cmd("beam store_get \"k\""), "caller");
    let p = stop_of(s, "the Agent handling {:get, _}", |p| same(p, store));
    assert_eq!(p.stop.paused.line, Some(line));
    assert!(
        !s.snapshot()
            .paused
            .iter()
            .any(|x| same(x.handle.pid, caller)),
        "the caller passed the line"
    );
    s.callers(vec![p.handle]).unwrap();
    let snap = until(s, "the Agent's caller", |snap| {
        snap.beam.callers.as_ref().is_some_and(|(m, _)| {
            m.servers
                .first()
                .is_some_and(|sv| m.callers_of(sv).iter().any(|c| same_w(c.pid, caller)))
        })
    });
    drop(snap);
    // A second caller queues its call in the Agent's mailbox.
    let second = pid_of(&vm.cmd("beam store_get \"k\""), "caller");
    std::thread::sleep(Duration::from_millis(300));
    s.mailbox(p.handle, 0, 50).unwrap();
    let snap = until(s, "the Agent's mailbox", |snap| {
        snap.beam
            .mailbox(p.handle.pid)
            .is_some_and(|m| m.total >= 1)
    });
    let mb = snap.beam.mailbox(p.handle.pid).unwrap();
    assert_eq!(mb.messages[0].kind, MessageKind::Call);
    assert_eq!(mb.messages[0].from.map(|x| (x.id, x.serial)), Some(second));
    eprintln!(
        "agent mailbox: {} message(s), {}",
        mb.total,
        mb.text.get(mb.messages[0].preview)
    );
    s.clear_breakpoint(&file, line).unwrap();
    s.resume(p.handle).unwrap();
    gone(s, p.handle);
    eprintln!("agent scope: the Agent stopped, its caller listed");
}

/// Message scope, callers against their timeout, the mailbox, holding the callers.
fn callers_mailbox_and_hold(s: &DebugSession, vm: &mut Vm, cart: (u32, u32)) -> ProcessHandle {
    let line = line_of(LAB, "add");
    let file = source(LAB);
    // Built on DBG-05's options: the scope goes with them, and a hit outside the scope is
    // not counted (only the first matching message stops).
    s.set_breakpoint_with(
        &file,
        line,
        &module_of(LAB, line),
        Scope::Message {
            target: MessageTarget::Name(CART.into()),
            pattern: "{:add, \"b\"}".into(),
        },
        BreakpointOptions {
            hit_count: Some(HitCount {
                mode: HitMode::Exactly,
                n: 1,
            }),
            ..BreakpointOptions::default()
        },
    )
    .unwrap();
    assert_eq!(resolved(s, LAB, line), (Status::Verified, Some(line)));
    // The user's own :dbg session on the cart (counting its handle_call/3 calls).
    vm.cmd("beam user_dbg nil");

    // Another message: no stop.
    vm.cmd("beam call {\"a\", 5000}");
    assert_eq!(wait_result(vm, "a"), "ok");
    assert!(
        s.snapshot().paused.is_empty(),
        "{{:add, \"a\"}} does not match"
    );

    // The matching message stops the cart; a second caller queues behind it.
    let b = pid_of(&vm.cmd("beam call {\"b\", 5000}"), "caller");
    let p = stop_of(s, "the cart handling {:add, \"b\"}", |p| same(p, cart));
    assert_eq!(p.stop.paused.reason, StopReason::Breakpoint);
    assert_eq!(p.stop.paused.line, Some(line));
    let h = p.handle;
    s.clear_breakpoint(&file, line).unwrap();
    let c = pid_of(&vm.cmd("beam call {\"c\", 5000}"), "caller");
    // c's process calls after the command returns (later under load): wait until its call
    // is queued, then 400 ms, so both callers have waited at least that long.
    let deadline = Instant::now() + W;
    loop {
        s.mailbox(h, 0, 50).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        if s.snapshot()
            .beam
            .mailbox(h.pid)
            .is_some_and(|m| m.total >= 1)
        {
            break;
        }
        assert!(Instant::now() < deadline, "c's call never queued");
    }
    std::thread::sleep(Duration::from_millis(400));

    let t_ask = Instant::now();
    s.callers(vec![h]).unwrap();
    let snap = until(s, "callers", |snap| {
        snap.beam.callers.as_ref().is_some_and(|(m, _)| {
            m.servers
                .first()
                .is_some_and(|sv| m.callers_of(sv).len() >= 2)
        })
    });
    let callers_ms = t_ask.elapsed().as_secs_f64() * 1e3;
    let (msg, _) = snap.beam.callers.as_ref().unwrap();
    let sv = &msg.servers[0];
    assert!(sv.paused_ms.unwrap() >= 400, "{sv:?}");
    let cs = msg.callers_of(sv);
    let find = |who: (u32, u32)| {
        cs.iter()
            .find(|x| (x.pid.id, x.pid.serial) == who)
            .unwrap_or_else(|| panic!("caller {who:?} listed: {cs:?}"))
    };
    let (cb, cc) = (find(b), find(c));
    for (name, x) in [("b", cb), ("c", cc)] {
        assert_eq!(x.timeout, CallTimeout::Ms(5000), "{name}");
        let waited = x.waited_ms.unwrap();
        assert!((350..5000).contains(&waited), "{name}: waited {waited}");
        assert_eq!(x.remaining_ms, Some(5000 - waited as i64), "{name}");
        assert!(!x.held);
        eprintln!(
            "caller {name}: waited {waited} ms of 5000 (exact {}), {} ms left, queued {}, \
             request {}",
            x.exact,
            x.remaining_ms.unwrap(),
            x.queued,
            x.request.map_or("(being handled)", |r| msg.text.get(r))
        );
    }
    assert!(!cb.queued, "b's call is the one being handled");
    assert!(cc.queued && cc.exact, "c called after the pause");
    // Soonest to time out first.
    assert!(
        cs.windows(2)
            .all(|w| w[0].remaining_ms <= w[1].remaining_ms)
    );
    eprintln!("callers answered in {callers_ms:.1} ms");

    // The mailbox: c's call, with its sender; the callers monitor the cart.
    s.mailbox(h, 0, 50).unwrap();
    let snap = until(s, "mailbox", |snap| snap.beam.mailbox(h.pid).is_some());
    let mb = snap.beam.mailbox(h.pid).unwrap();
    assert_eq!(mb.total, 1, "c's call is queued");
    let m0 = mb.messages[0];
    assert_eq!(m0.kind, MessageKind::Call);
    assert_eq!(m0.from.map(|p| (p.id, p.serial)), Some(c));
    assert_eq!(mb.text.get(m0.preview), "{:add, \"c\"}");
    assert_eq!(mb.text.get(mb.registered_name.unwrap()), CART);
    let mons: Vec<(u32, u32)> = mb.monitored_by.iter().map(|p| (p.id, p.serial)).collect();
    assert!(mons.contains(&b) && mons.contains(&c), "{mons:?}");
    eprintln!(
        "mailbox: {} message(s), #0 {} from <{}.{}> {}; {} link(s), monitored by {}",
        mb.total,
        m0.kind.label(),
        c.0,
        c.1,
        mb.text.get(m0.preview),
        mb.links.len(),
        mb.monitored_by.len()
    );

    // Hold the callers past their 5 s timeout: both still get their reply.
    s.hold_callers(h, true).unwrap();
    until(s, "held", |snap| snap.beam.holds(h.pid));
    std::thread::sleep(Duration::from_millis(5500));
    assert_eq!(result(vm, "b"), "pending");
    assert_eq!(result(vm, "c"), "pending");
    s.callers(vec![h]).unwrap();
    let snap = until(s, "held callers", |snap| {
        snap.beam.callers.as_ref().is_some_and(|(m, _)| {
            m.servers
                .first()
                .is_some_and(|sv| m.callers_of(sv).iter().all(|x| x.held))
        })
    });
    let (msg, _) = snap.beam.callers.as_ref().unwrap();
    for x in msg.callers_of(&msg.servers[0]) {
        assert!(x.remaining_ms.unwrap() < 0, "past the timeout: {x:?}");
    }
    s.resume(h).unwrap();
    assert_eq!(wait_result(vm, "b"), "ok", "held b got its reply");
    assert_eq!(wait_result(vm, "c"), "ok", "held c got its reply");
    let snap = s.snapshot();
    assert!(snap.beam.mailbox(h.pid).is_none() && !snap.beam.holds(h.pid));
    eprintln!("ok  held callers survived a 5.5 s pause (timeout 5 s) and got :ok");
    h
}

/// The debugger's call history and the user's `:dbg` session on the same process, and
/// what recording costs per call.
fn history_beside_user_dbg_and_overhead(s: &DebugSession, vm: &mut Vm, cart: ProcessHandle) {
    let dbg0 = dbg_reaches(vm, 3);
    assert_eq!(dbg0, 3, "the user's :dbg saw a, b and c");

    s.history_start(vec![cart]).unwrap();
    until(s, "recording", |snap| snap.beam.records(cart.pid));
    for item in ["d", "e"] {
        vm.cmd(&format!("beam call {{\"{item}\", 5000}}"));
        assert_eq!(wait_result(vm, item), "ok");
    }
    s.history(cart, None, 100).unwrap();
    let snap = until(s, "history", |snap| {
        snap.beam
            .history(cart.pid)
            .is_some_and(|h| h.events.len() >= 4)
    });
    let page = snap.beam.history(cart.pid).unwrap();
    let calls: Vec<String> = page
        .events
        .iter()
        .map(|e| {
            format!(
                "{:?} {}/{} {}",
                e.kind,
                page.text.get(e.mfa.function),
                e.mfa.arity,
                page.text.get(e.preview)
            )
        })
        .collect();
    eprintln!("history: {calls:#?}");
    assert!(
        page.events.iter().any(|e| e.kind == HistoryKind::Call
            && page.text.get(e.mfa.function) == "handle_call"
            && page.text.get(e.preview).contains("\"e\"")),
        "{calls:?}"
    );
    assert!(page.events.iter().any(|e| e.kind == HistoryKind::Return));
    // The user's session saw both calls too.
    let dbg1 = dbg_reaches(vm, dbg0 + 2);
    assert_eq!(dbg1, dbg0 + 2, "the user's :dbg still sees its own events");
    // Stopping ours leaves theirs.
    s.history_stop(None).unwrap();
    until(s, "not recording", |snap| !snap.beam.records(cart.pid));
    vm.cmd("beam call {\"f\", 5000}");
    assert_eq!(wait_result(vm, "f"), "ok");
    assert_eq!(
        dbg_reaches(vm, dbg1 + 1),
        dbg1 + 1,
        "the user's :dbg outlives ours"
    );
    vm.cmd("beam dbg_stop nil");
    eprintln!(
        "ok  a user :dbg session alongside saw all its {} events",
        dbg1 + 1
    );

    // Overhead: a GenServer call every 100 µs (≈ 16k trace events a second, under the
    // rate guard), each timed in the VM; recording off, then on.
    let n = 4000;
    let _warm = bench(vm, 500, 100);
    let off = bench(vm, n, 100);
    s.history_start(vec![cart]).unwrap();
    until(s, "recording", |snap| snap.beam.records(cart.pid));
    let on = bench(vm, n, 100);
    let snap = s.snapshot();
    assert!(
        snap.beam.records(cart.pid),
        "the rate guard did not stop it"
    );
    let (p50_off, p50_on) = (pct(&off, 50.0), pct(&on, 50.0));
    let (p99_off, p99_on) = (pct(&off, 99.0), pct(&on, 99.0));
    eprintln!(
        "history overhead per GenServer call ({n} calls, load {}):\n  off: {}\n  on:  {}\n  \
         p50 +{:.1} µs ({:+.0} %), p99 +{:.1} µs",
        load(),
        summary_us(&off),
        summary_us(&on),
        p50_on - p50_off,
        (p50_on / p50_off - 1.0) * 100.0,
        p99_on - p99_off
    );
    // A traced call is two trace messages, two previews and two ring inserts; the previews
    // run in the low-priority recorder, not in the caller's path (ADR 0605: ≈ +4 µs).
    assert!(
        p50_on - p50_off < 25.0,
        "recording costs < 25 µs per call at p50"
    );
}

fn summary_us(v: &[f64]) -> String {
    format!(
        "p50 {:.1} µs, p90 {:.1} µs, p99 {:.1} µs",
        pct(v, 50.0),
        pct(v, 90.0),
        pct(v, 99.0)
    )
}

/// A crashing GenServer (recorded): a crash event with its reason, stack and history.
fn crash_event(s: &DebugSession, vm: &mut Vm, cart: (u32, u32), h: ProcessHandle) {
    let before = s.snapshot().beam.notices.len();
    let t0 = Instant::now();
    vm.cmd("beam crash nil");
    let snap = until(s, "crash event", |snap| {
        snap.beam.notices[before.min(snap.beam.notices.len())..]
            .iter()
            .any(|n| matches!(&n.kind, NoticeKind::Crashed(c) if same_w(c.pid, cart)))
    });
    let ms_ = t0.elapsed().as_secs_f64() * 1e3;
    let c = snap.beam.notices[before..]
        .iter()
        .find_map(|n| match &n.kind {
            NoticeKind::Crashed(c) if same_w(c.pid, cart) => Some(c),
            _ => None,
        })
        .unwrap();
    let t = &c.text;
    assert_eq!(c.class, RaiseClass::Error);
    assert_eq!(c.kind.map(|k| t.get(k)), Some("Elixir.KeyError"));
    // An Erlang `{badkey, K}`, named as Elixir names it, with KeyError's message.
    let msg = c.message.map(|m| t.get(m)).unwrap_or("");
    assert!(
        msg.starts_with("key {:missing, ") && msg.ends_with(" not found"),
        "{msg}"
    );
    assert_eq!(c.registered_name.map(|n| t.get(n)), Some(CART));
    assert!(
        c.stack.iter().any(
            |e| e.mfa.is_some_and(|m| t.get(m.function) == "handle_cast")
                && e.line == Some(line_of(LAB, "crash"))
        ),
        "the stack has handle_cast at the crash line"
    );
    assert_eq!(
        c.last_message.map(|m| t.get(m)),
        Some("{:\"$gen_cast\", :crash}")
    );
    assert!(c.history_total > 0 && !c.history.is_empty());
    let last = c.history.last().unwrap();
    eprintln!(
        "crash event in {ms_:.0} ms: {} ({}), {} stack entries, history {} of {} (last: {:?} \
         {})",
        t.get(c.reason),
        t.get(c.message.unwrap_or_default()),
        c.stack.len(),
        c.history.len(),
        c.history_total,
        last.kind,
        t.get(last.mfa.function)
    );
    assert!(
        c.history
            .iter()
            .any(|e| t.get(e.mfa.function) == "handle_cast"),
        "the history has the crashing handle_cast"
    );
    assert!(
        c.history
            .iter()
            .all(|e| !t.get(e.mfa.function).starts_with("module_info")),
        "generated reflection is not recorded"
    );
    let snap = s.snapshot();
    assert!(
        !snap.beam.records(h.pid),
        "a crashed process is no longer recorded"
    );
}

fn same_w(p: ide_debug::decode::WirePid, b: (u32, u32)) -> bool {
    (p.id, p.serial) == b
}

/// Break on raise in a controller (instrumented by a breakpoint elsewhere in it): the stop
/// is at the raise line with the variables there, and it can only continue. A raise in an
/// uninstrumented project module is a notice.
fn raise_in_a_controller(s: &DebugSession, vm: &mut Vm) {
    let ok_line = line_of(CTRL, "ok");
    let raise_line = line_of(CTRL, "raise");
    let file = source(CTRL);
    s.set_breakpoint(&file, ok_line, &module_of(CTRL, ok_line), Scope::Any)
        .unwrap();
    assert_eq!(
        resolved(s, CTRL, ok_line),
        (Status::Verified, Some(ok_line))
    );
    let opts = BeamOptions {
        break_on_raise: true,
        ..BeamOptions::default()
    };
    s.set_beam_options(opts).unwrap();
    until(s, "options", |snap| snap.beam.applied == Some(opts));

    // No raise: no stop.
    assert_eq!(http(vm.port, "/api/beam_lab/raise/2"), 200);
    assert!(s.snapshot().paused.is_empty());

    let t0 = now_ns();
    let req = std::thread::spawn({
        let port = vm.port;
        move || http(port, "/api/beam_lab/raise/10")
    });
    let p = stop_of(s, "the raise", |_| true);
    let stop_ms = ms(p.timing.model_ns - t0);
    let t = &p.stop.text;
    assert_eq!(p.stop.paused.reason, StopReason::Raise);
    assert_eq!(p.stop.paused.line, Some(raise_line));
    assert_eq!(t.get(p.stop.paused.mfa.function), "raise_it");
    let ri = p.stop.paused.raise.expect("what is raised");
    assert_eq!(ri.class, RaiseClass::Error);
    assert_eq!(ri.kind.map(|k| t.get(k)), Some("Elixir.ArgumentError"));
    assert_eq!(ri.message.map(|m| t.get(m)), Some("bad 20"));
    let top = &p.stop.frames.frames[0];
    let vars: Vec<(String, String)> = p
        .stop
        .frames
        .vars_of(top)
        .iter()
        .map(|v| (t.get(v.name).to_owned(), t.get(v.value).to_owned()))
        .collect();
    eprintln!(
        "raise stop in {stop_ms:.1} ms at {}:{raise_line}: {} {:?}; vars {vars:?}",
        CTRL,
        t.get(ri.kind.unwrap()),
        t.get(ri.message.unwrap())
    );
    let var = |n: &str| vars.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    assert_eq!(var("x"), Some("10"));
    assert_eq!(var("y"), Some("20"));
    assert!(var("conn").is_some(), "{vars:?}");
    assert!(
        vars.iter().all(|(k, _)| !k.starts_with("_iridis")),
        "the raise point's own variable is hidden"
    );
    // Only continue.
    s.step_over(p.handle).unwrap();
    let snap = until(s, "step refused", |snap| {
        snap.last_error
            .as_deref()
            .is_some_and(|e| matches!(e, CommandError::Failed { .. }))
    });
    eprintln!("step at a raise: {}", snap.last_error.as_ref().unwrap());
    let snap = until(s, "still paused", |snap| {
        snap.paused(p.handle).is_some_and(|x| !x.resuming)
    });
    assert!(snap.paused(p.handle).is_some());
    s.resume(p.handle).unwrap();
    assert_eq!(
        req.join().unwrap(),
        500,
        "the exception went on after continue"
    );

    // An uninstrumented project module: a notice. The loader arms a module as it loads it
    // (DBG-13, ADR 0651): the first raise after the load is seen, with no wait.
    vm.cmd("beam load_other nil");
    let before = s.snapshot().beam.notices.len();
    // The raise notice whose message starts with `what` (the controller's re-raise above
    // gives one too, in the router).
    fn notice<'a>(
        snap: &'a DebugSnapshot,
        before: usize,
        what: &str,
    ) -> Option<&'a ide_debug::decode::beam::RaisedMsg> {
        snap.beam.notices[before.min(snap.beam.notices.len())..]
            .iter()
            .find_map(|n| match &n.kind {
                NoticeKind::Raised(r)
                    if r.message.is_some_and(|m| r.text.get(m).starts_with(what)) =>
                {
                    Some(r)
                }
                _ => None,
            })
    }
    vm.cmd("beam other 3");
    let snap = until(s, "raise notice", |snap| {
        notice(snap, before, "other").is_some()
    });
    let r = notice(&snap, before, "other").unwrap();
    let t = &r.text;
    let mfa = r.mfa.unwrap();
    assert_eq!(t.get(mfa.module), "Elixir.Shop.BeamLab.Other");
    assert_eq!(t.get(mfa.function), "boom");
    assert_eq!(r.message.map(|m| t.get(m)), Some("other 3"));
    eprintln!(
        "raise notice: {}.{}/{} {}",
        t.get(mfa.module),
        t.get(mfa.function),
        mfa.arity,
        t.get(r.preview)
    );
    // A module loaded by the very call that raises in it, microseconds later.
    let t0 = now_ns();
    let fresh = atom_of(&vm.cmd("beam fresh 4"), "fresh");
    assert_eq!(fresh, "spawned", "Fresh was loaded before the call");
    let snap = until(s, "raise notice in a module just loaded", |snap| {
        notice(snap, before, "fresh").is_some()
    });
    let r = notice(&snap, before, "fresh").unwrap();
    let t = &r.text;
    let mfa = r.mfa.unwrap();
    assert_eq!(t.get(mfa.module), "Elixir.Shop.BeamLab.Fresh");
    assert_eq!(t.get(mfa.function), "boom");
    assert_eq!(r.message.map(|m| t.get(m)), Some("fresh 4"));
    eprintln!(
        "raise notice in a module loaded by the raising call: {:.1} ms after the command",
        ms(now_ns() - t0)
    );
    s.set_beam_options(BeamOptions::default()).unwrap();
    s.clear_breakpoint(&file, ok_line).unwrap();
}
