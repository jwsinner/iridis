//! gpui-base editor providers backed by Expert (ADR 0241): hover, go to definition (F12,
//! Ctrl+click) and completion. Each tab of an Expert-served file gets one [`TabLsp`] set.
//!
//! **Go to definition** asks Expert; when Expert is not ready (or not trusted) or finds
//! nothing, the answer is the syntactic match from the workspace index (P-06, ADR 0352),
//! and the jump says so in the status bar.
//!
//! The editor calls a provider *during* the keystroke or mouse event, before the document
//! store has seen the edit (its `InputEditsEvent` subscribers run afterwards). So every
//! provider returns a task that first asks [`Editors`] (after the event, with the store in
//! step) to flush pending edits and make the request, then awaits the result; nothing on
//! the keystroke path waits for Expert. Answers for an older document version are discarded
//! by ide-lsp (`Stale`) and by the editor itself (it checks its revision and cursor).
//!
//! **Completion** asks Expert once per word (at its first character or after a trigger
//! character) and filters that list on the client as the word grows, with ide-search's
//! quick-open matcher (incremental narrowing, no allocation per keystroke in the matcher).
//! Expert is asked again when its list was incomplete, the word starts over, or a trigger
//! character is typed.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::str::FromStr as _;

use anyhow::Result;
use gpui_kit::component::input::{
    CompletionProvider, DefinitionProvider, HoverProvider, Rope, RopeExt as _,
};
use gpui_kit::*;
use ide_doc::DocId;
use ide_lsp::lsp_types as lsp;
use ide_lsp::{CompletionItem, CompletionList, CompletionTrigger, TextPos};
use ide_search::{CandidateKind, Candidates, QuickOpen};

use super::{markdown, snippet};
use crate::editor::Editors;

/// Completion items shown at most.
const MAX_ITEMS: usize = 200;

/// Snippet items of the list shown last: (inserted text, selection inside it).
pub type Snippets = Rc<RefCell<Vec<(String, Range<usize>)>>>;

/// The providers of one tab (cheap to clone: shared state).
#[derive(Clone)]
pub struct TabLsp {
    editors: WeakEntity<Editors>,
    doc: DocId,
    completion: Rc<RefCell<CompletionCache>>,
    /// Snippet items of the list shown last: (inserted text, selection inside it).
    pub snippets: Snippets,
}

/// Expert's list for the word being typed.
#[derive(Default)]
struct CompletionCache {
    /// Byte offset where the word starts (`None`: no list).
    start: Option<usize>,
    /// The word when Expert was asked.
    asked_with: String,
    incomplete: bool,
    items: Vec<CompletionItem>,
    cands: Candidates,
    matcher: Option<QuickOpen>,
    /// A request is in flight for this word start.
    in_flight: bool,
}

impl TabLsp {
    /// Providers for `doc`'s tab.
    pub fn new(editors: WeakEntity<Editors>, doc: DocId) -> Self {
        Self {
            editors,
            doc,
            completion: Rc::default(),
            snippets: Rc::default(),
        }
    }

    /// The editor's LSP configuration for this tab.
    pub fn install(&self, lsp: &mut gpui_kit::component::input::Lsp, show: ShowDocument) {
        let me = Rc::new(self.clone());
        lsp.hover_provider = Some(me.clone());
        lsp.definition_provider = Some(me.clone());
        lsp.completion_provider = Some(me);
        lsp.show_document = Some(show);
        lsp.completion_menu.max_width = px(560.);
        lsp.set_completion_highlighter(Rc::new(gpui_kit::component::input::highlight_characters));
    }
}

/// The host hook for definition locations (see [`show_document`]).
pub type ShowDocument = gpui_kit::component::input::ShowDocumentHandler;

/// Opens a definition target in the editor area: definitions travel as `LocationLink`s
/// whose positions are **(line, UTF-8 byte column)** (this hook is the only consumer; the
/// editor's own char-column handling never sees them). Deferred, because the editor that
/// asked is still being updated.
pub fn show_document(editors: WeakEntity<Editors>) -> ShowDocument {
    Rc::new(
        move |params: &lsp::ShowDocumentParams, window: &mut Window, cx: &mut App| {
            let uri = params.uri.as_str();
            let (uri, syntactic) = match uri.strip_suffix(crate::windex::SYNTACTIC_FRAGMENT) {
                Some(u) => (u, true),
                None => (uri, false),
            };
            let Some(path) = ide_lsp::uri::uri_to_path(uri) else {
                return false;
            };
            let at = params
                .selection
                .map(|r| TextPos::new(r.start.line, r.start.character))
                .unwrap_or_default();
            let editors = editors.clone();
            window.defer(cx, move |window, cx| {
                editors
                    .update(cx, |e, cx| {
                        e.jump_to(path, at, true, window, cx);
                        if syntactic {
                            cx.emit(crate::editor::EditorsEvent::Notice(
                                "Go to definition: syntactic match from the workspace index \
                                 (Expert did not answer)"
                                    .into(),
                            ));
                        }
                    })
                    .ok();
            });
            true
        },
    )
}

fn byte_pos(p: TextPos) -> lsp::Position {
    lsp::Position::new(p.line, p.col)
}

fn link(l: &ide_lsp::Location) -> Option<lsp::LocationLink> {
    let uri = lsp::Uri::from_str(&ide_lsp::uri::path_to_uri(&l.path)).ok()?;
    let r = lsp::Range::new(byte_pos(l.range.start), byte_pos(l.range.end));
    Some(lsp::LocationLink {
        origin_selection_range: None,
        target_uri: uri,
        target_range: r,
        target_selection_range: r,
    })
}

impl HoverProvider for TabLsp {
    fn hover(
        &self,
        _text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<lsp::Hover>>> {
        let (editors, doc) = (self.editors.clone(), self.doc);
        cx.spawn(async move |cx| {
            let rx = editors
                .update(cx, |e, cx| e.lsp_hover(doc, offset, cx))
                .ok()
                .flatten();
            let Some(rx) = rx else { return Ok(None) };
            Ok(match rx.recv().await {
                Ok(Ok(Some(h))) if !h.markdown.trim().is_empty() => Some(lsp::Hover {
                    contents: lsp::HoverContents::Markup(lsp::MarkupContent {
                        kind: lsp::MarkupKind::Markdown,
                        value: markdown::sanitize(&h.markdown),
                    }),
                    range: None,
                }),
                _ => None,
            })
        })
    }
}

impl DefinitionProvider for TabLsp {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<lsp::LocationLink>>> {
        let (editors, doc, text) = (self.editors.clone(), self.doc, text.clone());
        cx.spawn(async move |cx| {
            // HEEx tags and `~p` paths: the framework facts answer first (Expert does not
            // resolve function components; C-23, ADR 0893).
            let framework = editors
                .update(cx, |e, _| e.framework_definition(doc, &text, offset))
                .ok()
                .flatten();
            if let Some(links) = framework {
                return Ok(links);
            }
            // Lookups only (the index is an immutable snapshot): microseconds.
            let (rx, syntactic) = editors
                .update(cx, |e, cx| {
                    let rx = e.lsp_definition(doc, offset, cx);
                    (rx, e.syntactic_definition(doc, &text, offset))
                })
                .unwrap_or_default();
            let Some(rx) = rx else { return Ok(syntactic) };
            let locs = match rx.recv().await {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => {
                    log::debug!("definition: {e}");
                    Vec::new()
                }
                Err(_) => Vec::new(),
            };
            if locs.is_empty() {
                return Ok(syntactic);
            }
            Ok(locs.iter().filter_map(link).collect())
        })
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '?' || c == '!'
}

/// Start of the identifier (with `?`/`!`) ending at `offset`.
fn word_start(text: &Rope, offset: usize) -> usize {
    let len: usize = text
        .chars_at(offset)
        .reversed()
        .take_while(|c| is_word_char(*c))
        .map(char::len_utf8)
        .sum();
    offset - len
}

impl CompletionCache {
    fn set(&mut self, start: usize, asked_with: String, list: CompletionList) {
        self.start = Some(start);
        self.asked_with = asked_with;
        self.incomplete = list.is_incomplete;
        self.items = list.items;
        // Server order (sort text) for an empty query; the matcher ranks otherwise.
        self.items.sort_by(|a, b| {
            let ka = a.sort_text.as_deref().unwrap_or(&a.label);
            let kb = b.sort_text.as_deref().unwrap_or(&b.label);
            ka.cmp(kb)
        });
        self.cands.clear();
        for it in &self.items {
            self.cands.push(
                CandidateKind::Plain,
                it.filter_text.as_deref().unwrap_or(&it.label),
            );
        }
        self.matcher = Some(QuickOpen::new(MAX_ITEMS));
        self.in_flight = false;
    }

    /// Indices of the items matching `query`, best first.
    fn filter(&mut self, query: &str, out: &mut Vec<usize>) {
        out.clear();
        if query.is_empty() {
            out.extend(0..self.items.len().min(MAX_ITEMS));
            return;
        }
        let Some(m) = self.matcher.as_mut() else {
            return;
        };
        out.extend(
            m.update(&self.cands, query)
                .iter()
                .map(|m| m.index as usize),
        );
    }
}

/// The leading whitespace of the line holding `offset`: the indent a multi-line completion
/// inserted there takes (ADR 0590).
fn line_indent(text: &Rope, offset: usize) -> String {
    let row = text.offset_to_point(offset).row;
    let line_start = text.line_start_offset(row);
    text.slice(line_start..offset)
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// An item for the editor's menu, replacing `start..offset` (the typed word) with its text,
/// a multi-line one indented like the line (`indent`).
fn menu_item(
    it: &CompletionItem,
    text: &Rope,
    start: usize,
    offset: usize,
    indent: &str,
    snippets: &mut Vec<(String, Range<usize>)>,
) -> lsp::CompletionItem {
    let (new_text, select) = if it.is_snippet {
        let e = snippet::expand(&it.insert_text);
        snippet::reindent(&e.text, indent, snippet::INDENT_UNIT, true, e.select)
    } else {
        snippet::reindent(&it.insert_text, indent, snippet::INDENT_UNIT, false, None)
    };
    if let Some(sel) = select {
        snippets.push((new_text.clone(), sel));
    }
    let range = lsp::Range::new(
        text.offset_to_position(start),
        text.offset_to_position(offset),
    );
    lsp::CompletionItem {
        label: it.label.clone(),
        label_details: it
            .label_detail
            .as_ref()
            .map(|d| lsp::CompletionItemLabelDetails {
                detail: Some(d.clone()),
                description: None,
            }),
        kind: it.kind,
        detail: it.detail.clone().or_else(|| it.label_detail.clone()),
        documentation: it.documentation.as_ref().map(|d| {
            lsp::Documentation::MarkupContent(lsp::MarkupContent {
                kind: lsp::MarkupKind::Markdown,
                value: markdown::sanitize(d),
            })
        }),
        filter_text: it.filter_text.clone(),
        text_edit: Some(lsp::CompletionTextEdit::Edit(lsp::TextEdit {
            range,
            new_text,
        })),
        ..Default::default()
    }
}

impl TabLsp {
    /// The cached list filtered by the current word, as the editor's response.
    fn respond(&self, text: &Rope, start: usize, offset: usize) -> lsp::CompletionResponse {
        let query = text.slice(start..offset).to_string();
        let mut c = self.completion.borrow_mut();
        let mut ix = Vec::new();
        c.filter(&query, &mut ix);
        let mut snippets = self.snippets.borrow_mut();
        snippets.clear();
        let indent = line_indent(text, start);
        let items = ix
            .into_iter()
            .map(|i| menu_item(&c.items[i], text, start, offset, &indent, &mut snippets))
            .collect();
        lsp::CompletionResponse::List(lsp::CompletionList {
            is_incomplete: c.incomplete,
            items,
        })
    }
}

impl CompletionProvider for TabLsp {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: lsp::CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<lsp::CompletionResponse>> {
        // Inside HEEx, the components' own declarations (C-23, ADR 0893): a lookup, no wait.
        if let Some(e) = self.editors.upgrade()
            && let Some(fc) = e.read(cx).framework_completion(self.doc, text, offset)
        {
            let asked = text.slice(fc.start..offset).to_string();
            self.completion.borrow_mut().set(fc.start, asked, fc.list);
            return Task::ready(Ok(self.respond(text, fc.start, offset)));
        }
        let start = word_start(text, offset);
        let typed_char = trigger
            .trigger_character
            .as_deref()
            .and_then(|s| s.chars().last());
        let trigger_char = typed_char.filter(|c| !is_word_char(*c));
        {
            let c = self.completion.borrow();
            let same_word = c.start == Some(start)
                && text
                    .slice(start..offset)
                    .to_string()
                    .starts_with(c.asked_with.as_str());
            if same_word && trigger_char.is_none() && !c.incomplete && !c.in_flight {
                drop(c);
                return Task::ready(Ok(self.respond(text, start, offset)));
            }
        }
        let kind = match trigger_char {
            Some(ch) => CompletionTrigger::Character(ch),
            None if self.completion.borrow().incomplete
                && self.completion.borrow().start == Some(start) =>
            {
                CompletionTrigger::Incomplete
            }
            None => CompletionTrigger::Invoked,
        };
        self.completion.borrow_mut().in_flight = true;
        let (editors, doc, me, text) = (self.editors.clone(), self.doc, self.clone(), text.clone());
        cx.spawn(async move |cx| {
            let rx = editors
                .update(cx, |e, cx| e.lsp_completion(doc, offset, kind, cx))
                .ok()
                .flatten();
            let empty = lsp::CompletionResponse::Array(Vec::new());
            let Some(rx) = rx else {
                me.completion.borrow_mut().in_flight = false;
                return Ok(empty);
            };
            let list = match rx.recv().await {
                Ok(Ok(list)) => list,
                other => {
                    if let Ok(Err(e)) = other {
                        log::debug!("completion: {e}");
                    }
                    me.completion.borrow_mut().in_flight = false;
                    return Ok(empty);
                }
            };
            let asked = text.slice(start..offset).to_string();
            me.completion.borrow_mut().set(start, asked, list);
            Ok(me.respond(&text, start, offset))
        })
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
        let mut chars = new_text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return false;
        };
        let Some(editors) = self.editors.upgrade() else {
            return false;
        };
        let e = editors.read(cx);
        if e.framework_trigger(self.doc, offset, c) {
            return true;
        }
        let Some(client) = e.lsp_client() else {
            return false;
        };
        let client = client.borrow();
        if !client.ready() {
            return false;
        }
        is_word_char(c)
            || client
                .caps()
                .is_some_and(|caps| caps.completion_triggers.iter().any(|t| t.starts_with(c)))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;
    use ide_lsp::lsp_types as lsp;
    use ide_lsp::{CompletionItem, CompletionList};

    use super::{CompletionCache, line_indent, menu_item, word_start};

    fn item(label: &str) -> CompletionItem {
        CompletionItem {
            label: label.into(),
            label_detail: None,
            kind: None,
            detail: None,
            documentation: None,
            insert_text: label.into(),
            is_snippet: false,
            replace: None,
            filter_text: None,
            sort_text: None,
        }
    }

    #[test]
    fn words_and_client_side_filtering() {
        let r = Rope::from("x = Money.ad");
        assert_eq!(word_start(&r, r.len()), 10);
        assert_eq!(word_start(&Rope::from("valid? "), 6), 0);
        let mut c = CompletionCache::default();
        c.set(
            10,
            "a".into(),
            CompletionList {
                is_incomplete: false,
                items: vec![item("subtract"), item("add"), item("new"), item("add_all")],
            },
        );
        let mut ix = Vec::new();
        c.filter("", &mut ix);
        assert_eq!(ix.len(), 4);
        c.filter("ad", &mut ix);
        let labels: Vec<_> = ix.iter().map(|i| c.items[*i].label.as_str()).collect();
        assert_eq!(labels, ["add", "add_all"]);
        c.filter("adl", &mut ix);
        assert_eq!(ix.len(), 1);
    }

    #[test]
    fn snippet_items_replace_the_word() {
        let r = Rope::from("Money.de");
        let mut it = item("deposit/2");
        it.insert_text = "deposit(${1:account}, ${2:amount})".into();
        it.is_snippet = true;
        let mut sn = Vec::new();
        let m = menu_item(&it, &r, 6, 8, &line_indent(&r, 6), &mut sn);
        match m.text_edit {
            Some(lsp::CompletionTextEdit::Edit(e)) => {
                assert_eq!(e.new_text, "deposit(account, amount)");
                assert_eq!(e.range.start, lsp::Position::new(0, 6));
                assert_eq!(e.range.end, lsp::Position::new(0, 8));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(sn, [("deposit(account, amount)".to_owned(), 8..15)]);
    }

    #[test]
    fn multi_line_items_take_the_indent_of_their_line() {
        // `end` under the `def`, not at column 0 (founder report; ADR 0590).
        let r = Rope::from("defmodule A do\n  de\nend\n");
        let start = "defmodule A do\n  ".len();
        assert_eq!(line_indent(&r, start), "  ");
        let mut it = item("def");
        it.insert_text = "def ${1:name}(${2:args}) do\n  $0\nend".into();
        it.is_snippet = true;
        let mut sn = Vec::new();
        let m = menu_item(&it, &r, start, start + 2, &line_indent(&r, start), &mut sn);
        let want = "def name(args) do\n    \n  end";
        match m.text_edit {
            Some(lsp::CompletionTextEdit::Edit(e)) => assert_eq!(e.new_text, want),
            other => panic!("{other:?}"),
        }
        assert_eq!(sn, [(want.to_owned(), 4..8)]);
        // A word typed mid-line still takes the line's indent, not its column.
        let r = Rope::from("\tx = ca");
        assert_eq!(line_indent(&r, 5), "\t");
    }
}
