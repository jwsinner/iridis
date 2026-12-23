//! DBG-05 acceptance on a real Phoenix app: variables (rebinding, pipelines, case/cond/with,
//! comprehensions, macro variables), evaluation in a frame with the module's aliases,
//! imports and requires, watches, masking (also in value pages and watch results),
//! conditions, hit counts and log points with their costs, through the typed
//! [`ide_debug::session::DebugSession`] against the runtime helper's debug engine.
//!
//! The variables module is `tests/support/variables.ex`, added to the copy of
//! `fixtures/phoenix` as `lib/shop/variables.ex`. [`TABLE`] is the table of expected
//! variables at each breakpoint.
//!
//! Ignored by default (no BEAM toolchain in plain test runs):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test values_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_debug::decode::{EvalOutcome, EvalResult};
use ide_debug::model::{EvalGate, EvalState, Paused, ProcessHandle, WatchId};
use ide_debug::session::{DebugSession, wait_for};
use ide_debug::wire::{BreakpointOptions, HitCount, HitMode, ValueTarget};
use ide_runtime::helper::inspect::{RowKind, TermView};
use ide_runtime::helper::{PathStep, Term, TermPart, TermTree};
use phoenix::*;

const VARS: &str = "lib/shop/variables.ex";
const MACROS: &str = "Elixir.Shop.Stepping.Vars.Macros";

/// (name, preview, rebound, earlier previews newest first, macro module)
type Row = (
    &'static str,
    &'static str,
    u32,
    &'static [&'static str],
    Option<&'static str>,
);

/// A variable as shown: name, preview, rebound, history, macro module.
type Shown = (String, String, u32, Vec<String>, Option<String>);

struct Case {
    run: &'static str,
    arg: &'static str,
    bp: u32,
    stop: u32,
    vars: &'static [Row],
}

/// The variables the frame shows at each stop, exactly (names, values, rebinding).
const TABLE: &[Case] = &[
    Case {
        run: "rebinding",
        arg: "3",
        bp: 47,
        stop: 47,
        // `x` was bound three times; `y` is not bound yet.
        vars: &[("x", "8", 2, &["4", "3"], None)],
    },
    Case {
        run: "pipeline",
        arg: "[1, 2, 3]",
        bp: 59,
        stop: 59,
        vars: &[
            ("list", "[1, 2, 3]", 0, &[], None),
            ("total", "10", 0, &[], None),
        ],
    },
    Case {
        run: "branches",
        arg: "5",
        bp: 79,
        stop: 79,
        vars: &[
            ("kind", "{:pos, 5}", 0, &[], None),
            ("n", "5", 0, &[], None),
            ("p", "5", 0, &[], None),
            ("q", "15", 0, &[], None),
            ("size", ":small", 0, &[], None),
        ],
    },
    Case {
        // The comprehension's body is a breakable line of its own since DBG-06 (the pair
        // takes its first element's line): it stops in the lifted function, once per
        // element that passed the filter.
        run: "comprehension",
        arg: "3",
        bp: 89,
        stop: 89,
        vars: &[("i", "1", 0, &[], None), ("j", "10", 0, &[], None)],
    },
    Case {
        // A macro's hygienic `tmp` beside the user's `tmp`, and the unhygienic `leaked`.
        run: "macros",
        arg: "2",
        bp: 100,
        stop: 100,
        vars: &[
            ("leaked", "60", 0, &[], None),
            ("tmp", "3", 0, &[], Some(MACROS)),
            ("tmp", "3", 0, &[], None),
            ("x", "2", 0, &[], None),
            ("y", "6", 0, &[], None),
        ],
    },
    Case {
        run: "secrets",
        arg: "\"ann\"",
        bp: 109,
        stop: 109,
        vars: &[
            (
                "account",
                "%Shop.Stepping.Vars.Account{name: \"ann\", password: \"*****\", api_token: \"*****\", role: :admin}",
                0,
                &[],
                None,
            ),
            ("name", "\"ann\"", 0, &[], None),
            (
                "opts",
                "[user: \"ann\", secret: \"*****\", page: 1]",
                0,
                &[],
                None,
            ),
            ("password", "*****", 0, &[], None),
        ],
    },
];

fn trusted() -> (Arc<DebugSession>, Ui) {
    let s = shop();
    let (d, ui) = start_with(&s.dir, Some(s.project.clone()));
    (d, ui)
}

thread_local! {
    /// The test's session, for what a timeout reports.
    static SESSION: std::cell::RefCell<Option<Arc<DebugSession>>> =
        const { std::cell::RefCell::new(None) };
}

/// What the session holds when a wait fails: paused processes and breakpoint reports.
fn state() -> String {
    SESSION.with(|c| {
        let Some(s) = c.borrow().clone() else {
            return String::new();
        };
        let snap = s.snapshot();
        let paused: Vec<String> = snap
            .paused
            .iter()
            .map(|p| {
                format!(
                    "{:?} at {:?} ({:?}, resuming {}, error {:?})",
                    p.handle.pid,
                    p.stop.paused.line,
                    p.stop.paused.reason,
                    p.resuming,
                    p.stop.paused.condition_error.map(|e| p.stop.text.get(e))
                )
            })
            .collect();
        let bps: Vec<String> = snap
            .breakpoints
            .iter()
            .map(|b| format!("{}: {:?} {:?}", b.line, b.state, b.report))
            .collect();
        format!(
            "paused {paused:?}; breakpoints {bps:?}; last error {:?}",
            snap.last_error
        )
    })
}

fn on(s: &Arc<DebugSession>, vm: &mut Vm) {
    SESSION.with(|c| *c.borrow_mut() = Some(s.clone()));
    s.bind_session(vm.session()).unwrap();
    attached(s);
    wait_for(s, W, |snap| snap.evaluation == EvalGate::On)
        .unwrap_or_else(|snap| panic!("evaluation not on: {:?}", snap.evaluation));
}

fn set_at(s: &DebugSession, rel: &str, line: u32, o: BreakpointOptions) {
    let file = source(rel);
    let want = o.clone();
    s.set_breakpoint_with(
        &file,
        line,
        &module_of(rel, line),
        ide_debug::wire::Scope::Any,
        o,
    )
    .unwrap();
    // Armed with these options before the scenario runs.
    wait_for(s, W, |snap| {
        snap.breakpoint_at(&file, line)
            .is_some_and(|b| b.options == want && b.state.is_armed())
    })
    .unwrap_or_else(|snap| panic!("{rel}:{line}: {:?}", snap.breakpoint_at(&file, line)));
}

fn clear(s: &DebugSession, rel: &str, line: u32) {
    s.clear_breakpoint(&source(rel), line).unwrap();
    let f = source(rel);
    wait_for(s, W, |snap| snap.breakpoint_at(&f, line).is_none()).unwrap();
}

fn table(p: &Paused) -> Vec<Shown> {
    let st = &p.stop;
    let top = &st.frames.frames[0];
    st.frames
        .vars_of(top)
        .iter()
        // DBG-06's pipeline stage values: lines_elixir.rs.
        .filter(|v| v.stage.is_none())
        .map(|v| {
            (
                st.text.get(v.name).to_owned(),
                st.text.get(v.value).to_owned(),
                v.rebound,
                st.frames
                    .history_of(v)
                    .iter()
                    .map(|r| st.text.get(*r).to_owned())
                    .collect(),
                v.macro_module.map(|m| st.text.get(m).to_owned()),
            )
        })
        .collect()
}

fn eval(s: &DebugSession, h: ProcessHandle, frame: Option<u32>, expr: &str) -> Arc<EvalResult> {
    let t0 = std::time::Instant::now();
    let id = s.evaluate(h, frame, expr).unwrap();
    let snap = wait_for(s, W, |snap| {
        snap.paused(h)
            .and_then(|p| p.eval(id))
            .is_some_and(|e| !matches!(e.state, EvalState::Pending))
    })
    .unwrap_or_else(|_| panic!("{expr}: no answer"));
    match &snap.paused(h).unwrap().eval(id).unwrap().state {
        EvalState::Done(r) => {
            // Request to answer in the snapshot, and the evaluation's own time in the VM.
            eprintln!(
                "eval {expr:?}: {:.2} ms round trip, {} us in the VM",
                t0.elapsed().as_secs_f64() * 1e3,
                r.us
            );
            r.clone()
        }
        other => panic!("{expr}: {other:?}"),
    }
}

fn preview(r: &EvalResult) -> &str {
    match &r.outcome {
        EvalOutcome::Value { preview, .. } => preview,
        EvalOutcome::Error { kind, message } => panic!("{}: {kind}: {message}", r.expr),
    }
}

fn error(r: &EvalResult) -> (&str, &str) {
    match &r.outcome {
        EvalOutcome::Error { kind, message } => (kind, message),
        EvalOutcome::Value { preview, .. } => panic!("{}: a value {preview}", r.expr),
    }
}

fn part(r: &EvalResult) -> TermPart {
    match &r.outcome {
        EvalOutcome::Value { value, .. } => value.clone(),
        EvalOutcome::Error { kind, message } => panic!("{}: {kind}: {message}", r.expr),
    }
}

fn value(
    s: &DebugSession,
    h: ProcessHandle,
    target: ValueTarget,
    path: Vec<PathStep>,
    offset: u64,
) -> Result<TermPart, String> {
    let tok = s.fetch_value(h, target, path, offset).unwrap();
    let snap = wait_for(s, W, |snap| {
        snap.paused(h)
            .and_then(|p| p.value(tok))
            .is_some_and(|v| v.result.is_some())
    })
    .unwrap_or_else(|_| panic!("no VALUE answer"));
    match snap
        .paused(h)
        .unwrap()
        .value(tok)
        .unwrap()
        .result
        .clone()
        .unwrap()
    {
        Ok(p) => Ok(p),
        Err(e) => Err(e.to_string()),
    }
}

fn var(name: &str) -> ValueTarget {
    ValueTarget::Var {
        frame: None,
        name: name.into(),
        macro_module: None,
    }
}

/// Every row of a fully expanded view, as text.
fn text_of(v: &mut TermView<TermPart>) -> String {
    v.expand_all();
    (0..v.rows().len())
        .map(|i| {
            let mut s = "  ".repeat(v.rows()[i].depth as usize);
            v.write_row(i, &mut s);
            s
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn watch(s: &DebugSession, h: ProcessHandle, w: WatchId) -> Arc<EvalResult> {
    let snap = wait_for(s, W, |snap| {
        snap.paused(h)
            .and_then(|p| p.watch(w))
            .is_some_and(|w| !matches!(w, EvalState::Pending))
    })
    .unwrap_or_else(|_| panic!("watch not evaluated"));
    match snap.paused(h).unwrap().watch(w).unwrap() {
        EvalState::Done(r) => r.clone(),
        other => panic!("watch: {other:?}"),
    }
}

fn reductions(vm: &mut Vm, h: ProcessHandle) -> i64 {
    let st = vm.cmd(&format!("reductions {} {}", h.pid.id, h.pid.serial));
    st.as_int(st.map_get(st.root(), "reductions").unwrap())
        .unwrap()
}

/// The newest result line of the lab that starts with `prefix`, waiting for it.
fn result(vm: &Vm, prefix: &str, after: usize) -> String {
    let deadline = Instant::now() + T;
    loop {
        if let Ok(b) = std::fs::read(&vm.status)
            && let Ok(t) = TermTree::decode(&b)
            && let Some(l) = t.map_get(t.root(), "results")
        {
            let lines: Vec<String> = t
                .list(l)
                .iter()
                .filter_map(|n| t.as_binary(*n))
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .collect();
            if lines.len() > after
                && let Some(x) = lines.iter().find(|x| x.starts_with(prefix))
            {
                return x.clone();
            }
        }
        assert!(Instant::now() < deadline, "no result {prefix}: {}", state());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn runs(vm: &Vm) -> usize {
    std::fs::read(&vm.status)
        .ok()
        .and_then(|b| TermTree::decode(&b).ok())
        .and_then(|t| {
            let l = t.map_get(t.root(), "results")?;
            Some(t.list(l).len())
        })
        .unwrap_or(0)
}

fn resume(s: &DebugSession, h: ProcessHandle) {
    s.resume(h).unwrap();
    gone(s, h);
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn variables_and_evaluation_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("values");
    let (s, _ui) = trusted();
    on(&s, &mut vm);

    for c in TABLE {
        set_at(&s, VARS, c.bp, BreakpointOptions::default());
        let n = runs(&vm);
        vm.cmd(&format!("run Vars.{} {}", c.run, c.arg));
        let p = paused_at(&s, c.stop, None);
        let got = table(&p);
        let want: Vec<Shown> = c
            .vars
            .iter()
            .map(|(n, v, r, h, m)| {
                (
                    (*n).to_owned(),
                    (*v).to_owned(),
                    *r,
                    h.iter().map(|x| (*x).to_owned()).collect(),
                    m.map(str::to_owned),
                )
            })
            .collect();
        assert_eq!(got, want, "{}({}) at line {}", c.run, c.arg, c.stop);

        if c.run == "rebinding" {
            // The module's aliases, requires and __MODULE__ at that line; the frame's binding.
            let h = p.handle;
            let r0 = reductions(&mut vm, h);
            assert_eq!(preview(&eval(&s, h, None, "x * 100")), "800");
            assert_eq!(
                preview(&eval(&s, h, None, "__MODULE__")),
                "Shop.Stepping.Vars"
            );
            assert_eq!(
                preview(&eval(
                    &s,
                    h,
                    None,
                    "Account.__struct__ |> Map.keys() |> length()"
                )),
                "5"
            );
            assert_eq!(preview(&eval(&s, h, None, "Macros.twice(x)")), "16");
            let e = eval(&s, h, None, "y + 1");
            let (kind, msg) = error(&e);
            assert_eq!(kind, "compile");
            assert!(msg.contains("undefined variable \"y\""), "{msg}");
            let e = eval(&s, h, None, "raise ArgumentError, \"boom\"");
            let (kind, msg) = error(&e);
            assert_eq!(kind, "error");
            assert!(msg.contains("boom"), "{msg}");
            let e = eval(&s, h, None, "x +");
            assert_eq!(error(&e).0, "syntax");
            let t0 = Instant::now();
            let e = eval(&s, h, None, "Process.sleep(:infinity)");
            assert_eq!(error(&e).0, "timeout");
            assert!(t0.elapsed() < Duration::from_secs(8));
            // Nothing ran in the paused process.
            assert_eq!(reductions(&mut vm, h), r0, "the paused process ran");
        }
        if c.run == "macros" {
            // The hygienic `tmp` by its macro, the user's by name.
            let h = p.handle;
            let user = value(&s, h, var("tmp"), vec![], 0).unwrap();
            assert_eq!(user.tree().as_int(user.root()), Some(3));
            let hyg = value(
                &s,
                h,
                ValueTarget::Var {
                    frame: None,
                    name: "tmp".into(),
                    macro_module: Some(MACROS.into()),
                },
                vec![],
                0,
            )
            .unwrap();
            assert_eq!(hyg.tree().as_int(hyg.root()), Some(3));
            assert_eq!(preview(&eval(&s, h, None, "leaked + y")), "66");
        }
        // Cleared first: the comprehension's body stops once per element (DBG-06), and a
        // second stop would race `resume`'s wait for the process to run.
        clear(&s, VARS, c.bp);
        resume(&s, p.handle);
        result(&vm, &format!("{}: ", c.run), n);
    }

    // Large values page lazily, through the same TermView as the state inspector.
    // Line 115 calls a named function: it used to hold `&{&1, &1 * &1}`, a function of its
    // own on that line, so the process stopped again in it, once per element, after the
    // resume, and the test raced that stop (DBG-13, ADR 0653).
    set_at(&s, VARS, 115, BreakpointOptions::default());
    let n = runs(&vm);
    vm.cmd("run Vars.large 500");
    let p = paused_at(&s, 115, None);
    let h = p.handle;
    let base = value(&s, h, var("list"), vec![], 0).unwrap();
    let mut view: TermView<TermPart> = TermView::new(base);
    let more = view
        .rows()
        .iter()
        .position(|r| matches!(r.kind, RowKind::More { .. }))
        .expect("a long list is cut");
    let req = view.fetch_request(more).unwrap();
    let page = value(&s, h, var("list"), req.path.clone(), req.offset).unwrap();
    let first = match page.tree().get(page.root()) {
        Term::List { .. } => page.tree().as_int(page.tree().list(page.root())[0]),
        _ => None,
    };
    assert_eq!(first, Some(req.offset as i64 + 1));
    view.attach(&req, page);
    // A map result, by key.
    let r = eval(&s, h, None, "Map.new(list, &{&1, &1 * &1})");
    let m = value(
        &s,
        h,
        ValueTarget::Result(r.id),
        vec![PathStep::IntKey(7)],
        0,
    )
    .unwrap();
    assert_eq!(m.tree().as_int(m.root()), Some(49));
    resume(&s, h);
    // It ran to the end: nothing stopped it again.
    assert_eq!(result(&vm, "large: ", n), "large: {500, 500}");
    clear(&s, VARS, 115);
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn controller_frame_watches_and_reductions_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("values-ctrl");
    let (s, _ui) = trusted();
    on(&s, &mut vm);
    let w = s.add_watch("conn.request_path").unwrap();
    set(&s, CONTROLLER, 7);
    resolved(&s, CONTROLLER, 7);
    let port = vm.port;
    let req = std::thread::spawn(move || http(port, "/api/products?page=2&sort=name"));
    let p = paused_at(&s, 7, None);
    let h = p.handle;
    assert_eq!(preview(&watch(&s, h, w)), "\"/api/products\"");
    let r0 = reductions(&mut vm, h);
    let keys = eval(&s, h, None, "Map.keys(conn.params)");
    assert_eq!(preview(&keys), "[\"page\", \"sort\"]");
    // Phoenix.Controller's import (from `use ShopWeb, :controller`) and the module's alias.
    assert_eq!(preview(&eval(&s, h, None, "get_format(conn)")), "\"json\"");
    let n = eval(&s, h, None, "Catalog.list_products() |> length()");
    assert!(preview(&n).parse::<u64>().is_ok(), "{n:?}");
    assert_eq!(
        preview(&eval(&s, h, None, "conn.params[\"page\"]")),
        "\"2\""
    );
    // The result itself pages (VALUE on the kept result).
    let part0 = value(
        &s,
        h,
        ValueTarget::Result(keys.id),
        vec![PathStep::Elem(1)],
        0,
    )
    .unwrap();
    assert_eq!(part0.tree().as_binary(part0.root()), Some(&b"sort"[..]));
    // The frame below is the action Phoenix.Controller's `use` defined.
    let st = &p.stop;
    let gen_frame = st.frames.frames.iter().find(|f| f.generated.is_some());
    if let Some(f) = gen_frame {
        let g = f.generated.unwrap();
        eprintln!(
            "generated frame {}: by {} at line {:?}",
            st.text.get(f.mfa.function),
            st.text.get(g.macro_module),
            g.line
        );
    }
    assert!(
        gen_frame.is_some(),
        "the action frame is labelled as generated"
    );
    assert_eq!(reductions(&mut vm, h), r0, "the paused process ran");
    resume(&s, h);
    assert_eq!(req.join().unwrap(), 200);
    s.remove_watch(w).unwrap();
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn masked_fields_stay_masked_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("values-mask");
    let (s, _ui) = trusted();
    on(&s, &mut vm);
    let w = s.add_watch("account").unwrap();
    set_at(&s, VARS, 109, BreakpointOptions::default());
    vm.cmd("run Vars.secrets \"ann\"");
    let p = paused_at(&s, 109, None);
    let h = p.handle;
    let leaks = |t: &str| t.contains("hunter2") || t.contains("tok-123") || t.contains("\"s3\"");

    // Watch results.
    let wr = watch(&s, h, w);
    assert!(!leaks(preview(&wr)), "{}", preview(&wr));
    let mut v = TermView::new(part(&wr));
    let t = text_of(&mut v);
    assert!(!leaks(&t) && v.masked() >= 2, "{t}");

    // Evaluation results: the field, the whole struct, keyword access.
    for e in [
        "account.password",
        "account.api_token",
        "password",
        "opts[:secret]",
        "Keyword.get(opts, :secret)",
        "account |> Map.get(:password)",
    ] {
        let r = eval(&s, h, None, e);
        assert_eq!(preview(&r), "*****", "{e}");
        let mut v = TermView::new(part(&r));
        assert!(!leaks(&text_of(&mut v)), "{e}");
    }
    let r = eval(&s, h, None, "account");
    assert!(!leaks(preview(&r)), "{}", preview(&r));
    let r = eval(&s, h, None, "{account, opts}");
    assert!(!leaks(preview(&r)), "{}", preview(&r));
    // An error message that would show the value.
    let r = eval(&s, h, None, "raise inspect(account)");
    assert!(!leaks(error(&r).1), "{}", error(&r).1);

    // Variables and their paths.
    for (name, path) in [
        ("account", vec![]),
        ("account", vec![PathStep::AtomKey("password".into())]),
        ("password", vec![]),
        ("opts", vec![]),
    ] {
        let part = value(&s, h, var(name), path.clone(), 0).unwrap();
        let mut v = TermView::new(part);
        let t = text_of(&mut v);
        assert!(!leaks(&t), "{name} {path:?}: {t}");
    }
    // A page into a secret pair is refused.
    let r = value(&s, h, var("opts"), vec![PathStep::Elem(1)], 1);
    assert!(
        r.as_ref()
            .map_or(true, |p| !leaks(&format!("{:?}", p.tree().get(p.root()))))
    );

    // Lazily fetched pages of a long result with secrets in every element.
    let r = eval(
        &s,
        h,
        None,
        "Enum.map(1..300, &[secret: \"s#{&1}\", n: &1])",
    );
    let mut view = TermView::new(part(&r));
    let more = view
        .rows()
        .iter()
        .position(|r| matches!(r.kind, RowKind::More { .. }))
        .expect("cut");
    let req = view.fetch_request(more).unwrap();
    let page = value(
        &s,
        h,
        ValueTarget::Result(r.id),
        req.path.clone(),
        req.offset,
    )
    .unwrap();
    assert!(page.masked > 0, "the page masks its secrets");
    view.attach(&req, page);
    let t = text_of(&mut view);
    assert!(!t.contains("\"s1") && !t.contains("\"s2"), "{t}");
    resume(&s, h);

    // Log messages are masked too.
    s.set_breakpoint_options(
        &source(VARS),
        109,
        BreakpointOptions {
            log_message: Some("pw #{password} token #{account.api_token} user #{name}".into()),
            ..BreakpointOptions::default()
        },
    )
    .unwrap();
    wait_for(&s, W, |snap| {
        snap.breakpoint_at(&source(VARS), 109)
            .is_some_and(|b| b.state.is_armed() && b.options.log_message.is_some())
    })
    .unwrap();
    let n = runs(&vm);
    vm.cmd("run Vars.secrets \"bob\"");
    result(&vm, "secrets: ", n);
    let snap = wait_for(&s, W, |snap| !snap.logs.is_empty()).unwrap();
    assert_eq!(&*snap.logs[0].message, "pw ***** token ***** user bob");
    s.remove_watch(w).unwrap();
}

/// Median of `xs`.
fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs[xs.len() / 2]
}

/// `timed(n)` in the VM, `reps` times: the loop's µs each time.
fn timed(vm: &mut Vm, n: u32, reps: usize) -> Vec<f64> {
    (0..reps)
        .map(|_| {
            let before = runs(vm);
            vm.cmd(&format!("run Vars.timed {n}"));
            let line = result(vm, "timed: ", before);
            // "timed: {us, acc}"
            let us: f64 = line["timed: {".len()..]
                .split(',')
                .next()
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            us
        })
        .collect()
}

#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn conditions_hit_counts_log_points_and_their_costs_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("values-cost");
    let (s, _ui) = trusted();
    on(&s, &mut vm);
    const N: u32 = 2000;
    const LOGS: u32 = 500;
    const REPS: usize = 7;
    let file = source(VARS);

    // A condition that fails stops the process with the error, at the breakpoint.
    set_at(
        &s,
        VARS,
        128,
        BreakpointOptions {
            condition: Some("nope.x == 1".into()),
            ..BreakpointOptions::default()
        },
    );
    vm.cmd("run Vars.timed 3");
    let p = paused_at(&s, 128, None);
    let err = p
        .stop
        .text
        .get(p.stop.paused.condition_error.expect("the error"));
    assert!(err.contains("undefined variable \"nope\""), "{err}");
    let snap = wait_for(&s, W, |snap| {
        snap.breakpoint_at(&file, 128)
            .is_some_and(|b| b.report.errors >= 1)
    })
    .unwrap();
    let b = snap.breakpoint_at(&file, 128).unwrap();
    assert!(b.report.last_error.as_deref().unwrap().contains("nope"));
    // Fix it while paused: the next hits use the new condition.
    s.set_breakpoint_options(
        &file,
        128,
        BreakpointOptions {
            condition: Some("n == 2".into()),
            ..BreakpointOptions::default()
        },
    )
    .unwrap();
    wait_for(&s, W, |snap| {
        snap.breakpoint_at(&file, 128)
            .is_some_and(|b| b.state.is_armed())
    })
    .unwrap();
    // The same process stops again at once (n == 2): wait for that stop, not for a gap.
    let h = p.handle;
    s.resume(h).unwrap();
    let snap = wait_for(&s, W, |snap| {
        snap.paused(h)
            .is_some_and(|q| !q.resuming && table(q).iter().any(|(n, v, ..)| n == "n" && v == "2"))
    })
    .unwrap_or_else(|snap| panic!("no stop at n == 2: {:?}", snap.paused(h).map(table)));
    assert!(
        snap.paused(h)
            .unwrap()
            .stop
            .paused
            .condition_error
            .is_none()
    );
    resume(&s, h);

    // A log message that does not finish in time is the log point's error: the process runs
    // on (it used to stop as if a condition had failed; DBG-13, ADR 0653).
    s.set_breakpoint_options(
        &file,
        128,
        BreakpointOptions {
            log_message: Some("slow #{Process.sleep(1500)}".into()),
            ..BreakpointOptions::default()
        },
    )
    .unwrap();
    wait_for(&s, W, |snap| {
        snap.breakpoint_at(&file, 128)
            .is_some_and(|b| b.state.is_armed() && b.options.log_message.is_some())
    })
    .unwrap();
    let before = runs(&vm);
    let t0 = Instant::now();
    vm.cmd("run Vars.timed 2");
    result(&vm, "timed: ", before);
    let snap = wait_for(&s, W, |snap| {
        // New options start the breakpoint's counters again.
        snap.breakpoint_at(&file, 128).is_some_and(|b| {
            b.report.errors >= 2
                && b.report
                    .last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("did not finish"))
        })
    })
    .unwrap_or_else(|_| panic!("no log errors: {}", state()));
    let b = snap.breakpoint_at(&file, 128).unwrap();
    let e = b.report.last_error.as_deref().unwrap_or_default();
    assert!(e.contains("did not finish within 1000 ms"), "{e}");
    assert!(snap.paused.is_empty(), "a log point stopped: {}", state());
    eprintln!(
        "slow log message: 2 hits ran on in {:.1} s ({e})",
        t0.elapsed().as_secs_f64()
    );

    // Hit counts: every 3rd counted hit, after the condition (n odd: 9, 7, 5, 3, 1).
    s.set_breakpoint_options(
        &file,
        128,
        BreakpointOptions {
            condition: Some("rem(n, 2) == 1".into()),
            hit_count: Some(HitCount {
                mode: HitMode::Every,
                n: 3,
            }),
            ..BreakpointOptions::default()
        },
    )
    .unwrap();
    wait_for(&s, W, |snap| {
        snap.breakpoint_at(&file, 128)
            .is_some_and(|b| b.state.is_armed() && b.options.hit_count.is_some())
    })
    .unwrap();
    let before = runs(&vm);
    vm.cmd("run Vars.timed 9");
    let p = paused_at(&s, 128, None);
    // Counted: 9, 7, 5 -> the third is n = 5.
    assert!(
        table(&p).iter().any(|(n, v, ..)| n == "n" && v == "5"),
        "{:?}",
        table(&p)
    );
    resume(&s, p.handle);
    result(&vm, "timed: ", before);
    clear(&s, VARS, 128);

    // Costs (ms per hit), medians of REPS runs.
    let _ = timed(&mut vm, N, 2); // warm
    let base = median(timed(&mut vm, N, REPS));
    // A false condition.
    set_at(
        &s,
        VARS,
        128,
        BreakpointOptions {
            condition: Some("n < 0".into()),
            ..BreakpointOptions::default()
        },
    );
    resolved(&s, VARS, 128);
    let _ = timed(&mut vm, 10, 1); // compile the condition once
    let cond = median(timed(&mut vm, N, REPS));
    clear(&s, VARS, 128);
    // A plain breakpoint's hit count that never stops (no code runs).
    set_at(
        &s,
        VARS,
        128,
        BreakpointOptions {
            hit_count: Some(HitCount {
                mode: HitMode::Exactly,
                n: 1 << 30,
            }),
            ..BreakpointOptions::default()
        },
    );
    resolved(&s, VARS, 128);
    let hits = median(timed(&mut vm, N, REPS));
    clear(&s, VARS, 128);
    // A log point (fewer hits: the engine logs at most 1,000 a second).
    let base_l = median(timed(&mut vm, LOGS, REPS));
    set_at(
        &s,
        VARS,
        128,
        BreakpointOptions {
            log_message: Some("n=#{n} acc=#{acc}".into()),
            ..BreakpointOptions::default()
        },
    );
    resolved(&s, VARS, 128);
    let _ = timed(&mut vm, 10, 1);
    std::thread::sleep(Duration::from_millis(1100));
    let mut logs = Vec::new();
    for _ in 0..REPS {
        logs.push(timed(&mut vm, LOGS, 1)[0]);
        // Stay below the rate limit: each run is its own second.
        std::thread::sleep(Duration::from_millis(1100));
    }
    let log = median(logs);
    let snap = wait_for(&s, W, |snap| {
        snap.breakpoint_at(&file, 128)
            .is_some_and(|b| b.report.logged >= u64::from(LOGS) * REPS as u64)
    })
    .unwrap_or_else(|snap| {
        panic!(
            "logged {:?}",
            snap.breakpoint_at(&file, 128).map(|b| &b.report)
        )
    });
    assert!(snap.logs.iter().any(|l| l.message.starts_with("n=")));
    let b = snap.breakpoint_at(&file, 128).unwrap();
    assert_eq!(b.report.log_dropped, 0);
    clear(&s, VARS, 128);

    let per = |t: f64, b: f64, n: u32| (t - b) / f64::from(n);
    eprintln!("load {}", load());
    eprintln!(
        "loop of {N}: no breakpoint {base:.0} us; false condition {cond:.0} us; hit count only {hits:.0} us"
    );
    eprintln!("loop of {LOGS}: no breakpoint {base_l:.0} us; log point {log:.0} us");
    eprintln!(
        "per hit: false condition {:.1} us, hit count only {:.1} us, log point {:.1} us",
        per(cond, base, N),
        per(hits, base, N),
        per(log, base_l, LOGS)
    );
    let _ = Path::new("");
}
