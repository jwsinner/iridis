//! Steps in the debug session against a fake helper on the real framed channel (ticket
//! DBG-04): the requests the step API sends, the stepping set (resumed for a step, stopped
//! again, cancelled, exited), "continued in process X", run to cursor, and an engine from
//! before DBG-04. The real engine's stop sequences are `stepping_elixir.rs`.

#![allow(clippy::disallowed_macros, clippy::disallowed_types, missing_docs)] // HOT-OK: tests

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_debug::decode::{Status, StopReason};
use ide_debug::model::{CommandError, DebugSnapshot, LinkState, ProcessHandle};
use ide_debug::session::{DebugSession, SessionConfig, wait_for};
use ide_debug::wire::{Scope, StepKind, event, method};
use ide_runtime::channel::ErrorCode;
use ide_runtime::helper::TermTree;
use support::*;

const T: Duration = Duration::from_secs(20);
const FILE: &str = "/src/lib/shop_web/controllers/product_controller.ex";
const CTRL: &str = "Elixir.ShopWeb.ProductController";

fn session_with(config: SessionConfig) -> DebugSession {
    DebugSession::start(config, || {}).unwrap()
}

fn until(
    d: &DebugSession,
    what: &str,
    pred: impl Fn(&DebugSnapshot) -> bool,
) -> std::sync::Arc<DebugSnapshot> {
    match wait_for(d, T, pred) {
        Ok(s) => s,
        Err(s) => panic!("timed out waiting for {what}: {s:#?}"),
    }
}

/// Attached, with a verified breakpoint at line 7 and process 100 stopped there.
fn stopped_at_7(d: &DebugSession, f: &mut Fake) -> ProcessHandle {
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let r = f.expect(method::BREAKPOINT_SET);
    f.ok(r.id, &bp(CTRL, 7, Some(7), "verified"));
    until(d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    f.event(event::STOPPED, &stopped(100, CTRL, 7, 3, 1));
    until(d, "stopped", |s| s.paused.len() == 1).paused[0].handle
}

fn atom(t: &TermTree, k: &str) -> String {
    t.as_atom(t.map_get(t.root(), k).unwrap())
        .unwrap()
        .to_owned()
}

fn pid_of(t: &TermTree, k: &str) -> u32 {
    t.as_pid(t.map_get(t.root(), k).unwrap()).unwrap().id
}

/// A STOPPED that ends a step of `kind` (`from`: the process whose step continued here).
fn step_stop(pid: u32, line: i64, kind: &str, from: Option<u32>) -> T {
    let mut s = stopped(pid, CTRL, line, 2, 1);
    if let T::M(kv) = &mut s {
        kv.retain(|(k, _)| k != "breakpoint" && k != "reason");
        kv.push(("reason".into(), a("step")));
        kv.push((
            "step".into(),
            m(vec![
                ("kind", a(kind)),
                ("from", from.map_or(a("undefined"), T::P)),
                ("t_step", T::I(now_ns())),
            ]),
        ));
    }
    s
}

fn step_answer(pid: u32, kind: &str) -> T {
    m(vec![
        ("pid", T::P(pid)),
        ("kind", a(kind)),
        ("depth", T::I(4)),
        ("lines", T::I(6)),
        ("follow", T::I(0)),
        ("instrumented", T::L(vec![a("Elixir.Shop.Catalog")])),
    ])
}

fn resumed_for(pid: u32, kind: &str) -> T {
    m(vec![
        ("pid", T::P(pid)),
        ("reason", a("step")),
        ("step", a(kind)),
    ])
}

#[test]
fn steps_track_the_stepping_set_and_follow_into_another_process() {
    let (mut rs, mut f) = attach();
    let d = session_with(SessionConfig {
        project_root: Some(PathBuf::from("/src")),
        step_packages: vec!["phoenix".into()],
        ..SessionConfig::default()
    });
    d.bind_session(&mut rs).unwrap();
    let h = stopped_at_7(&d, &mut f);

    // The first step of a link sends the options first (pipelined, applied in order).
    d.step_over(h).unwrap();
    let r = f.expect(method::STEP_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    let root = t.map_get(t.root(), "project_root").unwrap();
    assert_eq!(t.as_binary(root), Some(&b"/src"[..]));
    let pk = t.list(t.map_get(t.root(), "packages").unwrap());
    assert_eq!(pk.len(), 1);
    assert_eq!(t.as_binary(pk[0]), Some(&b"phoenix"[..]));
    f.ok(r.id, &m(vec![]));
    let r = f.expect(method::STEP);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(
        (pid_of(&t, "pid"), atom(&t, "kind").as_str()),
        (100, "over")
    );
    let s = until(&d, "resuming", |s| {
        s.paused.first().is_some_and(|p| p.resuming)
    });
    assert!(s.stepping.is_empty());
    f.ok(r.id, &step_answer(100, "over"));
    f.event(event::RESUMED, &resumed_for(100, "over"));
    let s = until(&d, "stepping", |s| {
        s.paused.is_empty() && s.stepping.len() == 1
    });
    assert_eq!(s.stepping[0].kind, StepKind::Over);
    assert_eq!(s.stepping[0].handle, h);
    assert!(s.stepping(h).is_some());

    // The step stops at line 9.
    f.event(event::STOPPED, &step_stop(100, 9, "over", None));
    let s = until(&d, "stepped", |s| {
        s.paused.len() == 1 && s.stepping.is_empty()
    });
    let p = &s.paused[0];
    assert_eq!(p.stop.paused.line, Some(9));
    assert_eq!(p.stop.paused.reason, StopReason::Step);
    assert_eq!(p.breakpoint, None);
    let info = p.stop.paused.step.unwrap();
    assert_eq!(info.kind, StepKind::Over);
    assert!(info.from.is_none() && info.t_step_ns.is_some());

    // Step into a GenServer call: the step continues in process 200, which stops; 100 runs
    // on (stepping) until its own next line.
    d.step_into(h).unwrap();
    let r = f.expect(method::STEP);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(atom(&t, "kind"), "into", "no second STEP_OPTIONS in a link");
    f.ok(r.id, &step_answer(100, "into"));
    f.event(event::RESUMED, &resumed_for(100, "into"));
    f.event(
        event::STEP_CONTINUED,
        &m(vec![
            ("pid", T::P(100)),
            ("to", T::P(200)),
            ("mfa", mfa("Elixir.Shop.Counter", "handle_call", 3)),
            ("line", T::I(12)),
        ]),
    );
    f.event(event::STOPPED, &step_stop(200, 12, "into", Some(100)));
    let s = until(&d, "continued", |s| {
        s.paused.len() == 1 && s.stepping.first().is_some_and(|x| x.continued_in.is_some())
    });
    assert_eq!(s.stepping[0].kind, StepKind::Into);
    assert_eq!(s.stepping[0].continued_in.unwrap().id, 200);
    let p200 = &s.paused[0];
    assert_eq!(p200.handle.pid.id, 200);
    let from = p200.stop.paused.step.unwrap().from.unwrap();
    assert_eq!(from.id, 100);

    // Continue on the stepping process cancels its step.
    d.resume(h).unwrap();
    let r = f.expect(method::CONTINUE);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(pid_of(&t, "pid"), 100);
    f.ok(
        r.id,
        &m(vec![("pid", T::P(100)), ("step_cancelled", a("true"))]),
    );
    f.event(
        event::STEP_ENDED,
        &m(vec![("pid", T::P(100)), ("reason", a("cancelled"))]),
    );
    let s = until(&d, "cancelled", |s| s.stepping.is_empty());
    assert_eq!(s.paused.len(), 1, "200 is still paused");
    assert_eq!(s.stats.decode_errors, 0);
    assert!(s.last_error.is_none(), "{:?}", s.last_error);
}

#[test]
fn run_to_cursor_resolves_the_module_and_reports_unbreakable_lines() {
    let (mut rs, mut f) = attach();
    let d = session_with(SessionConfig::default());
    d.bind_session(&mut rs).unwrap();
    let h = stopped_at_7(&d, &mut f);

    // The module comes from the file when the caller does not pass it.
    let dir = std::env::temp_dir().join(format!("dbg04-run-to-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("thing.ex");
    std::fs::write(
        &file,
        "defmodule Shop.Outer do\n  defmodule Inner do\n    def f(x) do\n      x + 1\n    end\n  end\nend\n",
    )
    .unwrap();
    d.run_to(h, &file, 4).unwrap();
    let r = f.expect(method::STEP_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    assert!(
        t.map_get(t.root(), "project_root").is_none(),
        "no root: the VM's working directory"
    );
    f.ok(r.id, &m(vec![]));
    let r = f.expect(method::RUN_TO);
    let t = TermTree::decode(&r.payload).unwrap();
    let module = t.map_get(t.root(), "module").unwrap();
    assert_eq!(t.as_binary(module), Some(&b"Elixir.Shop.Outer.Inner"[..]));
    assert_eq!(t.as_int(t.map_get(t.root(), "line").unwrap()), Some(4));
    assert_eq!(pid_of(&t, "pid"), 100);
    // The line cannot be stopped at: the engine leaves the process paused.
    f.ok(
        r.id,
        &m(vec![
            ("pid", T::P(100)),
            ("kind", a("run_to")),
            ("module", a("Elixir.Shop.Outer.Inner")),
            ("requested_line", T::I(4)),
            ("line", a("undefined")),
            ("status", a("unverified")),
            ("reason", a("not_in_function")),
        ]),
    );
    let s = until(&d, "run-to refused", |s| s.last_error.is_some());
    assert!(!s.paused[0].resuming, "still paused, not resuming");
    let e = s.last_error.as_ref().unwrap().to_string();
    assert!(e.contains("not_in_function"), "{e}");

    // A known module; the line runs to.
    d.run_to_module(h, Path::new(FILE), 9, CTRL).unwrap();
    let r = f.expect(method::RUN_TO);
    f.ok(
        r.id,
        &m(vec![
            ("pid", T::P(100)),
            ("kind", a("run_to")),
            ("module", a(CTRL)),
            ("requested_line", T::I(9)),
            ("line", T::I(9)),
            ("status", a("verified")),
        ]),
    );
    f.event(event::RESUMED, &resumed_for(100, "run_to"));
    let s = until(&d, "running to", |s| s.stepping.len() == 1);
    assert_eq!(s.stepping[0].kind, StepKind::RunTo);
    assert_eq!(
        s.paused.len(),
        0,
        "{:?}",
        s.paused.iter().map(|p| p.handle).collect::<Vec<_>>()
    );

    // It exits while running to the line.
    f.event(
        event::PROCESS_EXITED,
        &m(vec![
            ("pid", T::P(100)),
            ("reason", a("normal")),
            ("stepping", a("true")),
        ]),
    );
    until(&d, "exited", |s| s.stepping.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn steps_on_a_process_that_is_not_paused_fail_and_an_older_engine_is_tolerated() {
    let (mut rs, mut f) = attach();
    let d = session_with(SessionConfig::default());
    d.bind_session(&mut rs).unwrap();
    let h = stopped_at_7(&d, &mut f);
    let other = ProcessHandle {
        link: h.link,
        pid: ide_debug::wire::ProcId { id: 999, ..h.pid },
    };
    d.step_over(other).unwrap();
    let s = until(&d, "not paused", |s| s.last_error.is_some());
    assert_eq!(**s.last_error.as_ref().unwrap(), CommandError::NotPaused);

    // An engine before DBG-04: STEP_OPTIONS and STEP are unknown methods. The options'
    // refusal is silent; the step's is shown and the process stays paused.
    d.step_out(h).unwrap();
    let r = f.expect(method::STEP_OPTIONS);
    f.c.respond_error(r.id, ErrorCode(5), "unknown method")
        .unwrap();
    let r = f.expect(method::STEP);
    f.c.respond_error(r.id, ErrorCode(5), "unknown method")
        .unwrap();
    let s = until(&d, "step refused", |s| {
        s.last_error
            .as_ref()
            .is_some_and(|e| matches!(**e, CommandError::Failed { .. }))
    });
    assert!(!s.paused[0].resuming);
    assert!(s.stepping.is_empty());
    match &**s.last_error.as_ref().unwrap() {
        CommandError::Failed { method: m, .. } => assert_eq!(*m, method::STEP),
        e => panic!("{e:?}"),
    }
    let _ = Status::Verified;
}
