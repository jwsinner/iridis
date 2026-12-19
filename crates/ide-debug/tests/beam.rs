//! The BEAM-only part of the session (ticket DBG-07) against a fake helper on the real
//! channel: options re-sent at attach, raise stops, mailbox and callers answers, holds,
//! history pages, notices, message-scoped breakpoints refused or encoded.

#![allow(clippy::disallowed_macros, clippy::disallowed_types, missing_docs)] // HOT-OK: tests

mod support;

use std::time::Duration;

use ide_debug::decode::StopReason;
use ide_debug::decode::beam::{CallTimeout, HistoryKind, MessageKind, RaiseClass};
use ide_debug::features::Feature;
use ide_debug::model::{CommandError, DebugSnapshot, NoticeKind, ProcessHandle};
use ide_debug::session::{DebugSession, SessionConfig, wait_for};
use ide_debug::wire::{BeamOptions, MessageTarget, Scope, event, method};
use ide_runtime::helper::TermTree;
use support::*;

const T: Duration = Duration::from_secs(20);
const FILE: &str = "/src/lib/shop/cart.ex";
const MOD: &str = "Elixir.Shop.Cart";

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

fn features() -> T {
    T::L(
        [
            "line_breakpoints",
            "process_scope",
            "continue",
            "frames",
            "detach",
            "modules_changed",
            "mailbox",
            "callers",
            "hold_callers",
            "message_scope",
            "break_on_raise",
            "crash_events",
            "call_history",
        ]
        .iter()
        .map(|f| a(f))
        .collect(),
    )
}

fn info_with_features() -> T {
    let mut i = debug_info(vec![]);
    if let T::M(kv) = &mut i {
        kv.push(("features".into(), features()));
    }
    i
}

fn raise_stop(pid: u32) -> T {
    let mut s = stopped(pid, MOD, 17, 2, 2);
    if let T::M(kv) = &mut s {
        kv.retain(|(k, _)| k != "reason" && k != "breakpoint");
        kv.push(("reason".into(), a("raise")));
        kv.push((
            "raise".into(),
            m(vec![
                ("class", a("error")),
                ("kind", b("Elixir.ArgumentError")),
                ("message", b("bad 10")),
                ("preview", b("%ArgumentError{message: \"bad 10\"}")),
                (
                    "caught_by",
                    m(vec![("mfa", mfa(MOD, "safe", 1)), ("line", T::I(22))]),
                ),
            ]),
        ));
    }
    s
}

fn handle(s: &DebugSnapshot) -> ProcessHandle {
    s.paused[0].handle
}

#[test]
fn options_raise_stops_mailbox_callers_hold_history_and_notices() {
    let (mut rs, mut f) = attach();
    let d = DebugSession::start(SessionConfig::default(), || {}).unwrap();
    let opts = BeamOptions {
        break_on_raise: true,
        ..BeamOptions::default()
    };
    // Before any connection: kept, sent once the engine says it has the feature.
    d.set_beam_options(opts).unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &info_with_features());
    let r = f.expect(method::BEAM_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(
        t.as_atom(t.map_get(t.root(), "break_on_raise").unwrap()),
        Some("true")
    );
    f.ok(
        r.id,
        &m(vec![
            ("break_on_raise", a("true")),
            ("raise_notices", a("true")),
            ("crash_events", a("true")),
        ]),
    );
    let s = until(&d, "options applied", |s| s.beam.applied == Some(opts));
    assert!(s.features.has(Feature::Mailbox) && s.features.has(Feature::HoldCallers));

    // A raise stop: its reason, what is raised, and who catches it.
    f.event(event::STOPPED, &raise_stop(7));
    let s = until(&d, "raise stop", |s| !s.paused.is_empty());
    let stop = &s.paused[0].stop;
    assert_eq!(stop.paused.reason, StopReason::Raise);
    let ri = stop.paused.raise.expect("raise info");
    assert_eq!(ri.class, RaiseClass::Error);
    assert_eq!(stop.text.get(ri.kind.unwrap()), "Elixir.ArgumentError");
    assert_eq!(stop.text.get(ri.message.unwrap()), "bad 10");
    let (by, line) = ri.caught_by.unwrap();
    assert_eq!(stop.text.get(by.function), "safe");
    assert_eq!(line, Some(22));
    let h = handle(&s);

    // Mailbox page.
    d.mailbox(h, 0, 100).unwrap();
    let r = f.expect(method::MAILBOX);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_int(t.map_get(t.root(), "limit").unwrap()), Some(100));
    f.ok(
        r.id,
        &m(vec![
            ("pid", T::P(7)),
            ("total", T::I(2)),
            ("offset", T::I(0)),
            (
                "messages",
                T::L(vec![
                    m(vec![
                        ("index", T::I(0)),
                        ("kind", a("call")),
                        ("from", T::P(9)),
                        ("preview", b("{:add, \"b\"}")),
                    ]),
                    m(vec![
                        ("index", T::I(1)),
                        ("kind", a("cast")),
                        ("preview", b(":flush")),
                    ]),
                ]),
            ),
            ("read", a("true")),
            ("registered_name", a("Elixir.Shop.Cart")),
            ("links", T::L(vec![T::P(1)])),
            ("ports", T::I(0)),
            ("monitors", T::L(vec![])),
            ("monitor_names", T::L(vec![])),
            ("monitored_by", T::L(vec![T::P(9)])),
            ("trap_exit", a("false")),
            ("status", a("suspended")),
        ]),
    );
    let s = until(&d, "mailbox", |s| s.beam.mailbox(h.pid).is_some());
    let mb = s.beam.mailbox(h.pid).unwrap();
    assert_eq!(mb.total, 2);
    assert_eq!(mb.messages[0].kind, MessageKind::Call);
    assert!(mb.messages[0].from.is_some());
    assert_eq!(mb.text.get(mb.messages[0].preview), "{:add, \"b\"}");
    assert_eq!(mb.messages[1].kind, MessageKind::Cast);
    assert_eq!(mb.text.get(mb.registered_name.unwrap()), "Elixir.Shop.Cart");
    assert_eq!(mb.monitored_by.len(), 1);

    // Callers, soonest to time out first.
    d.callers(vec![h]).unwrap();
    let r = f.expect(method::CALLERS);
    f.ok(
        r.id,
        &m(vec![(
            "servers",
            T::L(vec![m(vec![
                ("pid", T::P(7)),
                ("paused_ms", T::I(1200)),
                ("hold", a("false")),
                (
                    "callers",
                    T::L(vec![m(vec![
                        ("pid", T::P(9)),
                        ("registered_name", a("undefined")),
                        ("initial_call", mfa("erlang", "apply", 2)),
                        ("timeout_ms", T::I(5000)),
                        ("waited_ms", T::I(1200)),
                        ("exact", a("true")),
                        ("queued", a("true")),
                        ("request", b("{:add, \"b\"}")),
                        ("held", a("false")),
                        ("remaining_ms", T::I(3800)),
                    ])]),
                ),
            ])]),
        )]),
    );
    let s = until(&d, "callers", |s| s.beam.callers.is_some());
    let (c, _) = s.beam.callers.as_ref().unwrap();
    let sv = &c.servers[0];
    assert_eq!(sv.paused_ms, Some(1200));
    let cs = c.callers_of(sv);
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].timeout, CallTimeout::Ms(5000));
    assert_eq!(cs[0].remaining_ms, Some(3800));
    assert!(cs[0].exact && cs[0].queued);

    // Hold them.
    d.hold_callers(h, true).unwrap();
    let r = f.expect(method::HOLD_CALLERS);
    f.ok(
        r.id,
        &m(vec![
            ("pid", T::P(7)),
            ("hold", a("true")),
            ("held", T::L(vec![T::P(9)])),
        ]),
    );
    until(&d, "held", |s| s.beam.holds(h.pid));

    // History.
    d.history_start(vec![h]).unwrap();
    let r = f.expect(method::HISTORY_START);
    f.ok(
        r.id,
        &m(vec![
            ("recording", T::L(vec![T::P(7)])),
            ("modules", T::I(12)),
            ("setup_us", T::I(900)),
        ]),
    );
    until(&d, "recording", |s| s.beam.records(h.pid));
    d.history(h, None, 50).unwrap();
    let r = f.expect(method::HISTORY);
    let t = TermTree::decode(&r.payload).unwrap();
    assert!(t.map_get(t.root(), "before").is_none());
    f.ok(
        r.id,
        &m(vec![
            ("pid", T::P(7)),
            ("total", T::I(2)),
            ("recording", a("true")),
            ("more", a("false")),
            (
                "events",
                T::L(vec![
                    m(vec![
                        ("seq", T::I(1)),
                        ("t", T::I(10)),
                        ("kind", a("call")),
                        ("mfa", mfa(MOD, "add", 2)),
                        ("depth", T::I(0)),
                        ("preview", b("(%{}, \"b\")")),
                    ]),
                    m(vec![
                        ("seq", T::I(2)),
                        ("t", T::I(20)),
                        ("kind", a("return")),
                        ("mfa", mfa(MOD, "add", 2)),
                        ("depth", T::I(0)),
                        ("preview", b("%{\"b\" => 1}")),
                    ]),
                ]),
            ),
        ]),
    );
    let s = until(&d, "history", |s| s.beam.history(h.pid).is_some());
    let hp = s.beam.history(h.pid).unwrap();
    assert_eq!(hp.events.len(), 2);
    assert_eq!(hp.events[1].kind, HistoryKind::Return);
    assert_eq!(hp.text.get(hp.events[1].preview), "%{\"b\" => 1}");

    // The process resumes: its mailbox and hold are no longer current.
    f.event(event::RESUMED, &m(vec![("pid", T::P(7))]));
    let s = until(&d, "resumed", |s| s.paused.is_empty());
    assert!(s.beam.mailbox(h.pid).is_none());
    assert!(!s.beam.holds(h.pid));

    // Notices: a raise in an uninstrumented module, then a crash with its history.
    f.event(
        event::RAISED,
        &m(vec![
            ("pid", T::P(11)),
            ("mfa", mfa("Elixir.Shop.Other", "boom", 1)),
            ("class", a("error")),
            ("kind", b("Elixir.RuntimeError")),
            ("message", b("boom")),
            ("preview", b("%RuntimeError{message: \"boom\"}")),
            ("registered_name", a("undefined")),
            ("t", T::I(now_ns())),
        ]),
    );
    f.event(
        event::CRASHED,
        &m(vec![
            ("pid", T::P(7)),
            ("registered_name", a("Elixir.Shop.Cart")),
            ("initial_call", mfa(MOD, "init", 1)),
            ("class", a("error")),
            ("kind", b("Elixir.KeyError")),
            ("message", a("undefined")),
            ("reason", b("%KeyError{key: :x}")),
            (
                "stack",
                T::L(vec![m(vec![
                    ("mfa", mfa(MOD, "handle_call", 3)),
                    ("file", b("lib/shop/cart.ex")),
                    ("line", T::I(30)),
                ])]),
            ),
            ("last_message", b("{:get, :x}")),
            (
                "history",
                T::L(vec![m(vec![
                    ("seq", T::I(3)),
                    ("t", T::I(30)),
                    ("kind", a("exception")),
                    ("mfa", mfa(MOD, "handle_call", 3)),
                    ("depth", T::I(0)),
                    ("preview", b("error %KeyError{key: :x}")),
                ])]),
            ),
            ("history_total", T::I(3)),
            ("t", T::I(now_ns())),
            ("source", a("logger")),
        ]),
    );
    let s = until(&d, "notices", |s| s.beam.notices.len() == 2);
    assert!(matches!(&s.beam.notices[0].kind, NoticeKind::Raised(r)
        if r.text.get(r.message.unwrap()) == "boom"));
    let NoticeKind::Crashed(c) = &s.beam.notices[1].kind else {
        panic!("crash notice")
    };
    assert_eq!(c.text.get(c.reason), "%KeyError{key: :x}");
    assert!(c.message.is_none());
    assert_eq!(c.stack[0].line, Some(30));
    assert_eq!(c.history[0].kind, HistoryKind::Exception);
    assert!(
        !s.beam.records(h.pid),
        "a crashed process is no longer recorded"
    );
    let id = s.beam.notices[0].id;
    d.dismiss_notice(Some(id)).unwrap();
    until(&d, "dismissed", |s| s.beam.notices.len() == 1);
}

#[test]
fn message_scopes_are_checked_then_encoded() {
    let (mut rs, mut f) = attach();
    let d = DebugSession::start(SessionConfig::default(), || {}).unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &info_with_features());
    until(&d, "attached", |s| s.features.has(Feature::MessageScope));

    d.set_breakpoint(
        FILE,
        12,
        MOD,
        Scope::Message {
            target: MessageTarget::Name("Elixir.Shop.Cart".into()),
            pattern: "{:add, ".into(),
        },
    )
    .unwrap();
    let s = until(&d, "refused", |s| s.last_error.is_some());
    assert!(matches!(
        s.last_error.as_deref(),
        Some(CommandError::Failed {
            method: method::BREAKPOINT_SET,
            ..
        })
    ));
    assert!(s.breakpoints.is_empty(), "nothing stored");

    d.set_breakpoint(
        FILE,
        12,
        MOD,
        Scope::Message {
            target: MessageTarget::Name("Elixir.Shop.Cart".into()),
            pattern: "{:add, item}".into(),
        },
    )
    .unwrap();
    let r = f.expect(method::BREAKPOINT_SET);
    let t = TermTree::decode(&r.payload).unwrap();
    let sc = t.map_get(t.root(), "scope").unwrap();
    let e = t.tuple(sc);
    assert_eq!(e.len(), 4);
    assert_eq!(t.as_atom(e[0]), Some("message"));
    let target = t.tuple(e[1]);
    assert_eq!(t.as_atom(target[0]), Some("name"));
    // The spec: {tuple, [{atom, <<"add">>}, {var, <<"item">>}]}.
    let spec = t.tuple(e[2]);
    assert_eq!(t.as_atom(spec[0]), Some("tuple"));
    assert_eq!(t.list(spec[1]).len(), 2);
}
