//! The debug session against a fake helper on the real framed channel (ticket DBG-03):
//! non-stop pausing, stop priority over bulk answers and full queues, ordering, re-arm on
//! reconnect with stale handles, and what happens when the VM cannot be debugged.

#![allow(clippy::disallowed_macros, clippy::disallowed_types, missing_docs)] // HOT-OK: tests

mod support;

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ide_debug::decode::Status;
use ide_debug::lines::LineEdit;
use ide_debug::model::Command;
use ide_debug::model::{BpState, CommandError, DebugSnapshot, LinkState, Rearm, SourceCheck};
use ide_debug::session::{DebugSession, SessionConfig, wait_for};
use ide_debug::wire::{MessageTarget, Scope, event, method};
use ide_runtime::channel::{ErrorCode, Flags};
use ide_runtime::helper::{
    CAP_DEBUG, CAP_SOURCE, ProcessOptions, ProcessSelection, RuntimeListener, TermTree,
};
use support::*;

const T: Duration = Duration::from_secs(20);
const FILE: &str = "/src/lib/shop_web/controllers/product_controller.ex";
const CTRL: &str = "Elixir.ShopWeb.ProductController";

fn session() -> DebugSession {
    DebugSession::start(SessionConfig::default(), || {}).unwrap()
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

fn resolved(s: &DebugSnapshot, line: u32) -> Option<(Status, Option<u32>)> {
    let b = s.breakpoint_at(Path::new(FILE), line)?;
    match &b.state {
        BpState::Resolved { status, line, .. } => Some((*status, *line)),
        _ => None,
    }
}

/// Answers DEBUG_INFO and one BREAKPOINT_SET per entry of `answers` (in the order the
/// host sends them), returning the requested lines in that order.
fn arm(f: &mut Fake, answers: &[(i64, Option<i64>, &str)]) -> Vec<i64> {
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let mut lines = Vec::new();
    for _ in answers {
        let r = f.expect(method::BREAKPOINT_SET);
        let t = TermTree::decode(&r.payload).unwrap();
        let line = t.as_int(t.map_get(t.root(), "line").unwrap()).unwrap();
        let (_, to, status) = answers.iter().find(|a| a.0 == line).expect("asked line");
        f.ok(r.id, &bp(CTRL, line, *to, status));
        lines.push(line);
    }
    lines
}

#[test]
fn non_stop_paused_set_frames_and_resume() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    let s = until(&d, "stored", |s| {
        s.breakpoint_at(Path::new(FILE), 7).is_some()
    });
    assert_eq!(
        s.breakpoint_at(Path::new(FILE), 7).unwrap().state,
        BpState::Unarmed,
        "unbound: stored, not sent"
    );
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[(7, Some(7), "verified")]);
    let s = until(&d, "verified", |s| {
        matches!(s.state, LinkState::Attached { .. })
            && resolved(s, 7) == Some((Status::Verified, Some(7)))
    });
    let bp_id = s.breakpoint_at(Path::new(FILE), 7).unwrap().id;

    // Two processes stop at once; both stay paused (non-stop).
    f.event(event::STOPPED, &stopped(100, CTRL, 7, 3, 2));
    f.event(event::STOPPED, &stopped(101, CTRL, 7, 3, 2));
    let s = until(&d, "two paused", |s| s.paused.len() == 2);
    for p in s.paused.iter() {
        assert_eq!(p.breakpoint, Some(bp_id));
        let st = &p.stop;
        assert_eq!(st.paused.line, Some(7));
        assert_eq!(st.text.get(st.paused.mfa.module), CTRL);
        assert_eq!(st.frames.frames.len(), 3);
        let vars = st.frames.vars_of(&st.frames.frames[0]);
        let names: Vec<&str> = vars.iter().map(|v| st.text.get(v.name)).collect();
        assert_eq!(names, ["v0", "v1"]);
        assert_eq!(st.text.get(vars[1].value), "%{n: 1}");
        assert!(st.frames.vars_of(&st.frames.frames[1]).is_empty());
        assert!(p.timing.model_ns >= p.timing.popped_ns && p.timing.t_hit_ns.is_some());
    }
    let h100 = s.paused[0].handle;
    assert_eq!(h100.pid.id, 100);

    // Another frame's variables, on request.
    d.frames(h100, Some(1)).unwrap();
    let r = f.expect(method::FRAMES);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_int(t.map_get(t.root(), "frame").unwrap()), Some(1));
    let mut fr = stopped(100, CTRL, 7, 2, 0);
    if let T::M(kv) = &mut fr {
        kv.retain(|(k, _)| k == "frames");
        kv.push(("omitted".into(), T::I(0)));
        kv.push(("approximate".into(), a("false")));
    }
    f.ok(r.id, &fr);
    until(&d, "frames", |s| {
        s.paused(h100).is_some_and(|p| p.frames.is_some())
    });

    // Resume one; the other stays paused.
    d.resume(h100).unwrap();
    let r = f.expect(method::CONTINUE);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(
        t.as_pid(t.map_get(t.root(), "pid").unwrap()).unwrap().id,
        100
    );
    f.ok(r.id, &m(vec![("pid", T::P(100))]));
    f.event(
        event::RESUMED,
        &m(vec![("pid", T::P(100)), ("reason", a("continue"))]),
    );
    let s = until(&d, "one resumed", |s| s.paused.len() == 1);
    assert_eq!(s.paused[0].handle.pid.id, 101);

    // A process that exits while paused leaves the set.
    f.event(
        event::PROCESS_EXITED,
        &m(vec![("pid", T::P(101)), ("reason", a("killed"))]),
    );
    until(&d, "exited", |s| s.paused.is_empty());
    drop(d);
    // Dropping the session detaches the engine: nothing stays paused without an IDE.
    let r = f.expect(method::DEBUG_DETACH);
    f.ok(
        r.id,
        &m(vec![
            ("resumed", T::I(0)),
            ("restored", T::L(vec![])),
            ("pending", T::L(vec![])),
        ]),
    );
    drop(rs);
}

/// ticket DBG-03 acceptance (host side): a STOPPED sent right behind a 2 MiB PROCESSES
/// answer is decoded into the model before that answer is decoded.
#[test]
fn stop_is_decoded_before_a_2mib_processes_answer_completes() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[]);
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });

    // ~2 MiB of rows, just under the host's maximum payload.
    let mut rows = Vec::new();
    let mut i = 1000u32;
    // Each row encodes to 40 bytes.
    while rows.len() < 51_000 {
        rows.push(T::Tu(vec![T::P(i), a("waiting")]));
        i += 1;
    }
    let answer = enc(&m(vec![
        ("rows", T::L(rows)),
        ("total", T::I(i64::from(i - 1000))),
        ("omitted", T::I(0)),
    ]));
    assert!(
        answer.len() > 1_900_000 && answer.len() <= 2_097_152,
        "{}",
        answer.len()
    );
    let stop = enc(&stopped(7, CTRL, 7, 64, 64));

    for round in 0..5 {
        let client = rs.client().clone();
        let pending = client
            .processes(&ProcessSelection::All, &ProcessOptions::default())
            .unwrap();
        let r = f.expect(0x0104);
        // The worst order on the wire: the bulk answer first, the stop right behind it.
        f.c.queue(
            ide_runtime::channel::Kind::Response,
            Flags::NONE,
            0,
            r.id,
            &answer,
        )
        .unwrap();
        f.c.queue(
            ide_runtime::channel::Kind::Event,
            Flags::NONE,
            event::STOPPED,
            0,
            &stop,
        )
        .unwrap();
        f.c.flush().unwrap();
        let list = pending.wait().unwrap();
        let done = now_ns();
        assert_eq!(list.rows.len() as u32, i - 1000);
        let s = until(&d, "the stop", |s| s.paused.len() == 1);
        let p = &s.paused[0];
        eprintln!(
            "round {round}: stop in the model {:.3} ms before the 2 MiB answer was decoded",
            (done - p.timing.model_ns) as f64 / 1e6
        );
        assert!(
            p.timing.model_ns < done,
            "the stop waited for the bulk answer"
        );
        f.event(
            event::RESUMED,
            &m(vec![("pid", T::P(7)), ("reason", a("continue"))]),
        );
        until(&d, "resumed", |s| s.paused.is_empty());
    }
    drop(rs);
}

/// Stops are never dropped: the session's DropNewest policy applies to node events only.
#[test]
fn stops_are_never_dropped_when_the_event_queue_is_full() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[]);
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    // Nobody polls the session's own queue: 3,000 node events overflow its 1,024 items.
    let up = enc(&T::Tu(vec![a("node_up"), a("peer@host"), a("visible")]));
    for _ in 0..3000 {
        f.c.queue(
            ide_runtime::channel::Kind::Event,
            Flags::NONE,
            0x0201,
            0,
            &up,
        )
        .unwrap();
    }
    for pid in 0..300u32 {
        let st = enc(&stopped(10_000 + pid, CTRL, 7, 4, 4));
        f.c.queue(
            ide_runtime::channel::Kind::Event,
            Flags::NONE,
            event::STOPPED,
            0,
            &st,
        )
        .unwrap();
    }
    f.c.flush().unwrap();
    let s = until(&d, "300 paused", |s| s.paused.len() == 300);
    assert_eq!(s.stats.decode_errors, 0);
    rs.poll_events();
    // The node events were dropped (and counted); not one stop was.
    let _ = rs.take_debug_events();
    drop(rs);
}

#[test]
fn an_overtaken_answer_never_undoes_a_newer_event() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let r = f.expect(method::BREAKPOINT_SET);
    // The answer says pending (old code still runs); the event right behind it says
    // verified. Whatever order the session handles them in, verified wins.
    f.c.queue(
        ide_runtime::channel::Kind::Response,
        Flags::NONE,
        0,
        r.id,
        &enc(&bp(CTRL, 7, None, "pending")),
    )
    .unwrap();
    f.c.queue(
        ide_runtime::channel::Kind::Event,
        Flags::NONE,
        event::BREAKPOINT_RESOLVED,
        0,
        &enc(&bp(CTRL, 7, Some(7), "verified")),
    )
    .unwrap();
    f.c.flush().unwrap();
    until(&d, "verified", |s| {
        resolved(s, 7) == Some((Status::Verified, Some(7)))
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        resolved(&d.snapshot(), 7),
        Some((Status::Verified, Some(7)))
    );
    drop(rs);
}

/// ticket DBG-03 acceptance (host side): after a reconnect the store is re-armed and each
/// resolution compared with the one before; handles of the old connection are stale.
#[test]
fn reconnect_rearms_the_store_and_old_handles_are_stale() {
    let (mut rs, mut f) = attach();
    let d = session();
    for l in [3, 7, 8] {
        d.set_breakpoint(FILE, l, CTRL, Scope::Any).unwrap();
    }
    d.bind_session(&mut rs).unwrap();
    let first = [
        (3, None, "unverified"),
        (7, Some(7), "verified"),
        (8, Some(9), "moved"),
    ];
    assert_eq!(arm(&mut f, &first), [3, 7, 8], "sent in store order");
    until(&d, "armed", |s| {
        resolved(s, 8) == Some((Status::Moved, Some(9)))
    });
    f.event(event::STOPPED, &stopped(100, CTRL, 7, 2, 1));
    let s = until(&d, "paused", |s| s.paused.len() == 1);
    let old = s.paused[0].handle;
    assert_eq!(old.link, 1);

    // The connection is lost: the engine resumed everyone; the store stays.
    drop(f);
    let s = until(&d, "lost", |s| matches!(s.state, LinkState::Lost(_)));
    assert!(s.paused.is_empty());
    assert!(s.breakpoints.iter().all(|b| b.state == BpState::Unarmed));
    drop(rs);

    // A new connection: everything is sent again.
    let (mut rs2, mut f2) = attach_with(RuntimeListener::bind().unwrap(), ALL_CAPS & !CAP_SOURCE);
    d.bind_session(&mut rs2).unwrap();
    let again = [
        (3, None, "unverified"),
        (7, Some(7), "verified"),
        // Line 8 now resolves differently (the code changed meanwhile).
        (8, Some(10), "moved"),
    ];
    arm(&mut f2, &again);
    let s = until(&d, "re-armed", |s| {
        s.link == 2
            && s.breakpoints
                .iter()
                .all(|b| matches!(b.state, BpState::Resolved { .. }))
    });
    let rearm = |l| s.breakpoint_at(Path::new(FILE), l).unwrap().rearm;
    assert_eq!(rearm(3), Rearm::Same);
    assert_eq!(rearm(7), Rearm::Same);
    assert_eq!(
        rearm(8),
        Rearm::Changed {
            status: Status::Moved,
            line: Some(9)
        }
    );
    assert_eq!(
        d.resume(old),
        Err(CommandError::Stale {
            handle: 1,
            current: 2
        })
    );
    // A stop of the new connection gets a handle of link 2.
    f2.event(event::STOPPED, &stopped(100, CTRL, 7, 2, 1));
    let s = until(&d, "paused again", |s| s.paused.len() == 1);
    assert_eq!(s.paused[0].handle.link, 2);
    drop(rs2);
}

#[test]
fn clearing_a_breakpoint_in_flight_clears_it_in_the_engine() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[]);
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    d.clear_breakpoint(Path::new(FILE), 7).unwrap();
    let set = f.expect(method::BREAKPOINT_SET);
    let clr = f.expect(method::BREAKPOINT_CLEAR);
    f.ok(set.id, &bp(CTRL, 7, Some(7), "verified"));
    f.ok(
        clr.id,
        &m(vec![("cleared", a("true")), ("restored", a("true"))]),
    );
    std::thread::sleep(Duration::from_millis(50));
    let s = d.snapshot();
    assert!(s.breakpoints.is_empty(), "{:?}", s.breakpoints);
    drop(rs);
}

/// Breakpoints follow line edits (ADR 0984): the store moves at once and nothing is sent;
/// the save clears each moved one at its old line and sets it at the new one; the
/// engine's answers about the old line still reach it before the save.
#[test]
fn breakpoints_follow_line_edits_and_are_rearmed_on_save() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    d.set_breakpoint(FILE, 12, CTRL, Scope::Any).unwrap();
    d.bind_session(&mut rs).unwrap();
    arm(
        &mut f,
        &[(7, Some(7), "verified"), (12, Some(12), "verified")],
    );
    until(&d, "armed", |s| {
        resolved(s, 12).is_some() && resolved(s, 7).is_some()
    });
    // Two lines added above line 7 (Enter twice at the end of row 2).
    let edits = vec![LineEdit {
        start: 2,
        before_code: false,
        old_end: 2,
        new_end: 4,
    }];
    d.command(Command::ShiftLines {
        file: FILE.into(),
        edits,
    })
    .unwrap();
    let s = until(&d, "moved", |s| {
        resolved(s, 9).is_some() && resolved(s, 14).is_some()
    });
    assert!(s.breakpoint_at(Path::new(FILE), 7).is_none());
    let b = s.breakpoint_at(Path::new(FILE), 9).unwrap();
    assert_eq!((b.line, b.armed), (9, 7));
    // Unsaved: the VM still runs the old code, so the engine keeps line 7 and its events
    // about line 7 are this breakpoint's.
    f.event(event::BREAKPOINT_RESOLVED, &bp(CTRL, 7, Some(8), "moved"));
    until(&d, "event on the old line", |s| {
        resolved(s, 9) == Some((Status::Moved, Some(8)))
    });
    assert!(
        f.req_within(Duration::from_millis(200)).is_none(),
        "nothing is sent before the save"
    );
    // Saved: cleared at 7 and 12, set at 9 and 14.
    d.command(Command::FileSaved(FILE.into())).unwrap();
    let mut cleared = Vec::new();
    let mut set = Vec::new();
    for _ in 0..4 {
        let r = f.req().expect("a request");
        let t = TermTree::decode(&r.payload).unwrap();
        let line = t.as_int(t.map_get(t.root(), "line").unwrap()).unwrap();
        match r.method {
            method::BREAKPOINT_CLEAR => {
                cleared.push(line);
                f.ok(
                    r.id,
                    &m(vec![("cleared", a("true")), ("restored", a("false"))]),
                );
            }
            method::BREAKPOINT_SET => {
                set.push(line);
                f.ok(r.id, &bp(CTRL, line, Some(line), "verified"));
            }
            other => panic!("unexpected method {other:#x}"),
        }
    }
    cleared.sort_unstable();
    set.sort_unstable();
    assert_eq!((cleared, set), (vec![7, 12], vec![9, 14]));
    let s = until(&d, "re-armed", |s| {
        resolved(s, 9) == Some((Status::Verified, Some(9)))
            && resolved(s, 14) == Some((Status::Verified, Some(14)))
    });
    let b = s.breakpoint_at(Path::new(FILE), 14).unwrap();
    assert_eq!(b.armed, 14);
    // A second save with nothing moved sends nothing.
    d.command(Command::FileSaved(FILE.into())).unwrap();
    assert!(f.req_within(Duration::from_millis(200)).is_none());

    // Lines deleted between two breakpoints put both on one line: one stays, and the
    // other is cleared where the engine holds it.
    d.command(Command::ShiftLines {
        file: FILE.into(),
        edits: vec![LineEdit {
            start: 8,
            before_code: true,
            old_end: 13,
            new_end: 8,
        }],
    })
    .unwrap();
    let s = until(&d, "merged", |s| s.breakpoints.len() == 1);
    assert_eq!(s.breakpoints[0].line, 9);
    let r = f.expect(method::BREAKPOINT_CLEAR);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_int(t.map_get(t.root(), "line").unwrap()), Some(14));
    f.ok(
        r.id,
        &m(vec![("cleared", a("true")), ("restored", a("false"))]),
    );

    // Reverted: back to the engine's lines, nothing sent.
    d.command(Command::ShiftLines {
        file: FILE.into(),
        edits: vec![LineEdit {
            start: 0,
            before_code: true,
            old_end: 0,
            new_end: 3,
        }],
    })
    .unwrap();
    until(&d, "moved down", |s| {
        s.breakpoints.first().is_some_and(|b| b.line == 12)
    });
    d.command(Command::FileReverted(FILE.into())).unwrap();
    until(&d, "reverted", |s| {
        s.breakpoints.first().is_some_and(|b| b.line == 9)
    });
    assert!(f.req_within(Duration::from_millis(200)).is_none());
    drop(rs);
}

#[test]
fn a_vm_without_the_debugger_is_unavailable_and_gets_no_debug_request() {
    let (mut rs, mut f) = attach_with(RuntimeListener::bind().unwrap(), ALL_CAPS & !CAP_DEBUG);
    let d = session();
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    d.bind_session(&mut rs).unwrap();
    until(&d, "unavailable", |s| s.state == LinkState::Unavailable);
    assert!(
        f.c.recv_timeout(Duration::from_millis(200)).is_err(),
        "nothing sent"
    );
    assert_eq!(d.snapshot().breakpoints[0].state, BpState::Unarmed);
    drop(rs);
}

#[test]
fn another_debugger_holding_the_slot_is_reported() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    let mut detail = Vec::new();
    ide_runtime::channel::RemoteError::encode(
        ErrorCode(0x8007),
        "another debugger is registered on this node",
        &enc(&m(vec![("holder", T::P(77))])),
        &mut detail,
    );
    f.c.send(
        ide_runtime::channel::Kind::Error,
        Flags::NONE,
        0,
        r.id,
        &detail,
    )
    .unwrap();
    let s = until(&d, "busy", |s| matches!(s.state, LinkState::Busy { .. }));
    let LinkState::Busy { holder: Some(h) } = &s.state else {
        panic!()
    };
    assert!(h.contains("<77.0>"), "{h}");
    drop(rs);
}

#[test]
fn malformed_events_are_counted_and_the_session_goes_on() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[]);
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    let garbage: [&[u8]; 5] = [
        b"",
        b"\x83",
        b"\x83\x6d\xff\xff\xff\xff",
        &enc(&a("not_a_map")),
        &enc(&m(vec![("pid", a("nope"))])),
    ];
    for g in garbage {
        f.c.event(event::STOPPED, g).unwrap();
    }
    f.event(event::STOPPED, &stopped(5, CTRL, 7, 1, 1));
    let s = until(&d, "the valid stop", |s| s.paused.len() == 1);
    assert_eq!(s.stats.decode_errors, 5);
    drop(rs);
}

#[test]
fn source_check_uses_the_vms_compiled_path() {
    let (mut rs, mut f) = attach_with(RuntimeListener::bind().unwrap(), ALL_CAPS | CAP_SOURCE);
    let d = session();
    d.set_breakpoint(FILE, 7, CTRL, Scope::Any).unwrap();
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[(7, Some(7), "verified")]);
    let r = f.expect(0x0107);
    let row = T::Tu(vec![
        b(CTRL),
        a("loaded"),
        b("/src/_build/dev/lib/shop/ebin/Elixir.ShopWeb.ProductController.beam"),
        b("/elsewhere/product_controller.ex"),
        T::I(0),
        T::I(1),
    ]);
    f.ok(
        r.id,
        &m(vec![
            ("modules", T::L(vec![row])),
            ("functions", T::L(vec![])),
        ]),
    );
    let s = until(&d, "checked", |s| {
        s.breakpoints[0].source != SourceCheck::Unchecked
    });
    assert_eq!(
        s.breakpoints[0].source,
        SourceCheck::OtherFile("/elsewhere/product_controller.ex".into())
    );
    drop(rs);
}

/// Commands never block the caller, even with the engine slow to answer.
#[test]
fn commands_return_at_once() {
    let (mut rs, mut f) = attach();
    let (tx, rx) = mpsc::channel();
    let d = DebugSession::start(SessionConfig::default(), move || {
        let _ = tx.send(());
    })
    .unwrap();
    d.bind_session(&mut rs).unwrap();
    let _info = f.expect(method::DEBUG_INFO); // never answered
    let t0 = Instant::now();
    for l in 1..=200 {
        d.set_breakpoint(FILE, l, CTRL, Scope::Any).unwrap();
    }
    let took = t0.elapsed();
    assert!(took < Duration::from_millis(200), "{took:?}");
    assert!(rx.recv_timeout(T).is_ok(), "notified");
    // At most 8 requests are outstanding at once (the connection's 16 are shared).
    let mut seen = 0;
    while f.c.recv_timeout(Duration::from_millis(300)).is_ok() {
        seen += 1;
    }
    assert_eq!(seen, 7, "DEBUG_INFO plus 7 BREAKPOINT_SETs in flight");
    drop(rs);
}

/// DBG-10 (ADR 0550): the engine's feature list reaches the snapshot (an engine that sends
/// none gets the schema 1 set), and a stop carries the process's initial call.
#[test]
fn features_and_initial_calls_reach_the_snapshot() {
    use ide_debug::features::{Feature, Features};

    // No list: the schema 1 baseline.
    let (mut rs, mut f) = attach();
    let d = session();
    assert_eq!(d.snapshot().features, Features::NONE, "unbound: nothing");
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let s = until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    assert_eq!(s.features, Features::SCHEMA_1);
    assert!(s.features.has(Feature::Continue) && !s.features.has(Feature::Step));
    drop(rs);

    // A list, with a name this host does not know (ignored).
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    let mut info = debug_info(vec![]);
    if let T::M(kv) = &mut info {
        kv.push((
            "features".into(),
            T::L(vec![
                a("line_breakpoints"),
                a("continue"),
                a("step"),
                a("teleport"),
            ]),
        ));
    }
    f.ok(r.id, &info);
    let s = until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    assert!(s.features.has(Feature::Step) && s.features.has(Feature::Continue));
    assert!(
        !s.features.has(Feature::Frames),
        "only what the engine listed"
    );

    let mut st = stopped(100, CTRL, 7, 1, 0);
    if let T::M(kv) = &mut st {
        kv.push((
            "initial_call".into(),
            mfa("Elixir.Phoenix.Endpoint.Cowboy2Handler", "init", 2),
        ));
    }
    f.event(event::STOPPED, &st);
    let s = until(&d, "paused", |s| s.paused.len() == 1);
    let p = &s.paused[0].stop;
    let ic = p.paused.initial_call.expect("initial call");
    assert_eq!(
        p.text.get(ic.module),
        "Elixir.Phoenix.Endpoint.Cowboy2Handler"
    );
    assert_eq!((p.text.get(ic.function), ic.arity), ("init", 2));
    drop(rs);
}

fn not_on_code_path(f: &mut Fake, id: u32) {
    let mut detail = Vec::new();
    ide_runtime::channel::RemoteError::encode(
        ErrorCode(0x8001),
        "no such module on the code path",
        &[],
        &mut detail,
    );
    f.c.send(
        ide_runtime::channel::Kind::Error,
        Flags::NONE,
        0,
        id,
        &detail,
    )
    .unwrap();
}

/// DBG-10, DBG-13 (ADR 0650): a breakpoint set while Mix was still starting the VM (its module
/// not on the code path yet) is refused; that refusal is shown as pending, with no error in
/// the status line, and the next MODULES_CHANGED (the app is up) sends it again. Once the
/// app is up, the same refusal is a real error.
#[test]
fn an_early_refusal_is_pending_and_sent_again_on_modules_changed() {
    let (mut rs, mut f) = attach();
    let d = session();
    // A message-scoped one, as the founder saw it, and a plain one.
    let scope = Scope::Message {
        target: MessageTarget::Name("Shop.Cart".into()),
        pattern: "{:add, _}".into(),
    };
    d.set_breakpoint(FILE, 7, CTRL, scope).unwrap();
    d.set_breakpoint(FILE, 9, CTRL, Scope::Any).unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    for _ in 0..2 {
        let r = f.expect(method::BREAKPOINT_SET);
        not_on_code_path(&mut f, r.id);
    }
    let s = until(&d, "pending", |s| {
        s.breakpoints.iter().all(|b| b.state.waits_for_code_path())
    });
    assert!(s.last_error.is_none(), "silent: {:?}", s.last_error);
    assert!(s.breakpoints.iter().all(|b| matches!(
        b.state,
        BpState::Resolved {
            status: Status::Pending,
            ..
        }
    )));
    d.modules_changed(None).unwrap();
    let r = f.expect(method::MODULES_CHANGED);
    f.ok(r.id, &m(vec![]));
    let r = f.expect(method::BREAKPOINT_SET);
    f.ok(r.id, &bp(CTRL, 7, Some(7), "verified"));
    // The app is up: a module still not on the code path is an error now.
    let r = f.expect(method::BREAKPOINT_SET);
    not_on_code_path(&mut f, r.id);
    let s = until(&d, "verified and failed", |s| {
        resolved(s, 7) == Some((Status::Verified, Some(7)))
            && s.breakpoints
                .iter()
                .any(|b| b.line == 9 && matches!(b.state, BpState::Failed(_)))
    });
    let e = s.last_error.as_ref().expect("an error once the app is up");
    assert!(e.to_string().contains("no such module"), "{e}");
    drop(rs);
}

/// ADR 1310: a detach that left modules instrumented (a process still runs their original
/// code) names them in the snapshot; the next attach clears them.
#[test]
fn detach_names_the_modules_it_left_instrumented() {
    let (mut rs, mut f) = attach();
    let d = session();
    d.bind_session(&mut rs).unwrap();
    arm(&mut f, &[]);
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    d.detach().unwrap();
    let r = f.expect(method::DEBUG_DETACH);
    f.ok(
        r.id,
        &m(vec![
            ("resumed", T::I(0)),
            ("restored", T::L(vec![a(CTRL)])),
            ("pending", T::L(vec![a("Elixir.Shop.Worker")])),
        ]),
    );
    let s = until(&d, "detached", |s| matches!(s.state, LinkState::Detached));
    assert_eq!(
        &*s.left_instrumented,
        &["Elixir.Shop.Worker".into()] as &[Box<str>]
    );
    d.attach().unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let s = until(&d, "attached again", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    assert!(s.left_instrumented.is_empty());
    drop(d);
    let r = f.expect(method::DEBUG_DETACH);
    f.ok(
        r.id,
        &m(vec![
            ("resumed", T::I(0)),
            ("restored", T::L(vec![])),
            ("pending", T::L(vec![])),
        ]),
    );
    drop(rs);
}
