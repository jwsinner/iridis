//! Phoenix in the editor (C-23; ADRs 0893, 0897): go to definition on HEEx component
//! tags, their attributes and slots and on `~p` paths, attribute and slot completion, and
//! Phoenix's component-call checks as diagnostics.
//!
//! Everything reads the framework facts (`crate::phoenix_ui::Facts`), an immutable snapshot
//! built off the UI thread. Definition and completion answer from the index first (they
//! are lookups: microseconds) and never wait for Expert, which does not resolve function
//! components in HEEx. The checks run on the background executor when typing pauses, a
//! tab opens or the facts change, and land like Credo's issues: mapped through the edits
//! made since the text they were computed from.

use std::path::Path;
use std::str::FromStr as _;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::input::{Rope, RopeExt as _};
use gpui_kit::*;
use ide_doc::{Changes, DocId, Version};
use ide_index::framework::{
    Component, Context as HeexContext, FrameworkFacts, ModuleFacts, Scope, TagName, heex, verified,
};
use ide_lsp::lsp_types as lsp;
use ide_lsp::{CompletionItem, CompletionList, Severity};

use super::lsp_sync::{Diag, problem_of, replace_producer};
use super::{Editors, EditorsEvent};
use crate::lsp::map_range;
use crate::problems::{FileProblems, Producer};

/// True for files whose HEEx the checks read.
pub fn heex_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "heex" || e == "ex")
}

fn is_template(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "heex")
}

/// The module a position in `path` belongs to: its `defmodule` in an `.ex` file, the
/// embedding module for a template.
pub fn owner<'a>(facts: &'a FrameworkFacts, path: &Path, line: u32) -> Option<&'a ModuleFacts> {
    if is_template(path) {
        facts.template_owner(path)
    } else {
        facts.module_at(path, line)
    }
}

/// The component a tag calls, from `from`'s scope, else the only public component with that
/// name anywhere (navigation only).
fn component_for<'a>(
    facts: &'a FrameworkFacts,
    from: Option<(&ModuleFacts, &Scope)>,
    tag: &TagName,
    loose: bool,
) -> Option<(&'a ModuleFacts, &'a Component)> {
    if let Some((m, s)) = from
        && let Some(hit) = facts.resolve_component(m, s, tag)
    {
        return Some(hit);
    }
    if !loose {
        return None;
    }
    let (suffix, name) = match tag {
        TagName::Local(n) => (None, n.as_str()),
        TagName::Remote(m, n) => (Some(m.as_str()), n.as_str()),
        TagName::Slot(_) => return None,
    };
    facts
        .component_anywhere(suffix, name)
        .into_iter()
        .next()
        .map(|(_, m, c)| (m, c))
}

fn link(path: &Path, line: u32, col: u32, origin: Option<lsp::Range>) -> Option<lsp::LocationLink> {
    let uri = lsp::Uri::from_str(&ide_lsp::uri::path_to_uri(path)).ok()?;
    let at = lsp::Position::new(line, col);
    Some(lsp::LocationLink {
        origin_selection_range: origin,
        target_uri: uri,
        target_range: lsp::Range::new(at, at),
        target_selection_range: lsp::Range::new(at, at),
    })
}

/// A completion answer: the items and where the word they replace starts.
pub struct FrameworkCompletion {
    pub start: usize,
    pub list: CompletionList,
}

impl Editors {
    /// Shares the workspace's framework facts handle (once, at startup).
    pub fn set_framework(&mut self, handle: crate::phoenix_ui::Facts) {
        self.framework = handle;
    }

    /// Puts the active editor's cursor at `line`, `col` (0-based; the demo driver).
    pub fn demo_cursor(
        &mut self,
        line: u32,
        col: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.active() {
            let state = tab.state.clone();
            state.update(cx, |s, cx| {
                s.set_cursor_position(
                    gpui_kit::component::input::Position {
                        line,
                        character: col,
                    },
                    window,
                    cx,
                );
            });
            super::focus_editor(&state, window, cx);
        }
    }

    fn facts(&self) -> Option<Arc<FrameworkFacts>> {
        crate::phoenix_ui::current(&self.framework)
    }

    fn tab_path(&self, doc: DocId) -> Option<&Path> {
        self.tabs
            .iter()
            .find(|t| t.doc == doc)
            .map(|t| t.path.as_path())
    }

    /// Go to definition from the index for a HEEx tag, attribute or slot, or a `~p` path at
    /// byte `offset`. `None` when the cursor is on none of them (Expert answers).
    pub fn framework_definition(
        &self,
        doc: DocId,
        text: &Rope,
        offset: usize,
    ) -> Option<Vec<lsp::LocationLink>> {
        let facts = self.facts()?;
        let path = self.tab_path(doc)?.to_path_buf();
        if !heex_file(&path) && path.extension().is_none_or(|e| e != "exs") {
            return None;
        }
        let src = text.to_string();
        let b = src.as_bytes();
        let offset = offset.min(b.len());
        let range = |a: usize, z: usize| {
            Some(lsp::Range::new(
                text.offset_to_position(a),
                text.offset_to_position(z),
            ))
        };
        // `~p"/path"` anywhere in Elixir or HEEx.
        if facts.adapters.phoenix {
            let line_start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
            let line_end = src[offset..].find('\n').map_or(src.len(), |i| offset + i);
            let mut uses = Vec::new();
            verified::scan(&b[line_start..line_end], &mut uses);
            if let Some(u) = uses.iter().find(|u| {
                let (a, z) = (
                    line_start + u.bytes.0 as usize,
                    line_start + u.bytes.1 as usize,
                );
                a <= offset && offset <= z
            }) {
                let routes = facts.routes_for_path(&u.written);
                let origin = range(
                    line_start + u.bytes.0 as usize,
                    line_start + u.bytes.1 as usize,
                );
                let links: Vec<_> = routes
                    .iter()
                    .filter_map(|(f, r)| link(&f.path, r.at.line, r.at.col, origin))
                    .collect();
                return Some(links);
            }
        }
        if !facts.adapters.live_view || !heex_file(&path) {
            return None;
        }
        let (rs, re) = heex::regions(b, is_template(&path))
            .into_iter()
            .find(|&(s, e)| s <= offset && offset <= e)?;
        let line = text.offset_to_position(offset).line;
        let module = owner(&facts, &path, line);
        let scope = module.map(|m| facts.scope_of(m));
        let from = module.zip(scope.as_ref());
        // A tag name.
        if let Some((name, (a, z))) = heex::tag_name_at(b, rs, re, offset) {
            let origin = range(a as usize, z as usize);
            if let TagName::Slot(slot) = &name {
                let (tags, hit, open) = heex::tags_around(b, rs, re, offset);
                let parent = hit
                    .and_then(|h| tags[h].parent)
                    .map(|p| tags[p as usize].name.clone())
                    .or_else(|| heex::enclosing(&tags, &open))?;
                let (m, c) = component_for(&facts, from, &parent, true)?;
                let s = c.slots.iter().find(|s| &s.name == slot)?;
                let (f, _) = facts.module(&m.name)?;
                return Some(
                    link(&f.path, s.at.line, s.at.col, origin)
                        .into_iter()
                        .collect(),
                );
            }
            let (m, c) = component_for(&facts, from, &name, true)?;
            let (f, _) = facts.module(&m.name)?;
            return Some(
                link(&f.path, c.at.line, c.at.col, origin)
                    .into_iter()
                    .collect(),
            );
        }
        // An attribute name on a component or slot tag.
        let (tags, hit, _) = heex::tags_around(b, rs, re, offset);
        let t = &tags[hit?];
        let u = t
            .attrs
            .iter()
            .find(|u| (u.range.0 as usize) <= offset && offset <= u.range.1 as usize)?;
        let origin = range(u.range.0 as usize, u.range.1 as usize);
        let (attr_at, m) = match &t.name {
            TagName::Slot(slot) => {
                let parent = tags[t.parent? as usize].name.clone();
                let (m, c) = component_for(&facts, from, &parent, true)?;
                let s = c.slots.iter().find(|s| &s.name == slot)?;
                (s.attrs.iter().find(|a| a.name == u.name)?.at, m)
            }
            name => {
                let (m, c) = component_for(&facts, from, name, true)?;
                (c.attrs.iter().find(|a| a.name == u.name)?.at, m)
            }
        };
        let (f, _) = facts.module(&m.name)?;
        Some(
            link(&f.path, attr_at.line, attr_at.col, origin)
                .into_iter()
                .collect(),
        )
    }

    /// Completion inside HEEx from the components' declarations: component names after
    /// `<.`, attribute names inside a component or slot tag, slot names after `<:`. `None`
    /// outside HEEx (Expert answers).
    pub fn framework_completion(
        &self,
        doc: DocId,
        text: &Rope,
        offset: usize,
    ) -> Option<FrameworkCompletion> {
        let facts = self.facts()?;
        if !facts.adapters.live_view {
            return None;
        }
        let path = self.tab_path(doc)?.to_path_buf();
        if !heex_file(&path) {
            return None;
        }
        let src = text.to_string();
        let b = src.as_bytes();
        let offset = offset.min(b.len());
        let (rs, re) = heex::regions(b, is_template(&path))
            .into_iter()
            .find(|&(s, e)| s <= offset && offset <= e)?;
        let ctx = heex::context_at(b, rs, re, offset)?;
        let line = text.offset_to_position(offset).line;
        let module = owner(&facts, &path, line);
        let scope = module.map(|m| facts.scope_of(m));
        let from = module.zip(scope.as_ref());
        let mut items = Vec::new();
        let start = match &ctx {
            HeexContext::Component {
                module: written,
                start,
                ..
            } => {
                let comps: Vec<(&ModuleFacts, &Component)> = match (written, from) {
                    (None, Some((m, s))) => facts.callable_components(m, s),
                    (Some(w), _) => {
                        let full = scope
                            .as_ref()
                            .map_or_else(|| w.clone(), |s| s.aliases.expand(w));
                        facts
                            .module(&full)
                            .or_else(|| facts.module(w))
                            .map(|(_, m)| {
                                m.components
                                    .iter()
                                    .filter(|c| !c.private)
                                    .map(|c| (m, c))
                                    .collect()
                            })
                            .unwrap_or_default()
                    }
                    (None, None) => Vec::new(),
                };
                for (m, c) in comps {
                    items.push(component_item(m, c));
                }
                *start
            }
            HeexContext::Attr {
                tag,
                component,
                start,
                present,
                ..
            } => {
                let attrs = match tag {
                    TagName::Slot(slot) => {
                        let parent = component.as_ref()?;
                        let (_, c) = component_for(&facts, from, parent, true)?;
                        &c.slots.iter().find(|s| &s.name == slot)?.attrs
                    }
                    name => &component_for(&facts, from, name, true)?.1.attrs,
                };
                for a in attrs.iter().filter(|a| !a.is_global()) {
                    if present.iter().any(|p| p == &a.name) {
                        continue;
                    }
                    items.push(attr_item(a));
                }
                // What a `:global` attribute's `include:` lets through (`download`,
                // `target` on `<.link>`), after the declared ones.
                for g in attrs.iter().filter(|a| a.is_global()) {
                    for name in &g.include {
                        if present.iter().any(|p| p == name) {
                            continue;
                        }
                        items.push(CompletionItem {
                            label: name.clone(),
                            label_detail: Some(" global".into()),
                            kind: Some(lsp::CompletionItemKind::FIELD),
                            detail: Some(format!("HTML attribute, through :{}", g.name)),
                            documentation: None,
                            insert_text: format!("{name}=\"$1\""),
                            is_snippet: true,
                            replace: None,
                            filter_text: Some(name.clone()),
                            sort_text: Some(format!("2{name}")),
                        });
                    }
                }
                *start
            }
            HeexContext::Slot {
                component, start, ..
            } => {
                let (_, c) = component_for(&facts, from, component.as_ref()?, true)?;
                for s in c.slots.iter().filter(|s| s.name != "inner_block") {
                    items.push(CompletionItem {
                        label: s.name.clone(),
                        label_detail: Some(
                            if s.required {
                                " slot · required"
                            } else {
                                " slot"
                            }
                            .into(),
                        ),
                        kind: Some(lsp::CompletionItemKind::PROPERTY),
                        detail: Some(slot_detail(s)),
                        documentation: s.doc.clone(),
                        insert_text: s.name.clone(),
                        is_snippet: false,
                        replace: None,
                        filter_text: None,
                        sort_text: Some(sort_key(s.required, &s.name)),
                    });
                }
                *start
            }
        };
        if items.is_empty() {
            return None;
        }
        Some(FrameworkCompletion {
            start: start as usize,
            list: CompletionList {
                is_incomplete: false,
                items,
            },
        })
    }

    /// Whether typing `ch` at `offset` of `doc` should open HEEx completion without
    /// Expert: `.` or `:` right after `<`, or a space inside a component tag (a backward
    /// look of at most 512 bytes, on spaces only).
    pub fn framework_trigger(&self, doc: DocId, offset: usize, ch: char) -> bool {
        if !matches!(ch, '.' | ':' | ' ') {
            return false;
        }
        let Some(facts) = self.facts() else {
            return false;
        };
        if !facts.adapters.live_view || !self.tab_path(doc).is_some_and(heex_file) {
            return false;
        }
        let Some(d) = self.store.get(doc) else {
            return false;
        };
        let end = offset.min(d.len());
        let from = d.rope().floor_char_boundary(end.saturating_sub(512));
        let before = d.slice(from..end).to_string();
        let b = before.as_bytes();
        if ch != ' ' {
            return b.last() == Some(&b'<');
        }
        // Inside `<.name …` or `<Mod.name …` (no `>` since the `<`).
        let Some(lt) = b.iter().rposition(|&c| c == b'<') else {
            return false;
        };
        if b[lt..].contains(&b'>') {
            return false;
        }
        matches!(b.get(lt + 1), Some(b'.' | b':'))
            || b.get(lt + 1).is_some_and(u8::is_ascii_uppercase)
    }

    /// Runs the component-call checks of tab `ix` off the UI thread (a `.heex` file, or an
    /// `.ex` file with `~H`).
    pub(super) fn heex_check(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(facts) = self.facts() else {
            return;
        };
        if !facts.adapters.live_view {
            return;
        }
        let tab = &self.tabs[ix];
        if !heex_file(&tab.path) {
            return;
        }
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        let (path, doc_id, version) = (tab.path.clone(), tab.doc, doc.version());
        // A copy of the text (≈10 µs per 100 KB) for the background check.
        let text = doc.text_string();
        if !is_template(&path) && !text.contains("~H") {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let p2 = path.clone();
            let found = cx
                .background_executor()
                .spawn(async move { check_text(&facts, &p2, &text) })
                .await;
            this.update(cx, |this, cx| {
                this.set_heex(doc_id, &path, version, found, t0, cx)
            })
            .ok();
        });
        self.tabs[ix].heex_task = Some(task);
    }

    /// Re-checks every open HEEx tab (the facts changed).
    pub fn heex_check_all(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            self.heex_check(ix, cx);
        }
    }

    fn set_heex(
        &mut self,
        doc_id: DocId,
        path: &Path,
        version: Version,
        found: Vec<heex::Problem>,
        t0: Instant,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.doc == doc_id) else {
            return;
        };
        let Some(doc) = self.store.get(doc_id) else {
            return;
        };
        let len = doc.len();
        let mut diags: Vec<Diag> = found
            .into_iter()
            .map(|p| {
                let a = (p.range.0 as usize).min(len);
                Diag {
                    range: a..(p.range.1 as usize).clamp(a, len),
                    severity: Severity::Warning,
                    message: p.message.into(),
                    source: Some(Producer::Phoenix.label().into()),
                    code: Some(p.code.into()),
                    producer: Producer::Phoenix,
                    lint: None,
                    explained: None,
                }
            })
            .collect();
        if version != doc.version() {
            match doc.changes_since(version) {
                Changes::Edits(it) => {
                    for e in it {
                        let n = e.text.len();
                        diags.retain_mut(|d| match map_range(&d.range, e.start, e.old_end, n) {
                            Some(r) => {
                                d.range = r;
                                true
                            }
                            None => false,
                        });
                    }
                }
                Changes::Resync { .. } => diags.clear(),
                Changes::UpToDate => {}
            }
        }
        let had = self.tabs[ix]
            .diags
            .iter()
            .any(|d| d.producer == Producer::Phoenix);
        if diags.is_empty() && !had {
            return;
        }
        let items = diags.iter().map(|d| problem_of(d, doc)).collect();
        let n = diags.len();
        replace_producer(&mut self.tabs[ix].diags, Producer::Phoenix, diags);
        self.apply_diags(ix, cx);
        let display = self.display_path(path);
        self.problems.set(FileProblems {
            path: ide_lsp::uri::normalize(path),
            display,
            producer: Producer::Phoenix,
            items,
            received: Instant::now(),
            edited: false,
        });
        log::debug!(
            "heex: {n} problem(s) in {} ({:.1} ms)",
            path.display(),
            t0.elapsed().as_secs_f64() * 1000.0
        );
        cx.emit(EditorsEvent::Problems);
    }
}

/// Phoenix's component-call checks on the text of `path` (see
/// [`FrameworkFacts::check_heex`]).
pub fn check_text(facts: &FrameworkFacts, path: &Path, text: &str) -> Vec<heex::Problem> {
    facts.check_heex(path, text)
}

fn sort_key(required: bool, name: &str) -> String {
    let mut s = String::from(if required { "0" } else { "1" });
    s.push_str(name);
    s
}

fn component_item(m: &ModuleFacts, c: &Component) -> CompletionItem {
    let required: Vec<&str> = c
        .attrs
        .iter()
        .filter(|a| a.required && !a.is_global())
        .map(|a| a.name.as_str())
        .collect();
    let mut detail = m.name.clone();
    if !required.is_empty() {
        detail.push_str(" · requires ");
        detail.push_str(&required.join(", "));
    }
    CompletionItem {
        label: c.name.clone(),
        label_detail: Some(format!(" {}", ide_index::framework::last_segment(&m.name))),
        kind: Some(lsp::CompletionItemKind::FUNCTION),
        detail: Some(detail),
        documentation: None,
        insert_text: c.name.clone(),
        is_snippet: false,
        replace: None,
        filter_text: None,
        sort_text: None,
    }
}

fn attr_item(a: &ide_index::framework::Attr) -> CompletionItem {
    // `name="…"` for strings, `name={…}` otherwise; the cursor lands inside.
    let string = a.ty == ":string" || a.values.is_some() && a.ty == ":string";
    let insert = if string {
        format!("{}=\"$1\"", a.name)
    } else {
        format!("{}={{$1}}", a.name)
    };
    let mut detail = a.ty.clone();
    if let Some(v) = &a.values {
        detail.push_str(" · one of ");
        detail.push_str(v);
    }
    if let Some(d) = &a.default {
        detail.push_str(" · default ");
        detail.push_str(d);
    }
    CompletionItem {
        label: a.name.clone(),
        label_detail: Some(if a.required { " required" } else { "" }.into()),
        kind: Some(lsp::CompletionItemKind::FIELD),
        detail: Some(detail),
        documentation: a.doc.clone(),
        insert_text: insert,
        is_snippet: true,
        replace: None,
        filter_text: Some(a.name.clone()),
        sort_text: Some(sort_key(a.required, &a.name)),
    }
}

fn slot_detail(s: &ide_index::framework::Slot) -> String {
    let mut d = String::from("slot");
    if !s.attrs.is_empty() {
        d.push_str(" · ");
        d.push_str(
            &s.attrs
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    d
}
