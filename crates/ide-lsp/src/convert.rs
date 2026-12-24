//! LSP results → the crate's plain types, translating positions from the negotiated
//! encoding to UTF-8 byte columns.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lsp_types as lsp;
use serde_json::value::RawValue;

use crate::pos::{LineIndex, LspPosition, PositionEncoding, TextPos, TextRange};
use crate::types::{
    CompletionItem, CompletionList, Diagnostic, Hover, Location, LspError, Severity,
};
use crate::uri;

/// An open document: the text the server has, at `version`.
///
/// Invariant: `index` indexes `text`.
pub(crate) struct Doc {
    pub version: i32,
    pub text: String,
    pub index: LineIndex,
}

impl Doc {
    pub fn new(version: i32, text: String) -> Self {
        let index = LineIndex::new(&text);
        Self {
            version,
            text,
            index,
        }
    }
}

/// Translates server positions. Open documents use the text the server has; other files
/// are read from disk once per conversion (only when the encoding is UTF-16; UTF-8 columns
/// need no text).
pub(crate) struct Ctx<'a> {
    pub encoding: PositionEncoding,
    pub docs: &'a HashMap<PathBuf, Doc>,
    files: HashMap<PathBuf, Option<(String, LineIndex)>>,
    /// Items of a list answer that did not decode, and why: dropped one by one, so the
    /// rest of the answer still arrives (EXP-05). The session logs them.
    pub dropped: Vec<String>,
}

impl<'a> Ctx<'a> {
    pub fn new(encoding: PositionEncoding, docs: &'a HashMap<PathBuf, Doc>) -> Self {
        Self {
            encoding,
            docs,
            files: HashMap::new(),
            dropped: Vec::new(),
        }
    }

    pub fn pos(&mut self, path: &Path, p: lsp::Position) -> TextPos {
        let p = LspPosition::from(p);
        if self.encoding == PositionEncoding::Utf8 {
            return TextPos::new(p.line, p.character);
        }
        if let Some(d) = self.docs.get(path) {
            return d.index.lsp_to_text_pos(&d.text, p, self.encoding);
        }
        let entry = self.files.entry(path.to_path_buf()).or_insert_with(|| {
            std::fs::read_to_string(path).ok().map(|t| {
                let ix = LineIndex::new(&t);
                (t, ix)
            })
        });
        match entry {
            Some((t, ix)) => ix.lsp_to_text_pos(t, p, self.encoding),
            // Unreadable file: assume ASCII on that line (columns equal).
            None => TextPos::new(p.line, p.character),
        }
    }

    pub fn range(&mut self, path: &Path, r: lsp::Range) -> TextRange {
        TextRange {
            start: self.pos(path, r.start),
            end: self.pos(path, r.end),
        }
    }
}

fn parse<T: serde::de::DeserializeOwned>(raw: &RawValue) -> Result<T, LspError> {
    serde_json::from_str(raw.get()).map_err(|e| LspError::Decode(e.to_string()))
}

/// Decodes each item of a list on its own: a malformed one (a negative position, a `null`
/// where an object belongs, an unknown enum value) is dropped and recorded in
/// `ctx.dropped` instead of failing the whole answer (EXP-05).
pub(crate) fn lenient<T: serde::de::DeserializeOwned>(
    items: Vec<Box<RawValue>>,
    what: &str,
    dropped: &mut Vec<String>,
) -> Vec<T> {
    items
        .into_iter()
        .filter_map(|r| match serde_json::from_str::<T>(r.get()) {
            Ok(v) => Some(v),
            Err(e) => {
                let item: String = r.get().chars().take(160).collect();
                dropped.push(format!("{what}: {e}: {item}"));
                None
            }
        })
        .collect()
}

/// Like [`lenient`], for items already parsed as JSON values.
fn lenient_values<T: serde::de::DeserializeOwned>(
    items: Vec<serde_json::Value>,
    what: &str,
    dropped: &mut Vec<String>,
) -> Vec<T> {
    items
        .into_iter()
        .filter_map(|v| {
            let item = || v.to_string().chars().take(160).collect::<String>();
            match T::deserialize(&v) {
                Ok(x) => Some(x),
                Err(e) => {
                    dropped.push(format!("{what}: {e}: {}", item()));
                    None
                }
            }
        })
        .collect()
}

/// The items of `T[] | null` (or a single `T`), decoded leniently. Anything else (a number,
/// a string) is a decode error.
fn lenient_list<T: serde::de::DeserializeOwned>(
    raw: &RawValue,
    what: &str,
    dropped: &mut Vec<String>,
) -> Result<Vec<T>, LspError> {
    match parse::<serde_json::Value>(raw)? {
        serde_json::Value::Null => Ok(Vec::new()),
        serde_json::Value::Array(items) => Ok(lenient_values(items, what, dropped)),
        v @ serde_json::Value::Object(_) => Ok(lenient_values(vec![v], what, dropped)),
        other => Err(LspError::Decode(format!("expected a list, got {other}"))),
    }
}

/// A `Location` or a `LocationLink` (definition answers may mix neither, but each item is
/// decoded on its own).
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum AnyLocation {
    Link(lsp::LocationLink),
    Plain(lsp::Location),
}

pub(crate) fn definition(raw: &RawValue, ctx: &mut Ctx<'_>) -> Result<Vec<Location>, LspError> {
    let mut dropped = std::mem::take(&mut ctx.dropped);
    let items: Vec<AnyLocation> = lenient_list(raw, "location", &mut dropped)?;
    ctx.dropped = dropped;
    let mut out = Vec::new();
    for l in items {
        let (u, range) = match l {
            AnyLocation::Plain(l) => (l.uri, l.range),
            AnyLocation::Link(l) => (l.target_uri, l.target_selection_range),
        };
        if let Some(path) = uri::uri_to_path(u.as_str()) {
            let range = ctx.range(&path, range);
            out.push(Location { path, range });
        }
    }
    Ok(out)
}

fn marked(s: lsp::MarkedString) -> String {
    match s {
        lsp::MarkedString::String(s) => s,
        lsp::MarkedString::LanguageString(l) => format!("```{}\n{}\n```", l.language, l.value),
    }
}

fn markup(m: lsp::MarkupContent) -> String {
    match m.kind {
        lsp::MarkupKind::Markdown => m.value,
        // Plain text: keep line breaks and literal characters.
        lsp::MarkupKind::PlainText => format!("```text\n{}\n```", m.value),
    }
}

pub(crate) fn hover(
    raw: &RawValue,
    path: &Path,
    ctx: &mut Ctx<'_>,
) -> Result<Option<Hover>, LspError> {
    let Some(h): Option<lsp::Hover> = parse(raw)? else {
        return Ok(None);
    };
    let markdown = match h.contents {
        lsp::HoverContents::Scalar(s) => marked(s),
        lsp::HoverContents::Array(a) => a.into_iter().map(marked).collect::<Vec<_>>().join("\n\n"),
        lsp::HoverContents::Markup(m) => markup(m),
    };
    if markdown.trim().is_empty() {
        return Ok(None);
    }
    let range = h.range.map(|r| ctx.range(path, r));
    Ok(Some(Hover { markdown, range }))
}

pub(crate) fn completion(
    raw: &RawValue,
    path: &Path,
    ctx: &mut Ctx<'_>,
) -> Result<CompletionList, LspError> {
    let (is_incomplete, items) = match parse::<serde_json::Value>(raw)? {
        serde_json::Value::Null => (false, Vec::new()),
        serde_json::Value::Array(a) => (false, a),
        serde_json::Value::Object(mut o) => {
            let inc = o
                .get("isIncomplete")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            match o.remove("items") {
                Some(serde_json::Value::Array(a)) => (inc, a),
                None | Some(serde_json::Value::Null) => (inc, Vec::new()),
                Some(other) => {
                    return Err(LspError::Decode(format!("completion items: {other}")));
                }
            }
        }
        other => return Err(LspError::Decode(format!("completion: {other}"))),
    };
    let items: Vec<lsp::CompletionItem> =
        lenient_values(items, "completion item", &mut ctx.dropped);
    let items = items
        .into_iter()
        .map(|i| {
            let (insert_text, replace) = match i.text_edit {
                Some(lsp::CompletionTextEdit::Edit(e)) => {
                    (e.new_text, Some(ctx.range(path, e.range)))
                }
                Some(lsp::CompletionTextEdit::InsertAndReplace(e)) => {
                    (e.new_text, Some(ctx.range(path, e.replace)))
                }
                None => (
                    i.insert_text.clone().unwrap_or_else(|| i.label.clone()),
                    None,
                ),
            };
            CompletionItem {
                label_detail: i.label_details.and_then(|d| d.detail.or(d.description)),
                kind: i.kind,
                detail: i.detail,
                documentation: i.documentation.map(|d| match d {
                    lsp::Documentation::String(s) => s,
                    lsp::Documentation::MarkupContent(m) => markup(m),
                }),
                insert_text,
                is_snippet: i.insert_text_format == Some(lsp::InsertTextFormat::SNIPPET),
                replace,
                filter_text: i.filter_text,
                sort_text: i.sort_text,
                label: i.label,
            }
        })
        .collect();
    Ok(CompletionList {
        is_incomplete,
        items,
    })
}

/// `TextEdit[] | null` for an open document → the document's text after the edits, or
/// `None` for `null` (Expert answers `null` when it cannot format: engine not up, or the
/// formatter raised). Edits refer to the text the request was made at (`doc`); they are
/// applied in position order, inserts at one position in the order given and before a
/// replacement starting there; overlapping edits are a protocol error, implausible ones
/// `OutOfSync` (see `apply_formatting`).
pub(crate) fn formatting(
    raw: &RawValue,
    doc: &Doc,
    encoding: PositionEncoding,
) -> Result<Option<String>, LspError> {
    apply_formatting(&doc.text, &doc.index, raw.get(), encoding)
}

/// A `textDocument/formatting` answer (`raw`, JSON: `TextEdit[]` or `null`) applied to
/// `text`: the formatted text, or `None` for `null`. Overlapping edits are an error, and
/// edits that are not plausibly a formatter's (they change words or unbalance brackets:
/// computed for a drifted copy, ADR 1083) are `OutOfSync`. Public
/// for the `format.time` measurement (`examples/format_overhead.rs`, ADR 0364); the session
/// calls it on its own document copy.
pub fn apply_formatting(
    text: &str,
    index: &LineIndex,
    raw: &str,
    encoding: PositionEncoding,
) -> Result<Option<String>, LspError> {
    let edits: Option<Vec<lsp::TextEdit>> =
        serde_json::from_str(raw).map_err(|e| LspError::Decode(e.to_string()))?;
    let Some(edits) = edits else {
        return Ok(None);
    };
    let mut spans: Vec<(usize, usize, usize, &str)> = edits
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let a = index.from_lsp(text, e.range.start.into(), encoding);
            let b = index.from_lsp(text, e.range.end.into(), encoding).max(a);
            (a, i, b, e.new_text.as_str())
        })
        .collect();
    // Position order; at one position, inserts (in the order given) before a replacement.
    spans.sort_unstable_by_key(|&(a, i, b, _)| (a, b > a, i));
    let mut at = 0;
    for &(a, _, b, _) in &spans {
        if a < at {
            return Err(LspError::Decode("overlapping formatting edits".into()));
        }
        at = b;
    }
    // EXP-04 (ADR 1083): edits computed for a drifted copy of the text would garble it.
    let removed: Vec<&str> = spans.iter().map(|&(a, _, b, _)| &text[a..b]).collect();
    let inserted: Vec<&str> = spans.iter().map(|s| s.3).collect();
    crate::sanity::edits_plausible(&removed, &inserted).map_err(LspError::OutOfSync)?;
    let grow: usize = inserted.iter().map(|s| s.len()).sum();
    let mut out = String::with_capacity(text.len() + grow);
    let mut at = 0;
    for (a, _, b, new) in spans {
        out.push_str(&text[at..a]);
        out.push_str(new);
        at = b;
    }
    out.push_str(&text[at..]);
    Ok(Some(out))
}

pub(crate) fn diagnostics(
    path: &Path,
    ds: Vec<lsp::Diagnostic>,
    ctx: &mut Ctx<'_>,
) -> Vec<Diagnostic> {
    ds.into_iter()
        .map(|d| {
            let range = ctx.range(path, d.range);
            let offsets = ctx.docs.get(path).map(|doc| {
                let s = doc.index.offset(&doc.text, range.start);
                s..doc.index.offset(&doc.text, range.end).max(s)
            });
            Diagnostic {
                range,
                offsets,
                severity: match d.severity {
                    Some(lsp::DiagnosticSeverity::WARNING) => Severity::Warning,
                    Some(lsp::DiagnosticSeverity::INFORMATION) => Severity::Information,
                    Some(lsp::DiagnosticSeverity::HINT) => Severity::Hint,
                    _ => Severity::Error,
                },
                message: d.message,
                source: d.source,
                code: d.code.map(|c| match c {
                    lsp::NumberOrString::Number(n) => n.to_string(),
                    lsp::NumberOrString::String(s) => s,
                }),
            }
        })
        .collect()
}

/// `(Command | CodeAction)[] | null` → code actions with their edits as byte columns
/// (`changes` or `documentChanges`; file operations in `documentChanges` are skipped, and
/// an action that has only those is returned without edits). Bare commands are dropped:
/// this client runs no server command (ADR 0860).
pub(crate) fn code_actions(
    raw: &RawValue,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<crate::types::CodeAction>, LspError> {
    use crate::types::{CodeAction, FileEdits, TextEdit};
    let mut dropped = std::mem::take(&mut ctx.dropped);
    let r: Vec<lsp::CodeActionOrCommand> = lenient_list(raw, "code action", &mut dropped)?;
    ctx.dropped = dropped;
    let mut out = Vec::new();
    for a in r {
        let lsp::CodeActionOrCommand::CodeAction(a) = a else {
            continue;
        };
        let mut files: Vec<FileEdits> = Vec::new();
        let mut push =
            |u: &lsp::Uri, version: Option<i32>, edits: Vec<lsp::TextEdit>, ctx: &mut Ctx<'_>| {
                let Some(path) = uri::uri_to_path(u.as_str()) else {
                    return;
                };
                let edits = edits
                    .into_iter()
                    .map(|e| TextEdit {
                        range: ctx.range(&path, e.range),
                        new_text: e.new_text,
                    })
                    .collect();
                files.push(FileEdits {
                    path,
                    version,
                    edits,
                });
            };
        if let Some(w) = a.edit {
            if let Some(dc) = w.document_changes {
                let edits: Vec<lsp::TextDocumentEdit> = match dc {
                    lsp::DocumentChanges::Edits(es) => es,
                    lsp::DocumentChanges::Operations(ops) => ops
                        .into_iter()
                        .filter_map(|o| match o {
                            lsp::DocumentChangeOperation::Edit(e) => Some(e),
                            lsp::DocumentChangeOperation::Op(_) => None,
                        })
                        .collect(),
                };
                for e in edits {
                    let plain = e
                        .edits
                        .into_iter()
                        .map(|x| match x {
                            lsp::OneOf::Left(t) => t,
                            lsp::OneOf::Right(t) => t.text_edit,
                        })
                        .collect();
                    push(&e.text_document.uri, e.text_document.version, plain, ctx);
                }
            } else if let Some(ch) = w.changes {
                let mut ch: Vec<_> = ch.into_iter().collect();
                ch.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
                for (u, es) in ch {
                    push(&u, None, es, ctx);
                }
            }
        }
        out.push(CodeAction {
            title: a.title,
            kind: a.kind.map(|k| k.as_str().to_owned()),
            preferred: a.is_preferred.unwrap_or(false),
            disabled: a.disabled.map(|d| d.reason),
            edits: files,
            has_command: a.command.is_some(),
            fixes: a
                .diagnostics
                .unwrap_or_default()
                .into_iter()
                .map(|d| d.message)
                .collect(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(s: &str) -> Box<RawValue> {
        RawValue::from_string(s.to_owned()).unwrap()
    }

    #[test]
    fn utf16_ranges_use_document_text() {
        let text = "x = \"😀\" <> foo()\n".to_owned();
        let path = std::env::temp_dir().join("conv.ex");
        let mut docs = HashMap::new();
        docs.insert(path.clone(), Doc::new(1, text));
        let mut ctx = Ctx::new(PositionEncoding::Utf16, &docs);
        // "foo" starts at UTF-16 column 12 (the emoji is 2 units), byte column 14.
        let u = uri::path_to_uri(&path);
        let def = definition(
            &raw(&format!(
                r#"{{"uri":"{u}","range":{{"start":{{"line":0,"character":12}},"end":{{"line":0,"character":15}}}}}}"#
            )),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(def.len(), 1);
        assert_eq!(def[0].path, path);
        assert_eq!(def[0].range.start, TextPos::new(0, 14));
        assert_eq!(def[0].range.end, TextPos::new(0, 17));
    }

    #[test]
    fn hover_and_completion_shapes() {
        let docs = HashMap::new();
        let mut ctx = Ctx::new(PositionEncoding::Utf8, &docs);
        let p = Path::new("/x.ex");
        let h = hover(
            &raw(r#"{"contents":{"kind":"markdown","value":"**deposit/2**"}}"#),
            p,
            &mut ctx,
        )
        .unwrap()
        .unwrap();
        assert_eq!(h.markdown, "**deposit/2**");
        assert_eq!(hover(&raw("null"), p, &mut ctx).unwrap(), None);
        let h = hover(
            &raw(r#"{"contents":[{"language":"elixir","value":"@spec f() :: :ok"},"doc"]}"#),
            p,
            &mut ctx,
        )
        .unwrap()
        .unwrap();
        assert_eq!(h.markdown, "```elixir\n@spec f() :: :ok\n```\n\ndoc");

        let c = completion(
            &raw(r#"{"isIncomplete":true,"items":[{"label":"deposit/2","kind":3,
                "insertText":"deposit(${1:holder}, ${2:cents})","insertTextFormat":2},
                {"label":"x","textEdit":{"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":3}},"newText":"xy"}}]}"#),
            p,
            &mut ctx,
        )
        .unwrap();
        assert!(c.is_incomplete);
        assert_eq!(
            c.items[0].kind,
            Some(crate::types::CompletionItemKind::FUNCTION)
        );
        assert!(c.items[0].is_snippet);
        assert_eq!(c.items[1].insert_text, "xy");
        assert_eq!(c.items[1].replace.unwrap().start, TextPos::new(1, 2));
        assert_eq!(
            completion(&raw("null"), p, &mut ctx).unwrap().items.len(),
            0
        );
        assert!(matches!(
            completion(&raw("3"), p, &mut ctx),
            Err(LspError::Decode(_))
        ));
    }
}
