//! O-01 acceptance on real output (ADR 0802): the corpora under `tests/corpus/` were
//! captured from copies of `fixtures/phoenix` on Elixir 1.19.7 / OTP 28 and Elixir 1.20.5 /
//! OTP 29 (`tests/corpus/capture.sh`). Each yields the expected entries; the entries'
//! lines are the input exactly; no seeded canary reaches a headline, a row, a tree or a
//! copy.

#![allow(missing_docs)]

use ide_output::display::{self, copy_text, headline, row_text};
use ide_output::entry::{Entry, Kind};
use ide_output::frames::{Classifier, Side};
use ide_output::rows::{Expansion, Field, RowKind};
use ide_output::{Filter, Output, Rows};
use ide_runtime::helper::inspect::TermView;

const VERSIONS: &[&str] = &["elixir-1.19.7", "elixir-1.20.5"];
const CANARY: &str = "O01CANARY";

fn read(version: &str, case: &str) -> Vec<String> {
    let p = format!(
        "{}/tests/corpus/{version}/{case}.log",
        env!("CARGO_MANIFEST_DIR")
    );
    let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    ide_output::clean::lines(&bytes)
}

fn recognise(lines: &[String]) -> Output {
    let mut o = Output::new(Classifier::with_apps(&["shop"]));
    for l in lines {
        o.push_line(l);
    }
    o.finish();
    o
}

/// Entries partition the lines: the raw text is the input, line for line.
fn assert_partition(o: &Output, lines: &[String]) {
    let mut next = o.first_line();
    let mut text = Vec::new();
    for e in o.entries() {
        assert_eq!(e.lines.start, next, "gap or overlap before {:?}", e.id);
        next = e.lines.end;
        for l in e.lines.clone() {
            text.push(o.line(l).to_owned());
        }
    }
    assert_eq!(next, o.end_line());
    assert_eq!(text, lines, "raw text differs from the input");
}

fn top(o: &Output) -> Vec<&Entry> {
    o.entries()
        .filter(|e| e.parent.is_none() && !e.hidden && e.kind != Kind::Blank)
        .collect()
}

/// Everything open: every entry, fold, query list and term tree; returns every text the
/// view would draw or copy.
fn everything_shown(o: &Output) -> Vec<String> {
    let mut exp = Expansion::default();
    for e in o.entries() {
        exp.open(e);
        exp.toggle_fold(e.id, u32::MAX);
    }
    let f = Filter::default();
    let explains = |e: &Entry| display::explanation(e).is_some();
    let mut views: Vec<(
        (ide_output::EntryId, Field),
        TermView<ide_runtime::helper::TermPart>,
    )> = Vec::new();
    for _ in 0..3 {
        let mut rows = Rows::default();
        rows.update(o, &exp, &f, &explains);
        for r in rows.rows() {
            match r.kind {
                RowKind::Folded { from, .. } if !exp.fold_open(r.entry, from) => {
                    exp.toggle_fold(r.entry, from)
                }
                RowKind::Term(field) if !exp.term_open(r.entry, field) => {
                    let e = o.get(r.entry).unwrap();
                    if let Some((_, text)) = display::term_text(o, e, field)
                        && let Some(v) = ide_output::term::parse(&text)
                        && let Some(part) = v.to_part()
                    {
                        let mut tv = TermView::new(part);
                        tv.expand_all();
                        exp.set_term_rows(r.entry, field, Some(tv.rows().len() as u32 - 1));
                        views.push(((r.entry, field), tv));
                    }
                }
                _ => {}
            }
        }
    }
    let mut rows = Rows::default();
    rows.update(o, &exp, &f, &explains);
    let mut out = Vec::new();
    for r in rows.rows() {
        out.push(row_text(o, r));
        if let RowKind::TermRow(field, i) = r.kind
            && let Some((_, tv)) = views.iter().find(|(k, _)| *k == (r.entry, field))
        {
            let mut s = String::new();
            tv.write_row(i as usize + 1, &mut s);
            out.push(s);
        }
    }
    for e in o.entries() {
        out.push(headline(o, e));
        out.extend(display::badges(o, e));
        out.push(copy_text(o, e));
    }
    out
}

fn assert_no_canary(o: &Output, lines: &[String], case: &str) {
    for s in everything_shown(o) {
        assert!(!s.contains(CANARY), "{case}: a canary is shown: {s}");
    }
    let _ = lines;
}

fn each(case: &str, check: impl Fn(&str, &Output)) {
    for v in VERSIONS {
        let lines = read(v, case);
        let o = recognise(&lines);
        assert_partition(&o, &lines);
        assert_no_canary(&o, &lines, case);
        check(v, &o);
    }
}

#[test]
fn request_error() {
    each("request_error", |v, o| {
        let reqs: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Request)
            .collect();
        assert!(reqs.len() >= 9, "{v}: {} requests", reqs.len());
        // Every line with a request ID is in its request.
        for e in o.entries() {
            if e.request_id.is_some() && e.kind != Kind::Request {
                assert!(
                    e.parent.is_some(),
                    "{v}: {:?} not grouped: {}",
                    e.kind,
                    e.headline
                );
            }
        }
        let failed: Vec<&Entry> = reqs
            .iter()
            .copied()
            .filter(|r| r.request.as_ref().unwrap().status == Some(500))
            .collect();
        assert_eq!(failed.len(), 2, "{v}");
        let err = o
            .get(failed[0].request.as_ref().unwrap().error.unwrap())
            .unwrap();
        assert_eq!(err.error().unwrap().module, "FunctionClauseError");
        let f = err.first_project_frame().unwrap();
        assert_eq!(f.frame.file.as_deref(), Some("lib/shop/orders.ex"));
        assert_eq!(f.frame.line, Some(4));
        assert!(err.frames.iter().any(|f| f.side == Side::Toolchain));
        assert!(
            display::explanation(err).is_some(),
            "{v}: FunctionClauseError is explained"
        );
        let err2 = o
            .get(failed[1].request.as_ref().unwrap().error.unwrap())
            .unwrap();
        assert_eq!(err2.error().unwrap().module, "RuntimeError");
        assert!(failed.iter().all(|r| r.is_error()));
        // The parameters fold into a tree.
        let post = reqs
            .iter()
            .find(|r| r.request.as_ref().unwrap().path == "/api/sessions")
            .unwrap();
        let (_, params) = display::term_text(o, post, Field::Params).unwrap();
        let v = ide_output::term::parse(&params).unwrap();
        assert_eq!(v.masked(), 1, "api_key (Phoenix filtered the password)");
    });
}

#[test]
fn genserver_crash() {
    each("genserver_crash", |v, o| {
        let cards: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Crash)
            .collect();
        assert_eq!(cards.len(), 3, "{v}");
        let reasons: Vec<&str> = cards
            .iter()
            .map(|c| c.error().unwrap().module.as_str())
            .collect();
        assert_eq!(
            reasons,
            ["RuntimeError", "MatchError", "FunctionClauseError"],
            "{v}"
        );
        for (i, c) in cards.iter().enumerate() {
            let crash = c.crash.as_ref().unwrap();
            assert_eq!(crash.process, "Shop.Cart");
            assert_eq!(crash.behaviour, "GenServer");
            assert_eq!(crash.restarts, i as u32);
            assert!(crash.last_message.is_some() && crash.state.is_some(), "{v}");
            let (_, state) = display::term_text(o, c, Field::State).unwrap();
            let t = ide_output::term::parse(&state)
                .unwrap_or_else(|| panic!("{v}: state parses: {state}"));
            assert_eq!(t.struct_name(), Some("Shop.Cart.State"));
            assert!(t.masked() >= 3, "{v}: {} masked", t.masked());
            assert!(c.first_project_frame().is_some());
        }
        // The client stack of the call crash is the card's second stack.
        assert!(cards[1].frames.iter().any(|f| f.stack == 1), "{v}");
        assert!(cards[1].crash.as_ref().unwrap().client.is_some());
    });
}

#[test]
fn supervisor_reports() {
    each("supervisor_reports", |v, o| {
        let cards: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Crash)
            .collect();
        assert_eq!(
            cards.len(),
            3,
            "{v}: {:?}",
            cards.iter().map(|c| &c.headline).collect::<Vec<_>>()
        );
        for c in &cards {
            let kinds: Vec<Kind> = c.attached.iter().map(|a| o.get(*a).unwrap().kind).collect();
            assert!(kinds.contains(&Kind::Supervisor), "{v}: {kinds:?}");
            assert!(
                kinds.contains(&Kind::Crash),
                "{v}: the SASL crash report: {kinds:?}"
            );
            assert!(
                display::badges(o, c)
                    .iter()
                    .any(|b| b.starts_with("restarted")),
                "{v}"
            );
        }
    });
}

#[test]
fn compile_cascade() {
    each("compile_cascade", |v, o| {
        let errs: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Compile)
            .collect();
        assert_eq!(errs.len(), 1, "{v}");
        let e = errs[0].error().unwrap();
        assert_eq!(e.module, "TokenMissingError");
        assert_eq!(
            e.location.as_ref().map(|l| (l.0.as_str(), l.1)),
            Some(("lib/shop/catalog.ex", 57))
        );
        let x = display::explanation(errs[0]).unwrap();
        assert_eq!(x.topic.key(), "missing_terminator");
    });
    each("compile_errors", |v, o| {
        let errs: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Compile)
            .collect();
        assert_eq!(errs.len(), 1, "{v}: one group");
        let c = errs[0].compile.as_ref().unwrap();
        assert!(c.likely_cause);
        assert_eq!(
            c.cascade.len(),
            3,
            "{v}: two more errors and the CompileError"
        );
        assert_eq!(errs[0].error().unwrap().location.as_ref().unwrap().1, 43);
        assert_eq!(
            display::explanation(errs[0]).unwrap().topic.key(),
            "undefined_variable"
        );
        // Opened, the closing CompileError shows its `**` line once: as the headline.
        let last = o.get(*c.cascade.last().unwrap()).unwrap();
        let mut exp = Expansion::default();
        exp.open(errs[0]);
        exp.open(last);
        let mut rows = Rows::default();
        rows.update(o, &exp, &Filter::default(), &|_| false);
        let texts: Vec<String> = rows
            .rows()
            .iter()
            .filter(|r| r.entry == last.id)
            .map(|r| row_text(o, r))
            .collect();
        let n = texts
            .iter()
            .filter(|t| t.contains("cannot compile module"))
            .count();
        assert_eq!(n, 1, "{v}: {texts:?}");
    });
    each("compile_warnings", |v, o| {
        let w: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Compile)
            .collect();
        assert_eq!(w.len(), 3, "{v}");
        assert!(w.iter().all(|e| e.error().unwrap().location.is_some()));
        assert!(w.iter().all(|e| !e.is_error()));
    });
}

#[test]
fn recompile_warnings() {
    each("recompile_warnings", |v, o| {
        let w: Vec<&Entry> = o
            .entries()
            .filter(|e| e.kind == Kind::Compile && e.compile.as_ref().is_some_and(|c| !c.error))
            .collect();
        assert!(w.len() >= 3, "{v}: {}", w.len());
        let shown: Vec<&&Entry> = w.iter().filter(|e| !e.hidden).collect();
        assert_eq!(shown.len(), 1, "{v}: the same warning once");
        assert_eq!(shown[0].repeat as usize, w.len());
        assert!(o.markers().len() >= 3, "{v}: a marker per recompile");
        // "Show only new": after the last recompile only.
        let mut rows = Rows::default();
        let f = Filter {
            only_new: true,
            ..Filter::default()
        };
        rows.update(o, &Expansion::default(), &f, &|_| false);
        let last = o.markers().last().unwrap().from;
        assert!(rows.rows().iter().all(|r| r.entry >= last));
        assert!(
            o.entries()
                .any(|e| e.error().is_some_and(|x| x.module == "TokenMissingError"))
        );
    });
}

#[test]
fn ecto_n_plus_one() {
    each("ecto_n1", |v, o| {
        let reqs: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Request)
            .collect();
        let n1 = reqs
            .iter()
            .find(|r| r.request.as_ref().unwrap().path == "/api/store/n1")
            .unwrap();
        let r = n1.request.as_ref().unwrap();
        assert_eq!(r.queries, 6, "{v}");
        assert_eq!(r.repeated.map(|x| x.0), Some(5));
        assert!(r.db_ms > 0.0);
        assert!(display::badges(o, n1).iter().any(|b| b == "N+1"));
        let pre = reqs
            .iter()
            .find(|r| r.request.as_ref().unwrap().path == "/api/store/preload")
            .unwrap();
        assert_eq!(pre.request.as_ref().unwrap().queries, 2);
        assert!(!display::badges(o, pre).iter().any(|b| b == "N+1"));
        let q = o
            .get(
                r.children
                    .iter()
                    .copied()
                    .find(|c| o.get(*c).unwrap().kind == Kind::Query)
                    .unwrap(),
            )
            .unwrap();
        let qi = q.query.as_ref().unwrap();
        assert!(qi.sql.is_some() && qi.caller.is_some(), "{v}");
        assert_eq!(qi.source.as_deref(), Some("products"));
    });
}

#[test]
fn test_failures() {
    each("test_failure", |v, o| {
        let t: Vec<&Entry> = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::TestFailure)
            .collect();
        assert_eq!(t.len(), 3, "{v}");
        assert_eq!(t[0].error().unwrap().module, "ExUnit.AssertionError");
        assert_eq!(t[1].error().unwrap().module, "FunctionClauseError");
        assert!(t[1].frames.iter().any(|f| f.side == Side::Project));
        let text = o.entry_text(t[2]);
        assert!(text.contains("The following output was logged:"));
        assert!(text.contains("[error] importer: row 7 rejected"));
    });
}

#[test]
fn log_flood_sample() {
    each("log_flood_sample", |v, o| {
        let errs: Vec<&Entry> = o.entries().filter(|e| e.kind == Kind::Exception).collect();
        assert_eq!(errs.len(), 2, "{v}");
        assert!(
            errs.iter().all(|e| e.parent.is_some()),
            "{v}: errors in their requests"
        );
        let reqs = top(o)
            .into_iter()
            .filter(|e| e.kind == Kind::Request)
            .count();
        assert!(reqs > 100, "{v}: {reqs}");
    });
}

/// Handler records made from the recognised Logger entries themselves (first line, line
/// count, level), pushed before the lines and after them: the entries are the same as from
/// text alone, and every one of them is marked as the handler's (ADR 0798). The gated
/// `log_elixir` test does the same with a real handler's records.
#[test]
fn handler_records_give_the_same_entries() {
    use ide_output::handler::Record;
    use ide_output::{Level, Source};
    let shape = |o: &Output| -> Vec<(Kind, u64, u64)> {
        top(o)
            .iter()
            .map(|e| (e.kind, e.lines.start, e.lines.end))
            .collect()
    };
    for case in [
        "request_error",
        "genserver_crash",
        "supervisor_reports",
        "ecto_n1",
        "log_flood_sample",
    ] {
        each(case, |v, text| {
            let lines = read(v, case);
            let records: Vec<Record> = text
                .entries()
                .filter(|e| e.level.is_some())
                .map(|e| {
                    Record::new(
                        text.line(e.lines.start),
                        e.line_count() as u32,
                        e.level.unwrap_or(Level::Info),
                    )
                })
                .collect();
            assert!(!records.is_empty(), "{v}/{case}: no Logger entries");
            let mut first = Output::new(Classifier::with_apps(&["shop"]));
            for r in records.iter().cloned() {
                first.push_record(r);
            }
            for l in &lines {
                first.push_line(l);
            }
            first.finish();
            let mut late = Output::new(Classifier::with_apps(&["shop"]));
            for l in &lines {
                late.push_line(l);
            }
            for r in records.iter().cloned() {
                late.push_record(r);
            }
            late.finish();
            for (how, o) in [("first", &first), ("late", &late)] {
                assert_eq!(shape(text), shape(o), "{v}/{case}: records {how}");
                assert_partition(o, &lines);
                let s = o.stats();
                assert_eq!(s.records_mismatched, 0, "{v}/{case} {how}: {s:?}");
                let handled = o
                    .entries()
                    .filter(|e| e.level.is_some() && e.source == Source::Handler)
                    .count();
                assert_eq!(handled, records.len(), "{v}/{case} {how}: {s:?}");
            }
        });
    }
}

/// A crash whose reason and first frame carry the arguments (FunctionClauseError) or the
/// value (MatchError): headlines, rows, copies and the explanation mask them (ADR 1000).
#[test]
fn crash_reasons_and_arguments_are_masked() {
    let lines: Vec<String> = [
        "05:41:45.287 [error] GenServer Shop.Auth terminating",
        "** (FunctionClauseError) no function clause matching in Shop.Auth.check/1",
        "    (shop 0.1.0) lib/shop/auth.ex:5: Shop.Auth.check(%{user: \"a\", password: \"O01CANARY-fce\"})",
        "    (shop 0.1.0) lib/shop/auth.ex:12: Shop.Auth.handle_call/3",
        "    (stdlib 8.1.3) gen_server.erl:2381: :gen_server.try_handle_call/4",
        "Last message (from #PID<0.200.0>): {:check, %{user: \"a\", password: \"O01CANARY-msg\"}}",
        "State: %{secret: \"O01CANARY-st\"}",
        "Client #PID<0.200.0> is alive",
        "05:41:46.287 [error] GenServer Shop.Auth terminating",
        "** (MatchError) no match of right hand side value: %{token: \"O01CANARY-match\"}",
        "    (shop 0.1.0) lib/shop/auth.ex:7: Shop.Auth.go/1",
        "    (stdlib 8.1.3) gen_server.erl:2381: :gen_server.try_handle_call/4",
        "Last message: :go",
        "State: %{}",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let o = recognise(&lines);
    assert_partition(&o, &lines);
    assert_no_canary(&o, &lines, "masked crash");
    let mut explained = 0;
    for e in o.entries() {
        if let Some(x) = display::explanation(e) {
            explained += 1;
            assert!(!x.title.contains(CANARY), "{}", x.title);
            assert!(!x.body.contains(CANARY), "{}", x.body);
        }
    }
    assert!(explained >= 1, "the MatchError is explained");
}
