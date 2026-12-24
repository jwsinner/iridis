//! Evaluation, watches, breakpoint options, value pages and log points against a fake
//! helper (ticket DBG-05, host side): the trust gate (G9; ADR 0573), the request payloads,
//! and the decoded answers and events.

#![allow(clippy::disallowed_macros, clippy::disallowed_types, missing_docs)] // HOT-OK: tests

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_debug::decode::EvalOutcome;
use ide_debug::model::{BpState, CommandError, DebugSnapshot, EvalGate, EvalState, LinkState};
use ide_debug::session::{DebugSession, SessionConfig, wait_for};
use ide_debug::wire::{
    BreakpointOptions, HitCount, HitMode, Scope, ValueTarget, code, event, method,
};
use ide_runtime::helper::inspect::TermView;
use ide_runtime::helper::{PathStep, TermPart, TermTree};
use support::*;

const T: Duration = Duration::from_secs(20);
const FILE: &str = "/src/lib/shop_web/controllers/product_controller.ex";
const CTRL: &str = "Elixir.ShopWeb.ProductController";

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

fn root(dir: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("iridis-dbg05-{dir}-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn get(t: &TermTree, k: &str) -> ide_runtime::helper::NodeId {
    t.map_get(t.root(), k).unwrap_or_else(|| panic!("no {k}"))
}

fn text(t: &TermTree, k: &str) -> String {
    String::from_utf8(t.as_binary(get(t, k)).unwrap().to_vec()).unwrap()
}

fn is_eval_off(e: &CommandError) -> bool {
    matches!(e, CommandError::Failed { code: Some(c), .. } if *c == code::EVALUATION_OFF)
}

#[test]
fn untrusted_projects_never_evaluate() {
    let (mut rs, mut f) = attach();
    let d = DebugSession::start(SessionConfig::default(), || {}).unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    assert_eq!(d.snapshot().evaluation, EvalGate::Untrusted);

    // A condition or a log message is refused at once; a hit count is not code.
    let cond = BreakpointOptions {
        condition: Some("true".into()),
        ..BreakpointOptions::default()
    };
    let e = d.set_breakpoint_with(FILE, 7, CTRL, Scope::Any, cond).err();
    // The command is queued; the refusal shows as the last error.
    assert!(e.is_none());
    let s = until(&d, "refused", |s| s.last_error.is_some());
    assert!(is_eval_off(s.last_error.as_ref().unwrap()), "{s:#?}");
    assert!(s.breakpoint_at(Path::new(FILE), 7).is_none());
    let hits = BreakpointOptions {
        hit_count: Some(HitCount {
            mode: HitMode::Every,
            n: 3,
        }),
        ..BreakpointOptions::default()
    };
    d.set_breakpoint_with(FILE, 7, CTRL, Scope::Any, hits)
        .unwrap();
    // No DEBUG_OPTIONS went out: the next request is the breakpoint.
    let r = f.expect(method::BREAKPOINT_SET);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_int(get(&t, "hit_count")), Some(3));
    assert_eq!(t.as_atom(get(&t, "hit_mode")), Some("every"));
    assert!(t.map_get(t.root(), "condition").is_none());
    f.ok(r.id, &bp(CTRL, 7, Some(7), "verified"));

    f.event(event::STOPPED, &stopped(100, CTRL, 7, 1, 1));
    let s = until(&d, "paused", |s| s.paused.len() == 1);
    let h = s.paused[0].handle;
    // Evaluating is refused by the host; watches are kept but not evaluated.
    let id = d.evaluate(h, None, "1 + 1").unwrap();
    let s = until(&d, "eval refused", |s| {
        s.last_error.is_some() && s.version > 0
    });
    assert!(s.paused(h).unwrap().eval(id).is_none());
    assert!(is_eval_off(s.last_error.as_ref().unwrap()));
    d.add_watch("conn.params").unwrap();
    until(&d, "watch", |s| s.watches.len() == 1);
    // Variables can still be paged (no user code runs).
    d.fetch_value(
        h,
        ValueTarget::Var {
            frame: None,
            name: "v0".into(),
            macro_module: None,
        },
        vec![],
        0,
    )
    .unwrap();
    let r = f.expect(method::VALUE);
    f.ok(
        r.id,
        &m(vec![
            ("value", T::I(1)),
            ("masked", T::I(0)),
            ("truncated", a("false")),
            ("remaining", T::I(0)),
        ]),
    );
    until(&d, "value", |s| {
        s.paused(h)
            .is_some_and(|p| p.values.iter().any(|v| v.result.is_some()))
    });
    drop(d);
    let r = f.expect(method::DEBUG_DETACH);
    f.ok(
        r.id,
        &m(vec![
            ("resumed", T::I(1)),
            ("restored", T::L(vec![])),
            ("pending", T::L(vec![])),
        ]),
    );
    drop(rs);
}

#[test]
fn trusted_evaluation_watches_options_values_and_logs() {
    let dir = root("trusted");
    let mut store = ide_mix::TrustStore::in_memory();
    let project = store.trust(&dir, None).unwrap();
    let (mut rs, mut f) = attach();
    let d = DebugSession::start(
        SessionConfig {
            trust: Some(project),
            ..SessionConfig::default()
        },
        || {},
    )
    .unwrap();
    let options = BreakpointOptions {
        condition: Some("conn.params[\"page\"] == \"2\"".into()),
        hit_count: Some(HitCount {
            mode: HitMode::AtLeast,
            n: 2,
        }),
        log_message: None,
    };
    d.set_breakpoint_with(FILE, 7, CTRL, Scope::Any, options)
        .unwrap();
    d.set_breakpoint_with(
        FILE,
        9,
        CTRL,
        Scope::Any,
        BreakpointOptions {
            log_message: Some("page #{conn.params[\"page\"]}".into()),
            ..BreakpointOptions::default()
        },
    )
    .unwrap();
    until(&d, "stored", |s| s.breakpoints.len() == 2);
    d.bind_session(&mut rs).unwrap();

    // DEBUG_INFO, then evaluation on, then the breakpoints with their options.
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let r = f.expect(method::DEBUG_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_atom(get(&t, "evaluate")), Some("true"));
    f.ok(r.id, &m(vec![("evaluate", a("true"))]));
    for _ in 0..2 {
        let r = f.expect(method::BREAKPOINT_SET);
        let t = TermTree::decode(&r.payload).unwrap();
        let line = t.as_int(get(&t, "line")).unwrap();
        let mut answer = bp(CTRL, line, Some(line), "verified");
        if line == 7 {
            assert_eq!(text(&t, "condition"), "conn.params[\"page\"] == \"2\"");
            assert_eq!(t.as_int(get(&t, "hit_count")), Some(2));
            assert_eq!(t.as_atom(get(&t, "hit_mode")), Some("ge"));
            if let T::M(kv) = &mut answer {
                kv.push(("condition".into(), b("conn.params[\"page\"] == \"2\"")));
                kv.push(("hit_count".into(), T::Tu(vec![a("ge"), T::I(2)])));
                kv.push(("count".into(), T::I(0)));
                // DBG-06: the line is only in code a macro generated.
                kv.push((
                    "generated".into(),
                    m(vec![
                        ("macro", a("Elixir.Phoenix.Router")),
                        ("line", T::I(3)),
                    ]),
                ));
            }
        } else {
            assert_eq!(text(&t, "log"), "page #{conn.params[\"page\"]}");
        }
        f.ok(r.id, &answer);
    }
    let s = until(&d, "armed with evaluation on", |s| {
        s.evaluation == EvalGate::On && s.breakpoints.iter().all(|b| b.state.is_armed())
    });
    let b7 = s.breakpoint_at(Path::new(FILE), 7).unwrap();
    assert!(b7.options.condition.is_some());
    assert_eq!(
        b7.generated,
        Some(("Elixir.Phoenix.Router".into(), Some(3)))
    );

    // A watch before any stop: evaluated at the next stop, in its top frame.
    let w = d.add_watch("map_size(conn.params)").unwrap();

    // A stop whose condition failed, with a macro variable, a rebound one with history,
    // and a frame a macro defined.
    let mut st = stopped(100, CTRL, 7, 2, 0);
    if let T::M(kv) = &mut st {
        kv.push((
            "condition_error".into(),
            b("** (KeyError) key :page not found"),
        ));
        let frames = kv.iter_mut().find(|(k, _)| k == "frames").unwrap();
        if let T::L(fs) = &mut frames.1 {
            if let T::M(f0) = &mut fs[0] {
                f0.retain(|(k, _)| k != "vars");
                f0.push((
                    "vars".into(),
                    T::L(vec![
                        m(vec![
                            ("name", b("x")),
                            ("value", b("8")),
                            ("rebound", T::I(2)),
                            ("history", T::L(vec![b("4"), b("3")])),
                        ]),
                        m(vec![
                            ("name", b("tmp")),
                            ("value", b("3")),
                            ("macro", a("Elixir.Shop.Macros")),
                            ("rebound", T::I(0)),
                        ]),
                        // DBG-06: a pipeline stage's value.
                        m(vec![
                            ("name", b("|>2")),
                            ("value", b("[2, 4]")),
                            ("rebound", T::I(0)),
                            (
                                "pipe",
                                m(vec![
                                    ("stage", T::I(2)),
                                    ("stages", T::I(3)),
                                    ("line", T::I(9)),
                                    ("head", T::I(7)),
                                    ("label", b("Enum.filter")),
                                ]),
                            ),
                        ]),
                    ]),
                ));
            }
            if let T::M(f1) = &mut fs[1] {
                f1.push((
                    "generated".into(),
                    m(vec![
                        ("macro", a("Elixir.Phoenix.Controller")),
                        ("line", T::I(2)),
                    ]),
                ));
            }
        }
    }
    f.event(event::STOPPED, &st);
    // The watch batch for this stop.
    let r = f.expect(method::EVALUATE);
    let t = TermTree::decode(&r.payload).unwrap();
    let exprs = t.list(get(&t, "exprs"));
    assert_eq!(exprs.len(), 1);
    assert_eq!(t.as_binary(exprs[0]), Some(&b"map_size(conn.params)"[..]));
    assert!(t.map_get(t.root(), "frame").is_none());
    f.ok(
        r.id,
        &m(vec![(
            "results",
            T::L(vec![m(vec![
                ("id", T::I(1)),
                ("ok", a("true")),
                ("expr", b("map_size(conn.params)")),
                ("us", T::I(900)),
                ("preview", b("2")),
                ("value", T::I(2)),
                ("masked", T::I(0)),
                ("truncated", a("false")),
                ("remaining", T::I(0)),
            ])]),
        )]),
    );
    let s = until(&d, "watch value", |s| {
        s.paused
            .first()
            .and_then(|p| p.watch(w))
            .is_some_and(|w| matches!(w, EvalState::Done(_)))
    });
    let p = &s.paused[0];
    let h = p.handle;
    let stop = &p.stop;
    assert_eq!(
        stop.text.get(stop.paused.condition_error.unwrap()),
        "** (KeyError) key :page not found"
    );
    let top = &stop.frames.frames[0];
    let vars = stop.frames.vars_of(top);
    assert_eq!(stop.text.get(vars[0].name), "x");
    let hist: Vec<&str> = stop
        .frames
        .history_of(&vars[0])
        .iter()
        .map(|r| stop.text.get(*r))
        .collect();
    assert_eq!(hist, ["4", "3"]);
    assert_eq!(
        stop.text.get(vars[1].macro_module.unwrap()),
        "Elixir.Shop.Macros"
    );
    assert!(vars[0].stage.is_none());
    let st2 = vars[2].stage.unwrap();
    assert_eq!(
        (st2.index, st2.count, st2.line, st2.head),
        (2, 3, Some(9), Some(7))
    );
    assert_eq!(stop.text.get(st2.label), "Enum.filter");
    let g = stop.frames.frames[1].generated.unwrap();
    assert_eq!(stop.text.get(g.macro_module), "Elixir.Phoenix.Controller");
    assert_eq!(g.line, Some(2));

    // Evaluate in frame 1.
    let id = d.evaluate(h, Some(1), "Map.keys(conn.params)").unwrap();
    let r = f.expect(method::EVALUATE);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_int(get(&t, "frame")), Some(1));
    assert_eq!(t.as_int(get(&t, "timeout_ms")), Some(5000));
    f.ok(
        r.id,
        &m(vec![(
            "results",
            T::L(vec![m(vec![
                ("id", T::I(2)),
                ("ok", a("true")),
                ("expr", b("Map.keys(conn.params)")),
                ("us", T::I(1200)),
                ("preview", b("[\"page\", \"sort\"]")),
                (
                    "value",
                    T::Tu(vec![
                        a("$iridis"),
                        a("more"),
                        a("list"),
                        T::L(vec![b("page")]),
                        T::I(1),
                    ]),
                ),
                ("masked", T::I(0)),
                ("truncated", a("true")),
                ("remaining", T::I(0)),
            ])]),
        )]),
    );
    let s = until(&d, "evaluated", |s| {
        s.paused(h)
            .and_then(|p| p.eval(id))
            .is_some_and(|e| matches!(e.state, EvalState::Done(_)))
    });
    let e = s.paused(h).unwrap().eval(id).unwrap();
    let EvalState::Done(r0) = &e.state else {
        unreachable!()
    };
    assert_eq!(r0.id, 2);
    let EvalOutcome::Value { preview, value } = &r0.outcome else {
        panic!("{r0:?}")
    };
    assert_eq!(&**preview, "[\"page\", \"sort\"]");
    // The result pages in a TermView like a process state.
    let mut view: TermView<TermPart> = TermView::new(value.clone());
    let more = view
        .rows()
        .iter()
        .position(|r| matches!(r.kind, ide_runtime::helper::inspect::RowKind::More { .. }))
        .unwrap();
    let req = view.fetch_request(more).unwrap();
    assert_eq!((req.offset, req.page), (1, true));
    let tok = d
        .fetch_value(h, ValueTarget::Result(r0.id), req.path.clone(), req.offset)
        .unwrap();
    let r = f.expect(method::VALUE);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_int(get(&t, "result")), Some(2));
    assert_eq!(t.as_int(get(&t, "offset")), Some(1));
    f.ok(
        r.id,
        &m(vec![
            ("value", T::L(vec![b("sort")])),
            ("masked", T::I(0)),
            ("truncated", a("false")),
            ("remaining", T::I(0)),
        ]),
    );
    let s = until(&d, "page", |s| {
        s.paused(h)
            .and_then(|p| p.value(tok))
            .is_some_and(|v| v.result.is_some())
    });
    let part = s
        .paused(h)
        .unwrap()
        .value(tok)
        .unwrap()
        .result
        .clone()
        .unwrap()
        .unwrap();
    view.attach(&req, part);
    assert_eq!(view.rows().len(), 3, "{:?}", view.rows());

    // A path into a variable, with a macro module.
    d.fetch_value(
        h,
        ValueTarget::Var {
            frame: Some(1),
            name: "tmp".into(),
            macro_module: Some("Elixir.Shop.Macros".into()),
        },
        vec![PathStep::AtomKey("params".into())],
        0,
    )
    .unwrap();
    let r = f.expect(method::VALUE);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(text(&t, "name"), "tmp");
    assert_eq!(text(&t, "macro"), "Elixir.Shop.Macros");
    assert_eq!(t.list(get(&t, "path")).len(), 1);
    f.c.respond_error(
        r.id,
        ide_runtime::channel::ErrorCode(code::NO_VALUE),
        "no such variable in this frame",
    )
    .unwrap();
    until(&d, "value error", |s| {
        s.paused(h)
            .is_some_and(|p| p.values.iter().any(|v| matches!(v.result, Some(Err(_)))))
    });

    // Log points and breakpoint errors.
    f.event(
        event::LOG,
        &m(vec![
            ("module", a(CTRL)),
            ("line", T::I(9)),
            ("pid", T::P(101)),
            ("text", b("page 2")),
            ("t", T::I(now_ns())),
        ]),
    );
    f.event(
        event::BREAKPOINT_ERROR,
        &m(vec![
            ("module", a(CTRL)),
            ("line", T::I(7)),
            ("pid", T::P(102)),
            ("kind", a("condition")),
            ("message", b("** (KeyError) key :page not found")),
            ("errors", T::I(1)),
        ]),
    );
    let s = until(&d, "log and error", |s| {
        s.logs.len() == 1
            && s.breakpoint_at(Path::new(FILE), 7)
                .is_some_and(|b| b.report.errors == 1)
    });
    assert_eq!(&*s.logs[0].message, "page 2");
    assert_eq!(
        s.logs[0].breakpoint,
        Some(s.breakpoint_at(Path::new(FILE), 9).unwrap().id)
    );
    assert_eq!(
        s.breakpoint_at(Path::new(FILE), 9).unwrap().report.logged,
        1
    );
    assert_eq!(
        s.breakpoint_at(Path::new(FILE), 7)
            .unwrap()
            .report
            .last_error
            .as_deref(),
        Some("** (KeyError) key :page not found")
    );

    // Revoking the trust turns evaluation off in the engine before anything else.
    store.revoke(&dir).unwrap();
    d.refresh().unwrap();
    let r = f.expect(method::DEBUG_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_atom(get(&t, "evaluate")), Some("false"));
    f.ok(r.id, &m(vec![("evaluate", a("false"))]));
    let s = until(&d, "untrusted", |s| s.evaluation == EvalGate::Untrusted);
    assert!(
        s.breakpoints
            .iter()
            .all(|b| !matches!(b.state, BpState::Failed(_)))
    );
    d.evaluate(h, None, "1").unwrap();
    let s = until(&d, "refused", |s| {
        s.last_error.as_ref().is_some_and(|e| is_eval_off(e))
    });
    assert!(s.paused(h).unwrap().evals.len() == 1);
    drop(d);
    loop {
        let r = f.req().expect("detach");
        match r.method {
            method::DEBUG_DETACH => {
                f.ok(
                    r.id,
                    &m(vec![
                        ("resumed", T::I(1)),
                        ("restored", T::L(vec![])),
                        ("pending", T::L(vec![])),
                    ]),
                );
                break;
            }
            // PAUSED and BREAKPOINT_LIST from the refresh.
            method::PAUSED => f.ok(r.id, &m(vec![("paused", T::L(vec![]))])),
            method::BREAKPOINT_LIST => f.ok(r.id, &m(vec![("breakpoints", T::L(vec![]))])),
            other => panic!("unexpected {other:#x}"),
        }
    }
    drop(rs);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trust_granted_while_attached_turns_evaluation_on() {
    // The IDE starts its session with the first breakpoint, often before the folder is
    // trusted; the grant reaches the attached engine at once, and so does a revoke.
    let dir = root("granted");
    let mut store = ide_mix::TrustStore::in_memory();
    let (mut rs, mut f) = attach();
    let d = DebugSession::start(SessionConfig::default(), || {}).unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    until(&d, "attached", |s| {
        matches!(s.state, LinkState::Attached { .. })
    });
    assert_eq!(d.snapshot().evaluation, EvalGate::Untrusted);

    let project = store.trust(&dir, None).unwrap();
    d.set_trust(Some(project)).unwrap();
    let r = f.expect(method::DEBUG_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_atom(get(&t, "evaluate")), Some("true"));
    f.ok(r.id, &m(vec![("evaluate", a("true"))]));
    until(&d, "on", |s| s.evaluation == EvalGate::On);

    d.set_trust(None).unwrap();
    let r = f.expect(method::DEBUG_OPTIONS);
    let t = TermTree::decode(&r.payload).unwrap();
    assert_eq!(t.as_atom(get(&t, "evaluate")), Some("false"));
    f.ok(r.id, &m(vec![("evaluate", a("false"))]));
    until(&d, "off", |s| s.evaluation == EvalGate::Untrusted);
    drop(d);
    let r = f.expect(method::DEBUG_DETACH);
    f.ok(
        r.id,
        &m(vec![
            ("resumed", T::I(1)),
            ("restored", T::L(vec![])),
            ("pending", T::L(vec![])),
        ]),
    );
    drop(rs);
}

/// The watch batch the host sent for one stop: its pid and expressions. Answers it.
fn watch_batch(f: &mut Fake) -> (u32, Vec<String>) {
    let r = f.expect(method::EVALUATE);
    let t = TermTree::decode(&r.payload).unwrap();
    let pid = t.as_pid(get(&t, "pid")).unwrap().id;
    let exprs: Vec<String> = t
        .list(get(&t, "exprs"))
        .iter()
        .map(|&e| String::from_utf8(t.as_binary(e).unwrap().to_vec()).unwrap())
        .collect();
    let results = exprs
        .iter()
        .enumerate()
        .map(|(i, e)| {
            m(vec![
                ("id", T::I(i as i64 + 1)),
                ("ok", a("true")),
                ("expr", b(e)),
                ("us", T::I(10)),
                ("preview", b(":ok")),
                ("value", a("ok")),
                ("masked", T::I(0)),
                ("truncated", a("false")),
                ("remaining", T::I(0)),
            ])
        })
        .collect();
    f.ok(r.id, &m(vec![("results", T::L(results))]));
    (pid, exprs)
}

/// IEX-19 (ADR 1145): a watch runs only because the user added it, once per stop of a
/// process, in that stop's top frame; never when a process resumes, never after it is
/// removed, and a session starts with none (watches are not kept between sessions). A
/// watch with a side effect (`send`, `Repo.insert!`) therefore runs once per stop, which
/// the Watches tab's field says ("an expression for every stop").
#[test]
fn a_watch_runs_once_per_stop_and_only_while_it_exists() {
    let dir = root("watch-once");
    let mut store = ide_mix::TrustStore::in_memory();
    let project = store.trust(&dir, None).unwrap();
    let (mut rs, mut f) = attach();
    let d = DebugSession::start(
        SessionConfig {
            trust: Some(project),
            ..SessionConfig::default()
        },
        || {},
    )
    .unwrap();
    d.bind_session(&mut rs).unwrap();
    let r = f.expect(method::DEBUG_INFO);
    f.ok(r.id, &debug_info(vec![]));
    let r = f.expect(method::DEBUG_OPTIONS);
    f.ok(r.id, &m(vec![("evaluate", a("true"))]));
    let s = until(&d, "evaluation on", |s| s.evaluation == EvalGate::On);
    assert!(s.watches.is_empty(), "a new session has no watches");

    // A stop with no watch evaluates nothing.
    f.event(event::STOPPED, &stopped(100, CTRL, 7, 1, 0));
    until(&d, "paused", |s| s.paused.len() == 1);
    assert!(f.req_within(Duration::from_millis(200)).is_none());

    // Added while paused: evaluated once in the paused process, at once.
    let w = d.add_watch("send(self(), :ping)").unwrap();
    assert_eq!(
        watch_batch(&mut f),
        (100, vec!["send(self(), :ping)".into()])
    );
    let s = until(&d, "watch value", |s| {
        s.paused[0]
            .watch(w)
            .is_some_and(|w| matches!(w, EvalState::Done(_)))
    });
    let h = s.paused[0].handle;
    assert!(f.req_within(Duration::from_millis(200)).is_none());

    // Three stops: three evaluations, one per stop; resuming evaluates nothing.
    for stop in 0..3 {
        d.resume(h).unwrap();
        let r = f.expect(method::CONTINUE);
        f.ok(r.id, &m(vec![("pid", T::P(100))]));
        f.event(
            event::RESUMED,
            &m(vec![("pid", T::P(100)), ("reason", a("continue"))]),
        );
        until(&d, "resumed", |s| s.paused.is_empty());
        assert!(
            f.req_within(Duration::from_millis(200)).is_none(),
            "stop {stop}"
        );
        f.event(event::STOPPED, &stopped(100, CTRL, 7, 1, 0));
        assert_eq!(watch_batch(&mut f).0, 100, "stop {stop}");
        until(&d, "paused again", |s| {
            s.paused
                .first()
                .and_then(|p| p.watch(w))
                .is_some_and(|w| matches!(w, EvalState::Done(_)))
        });
        assert!(
            f.req_within(Duration::from_millis(200)).is_none(),
            "stop {stop}"
        );
    }

    // Removed: the next stop evaluates nothing.
    d.remove_watch(w).unwrap();
    until(&d, "removed", |s| s.watches.is_empty());
    let h = d.snapshot().paused[0].handle;
    d.resume(h).unwrap();
    let r = f.expect(method::CONTINUE);
    f.ok(r.id, &m(vec![("pid", T::P(100))]));
    f.event(
        event::RESUMED,
        &m(vec![("pid", T::P(100)), ("reason", a("continue"))]),
    );
    until(&d, "resumed", |s| s.paused.is_empty());
    f.event(event::STOPPED, &stopped(100, CTRL, 7, 1, 0));
    until(&d, "paused without watches", |s| s.paused.len() == 1);
    assert!(f.req_within(Duration::from_millis(300)).is_none());
    drop(d);
    drop(rs);
}
