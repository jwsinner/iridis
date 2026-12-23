//! Fuzzing the DEBUG decoders against their bounds (ticket DBG-03 acceptance: malformed and
//! oversized payloads fail cleanly). Every decoder sees arbitrary bytes, mutations and
//! truncations of valid payloads, and valid payloads far beyond the limits; none may
//! panic, and whatever decodes must fit the limits.

#![allow(clippy::disallowed_macros, clippy::disallowed_types, missing_docs)] // HOT-OK: tests

mod support;

use ide_debug::decode::{self, DecodeError, Limits};
use proptest::collection::vec;
use proptest::prelude::*;
use support::*;

/// Every decoder on `bytes`; returns how many accepted it. Panics propagate.
fn all(bytes: &[u8], lim: &Limits) -> usize {
    let mut ok = 0;
    ok += usize::from(decode::stopped(bytes, lim).is_ok_and(|s| check_stop(&s, lim)));
    ok += usize::from(decode::frames(bytes, lim).is_ok_and(|f| {
        f.frames.frames.len() <= lim.max_frames && f.text.len() <= lim.max_total_text
    }));
    ok +=
        usize::from(decode::breakpoint(bytes, lim).is_ok_and(|b| {
            b.text.len() <= lim.max_total_text && b.bp.functions.len() <= lim.max_list
        }));
    ok +=
        usize::from(decode::breakpoint_list(bytes, lim).is_ok_and(|l| {
            l.breakpoints.len() <= lim.max_list && l.text.len() <= lim.max_total_text
        }));
    ok += usize::from(
        decode::paused_list(bytes, lim)
            .is_ok_and(|l| l.paused.len() <= lim.max_list && l.text.len() <= lim.max_total_text),
    );
    ok += usize::from(decode::info(bytes, lim).is_ok_and(|i| {
        i.paused.len() <= lim.max_list
            && i.breakpoints.len() <= lim.max_list
            && i.text.len() <= lim.max_total_text
    }));
    ok += usize::from(decode::pid_msg(bytes, lim).is_ok());
    ok += usize::from(
        decode::pending(bytes, lim).is_ok_and(|p| p.pending.pids.len() <= lim.max_list),
    );
    ok += usize::from(decode::cleared(bytes, lim).is_ok());
    ok += usize::from(decode::detached(bytes, lim).is_ok());
    let _ = decode::busy_holder(bytes, lim);
    // DBG-05.
    ok += usize::from(decode::evaluated(bytes, lim).is_ok_and(|e| {
        e.results.len() <= lim.max_list && e.results.iter().all(|r| r.expr.len() <= lim.max_text)
    }));
    ok += usize::from(decode::value(bytes, lim).is_ok());
    ok += usize::from(decode::options(bytes, lim).is_ok());
    ok += usize::from(decode::log(bytes, lim).is_ok_and(|l| l.text.len() <= lim.max_total_text));
    ok += usize::from(decode::bp_error(bytes, lim).is_ok());
    ok += beam(bytes, lim);
    ok
}

/// The BEAM-only decoders (DBG-07): bounded like the rest.
fn beam(bytes: &[u8], lim: &Limits) -> usize {
    use ide_debug::decode::beam as d;
    let tl = |t: &decode::Text| t.len() <= lim.max_total_text;
    let mut ok = 0;
    ok += usize::from(d::mailbox(bytes, lim).is_ok_and(|x| {
        tl(&x.text)
            && x.messages.len() <= lim.max_list
            && x.links.len() <= lim.max_list
            && x.monitors.len() <= lim.max_list
    }));
    ok += usize::from(d::callers(bytes, lim).is_ok_and(|x| {
        tl(&x.text)
            && x.servers.len() <= 64
            && x.servers
                .iter()
                .all(|s| x.callers_of(s).len() <= lim.max_list)
    }));
    ok += usize::from(d::hold(bytes, lim).is_ok_and(|x| tl(&x.text)));
    ok += usize::from(d::options(bytes, lim).is_ok());
    ok += usize::from(d::recording(bytes, lim).is_ok_and(|x| tl(&x.text)));
    ok += usize::from(
        d::history(bytes, lim).is_ok_and(|x| tl(&x.text) && x.events.len() <= lim.max_list),
    );
    ok += usize::from(d::raised(bytes, lim).is_ok_and(|x| tl(&x.text)));
    ok += usize::from(d::crashed(bytes, lim).is_ok_and(|x| {
        tl(&x.text) && x.stack.len() <= lim.max_list && x.history.len() <= lim.max_list
    }));
    ok += usize::from(d::history_stopped(bytes, lim).is_ok_and(|x| tl(&x.text)));
    ok
}

fn check_stop(s: &decode::Stop, lim: &Limits) -> bool {
    let f = &s.frames;
    assert!(
        f.frames.len() <= lim.max_frames,
        "frames {}",
        f.frames.len()
    );
    assert!(
        f.vars.len() <= lim.max_frames * lim.max_vars,
        "vars {}",
        f.vars.len()
    );
    assert!(s.text.len() <= lim.max_total_text, "text {}", s.text.len());
    for fr in &f.frames {
        assert!(f.vars_of(fr).len() <= lim.max_vars);
        // Every span resolves inside the message's text.
        let _ = s.text.get(fr.mfa.module);
        for v in f.vars_of(fr) {
            assert!(s.text.get(v.value).len() <= lim.max_text);
            assert!(f.history_of(v).len() <= 8);
        }
    }
    true
}

fn small() -> Limits {
    Limits {
        max_payload: 256 * 1024,
        max_frames: 8,
        max_vars: 5,
        max_text: 40,
        max_total_text: 300,
        max_list: 16,
    }
}

/// DBG-06: a stop whose top frame has a pipeline stage's value.
fn stopped_with_stage() -> T {
    let mut st = stopped(43, "Elixir.Shop.Stepping.Lines", 153, 2, 1);
    if let T::M(kv) = &mut st
        && let Some((_, T::L(fs))) = kv.iter_mut().find(|(k, _)| k == "frames")
        && let Some(T::M(f0)) = fs.first_mut()
    {
        f0.retain(|(k, _)| k != "vars");
        f0.push((
            "vars".into(),
            T::L(vec![m(vec![
                ("name", b("|>1")),
                ("value", b("[3, 6, 9]")),
                ("rebound", T::I(0)),
                (
                    "pipe",
                    m(vec![
                        ("stage", T::I(1)),
                        ("stages", T::I(4)),
                        ("line", T::I(152)),
                        ("head", T::I(151)),
                        ("label", b("Enum.map")),
                    ]),
                ),
            ])]),
        ));
    }
    st
}

/// DBG-06: a breakpoint on a line only a macro's code holds.
fn bp_generated() -> T {
    let mut b0 = bp("Elixir.ShopWeb.ProductController", 2, Some(2), "verified");
    if let T::M(kv) = &mut b0 {
        kv.push((
            "generated".into(),
            m(vec![
                ("macro", a("Elixir.Phoenix.Controller.Pipeline")),
                ("line", T::I(2)),
            ]),
        ));
    }
    b0
}

fn valid_payloads() -> Vec<Vec<u8>> {
    vec![
        enc(&stopped(42, "Elixir.ShopWeb.ProductController", 7, 6, 4)),
        enc(&bp("Elixir.Shop.Catalog", 33, Some(33), "verified")),
        enc(&debug_info(vec![stopped(9, "Elixir.A", 3, 0, 0)])),
        enc(&m(vec![
            ("pid", T::P(3)),
            ("reason", T::Tu(vec![a("shutdown"), T::I(1)])),
        ])),
        enc(&m(vec![
            ("module", a("Elixir.A")),
            ("op", a("instrument")),
            ("pids", T::L(vec![T::P(1), T::P(2)])),
        ])),
        // DBG-05: an EVALUATE answer, a VALUE answer, a LOG event.
        enc(&m(vec![(
            "results",
            T::L(vec![
                m(vec![
                    ("id", T::I(1)),
                    ("ok", a("true")),
                    ("expr", b("Map.keys(conn.params)")),
                    ("preview", b("[\"page\"]")),
                    ("value", T::L(vec![b("page"), b("sort")])),
                    ("masked", T::I(0)),
                    ("truncated", a("false")),
                    ("remaining", T::I(0)),
                ]),
                m(vec![
                    ("ok", a("false")),
                    ("kind", a("compile")),
                    ("message", b("undefined variable \"y\"")),
                ]),
            ]),
        )])),
        enc(&m(vec![
            ("value", T::Tu(vec![a("$iridis"), a("masked"), a("binary")])),
            ("masked", T::I(1)),
        ])),
        enc(&m(vec![
            ("module", a("Elixir.A")),
            ("line", T::I(3)),
            ("pid", T::P(5)),
            ("text", b("hello")),
        ])),
        enc(&m(vec![
            ("pid", T::P(7)),
            ("total", T::I(2)),
            (
                "messages",
                T::L(vec![m(vec![
                    ("index", T::I(0)),
                    ("kind", a("call")),
                    ("from", T::P(9)),
                    ("preview", b("{:add, 1}")),
                ])]),
            ),
            ("links", T::L(vec![T::P(1)])),
            ("monitor_names", T::L(vec![b("Elixir.A")])),
            ("status", a("waiting")),
        ])),
        enc(&m(vec![(
            "servers",
            T::L(vec![m(vec![
                ("pid", T::P(7)),
                ("paused_ms", T::I(10)),
                (
                    "callers",
                    T::L(vec![m(vec![
                        ("pid", T::P(9)),
                        ("timeout_ms", T::I(5000)),
                        ("request", b("{:add, 1}")),
                        ("remaining_ms", T::I(-3)),
                    ])]),
                ),
            ])]),
        )])),
        enc(&m(vec![
            ("pid", T::P(7)),
            (
                "stack",
                T::L(vec![m(vec![
                    ("mfa", mfa("Elixir.A", "f", 1)),
                    ("line", T::I(3)),
                ])]),
            ),
            (
                "history",
                T::L(vec![m(vec![
                    ("seq", T::I(1)),
                    ("kind", a("call")),
                    ("mfa", mfa("Elixir.A", "f", 1)),
                    ("preview", b("(1)")),
                ])]),
            ),
            ("reason", b("boom")),
        ])),
        enc(&stopped_with_stage()),
        enc(&bp_generated()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 3000, ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_bytes_never_panic(bytes in vec(any::<u8>(), 0..1024)) {
        all(&bytes, &Limits::default());
        all(&bytes, &small());
    }

    #[test]
    fn etf_shaped_garbage_never_panics(tail in vec(any::<u8>(), 0..512)) {
        // A version byte and a map tag, then anything: deeper into the parser.
        let mut b = vec![131u8, 116, 0, 0, 0, 3];
        b.extend_from_slice(&tail);
        all(&b, &Limits::default());
    }

    #[test]
    fn mutated_valid_payloads_fail_cleanly(
        which in 0usize..13,
        flips in vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
        cut in any::<prop::sample::Index>(),
        truncate in any::<bool>(),
    ) {
        let mut p = valid_payloads()[which].clone();
        for (i, v) in &flips {
            let i = i.index(p.len());
            p[i] = *v;
        }
        if truncate {
            p.truncate(cut.index(p.len() + 1));
        }
        all(&p, &Limits::default());
        all(&p, &small());
    }

    #[test]
    fn valid_payloads_beyond_the_bounds_are_cut_and_marked(
        nframes in 0usize..40,
        nvars in 0usize..40,
        text in 0usize..600,
    ) {
        let lim = small();
        let mut st = stopped(1, "Elixir.ShopWeb.ProductController", 7, nframes, nvars);
        if let T::M(kv) = &mut st {
            kv.retain(|(k, _)| k != "registered_name");
            kv.push(("registered_name".into(), a(&"n".repeat(text.min(255)))));
        }
        // Long previews.
        let long = "x".repeat(text);
        if let T::M(kv) = &mut st
            && let Some((_, T::L(frames))) = kv.iter_mut().find(|(k, _)| k == "frames")
            && let Some(T::M(f0)) = frames.first_mut()
            && let Some((_, T::L(vars))) = f0.iter_mut().find(|(k, _)| k == "vars")
        {
            for v in vars.iter_mut() {
                if let T::M(vkv) = v {
                    vkv.retain(|(k, _)| k != "value");
                    vkv.push(("value".into(), b(&long)));
                }
            }
        }
        let p = enc(&st);
        match decode::stopped(&p, &lim) {
            Ok(s) => {
                prop_assert!(check_stop(&s, &lim));
                // Variables exist only in frame 0; previews only when there are variables.
                let vars_over = nframes > 0
                    && (nvars > lim.max_vars || (nvars > 0 && text > lim.max_text));
                let over = nframes > lim.max_frames || vars_over || text.min(255) > lim.max_text;
                prop_assert!(!over || s.truncated, "cut but not marked");
                prop_assert_eq!(
                    s.frames.frames.len() as u64 + s.frames.omitted,
                    nframes as u64,
                    "every frame is kept or counted"
                );
            }
            Err(DecodeError::TooLarge { .. }) => prop_assert!(p.len() > lim.max_payload),
            Err(e) => prop_assert!(false, "valid payload refused: {e}"),
        }
    }
}

#[test]
fn oversized_payloads_are_refused_without_parsing() {
    let lim = Limits::default();
    // Valid ETF, one byte over the limit.
    let mut big = vec![131u8, 109];
    let n = lim.max_payload - 6 + 1;
    big.extend_from_slice(&(n as u32).to_be_bytes());
    big.resize(6 + n, b'a');
    assert_eq!(big.len(), lim.max_payload + 1);
    let t0 = std::time::Instant::now();
    assert_eq!(
        decode::stopped(&big, &lim).unwrap_err(),
        DecodeError::TooLarge {
            len: lim.max_payload + 1,
            max: lim.max_payload
        }
    );
    assert!(t0.elapsed() < std::time::Duration::from_millis(5));
    assert_eq!(all(&big, &lim), 0);
}

#[test]
fn deep_nesting_and_impossible_lengths_fail_cleanly() {
    let lim = Limits::default();
    // 10,000 nested one-element lists.
    let mut deep = vec![131u8];
    for _ in 0..10_000 {
        deep.extend_from_slice(&[108, 0, 0, 0, 1]);
    }
    deep.extend(std::iter::repeat_n(106, 10_001));
    assert!(matches!(
        decode::stopped(&deep, &lim),
        Err(DecodeError::Etf(_))
    ));
    // A map claiming 2^32-1 pairs, a binary claiming 4 GiB, a list claiming 4 G elements.
    for p in [
        vec![131u8, 116, 255, 255, 255, 255],
        vec![131u8, 109, 255, 255, 255, 255, 1, 2],
        vec![131u8, 108, 255, 255, 255, 255, 106],
    ] {
        assert!(matches!(
            decode::stopped(&p, &lim),
            Err(DecodeError::Etf(_))
        ));
        assert_eq!(all(&p, &lim), 0);
    }
}

#[test]
fn wrong_shapes_are_typed_errors() {
    let lim = Limits::default();
    let no_pid = enc(&m(vec![("mfa", mfa("Elixir.A", "f", 0))]));
    assert_eq!(
        decode::stopped(&no_pid, &lim).unwrap_err(),
        DecodeError::Shape("pid")
    );
    let not_map = enc(&T::L(vec![]));
    assert!(matches!(
        decode::info(&not_map, &lim),
        Err(DecodeError::Shape(_))
    ));
    let bad_frames = enc(&m(vec![
        ("pid", T::P(1)),
        ("mfa", mfa("Elixir.A", "f", 0)),
        ("frames", a("nope")),
    ]));
    assert!(matches!(
        decode::stopped(&bad_frames, &lim),
        Err(DecodeError::Shape(_))
    ));
}

#[test]
fn unknown_keys_are_ignored() {
    let lim = Limits::default();
    let mut st = stopped(1, "Elixir.A", 3, 2, 2);
    if let T::M(kv) = &mut st {
        kv.push(("from_the_future".into(), T::L(vec![a("x"), T::I(1)])));
    }
    let s = decode::stopped(&enc(&st), &lim).unwrap();
    assert_eq!(s.frames.frames.len(), 2);
    assert!(!s.truncated);
}

#[test]
fn stage_values_and_generated_breakpoints_decode() {
    let lim = Limits::default();
    let p = valid_payloads();
    let s = decode::stopped(&p[11], &lim).unwrap();
    let top = &s.frames.frames[0];
    let v = &s.frames.vars_of(top)[0];
    let st = v.stage.unwrap();
    assert_eq!(s.text.get(v.name), "|>1");
    assert_eq!(
        (st.index, st.count, st.line, st.head),
        (1, 4, Some(152), Some(151))
    );
    assert_eq!(s.text.get(st.label), "Enum.map");
    let b = decode::breakpoint(&p[12], &lim).unwrap();
    let g = b.bp.generated.unwrap();
    assert_eq!(
        b.text.get(g.macro_module),
        "Elixir.Phoenix.Controller.Pipeline"
    );
    assert_eq!(g.line, Some(2));
}

#[test]
fn beam_payloads_decode_and_beyond_the_bounds_are_cut() {
    let lim = small();
    let p = valid_payloads();
    let d = ide_debug::decode::beam::mailbox(&p[8], &lim).unwrap();
    assert_eq!(d.messages.len(), 1);
    assert!(ide_debug::decode::beam::callers(&p[9], &lim).is_ok());
    let c = ide_debug::decode::beam::crashed(&p[10], &lim).unwrap();
    assert_eq!((c.stack.len(), c.history.len()), (1, 1));
    // 100 messages against a list limit of 16.
    let many: Vec<T> = (0..100)
        .map(|i| {
            m(vec![
                ("index", T::I(i)),
                ("kind", a("info")),
                ("preview", b(&"x".repeat(100))),
            ])
        })
        .collect();
    let big = enc(&m(vec![("pid", T::P(1)), ("messages", T::L(many))]));
    let d = ide_debug::decode::beam::mailbox(&big, &lim).unwrap();
    assert_eq!(d.messages.len(), lim.max_list);
    assert!(d.truncated);
    assert!(d.text.len() <= lim.max_total_text);
}
