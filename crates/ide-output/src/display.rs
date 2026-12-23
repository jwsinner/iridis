//! The words the readable view shows for each row (O-01; ADR 0800), GPUI-free so tests
//! check exactly what is drawn and copied. Every text here is masked ([`crate::mask`]).

use crate::entry::{Entry, Kind};
use crate::frames::fold_label;
use crate::mask::mask_text;
use crate::model::Output;
use crate::rows::{Field, Row, RowKind};

/// Characters of a folded term shown on its line.
pub const TERM_LINE: usize = 160;

/// The head row's main text.
pub fn headline(out: &Output, e: &Entry) -> String {
    match e.kind {
        Kind::Crash => {
            let c = e.crash.as_deref();
            let name = c.map_or("", |c| c.process.as_str());
            let behaviour = c.map_or("Process", |c| c.behaviour.as_str());
            let reason = e
                .error
                .as_deref()
                .map(|r| format!(" · {}", first_line_of(&r.module, &r.message)))
                .unwrap_or_default();
            mask_text(&format!("{behaviour} {name} crashed{reason}")).into_owned()
        }
        Kind::Exception => match e.error.as_deref() {
            Some(r) => mask_text(&first_line_of(&r.module, &r.message)).into_owned(),
            None => e.headline.clone(),
        },
        Kind::Request => match e.request.as_deref() {
            Some(r) => format!("{} {}", r.verb, r.path),
            None => e.headline.clone(),
        },
        Kind::Query => match e.query.as_deref() {
            Some(q) => {
                let sql = q.sql.map(|o| out.entry_line(e, o).trim()).unwrap_or("");
                mask_text(&crate::term::one_line(sql, TERM_LINE)).into_owned()
            }
            None => e.headline.clone(),
        },
        Kind::TestFailure => e.headline.clone(),
        _ => e.headline.clone(),
    }
}

fn first_line_of(module: &str, message: &str) -> String {
    let m = message.lines().next().unwrap_or("").trim();
    if module.is_empty() {
        m.to_owned()
    } else if m.is_empty() {
        module.to_owned()
    } else {
        format!("{module}: {m}")
    }
}

/// Facts on the right of a head row: status and time of a request, query counts, repeat
/// counts, restarts.
pub fn badges(out: &Output, e: &Entry) -> Vec<String> {
    let mut b = Vec::new();
    if let Some(r) = e.request.as_deref() {
        if let Some(s) = r.status {
            b.push(s.to_string());
        }
        if let Some(d) = &r.duration {
            b.push(d.clone());
        }
        if r.queries > 0 {
            b.push(format!(
                "{} quer{} · {:.1} ms DB",
                r.queries,
                if r.queries == 1 { "y" } else { "ies" },
                r.db_ms
            ));
        }
        if r.repeated
            .is_some_and(|(n, _)| n >= crate::model::N_PLUS_ONE)
        {
            b.push("N+1".into());
        }
    }
    if let Some(q) = e.query.as_deref() {
        if let Some(s) = &q.source {
            b.push(s.clone());
        }
        b.push(format!("{:.1} ms", q.db_ms));
    }
    if let Some(c) = e.crash.as_deref() {
        let restarts = e
            .attached
            .iter()
            .filter_map(|a| out.get(*a))
            .filter(|a| a.supervisor.as_ref().is_some_and(|s| s.event == "started"))
            .count() as u32;
        if restarts > 0 {
            b.push(format!(
                "restarted{}",
                if restarts > 1 {
                    format!(" {restarts}×")
                } else {
                    String::new()
                }
            ));
        }
        if c.restarts > 0 {
            b.push(format!("crash {} of {}", c.restarts + 1, c.process));
        }
    }
    if e.compile.as_ref().is_some_and(|c| c.likely_cause) {
        b.push("likely cause".into());
        let n = e.compile.as_ref().map_or(0, |c| c.cascade.len());
        b.push(format!("+{n} more"));
    }
    if e.repeat > 1 {
        b.push(format!("×{}", e.repeat));
    }
    b
}

/// The text of a non-head row (the UI draws heads, term rows and links itself).
pub fn row_text(out: &Output, row: &Row) -> String {
    let Some(e) = out.get(row.entry) else {
        return String::new();
    };
    match row.kind {
        RowKind::Head => headline(out, e),
        RowKind::Marker(i) => {
            let m = &out.markers()[i];
            match m.time.or_else(|| out.get(m.from).and_then(|x| x.time)) {
                Some(t) => format!("{} · {}", m.label, Entry::time_text(t)),
                None => m.label.to_owned(),
            }
        }
        RowKind::Line(k) | RowKind::Reason(k) => {
            mask_text(out.entry_line(e, k).trim_end()).into_owned()
        }
        RowKind::Frame(i) => e
            .frames
            .get(i as usize)
            .map(|f| mask_text(out.entry_line(e, f.offset).trim()).into_owned())
            .unwrap_or_default(),
        RowKind::Folded { from, to } => {
            let fs = &e.frames[from as usize..to as usize];
            let deps = fs.iter().any(|f| f.side == crate::frames::Side::Dependency);
            let tool = fs.iter().any(|f| f.side == crate::frames::Side::Toolchain);
            fold_label(fs.len(), deps, tool)
        }
        RowKind::Term(f) => {
            let (label, text) = term_text(out, e, f).unwrap_or(("", String::new()));
            format!("{label}{}", crate::term::one_line(&text, TERM_LINE))
        }
        RowKind::TermRow(..) => String::new(),
        RowKind::Queries => match e.request.as_deref() {
            Some(r) => format!(
                "{} quer{} · {:.1} ms in the database",
                r.queries,
                if r.queries == 1 { "y" } else { "ies" },
                r.db_ms
            ),
            None => String::new(),
        },
        RowKind::NPlusOne => match e.request.as_deref().and_then(|r| r.repeated) {
            Some((n, first)) => {
                let src = out
                    .get(first)
                    .and_then(|q| q.query.as_ref())
                    .and_then(|q| q.source.clone())
                    .unwrap_or_else(|| "the same table".into());
                let at = out
                    .get(first)
                    .and_then(|q| q.query.as_ref().and_then(|qq| qq.caller.map(|c| (q, c))))
                    .map(|(q, c)| {
                        out.entry_line(q, c)
                            .trim()
                            .trim_start_matches("↳ ")
                            .to_owned()
                    })
                    .unwrap_or_default();
                let at = if at.is_empty() {
                    String::new()
                } else {
                    format!(" ({at})")
                };
                format!(
                    "Possible N+1: the same query on {src} ran {n} times in this request{at}. Preload the association, or load it in one query."
                )
            }
            None => String::new(),
        },
        RowKind::Explain => String::new(),
        RowKind::Changeset(i) => {
            let errs = crate::term::changeset_errors(&out.entry_text(e));
            errs.get(i as usize).cloned().unwrap_or_default()
        }
    }
}

/// A term field's label and raw text (`State: `, the `inspect` text after it).
pub fn term_text(out: &Output, e: &Entry, f: Field) -> Option<(&'static str, String)> {
    match f {
        Field::State | Field::LastMessage => {
            let c = e.crash.as_deref()?;
            let (off, at) = match f {
                Field::State => c.state?,
                _ => c.last_message?,
            };
            let l = out.entry_line(e, off);
            let label = if f == Field::State {
                "State: "
            } else {
                "Last message: "
            };
            Some((label, l.get(at as usize..).unwrap_or("").to_owned()))
        }
        Field::Params => {
            let p = out.get(e.request.as_ref()?.processing?)?;
            (1..p.line_count() as u32).find_map(|k| {
                let l = out.entry_line(p, k).trim_start();
                l.strip_prefix("Parameters: ")
                    .map(|t| ("Parameters: ", t.to_owned()))
            })
        }
    }
}

/// An entry as copied ("Copy" on an entry): its lines, masked.
pub fn copy_text(out: &Output, e: &Entry) -> String {
    let mut s = String::new();
    let mut ids = vec![e.id];
    if let Some(r) = e.request.as_deref() {
        ids.extend(r.children.iter().copied());
    }
    ids.extend(e.attached.iter().copied());
    if let Some(c) = e.compile.as_deref() {
        ids.extend(c.cascade.iter().copied());
    }
    for id in ids {
        if let Some(x) = out.get(id) {
            for l in x.lines.clone() {
                s.push_str(&mask_text(out.line(l)));
                s.push('\n');
            }
        }
    }
    s
}

/// N-01's explanation of an entry's error (ADR 0694), when it is one N-01 knows. Called
/// for the rows drawn (a few substring searches).
pub fn explanation(e: &Entry) -> Option<ide_mix::explain::Explanation> {
    use ide_mix::explain::{Report, explain};
    let err = e.error.as_deref()?;
    let x = if err.diagnostic {
        explain(&Report::Diagnostic {
            message: &err.message,
        })
    } else if err.module.is_empty() {
        None
    } else {
        explain(&Report::Exception {
            module: &err.module,
            message: &err.message,
            code: None,
        })
    };
    x.map(crate::mask::mask_explanation)
}
