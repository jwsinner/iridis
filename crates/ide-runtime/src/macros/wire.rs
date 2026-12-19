//! Request encoding and answer decoding for the scratch methods (ETF maps; ADR 0500).

use std::path::Path;

use super::map::{self, LineIndex, RawMarker};
use super::{
    CallInfo, Caller, ErrorPhase, ExpandMode, ExpandRequest, Expansion, Frame, MacroError, Mark,
    MarkKind, Outcome, Timings, UnquoteSite,
};
use crate::helper::term::{DecodeError, EtfWriter, NodeId, Term, TermTree};

/// `MACRO_PREPARE`: the expander's source and hash.
pub(crate) fn encode_prepare(source: &str, hash: u64) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(2);
    w.atom("source").binary(source.as_bytes());
    w.atom("hash").int(hash as i64);
    w.finish()
}

/// Where a source's text comes from on the VM side.
pub(crate) enum TextRef<'a> {
    /// Read the file at the path.
    Disk,
    /// Inline.
    Inline(&'a str),
    /// A copy in this file (long unsaved buffers).
    File(&'a Path),
}

fn path_bytes(p: &Path) -> &[u8] {
    // The VM reads paths as UTF-8 binaries (Elixir's `File` API); a non-UTF-8 path is sent
    // lossily and the VM reports it cannot read it.
    p.as_os_str().as_encoded_bytes()
}

fn write_source(w: &mut EtfWriter, path: &Path, text: &TextRef<'_>) {
    match text {
        TextRef::Disk => {
            w.map(1);
            w.atom("path").binary(path_bytes(path));
        }
        TextRef::Inline(t) => {
            w.map(2);
            w.atom("path").binary(path_bytes(path));
            w.atom("text").binary(t.as_bytes());
        }
        TextRef::File(f) => {
            w.map(2);
            w.atom("path").binary(path_bytes(path));
            w.atom("text_file").binary(path_bytes(f));
        }
    }
}

/// `MACRO_EXPAND`'s parameters. `caller_text` / `macro_text` say where each text is read.
pub(crate) fn encode_expand(
    req: &ExpandRequest,
    caller_text: &TextRef<'_>,
    macro_text: &TextRef<'_>,
) -> Vec<u8> {
    let mut w = EtfWriter::new();
    let mut pairs = 2; // timeout, kernel
    match &req.caller {
        Caller::At { .. } => pairs += 3,
        Caller::Typed { .. } => pairs += 2,
    }
    if req.macro_module.is_some() {
        pairs += 1;
    }
    if req.target.is_some() {
        pairs += 1;
    }
    if req.mode != ExpandMode::Auto {
        pairs += 1;
    }
    w.map(pairs);
    w.atom("timeout")
        .int(req.timeout.as_millis().min(60_000) as i64);
    w.atom("kernel").bool(req.kernel);
    match &req.caller {
        Caller::At {
            source,
            line,
            column,
        } => {
            w.atom("caller");
            write_source(&mut w, &source.path, caller_text);
            w.atom("line").int(*line as i64);
            w.atom("column").int(*column as i64);
        }
        Caller::Typed { call, module } => {
            w.atom("typed").binary(call.as_bytes());
            w.atom("macro_name").binary(module.as_bytes());
        }
    }
    if let Some(m) = &req.macro_module {
        w.atom("macro");
        write_source(&mut w, &m.path, macro_text);
    }
    if let Some(t) = &req.target {
        w.atom("target").binary(t.as_bytes());
    }
    match req.mode {
        ExpandMode::Auto => {}
        ExpandMode::Steps(n) => {
            w.atom("steps").int(n.max(1) as i64);
        }
        ExpandMode::Full => {
            w.atom("full").bool(true);
        }
    }
    w.finish()
}

// ---------------------------------------------------------------------------------------
// Decoding

const SHAPE: fn(&'static str) -> DecodeError = DecodeError::Shape;

fn get(t: &TermTree, map: NodeId, key: &'static str) -> Option<NodeId> {
    t.map_get(map, key)
}

fn text(t: &TermTree, n: Option<NodeId>) -> String {
    let Some(n) = n else {
        return String::new();
    };
    match t.get(n) {
        Term::Binary { bytes, .. } => String::from_utf8_lossy(bytes).into_owned(),
        Term::Atom(a) => {
            let s = t.atom(a);
            if s == "nil" {
                String::new()
            } else {
                s.to_owned()
            }
        }
        _ => String::new(),
    }
}

fn opt_text(t: &TermTree, n: NodeId) -> Option<String> {
    match t.get(n) {
        Term::Binary { bytes, .. } => Some(String::from_utf8_lossy(bytes).into_owned()),
        Term::Atom(a) if t.atom(a) != "nil" => Some(t.atom(a).to_owned()),
        _ => None,
    }
}

fn int(t: &TermTree, n: Option<NodeId>) -> i64 {
    n.and_then(|n| t.as_int(n)).unwrap_or(0)
}

fn u32_of(t: &TermTree, n: Option<NodeId>) -> u32 {
    int(t, n).clamp(0, u32::MAX as i64) as u32
}

fn u64_of(t: &TermTree, n: Option<NodeId>) -> u64 {
    int(t, n).max(0) as u64
}

fn error_of(t: &TermTree, e: NodeId) -> MacroError {
    let phase = get(t, e, "phase")
        .and_then(|n| t.as_atom(n))
        .map_or(ErrorPhase::Other, ErrorPhase::from_atom);
    let stack = get(t, e, "stack")
        .map(|s| {
            t.list(s)
                .iter()
                .filter_map(|&f| {
                    let el = t.tuple(f);
                    if el.len() != 5 {
                        return None;
                    }
                    let mut function = text(t, Some(el[0]));
                    function.push('.');
                    function.push_str(&text(t, Some(el[1])));
                    function.push('/');
                    let _ = std::fmt::Write::write_fmt(
                        &mut function,
                        format_args!("{}", int(t, Some(el[2]))),
                    );
                    Some(Frame {
                        function,
                        file: text(t, Some(el[3])),
                        line: u32_of(t, Some(el[4])),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    MacroError {
        phase,
        message: text(t, get(t, e, "message")),
        file: text(t, get(t, e, "file")),
        line: u32_of(t, get(t, e, "line")),
        column: u32_of(t, get(t, e, "column")),
        call_line: u32_of(t, get(t, e, "call_line")),
        call_column: u32_of(t, get(t, e, "call_column")),
        stack,
    }
}

fn kind_of(t: &TermTree, k: NodeId) -> Option<MarkKind> {
    let el = t.tuple(k);
    let tag = t.as_atom(*el.first()?)?;
    Some(match (tag, el.len()) {
        ("unquote", 2) => MarkKind::Unquote(u32_of(t, Some(el[1]))),
        ("var", 4) => MarkKind::Var {
            name: text(t, Some(el[1])),
            context: opt_text(t, el[2]),
            counter: int(t, Some(el[3])),
        },
        ("var_bang", 2) => MarkKind::VarBang {
            name: text(t, Some(el[1])),
        },
        ("alias", 3) => MarkKind::Alias {
            written: text(t, Some(el[1])),
            resolved: text(t, Some(el[2])),
        },
        _ => return None,
    })
}

/// Decodes a `MACRO_EXPAND` answer. `macro_text` is the macro module's text as sent (to
/// turn its unquote positions into byte ranges); the output marks are aligned here (ADR
/// 0503), so the result is ready to draw.
pub fn decode_expansion(t: &TermTree, macro_text: Option<&str>) -> Result<Outcome, DecodeError> {
    let root = t.root();
    let status = get(t, root, "status")
        .and_then(|n| t.as_atom(n))
        .ok_or(SHAPE("status"))?;
    if status != "ok" {
        let e = get(t, root, "error").ok_or(SHAPE("error"))?;
        return Ok(Outcome::Failed(error_of(t, e)));
    }
    let clean = text(t, get(t, root, "text"));
    let marked = text(t, get(t, root, "marked"));
    let raw: Vec<RawMarker> = get(t, root, "markers")
        .map(|l| {
            t.list(l)
                .iter()
                .filter_map(|&m| {
                    let el = t.tuple(m);
                    if el.len() != 6 {
                        return None;
                    }
                    Some(RawMarker {
                        id: u32_of(t, Some(el[0])),
                        head: t.as_atom(el[1]) == Some("head"),
                        line: u32_of(t, Some(el[2])),
                        column: u32_of(t, Some(el[3])),
                        close_line: u32_of(t, Some(el[4])),
                        close_column: u32_of(t, Some(el[5])),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // Annotations: (id, kind), ids dense from 0.
    let mut kinds: Vec<Option<MarkKind>> = Vec::new();
    if let Some(l) = get(t, root, "annotations") {
        for &a in t.list(l) {
            let el = t.tuple(a);
            if el.len() != 2 {
                continue;
            }
            let id = u32_of(t, Some(el[0])) as usize;
            if id >= 1 << 20 {
                continue;
            }
            if kinds.len() <= id {
                kinds.resize(id + 1, None);
            }
            kinds[id] = kind_of(t, el[1]);
        }
    }
    let mut marks: Vec<Mark> = if marked.is_empty() {
        Vec::new()
    } else {
        map::align(&marked, &clean, &raw)
            .into_iter()
            .filter_map(|(id, range)| {
                let kind = kinds.get(id as usize)?.clone()?;
                Some(Mark { range, kind })
            })
            .collect()
    };
    marks.sort_by_key(|m| (m.range.start, std::cmp::Reverse(m.range.end)));
    let index = macro_text.map(LineIndex::new);
    let unquotes = get(t, root, "unquotes")
        .map(|l| {
            t.list(l)
                .iter()
                .filter_map(|&u| {
                    let el = t.tuple(u);
                    if el.len() != 5 {
                        return None;
                    }
                    let id = u32_of(t, Some(el[0]));
                    let (l, c) = (u32_of(t, Some(el[1])), u32_of(t, Some(el[2])));
                    let (el_, ec) = (u32_of(t, Some(el[3])), u32_of(t, Some(el[4])));
                    let range = match &index {
                        Some(ix) => match (ix.offset(l, c), ix.offset(el_, ec)) {
                            (Some(a), Some(b)) if a <= b => a..b,
                            _ => 0..0,
                        },
                        None => 0..0,
                    };
                    Some(UnquoteSite { id, range, line: l })
                })
                .collect()
        })
        .unwrap_or_default();
    let call = get(t, root, "call")
        .map(|c| CallInfo {
            line: u32_of(t, get(t, c, "line")),
            column: u32_of(t, get(t, c, "column")),
            end_line: u32_of(t, get(t, c, "end_line")),
            end_column: u32_of(t, get(t, c, "end_column")),
            module: text(t, get(t, c, "module")),
            name: text(t, get(t, c, "name")),
            source: text(t, get(t, c, "source")),
        })
        .unwrap_or_default();
    let errors = get(t, root, "errors")
        .map(|l| t.list(l).iter().map(|&e| error_of(t, e)).collect())
        .unwrap_or_default();
    let timings = get(t, root, "timings")
        .map(|m| Timings {
            macro_us: u64_of(t, get(t, m, "macro_us")),
            caller_us: u64_of(t, get(t, m, "caller_us")),
            expand_us: u64_of(t, get(t, m, "expand_us")),
            format_us: u64_of(t, get(t, m, "format_us")),
            total_us: u64_of(t, get(t, m, "total_us")),
        })
        .unwrap_or_default();
    Ok(Outcome::Expanded(Expansion {
        text: clean,
        call,
        levels: u32_of(t, get(t, root, "levels")),
        more: get(t, root, "more").and_then(|n| t.as_atom(n)) == Some("true"),
        errors,
        marks,
        unquotes,
        timings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::macros::Source;

    #[test]
    fn expand_request_round_trips_as_a_map() {
        let req = ExpandRequest {
            caller: Caller::At {
                source: Source {
                    path: PathBuf::from("/p/lib/a.ex"),
                    text: None,
                },
                line: 3,
                column: 5,
            },
            macro_module: Some(Source {
                path: PathBuf::from("/p/lib/m.ex"),
                text: None,
            }),
            target: Some("M".into()),
            mode: ExpandMode::Steps(2),
            kernel: false,
            timeout: Duration::from_secs(5),
        };
        let bytes = encode_expand(&req, &TextRef::Inline("x"), &TextRef::Disk);
        let t = TermTree::decode(&bytes).unwrap();
        let r = t.root();
        assert_eq!(t.as_int(t.map_get(r, "line").unwrap()), Some(3));
        assert_eq!(t.as_int(t.map_get(r, "steps").unwrap()), Some(2));
        assert_eq!(t.as_int(t.map_get(r, "timeout").unwrap()), Some(5000));
        let caller = t.map_get(r, "caller").unwrap();
        assert_eq!(
            t.as_binary(t.map_get(caller, "text").unwrap()),
            Some(&b"x"[..])
        );
        let m = t.map_get(r, "macro").unwrap();
        assert!(t.map_get(m, "text").is_none());
        assert_eq!(
            t.as_binary(t.map_get(m, "path").unwrap()),
            Some(&b"/p/lib/m.ex"[..])
        );
        assert!(t.map_get(r, "full").is_none());
    }

    /// An answer shaped like the expander's, built with the writer.
    fn answer() -> Vec<u8> {
        let clean = "def max_rate_bps() do\n  500\nend";
        let marked = "def __ih__(0, max_rate_bps()) do\n  __ir__(1, __ir__(2, 500))\nend";
        let mut w = EtfWriter::new();
        w.map(11);
        w.atom("status").atom("ok");
        w.atom("text").binary(clean.as_bytes());
        w.atom("marked").binary(marked.as_bytes());
        w.atom("markers").list(3);
        for (id, kind, l, c, cl, cc) in [
            (0, "head", 1, 5, 1, 29),
            (1, "node", 2, 3, 2, 27),
            (2, "node", 2, 13, 2, 26),
        ] {
            w.tuple(6).int(id).atom(kind).int(l).int(c).int(cl).int(cc);
        }
        w.nil();
        w.atom("annotations").list(2);
        w.tuple(2).int(0).tuple(2).atom("unquote").int(0);
        w.tuple(2)
            .int(1)
            .tuple(4)
            .atom("var")
            .binary(b"x")
            .atom("nil")
            .int(0);
        w.nil();
        w.atom("unquotes").list(1);
        w.tuple(5).int(0).int(2).int(7).int(2).int(20);
        w.nil();
        w.atom("call").map(2);
        w.atom("name").binary(b"defconst");
        w.atom("line").int(11);
        w.atom("levels").int(1);
        w.atom("more").atom("false");
        w.atom("errors").list(0);
        w.atom("timings").map(1);
        w.atom("total_us").int(1234);
        w.finish()
    }

    #[test]
    fn decodes_marks_and_unquote_sites() {
        let t = TermTree::decode(&answer()).unwrap();
        let macro_text = "x\n  def unquote(name)(), do: 1\n";
        let Outcome::Expanded(e) = decode_expansion(&t, Some(macro_text)).unwrap() else {
            panic!("expected an expansion");
        };
        assert_eq!(e.call.name, "defconst");
        assert_eq!(e.call.line, 11);
        assert_eq!(e.levels, 1);
        assert!(!e.more);
        assert_eq!(e.timings.total_us, 1234);
        // Marker 2 has no annotation: dropped. Marker 1 is a caller variable around "500".
        assert_eq!(e.marks.len(), 2);
        let head = &e.marks[0];
        assert_eq!(head.kind, MarkKind::Unquote(0));
        assert_eq!(
            &e.text[head.range.start as usize..head.range.end as usize],
            "max_rate_bps"
        );
        let site = e.site(0).unwrap();
        assert_eq!(
            &macro_text[site.range.start as usize..site.range.end as usize],
            "unquote(name)"
        );
        // Both directions of the hover.
        assert_eq!(
            e.unquote_at_output(head.range.start + 2).unwrap().kind,
            MarkKind::Unquote(0)
        );
        assert_eq!(e.unquote_at_source(site.range.start + 3).unwrap().id, 0);
        assert_eq!(
            e.outputs_of(0).collect::<Vec<_>>(),
            vec![head.range.clone()]
        );
        assert!(e.unquote_at_output(e.marks[1].range.start).is_none());
    }

    #[test]
    fn decodes_an_error() {
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("status").atom("error");
        w.atom("error").map(6);
        w.atom("phase").atom("expand");
        w.atom("message").binary(b"boom");
        w.atom("file").binary(b"/p/lib/m.ex");
        w.atom("line").int(12);
        w.atom("column").int(0);
        w.atom("stack").list(1);
        w.tuple(5)
            .binary(b"M")
            .binary(b"build")
            .int(1)
            .binary(b"lib/m.ex")
            .int(12);
        w.nil();
        let t = TermTree::decode(&w.finish()).unwrap();
        let Outcome::Failed(e) = decode_expansion(&t, None).unwrap() else {
            panic!("expected an error");
        };
        assert_eq!(e.phase, ErrorPhase::Expand);
        assert_eq!(e.message, "boom");
        assert_eq!(e.line, 12);
        assert_eq!(e.stack[0].function, "M.build/1");
    }
}
