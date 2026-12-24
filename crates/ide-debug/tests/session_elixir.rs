//! DBG-03 acceptance on a real Phoenix app: the typed [`DebugSession`] against the runtime
//! helper's debug engine (DBG-02), over the real channel.
//!
//! - `debug.break` and `debug.step` (ADR 0494, `perf/budgets.toml`; a real step over since
//!   DBG-04, with step into and out reported), with the wait for a simulated 60 Hz frame
//!   tick reported beside them (not budgeted, ADR 0430);
//! - a STOPPED sent while the helper answers a ~2 MiB PROCESSES request reaches the model
//!   before that answer is decoded;
//! - after the helper's connection is lost and a new helper connects, the breakpoint store
//!   is re-armed with the same resolutions and old handles are stale.
//!
//! Ignored by default (no BEAM toolchain in plain test runs). Budgets are asserted only in
//! a release build (the budgets are for the host release build):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh   # an OTP 29 cell first on PATH
//! IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test session_elixir \
//!     -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Dependencies of the fixture copy come from the local Hex cache (`HEX_OFFLINE=1`), never
//! hex.pm.

#![allow(clippy::disallowed_types, clippy::disallowed_macros, missing_docs)] // HOT-OK: tests

#[path = "support/phoenix.rs"]
mod phoenix;

use std::time::{Duration, Instant};

use ide_debug::decode::{Status, StopReason};
use ide_debug::model::{BpState, LinkState, Paused, ProcessHandle, Rearm, SourceCheck};
use ide_debug::session::wait_for;
use ide_debug::wire::StepKind;
use ide_runtime::helper::{ProcessOptions, ProcessSelection, RuntimeListener, take_reply_times};
use phoenix::*;

// ---------------------------------------------------------------------------------------

/// `debug.break` (hit -> decoded in the model, redraw requested) and `debug.step` (a real
/// step over, DBG-04: the command leaves the IDE -> the next stop decoded, redraw
/// requested) on phoenix; ADR 0494 budgets, asserted in a release build. Step into and step
/// out are measured the same way and reported.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn debug_break_and_step_budgets_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("budgets");
    let (s, ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    let snap = attached(&s);
    eprintln!("attached: {:?}", snap.state);
    assert_eq!(module_of(CONTROLLER, 7), "Elixir.ShopWeb.ProductController");
    set(&s, CONTROLLER, 7);
    assert_eq!(resolved(&s, CONTROLLER, 7), (Status::Verified, Some(7)));

    const WARMUP: usize = 5;
    const ROUNDS: usize = 60;
    let (mut brk, mut brk_model, mut step, mut tick) = (vec![], vec![], vec![], vec![]);
    let (mut into, mut out) = (vec![], vec![]);
    let mut model_only = vec![];
    for round in 0..WARMUP + ROUNDS {
        let req = http_async(vm.port);
        let p7 = paused_at(&s, 7, None);
        let hit = p7.timing.t_hit_ns.expect("t_hit");
        let redraw = ui.notify_after(p7.timing.model_ns);
        let shown = ui.tick_showing(p7.handle, redraw);
        assert!(p7.stop.frames.frames.len() > 1, "frames decoded");
        assert!(
            p7.stop
                .frames
                .vars_of(&p7.stop.frames.frames[0])
                .iter()
                .any(|v| p7.stop.text.get(v.name) == "conn"),
            "the top frame's Elixir variables are decoded"
        );

        // Step over line 7: the command leaves the IDE -> the stop at 9 is in the model.
        let t_cmd = now_ns();
        s.step_over(p7.handle).unwrap();
        let p9 = stepped_to(&s, p7.handle, 9, t_cmd);
        let step_redraw = ui.notify_after(p9.timing.model_ns);
        assert_eq!(p9.stop.paused.step.unwrap().kind, StepKind::Over);

        s.resume(p9.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200);
        gone(&s, p9.handle);

        if round >= WARMUP {
            brk.push(ms(redraw - hit));
            brk_model.push(ms(p7.timing.model_ns - hit));
            model_only.push(ms(p7.timing.model_ns - p7.timing.popped_ns));
            step.push(ms(step_redraw - t_cmd));
            if let Some(at) = shown {
                tick.push(ms(at - redraw));
            }
        }
    }

    // Step into Catalog.list_products/0 from line 7 (the first round instruments Catalog for
    // the step), then step out of it back to the controller's next line.
    for round in 0..WARMUP + ROUNDS / 2 {
        let req = http_async(vm.port);
        let p7 = paused_at(&s, 7, None);
        let t_cmd = now_ns();
        s.step_into(p7.handle).unwrap();
        let pc = stepped_to(&s, p7.handle, CATALOG_FIRST, t_cmd);
        assert_eq!(
            pc.stop.text.get(pc.stop.paused.mfa.module),
            "Elixir.Shop.Catalog"
        );
        assert_eq!(
            pc.stop.text.get(pc.stop.paused.mfa.function),
            "list_products"
        );
        let into_redraw = ui.notify_after(pc.timing.model_ns);
        let t_out = now_ns();
        s.step_out(pc.handle).unwrap();
        let p9 = stepped_to(&s, p7.handle, 9, t_out);
        let out_redraw = ui.notify_after(p9.timing.model_ns);
        s.resume(p9.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200);
        gone(&s, p9.handle);
        if round >= WARMUP {
            into.push(ms(into_redraw - t_cmd));
            out.push(ms(out_redraw - t_out));
        }
    }

    let snap = s.snapshot();
    eprintln!(
        "debug.break  (t_hit -> model + redraw requested): {}",
        summary(&brk)
    );
    eprintln!(
        "  t_hit -> in the model:                         {}",
        summary(&brk_model)
    );
    eprintln!(
        "  lane pop -> in the model (decode + apply):     {}",
        summary(&model_only)
    );
    eprintln!(
        "debug.step   (step over 7 -> stop at 9, redraw): {}",
        summary(&step)
    );
    eprintln!(
        "  step into (7 -> Catalog:{CATALOG_FIRST}), not budgeted: {}",
        summary(&into)
    );
    eprintln!(
        "  step out (Catalog -> controller:9), not budgeted: {}",
        summary(&out)
    );
    eprintln!(
        "frame-tick wait (redraw requested -> a 60 Hz tick shows it, not budgeted): {}",
        summary(&tick)
    );
    eprintln!("stats: {:?}; load {}", snap.stats, load());
    assert_eq!(snap.stats.decode_errors, 0);
    assert!(snap.stepping.is_empty(), "{:?}", snap.stepping);
    if cfg!(debug_assertions) {
        eprintln!("debug build: budgets not asserted (host release build only)");
        return;
    }
    let (b95, s95) = (pct(&brk, 95.0), pct(&step, 95.0));
    assert!(b95 <= 10.0, "debug.break p95 {b95:.3} ms > 10 ms");
    assert!(s95 <= 15.0, "debug.step p95 {s95:.3} ms > 15 ms");
}

/// The first line of `Shop.Catalog.list_products/0` a step into stops at. The body is a
/// pipeline (`__MODULE__ |> Agent.get(..) |> Enum.sort_by(..)`): the compiler alone marks
/// the outer call's line (28) first; DBG-06's line pass binds each stage in order (ADR
/// 0871), so the first line event is the first stage's, 27 (the literal head on 26 has none).
const CATALOG_FIRST: u32 = 27;

/// The step of `h`'s process ended at `line`: it stopped again for the step, the stop
/// decoded into the model after `after_ns` (the step command; until the worker applies the
/// command the previous stop is still there).
fn stepped_to(
    s: &ide_debug::session::DebugSession,
    h: ProcessHandle,
    line: u32,
    after_ns: i64,
) -> Paused {
    let ours = |p: &Paused| {
        p.handle.pid == h.pid
            && !p.resuming
            && p.stop.paused.reason == StopReason::Step
            && p.timing.model_ns > after_ns
    };
    let snap = wait_for(s, W, |snap| snap.paused.iter().any(ours)).unwrap_or_else(|snap| {
        panic!(
            "{h:?}'s step did not stop: paused {:?}, stepping {:?}",
            snap.paused
                .iter()
                .map(|p| (p.handle, p.stop.paused.line))
                .collect::<Vec<_>>(),
            snap.stepping
        )
    });
    let p = snap.paused.iter().find(|p| ours(p)).unwrap().clone();
    assert_eq!(
        p.stop.paused.line,
        Some(line),
        "the step stopped elsewhere: {:?}",
        p.stop
            .frames
            .frames
            .iter()
            .map(|f| (
                f.no,
                p.stop.text.get(f.mfa.module),
                p.stop.text.get(f.mfa.function),
                f.line
            ))
            .collect::<Vec<_>>()
    );
    p
}

/// A STOPPED sent while the helper builds or sends a ~2 MiB PROCESSES answer reaches the
/// model before that answer is decoded (ticket DBG-03, priority).
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn a_stop_overtakes_a_2mib_processes_answer_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("priority");
    let st = vm.cmd("spawn_idle 20000");
    eprintln!(
        "processes in the VM: {}",
        st.as_int(st.map_get(st.root(), "processes").unwrap())
            .unwrap()
    );
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    attached(&s);
    set(&s, CONTROLLER, 7);
    resolved(&s, CONTROLLER, 7);
    let client = vm.run.client().unwrap();
    let opts = ProcessOptions {
        limit: 100_000,
        refs_limit: 8,
        // Just under the channel's 2 MiB frame limit.
        budget: 2_000_000,
    };
    const ROUNDS: usize = 30;
    let (mut overlapped, mut lead) = (0, vec![]);
    let mut rows = 0;
    let mut decode_ms = vec![];
    for round in 0..ROUNDS {
        let req = http_async(vm.port);
        // Stagger: the hit lands at different points of the answer's life.
        std::thread::sleep(Duration::from_micros(500 * (round % 10) as u64));
        let _ = take_reply_times();
        let t0 = now_ns();
        let list = client
            .processes(&ProcessSelection::All, &opts)
            .unwrap()
            .wait()
            .unwrap();
        let t = take_reply_times();
        let answered = t0 + t.waited.as_nanos() as i64;
        let decoded = answered + t.decoded.as_nanos() as i64;
        rows = list.rows.len();
        decode_ms.push(ms(decoded - answered));
        let p = paused_at(&s, 7, None);
        let sent = p.timing.t_sent_ns.expect("t_sent");
        if sent < answered {
            // Sent before the answer was fully received: it must be in the model before
            // the answer is decoded.
            overlapped += 1;
            assert!(
                p.timing.model_ns < decoded,
                "round {round}: stop in the model {:.3} ms after the answer was decoded",
                ms(p.timing.model_ns - decoded)
            );
            lead.push(ms(decoded - p.timing.model_ns));
        }
        s.resume(p.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200);
        gone(&s, p.handle);
    }
    eprintln!(
        "PROCESSES answer: {rows} rows (budget {} bytes), decoded in {}",
        opts.budget,
        summary(&decode_ms)
    );
    eprintln!(
        "{overlapped}/{ROUNDS} stops sent before the answer arrived; each in the model before \
         the answer was decoded, by {}; load {}",
        if lead.is_empty() {
            "-".into()
        } else {
            summary(&lead)
        },
        load()
    );
    assert!(rows >= 10_000, "the answer is large ({rows} rows)");
    assert!(overlapped > 0, "no stop overlapped the answer");
    assert_eq!(s.snapshot().stats.decode_errors, 0);
}

/// After the helper's connection is lost and a new helper connects to the same VM, every
/// stored breakpoint is re-armed with the same resolution; old handles are stale.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn reconnect_rearms_with_the_same_resolutions_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut vm = launch("reconnect");
    let (s, _ui) = start(&shop().dir);
    s.bind_session(vm.session()).unwrap();
    let first = attached(&s).link;
    let points = [
        (CONTROLLER, 7),
        (CONTROLLER, 8),
        (CONTROLLER, 3),
        (CATALOG, 33),
    ];
    for (f, l) in points {
        set(&s, f, l);
    }
    let before: Vec<_> = points.iter().map(|&(f, l)| resolved(&s, f, l)).collect();
    eprintln!("resolutions: {before:?}");
    assert_eq!(before[0], (Status::Verified, Some(7)));
    assert_eq!(before[1].0, Status::Moved);
    assert_eq!(before[2].0, Status::Unverified);
    assert_eq!(before[3], (Status::Verified, Some(33)));

    // A process is paused when the connection goes away: the engine resumes it.
    let req = http_async(vm.port);
    let old = paused_at(&s, 7, None).handle;

    let listener = RuntimeListener::bind().unwrap();
    let [(_, port), (_, token)] = listener.env_vars();
    let t_lost = Instant::now();
    vm.cmd(&format!("reattach {port} {token}"));
    let mut s2 = listener.accept(T).expect("the new helper connects");
    wait_for(&s, W, |snap| {
        matches!(snap.state, LinkState::Lost(_)) || snap.link > first
    })
    .unwrap();
    assert_eq!(req.join().unwrap(), 200, "the paused request was resumed");
    s.bind_session(&mut s2).unwrap();
    let snap = wait_for(&s, W, |snap| {
        snap.link > first
            && snap
                .breakpoints
                .iter()
                .all(|b| matches!(b.state, BpState::Resolved { .. }))
    })
    .unwrap_or_else(|snap| panic!("not re-armed: {:?}", snap.breakpoints));
    eprintln!(
        "re-armed {} breakpoints in {:.1} ms after the loss",
        snap.breakpoints.len(),
        t_lost.elapsed().as_secs_f64() * 1e3
    );
    for (&(f, l), was) in points.iter().zip(&before) {
        let b = snap.breakpoint_at(&source(f), l).unwrap();
        assert_eq!(b.rearm, Rearm::Same, "{f}:{l}");
        assert_eq!(resolved(&s, f, l), *was, "{f}:{l}");
        assert_eq!(b.link, snap.link);
    }
    // Old handles are stale; the new link stops and resumes.
    assert!(matches!(
        s.resume(old),
        Err(ide_debug::model::CommandError::Stale { .. })
    ));
    let req = http_async(vm.port);
    let p = paused_at(&s, 7, None);
    assert_eq!(p.handle.link, snap.link);
    s.resume(p.handle).unwrap();
    // Line 8's breakpoint moved to 9.
    let p9 = paused_at(&s, 9, None);
    assert_eq!(p9.handle.pid, p.handle.pid);
    s.resume(p9.handle).unwrap();
    assert_eq!(req.join().unwrap(), 200);
    gone(&s, p9.handle);

    // E-04: the VM compiled both modules from the files the breakpoints are in, and the
    // instrumented code keeps that link.
    let snap = wait_for(&s, W, |snap| {
        snap.breakpoints
            .iter()
            .filter(|b| b.state.is_armed())
            .all(|b| matches!(b.source, SourceCheck::Matches(_)))
    })
    .unwrap_or_else(|snap| panic!("source not checked: {:?}", snap.breakpoints));
    for b in snap.breakpoints.iter().filter(|b| b.state.is_armed()) {
        assert_eq!(b.source, SourceCheck::Matches(vec![]), "{:?}", b);
    }
    drop(s);
    drop(s2);
}

/// ELS-04 (ADR 1144): five debug runs of the Phoenix app in a row (the IDE starts a new VM
/// for each; a debug session belongs to one helper connection), each attaching, stopping a
/// request at a breakpoint and ending: every run stops (none fails silently after the
/// first), the request completes, and stopping the VM leaves no process behind.
#[test]
#[ignore = "needs a BEAM toolchain; IRIDIS_ELIXIR_TESTS=1"]
fn five_debug_runs_in_a_row_each_stop_on_phoenix() {
    if !enabled() || env().otp_major < 29 {
        return;
    }
    let mut times = Vec::new();
    for round in 0..5 {
        let t0 = Instant::now();
        let mut vm = launch(&format!("five{round}"));
        let (s, ui) = start(&shop().dir);
        s.bind_session(vm.session()).unwrap();
        attached(&s);
        set(&s, CONTROLLER, 7);
        assert_eq!(
            resolved(&s, CONTROLLER, 7),
            (Status::Verified, Some(7)),
            "round {round}"
        );
        let req = http_async(vm.port);
        let p = paused_at(&s, 7, None);
        s.resume(p.handle).unwrap();
        assert_eq!(req.join().unwrap(), 200, "round {round}");
        gone(&s, p.handle);
        drop(ui);
        drop(s);
        let pid = vm.run.process().pid();
        let report = vm
            .run
            .stop(ide_proc::StopOptions::with_grace(Duration::from_secs(3)));
        assert!(report.is_ok(), "round {round}: {report:?}");
        assert!(
            vm.run
                .process()
                .live_processes()
                .unwrap_or_default()
                .is_empty(),
            "round {round}: nothing of the VM ({pid}) is left"
        );
        times.push(t0.elapsed());
    }
    eprintln!("five debug runs: {times:?}");
}
