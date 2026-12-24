//! The editor area's side of the language client (C-04; ADRs 0241, 0242): keeping Expert's
//! copy of each open Elixir document in step with ide-doc, the requests behind the
//! providers, diagnostics in the editor (squiggles, gutter, mapped through edits), go to
//! definition with back navigation, and find references.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::input::{Diagnostic as EditorDiagnostic, DiagnosticSeverity};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{LineDecoration, LineDecorationProvider, Position};
use gpui_kit::*;
use ide_doc::{Changes, Cursor, DocId, Version};
use ide_fs::watch::{FsBatch, FsChange};
use ide_lsp::{
    CompletionList, CompletionTrigger, FileChange, FileDiagnostics, Hover, Location, LspError,
    Severity, TextChange, TextPos,
};

use super::{Editors, EditorsEvent};
use crate::lsp::{self, map_range};
use crate::perf::{self, Phase};
use crate::problems::{FileProblems, Problem, Producer};

/// Flushed versions remembered per tab (to find the version a diagnostics set is for).
const FLUSHED: usize = 8;

/// A tab's document in the Expert session.
pub(super) struct TabSync {
    cursor: Cursor,
    generation: u64,
    flushed: [Option<Version>; FLUSHED],
    next: usize,
}

impl TabSync {
    fn new(cursor: Cursor, generation: u64) -> Self {
        let mut s = Self {
            cursor,
            generation,
            flushed: [None; FLUSHED],
            next: 0,
        };
        s.remember(cursor.seen());
        s
    }

    fn remember(&mut self, v: Version) {
        self.flushed[self.next] = Some(v);
        self.next = (self.next + 1) % FLUSHED;
    }

    fn find(&self, lsp_version: i32) -> Option<Version> {
        self.flushed
            .iter()
            .flatten()
            .find(|v| v.lsp() == lsp_version)
            .copied()
    }
}

/// One diagnostic in an open document, in byte offsets of its current text.
#[derive(Clone, Debug)]
pub(super) struct Diag {
    pub(super) range: std::ops::Range<usize>,
    pub(super) severity: Severity,
    pub(super) message: SharedString,
    pub(super) source: Option<SharedString>,
    pub(super) code: Option<SharedString>,
    /// Who reported it: each producer's set is replaced on its own (ADR 0837).
    pub(super) producer: Producer,
    /// Credo's or Dialyzer's issue (its check, classification and fixes; C-22).
    pub(super) lint: Option<std::sync::Arc<ide_mix::lint::Issue>>,
    /// The popover text with the plain-language explanation (N-01; ADR 0696): `None`
    /// until the popover first shows this diagnostic, then `Some(None)` when there is
    /// nothing to add. Never computed on the diagnostics path.
    pub(super) explained: Option<Option<SharedString>>,
}

/// Gutter icons of one tab: the worst diagnostic severity per line and the test markers
/// (D-01/D-02, ADR 0271), each sorted by line. One provider for both, because the editor
/// paints one icon column: a test marker wins on its line (it is the line's run button;
/// the diagnostic keeps its squiggle and hover).
#[derive(Default)]
pub(super) struct DiagGutter {
    rows: RefCell<Vec<(usize, Severity)>>,
    pub(super) tests: RefCell<Vec<(usize, crate::exunit_ui::gutter::Mark)>>,
    /// Breakpoints and execution points (DBG-10): they win their row.
    pub(super) debug: RefCell<Vec<super::debug_marks::DebugMark>>,
    /// Traced functions (C-20): after breakpoints, before tests and diagnostics.
    pub(super) traces: RefCell<Vec<super::live_marks::TraceMark>>,
}

impl LineDecorationProvider for DiagGutter {
    fn line_decorations(&self, rows: std::ops::Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let all = self.rows.borrow();
        let tests = self.tests.borrow();
        let debug = self.debug.borrow();
        let from = all.partition_point(|(r, _)| *r < rows.start);
        let tfrom = tests.partition_point(|(r, _)| *r < rows.start);
        let dfrom = debug.partition_point(|m| m.0 < rows.start);
        let dbg = &debug[dfrom..dfrom + debug[dfrom..].partition_point(|m| m.0 < rows.end)];
        let t = cx.theme();
        let mut out: Vec<LineDecoration> = dbg
            .iter()
            .map(|(r, m, _)| {
                let (icon, color) = m.icon(cx);
                let d = LineDecoration::new(*r).with_gutter_icon(icon, color);
                match m.background(cx) {
                    Some(bg) => d.with_background(bg),
                    None => d,
                }
            })
            .collect();
        let traces = self.traces.borrow();
        let trfrom = traces.partition_point(|m| m.0 < rows.start);
        let p = crate::design::colors(cx);
        let (on, off) = (p.accent, p.text_muted);
        let traced: Vec<(usize, bool)> = traces[trfrom..]
            .iter()
            .take_while(|m| m.0 < rows.end)
            .filter(|m| dbg.binary_search_by_key(&m.0, |d| d.0).is_err())
            .map(|&(r, running, _)| (r, running))
            .collect();
        out.extend(traced.iter().map(|&(r, running)| {
            LineDecoration::new(r).with_gutter_icon(
                super::live_marks::TRACE_ICON,
                if running { on } else { off },
            )
        }));
        let taken = |r: &usize| {
            dbg.binary_search_by_key(r, |m| m.0).is_ok()
                || traced.binary_search_by_key(r, |t| t.0).is_ok()
        };
        out.extend(
            tests[tfrom..]
                .iter()
                .take_while(|(r, _)| *r < rows.end)
                .filter(|(r, _)| !taken(r))
                .map(|(r, m)| {
                    let (icon, color) = m.icon(cx);
                    LineDecoration::new(*r).with_gutter_icon(icon, color)
                }),
        );
        let tests = &tests[tfrom..];
        out.extend(
            all[from..]
                .iter()
                .take_while(|(r, _)| *r < rows.end)
                .filter(|(r, _)| !taken(r) && tests.binary_search_by_key(r, |x| x.0).is_err())
                .map(|(r, s)| {
                    let (icon, color) = match s {
                        Severity::Error => ("icons/circle-x.svg", t.danger),
                        Severity::Warning => ("icons/triangle-alert.svg", t.warning),
                        Severity::Information => ("icons/info.svg", t.info),
                        Severity::Hint => ("icons/info.svg", t.muted_foreground),
                    };
                    LineDecoration::new(*r).with_gutter_icon(icon, color)
                }),
        );
        out
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    a == b || ide_lsp::uri::normalize(a) == ide_lsp::uri::normalize(b)
}

fn editor_severity(s: Severity) -> DiagnosticSeverity {
    match s {
        Severity::Error => DiagnosticSeverity::Error,
        Severity::Warning => DiagnosticSeverity::Warning,
        Severity::Information => DiagnosticSeverity::Info,
        Severity::Hint => DiagnosticSeverity::Hint,
    }
}

impl Editors {
    /// The shared client, if the services gave one.
    pub fn lsp_client(&self) -> Option<&lsp::Shared> {
        self.lsp.as_ref()
    }

    /// Attaches the language client (once, at startup).
    pub fn set_lsp(&mut self, client: lsp::Shared) {
        self.lsp = Some(client);
    }

    /// A new Expert session exists (or none: revoked): (re)open every served tab in it, or
    /// forget the documents and diagnostics.
    pub fn lsp_session_changed(&mut self, cx: &mut Context<Self>) {
        let has = self
            .lsp
            .as_ref()
            .is_some_and(|c| c.borrow().session().is_some());
        for ix in 0..self.tabs.len() {
            self.tabs[ix].lsp = None;
            if has {
                self.lsp_open_tab(ix);
            } else {
                self.tabs[ix]
                    .diags
                    .retain(|d| d.producer != Producer::Expert);
                self.apply_diags(ix, cx);
            }
        }
        if !has {
            self.problems.clear_producer(Producer::Expert);
            cx.emit(EditorsEvent::Problems);
        }
    }

    pub(super) fn lsp_wanted(&self, path: &Path) -> bool {
        lsp::is_lsp_file(path) && self.root.as_deref().is_some_and(|r| path.starts_with(r))
    }

    /// Opens tab `ix`'s document in the session (if it is a served file).
    pub(super) fn lsp_open_tab(&mut self, ix: usize) {
        let Some(client) = self.lsp.clone() else {
            return;
        };
        let tab = &self.tabs[ix];
        if !self.lsp_wanted(&tab.path) || tab.read_only {
            return;
        }
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        let mut c = client.borrow_mut();
        if c.session().is_none() {
            return;
        }
        c.open(&tab.path, doc.version().lsp(), doc.text_string());
        let sync = TabSync::new(Cursor::new(doc), c.generation());
        drop(c);
        self.tabs[ix].lsp = Some(sync);
    }

    /// Closes tab `ix`'s document in the session.
    pub(super) fn lsp_close_tab(&mut self, ix: usize) {
        let tab = &mut self.tabs[ix];
        if tab.lsp.take().is_some()
            && let Some(c) = &self.lsp
        {
            c.borrow_mut().close(&tab.path);
        }
    }

    /// Tab `ix` was written to disk: `didSave`, and time its next diagnostics (`s2f.diag`).
    pub(super) fn lsp_saved(&mut self, ix: usize, issued: Instant) {
        let tab = &self.tabs[ix];
        if tab.lsp.is_none() {
            return;
        }
        if let Some(c) = &self.lsp {
            c.borrow().save(&tab.path);
            let key = ide_lsp::uri::normalize(&tab.path);
            self.awaiting_diag.retain(|(p, _)| *p != key);
            self.awaiting_diag.push((key, issued));
        }
    }

    /// Elixir files in the project changed on disk that are not open here: Expert is told
    /// (`workspace/didChangeWatchedFiles`); open ones reach it through their documents.
    pub(super) fn lsp_files_changed(&mut self, batch: &FsBatch) {
        let Some(client) = &self.lsp else { return };
        let c = client.borrow();
        let Some(session) = c.session() else { return };
        let open = |p: &Path| self.tabs.iter().any(|t| t.lsp.is_some() && t.path == p);
        let mut out = Vec::new();
        let mut add = |p: &Path, k: FileChange| {
            if self.lsp_wanted(p) && !open(p) {
                out.push((p.to_owned(), k));
            }
        };
        for ch in &batch.changes {
            match ch {
                FsChange::Created(p) => add(p, FileChange::Created),
                FsChange::Modified(p) => add(p, FileChange::Changed),
                FsChange::Removed(p) => add(p, FileChange::Deleted),
                FsChange::Renamed { from, to } => {
                    add(from, FileChange::Deleted);
                    add(to, FileChange::Created);
                }
            }
        }
        if !out.is_empty() {
            session.files_changed(&out);
        }
    }

    /// An edit happened in tab `ix`: send it within [`lsp::FLUSH`] (one timer for every tab;
    /// nothing else on the keystroke path).
    pub(super) fn lsp_note_edit(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.tabs[ix].lsp.is_none() || self.lsp_flush.is_some() {
            return;
        }
        self.lsp_flush = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(lsp::FLUSH).await;
            this.update(cx, |this, _| {
                this.lsp_flush = None;
                this.lsp_flush_all();
            })
            .ok();
        }));
    }

    /// Sends every tab's pending edits.
    pub(super) fn lsp_flush_all(&mut self) {
        let t0 = crate::perf_edit::active().then(Instant::now);
        for ix in 0..self.tabs.len() {
            self.lsp_flush_tab(ix);
        }
        if let Some(t0) = t0 {
            crate::perf_edit::lsp_sample(crate::perf_edit::LspSample::Flush, t0.elapsed());
        }
    }

    /// Sends tab `ix`'s edits since the last flush as one `didChange` (or the whole text if
    /// the change log no longer reaches back). Returns the version Expert now has.
    pub(super) fn lsp_flush_tab(&mut self, ix: usize) -> Option<i32> {
        let client = self.lsp.clone()?;
        let tab = &mut self.tabs[ix];
        let sync = tab.lsp.as_mut()?;
        let mut c = client.borrow_mut();
        if sync.generation != c.generation() {
            tab.lsp = None;
            return None;
        }
        let doc = self.store.get(tab.doc)?;
        match sync.cursor.poll(doc) {
            Changes::UpToDate => {}
            Changes::Edits(it) => {
                let v = it.new_version();
                let changes: Vec<TextChange> = it
                    .map(|e| TextChange::replace(e.start..e.old_end, e.text))
                    .collect();
                c.change(&tab.path, v.lsp(), changes);
                sync.remember(v);
            }
            Changes::Resync { current, .. } => {
                c.change(
                    &tab.path,
                    current.lsp(),
                    vec![TextChange::full(doc.text_string())],
                );
                sync.remember(current);
            }
        }
        c.version(&tab.path)
    }

    /// Flushes `doc`'s tab and returns where a request at byte `offset` goes, if Expert can
    /// take requests.
    fn lsp_request_at(&mut self, doc: DocId, offset: usize) -> Option<(PathBuf, i32, TextPos)> {
        let ix = self.tabs.iter().position(|t| t.doc == doc)?;
        let version = self.lsp_flush_tab(ix)?;
        let client = self.lsp.as_ref()?;
        if !client.borrow().ready() {
            return None;
        }
        let d = self.store.get(doc)?;
        let p = d.pos(offset);
        Some((
            self.tabs[ix].path.clone(),
            version,
            TextPos::new(p.line, p.col),
        ))
    }

    /// Hover at byte `offset` of `doc` (the hover provider).
    pub fn lsp_hover(
        &mut self,
        doc: DocId,
        offset: usize,
        _cx: &mut Context<Self>,
    ) -> Option<async_channel::Receiver<Result<Option<Hover>, LspError>>> {
        let (path, v, pos) = self.lsp_request_at(doc, offset)?;
        let client = self.lsp.clone()?;
        let mut c = client.borrow_mut();
        let p = c.session()?.hover(path, v, pos);
        Some(c.track(p))
    }

    /// Definition at byte `offset` of `doc` (the definition provider; F12, Ctrl+click).
    pub fn lsp_definition(
        &mut self,
        doc: DocId,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> Option<async_channel::Receiver<Result<Vec<Location>, LspError>>> {
        // Silent when unavailable: Ctrl+hover asks for every word under the mouse.
        let _ = cx;
        let (path, v, pos) = self.lsp_request_at(doc, offset)?;
        let client = self.lsp.clone()?;
        let mut c = client.borrow_mut();
        let p = c.session()?.definition(path, v, pos);
        Some(c.track(p))
    }

    /// Completion at byte `offset` of `doc` (the completion provider).
    pub fn lsp_completion(
        &mut self,
        doc: DocId,
        offset: usize,
        trigger: CompletionTrigger,
        _cx: &mut Context<Self>,
    ) -> Option<async_channel::Receiver<Result<CompletionList, LspError>>> {
        let (path, v, pos) = self.lsp_request_at(doc, offset)?;
        let client = self.lsp.clone()?;
        let mut c = client.borrow_mut();
        let p = c.session()?.completion(path, v, pos, trigger);
        Some(c.track(p))
    }

    fn notice_unavailable(&self, what: &str, cx: &mut Context<Self>) {
        let why = match &self.lsp {
            Some(c) if c.borrow().session().is_some() => {
                format!(
                    "{what}: Expert is not ready yet ({})",
                    c.borrow().state().label()
                )
            }
            _ => format!("{what} needs Expert: trust this folder to start it"),
        };
        cx.emit(EditorsEvent::Notice(why.into()));
    }

    /// Find references to the symbol at the active editor's cursor (Shift+F12); the result
    /// arrives as [`EditorsEvent::References`].
    pub fn find_references(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.active else { return };
        let tab = &self.tabs[ix];
        let (doc, cursor) = (tab.doc, tab.state.read(cx).cursor());
        let word = {
            let rope = tab.state.read(cx).text();
            let start = rope
                .chars_at(cursor)
                .reversed()
                .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '?' | '!' | '.'))
                .map(char::len_utf8)
                .sum::<usize>();
            let end = rope
                .chars_at(cursor)
                .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '?' | '!'))
                .map(char::len_utf8)
                .sum::<usize>();
            SharedString::from(rope.slice(cursor - start..cursor + end).to_string())
        };
        let Some((path, v, pos)) = self.lsp_request_at(doc, cursor) else {
            self.notice_unavailable("Find references", cx);
            return;
        };
        let Some(client) = self.lsp.clone() else {
            return;
        };
        let rx = {
            let mut c = client.borrow_mut();
            let Some(s) = c.session() else { return };
            let p = s.references(path, v, pos, true);
            c.track(p)
        };
        cx.emit(EditorsEvent::Notice(
            format!("Finding references to {word}…").into(),
        ));
        self.references_task = Some(cx.spawn(async move |this, cx| {
            let r = rx.recv().await;
            this.update(cx, |_, cx| match r {
                Ok(Ok(locs)) => cx.emit(EditorsEvent::References(word, Rc::new(locs))),
                Ok(Err(e)) => cx.emit(EditorsEvent::Notice(format!("Find references: {e}").into())),
                Err(_) => {}
            })
            .ok();
        }));
    }

    /// Go to the next (`forward`) or previous problem in the active file, wrapping around,
    /// with its message in the status bar (Vim's `]d` and `[d`; V-01).
    pub fn goto_diagnostic(&mut self, forward: bool, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active else { return };
        let tab = &self.tabs[ix];
        let at = tab.state.read(cx).cursor();
        let diags = &tab.diags;
        let pick = if forward {
            diags.iter().find(|d| d.range.start > at).or(diags.first())
        } else {
            diags
                .iter()
                .rev()
                .find(|d| d.range.start < at)
                .or(diags.last())
        };
        let Some(d) = pick else {
            cx.emit(EditorsEvent::Notice("No problems in this file".into()));
            return;
        };
        let (start, message) = (d.range.start, d.message.clone());
        let n = diags.len();
        let state = tab.state.clone();
        state.update(cx, |s, cx| s.set_selected_range(start..start, cx));
        cx.emit(EditorsEvent::Notice(
            if n > 1 {
                format!("{message} ({n} problems)")
            } else {
                message.to_string()
            }
            .into(),
        ));
    }

    /// Opens `path` with the cursor at `at` (line, UTF-8 byte column), remembering where the
    /// cursor was for [`Editors::navigate_back`] when `remember`.
    pub fn jump_to(
        &mut self,
        path: PathBuf,
        at: TextPos,
        remember: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if remember && let Some(t) = self.active() {
            let here = (t.path.clone(), t.state.read(cx).cursor());
            if self.nav_back.last() != Some(&here) {
                self.nav_back.push(here);
                if self.nav_back.len() > 100 {
                    self.nav_back.remove(0);
                }
            }
        }
        if let Some(ix) = self.tabs.iter().position(|t| same_path(&t.path, &path)) {
            if self.active != Some(ix) {
                self.activate(ix, window, cx);
            }
            self.place_cursor(ix, at, window, cx);
        } else {
            self.pending_jump = Some((path.clone(), at));
            self.open(path, Some(at.line), window, cx);
        }
    }

    /// Puts the cursor at `at` when `path`'s tab opens (a restore that is under way).
    pub fn jump_when_opened(&mut self, path: PathBuf, at: TextPos) {
        self.pending_jump = Some((path, at));
    }

    /// After a tab for a pending jump opened: the exact column.
    pub(super) fn finish_pending_jump(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((p, at)) = self.pending_jump.take() {
            if same_path(&p, &self.tabs[ix].path) {
                self.place_cursor(ix, at, window, cx);
            } else {
                self.pending_jump = Some((p, at));
            }
        }
        self.finish_pending_fix(ix, window, cx);
    }

    fn place_cursor(
        &mut self,
        ix: usize,
        at: TextPos,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[ix];
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        let byte = doc
            .byte_of(ide_doc::Pos {
                line: at.line,
                col: at.col,
            })
            .or_else(|| doc.line_start(at.line as usize))
            .unwrap_or(0);
        let p = doc.pos_chars(byte);
        let state = tab.state.clone();
        state.update(cx, |s, cx| {
            s.set_cursor_position(
                Position {
                    line: p.line,
                    character: p.col,
                },
                window,
                cx,
            );
            s.focus(window, cx);
        });
    }

    /// Back to where the last jump started (Alt+Left).
    pub fn navigate_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, offset)) = self.nav_back.pop() else {
            cx.emit(EditorsEvent::Notice("No earlier position".into()));
            return;
        };
        let pos = self
            .tabs
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| self.store.get(t.doc))
            .map(|d| d.pos(offset));
        let at = pos.map_or(TextPos::default(), |p| TextPos::new(p.line, p.col));
        self.jump_to(path, at, false, window, cx);
    }

    /// The snippet selection after a completion inserted `inserted` at `start` in tab `ix`.
    /// `converted`: the insertion was then given the file's line ending (ADR 1112), so the
    /// placeholder's offsets move with the added or removed `\r`s.
    pub(super) fn select_snippet_placeholder(
        &mut self,
        ix: usize,
        start: usize,
        inserted: &str,
        converted: Option<ide_doc::LineEnding>,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = &self.tabs[ix].providers else {
            return;
        };
        let sel = {
            let mut sn = p.snippets.borrow_mut();
            let Some(i) = sn.iter().position(|(t, _)| t == inserted) else {
                return;
            };
            let (_, r) = sn.swap_remove(i);
            sn.clear();
            r
        };
        let state = self.tabs[ix].state.clone();
        let at = |o: usize| start + converted.map_or(o, |nl| nl.convert_offset(inserted, o));
        let r = at(sel.start)..at(sel.end);
        // After the editor finished the insertion (it moves the cursor to its end).
        cx.defer(move |cx| state.update(cx, |s, cx| s.set_selected_range(r, cx)));
    }

    // ----- diagnostics -----

    /// A diagnostics set from Expert: shown in the file's editor (mapped through the edits
    /// made since the version it is for) and in Problems.
    pub fn set_diagnostics(
        &mut self,
        fd: FileDiagnostics,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let display = self.display_path(&fd.path);
        let ix = self.tabs.iter().position(|t| same_path(&t.path, &fd.path));
        let mut edited = false;
        let items: Vec<Problem>;
        if let Some(ix) = ix
            && let Some(doc) = self.store.get(self.tabs[ix].doc)
        {
            let base = self.tabs[ix]
                .lsp
                .as_ref()
                .zip(fd.doc_version)
                .and_then(|(s, v)| s.find(v));
            let mut diags: Vec<Diag> = fd
                .diagnostics
                .iter()
                .map(|d| Diag {
                    range: d.offsets.clone().unwrap_or_else(|| {
                        let b = |p: TextPos| {
                            doc.byte_of(ide_doc::Pos {
                                line: p.line,
                                col: p.col,
                            })
                            .or_else(|| doc.line_end(p.line as usize))
                            .unwrap_or(doc.len())
                        };
                        let s = b(d.range.start);
                        s..b(d.range.end).max(s)
                    }),
                    severity: d.severity,
                    message: d.message.clone().into(),
                    source: d.source.clone().map(Into::into),
                    code: d.code.clone().map(Into::into),
                    producer: Producer::Expert,
                    lint: None,
                    explained: None,
                })
                .collect();
            diags.sort_by_key(|d| (d.range.start, d.range.end));
            if let Some(base) = base
                && base != doc.version()
            {
                edited = true;
                match doc.changes_since(base) {
                    Changes::Edits(it) => {
                        for e in it {
                            let n = e.text.len();
                            diags.retain_mut(|d| {
                                match map_range(&d.range, e.start, e.old_end, n) {
                                    Some(r) => {
                                        d.range = r;
                                        true
                                    }
                                    None => false,
                                }
                            });
                        }
                    }
                    Changes::Resync { .. } => diags.clear(),
                    Changes::UpToDate => {}
                }
            }
            items = diags.iter().map(|d| problem_of(d, doc)).collect();
            self.closed_diags.remove(&fd.path);
            replace_producer(&mut self.tabs[ix].diags, Producer::Expert, diags);
            self.tabs[ix].diags_moved = false;
            self.apply_diags(ix, cx);
        } else {
            items = fd
                .diagnostics
                .iter()
                .map(|d| Problem {
                    severity: d.severity,
                    message: d.message.clone().into(),
                    source: d.source.clone().map(Into::into),
                    start: d.range.start,
                    lint: None,
                })
                .collect();
            if fd.diagnostics.is_empty() {
                self.closed_diags.remove(&fd.path);
            } else {
                self.closed_diags
                    .insert(fd.path.clone(), fd.diagnostics.clone());
            }
        }
        let shown = items.len();
        self.problems.set(FileProblems {
            path: fd.path.clone(),
            display,
            producer: Producer::Expert,
            items,
            received: Instant::now(),
            edited,
        });
        cx.emit(EditorsEvent::Problems);
        // s2f.diag (ADR 0242): the first set for a file saved since, once it is drawn.
        if let Some(i) = self.awaiting_diag.iter().position(|(p, _)| *p == fd.path) {
            let (_, saved_at) = self.awaiting_diag.swap_remove(i);
            let received = fd.received;
            window.on_next_frame(move |_, cx| {
                let now = Instant::now();
                log::info!(
                    "s2f.diag: {shown} diagnostic(s) drawn {:.1} ms after save \
                     (Expert {:.1} ms, IDE {:.1} ms after it arrived)",
                    (now - saved_at).as_secs_f64() * 1000.0,
                    (received.saturating_duration_since(saved_at)).as_secs_f64() * 1000.0,
                    (now - received).as_secs_f64() * 1000.0
                );
                perf::reached(Phase::DiagnosticsShown, cx);
            });
            cx.notify();
        }
    }

    /// A tab opened on a file Expert, Credo or Dialyzer reported problems for while it was
    /// closed.
    pub(super) fn diags_from_closed(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.lint_from_closed(ix, cx);
        self.heex_check(ix, cx);
        let tab = &self.tabs[ix];
        let key = ide_lsp::uri::normalize(&tab.path);
        let Some(set) = self.closed_diags.get(&key) else {
            return;
        };
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        let b = |p: TextPos| {
            doc.byte_of(ide_doc::Pos {
                line: p.line,
                col: p.col,
            })
            .or_else(|| doc.line_end(p.line as usize))
            .unwrap_or(doc.len())
        };
        let diags: Vec<Diag> = set
            .iter()
            .map(|d| {
                let s = b(d.range.start);
                Diag {
                    range: s..b(d.range.end).max(s),
                    severity: d.severity,
                    message: d.message.clone().into(),
                    source: d.source.clone().map(Into::into),
                    code: d.code.clone().map(Into::into),
                    producer: Producer::Expert,
                    lint: None,
                    explained: None,
                }
            })
            .collect();
        replace_producer(&mut self.tabs[ix].diags, Producer::Expert, diags);
        self.apply_diags(ix, cx);
    }

    /// The tab's gutter icon provider, created on first use.
    pub(super) fn ensure_gutter(tab: &mut super::Tab, cx: &mut Context<Self>) -> Rc<DiagGutter> {
        if let Some((_, g)) = &tab.gutter {
            return g.clone();
        }
        let g = Rc::new(DiagGutter::default());
        let col = tab.state.update(cx, |s, cx| {
            s.create_line_decorations_collection(g.clone(), cx)
        });
        tab.gutter = Some((col, g.clone()));
        g
    }

    /// Tab `ix`'s diagnostics into its editor: squiggles, hover text and gutter markers.
    pub(super) fn apply_diags(&mut self, ix: usize, cx: &mut Context<Self>) {
        // Toggle Inline Diagnostics (B-08): off, only the gutter and Problems show them.
        let inline = self.toggles.inline_diagnostics;
        let tab = &mut self.tabs[ix];
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        if tab.diags.is_empty() && tab.gutter.is_none() {
            return;
        }
        let state = tab.state.clone();
        let diags = &tab.diags;
        state.update(cx, |s, cx| {
            if let Some(set) = s.diagnostics_mut() {
                set.clear();
                for d in diags.iter().filter(|_| inline) {
                    let a = doc.pos_chars(d.range.start);
                    let b = doc.pos_chars(d.range.end);
                    let message = match &d.explained {
                        Some(Some(md)) => md.clone(),
                        _ => d.message.clone(),
                    };
                    let mut g = EditorDiagnostic::new(
                        Position::new(a.line, a.col)..Position::new(b.line, b.col),
                        message,
                    )
                    .with_severity(editor_severity(d.severity));
                    if let Some(src) = &d.source {
                        g = g.with_source(src.clone());
                    }
                    if let Some(code) = &d.code {
                        g = g.with_code(code.clone());
                    }
                    set.push(g);
                }
            }
            cx.notify();
        });
        let gutter = Self::ensure_gutter(tab, cx);
        let mut rows = gutter.rows.borrow_mut();
        rows.clear();
        // `diags` is sorted by start, so lines come in order: merge with the last row.
        for d in &tab.diags {
            let line = doc.pos(d.range.start).line as usize;
            match rows.last_mut() {
                Some((r, s)) if *r == line => *s = (*s).min(d.severity),
                _ => rows.push((line, d.severity)),
            }
        }
        if crate::perf_edit::active() {
            crate::perf_edit::lsp_diagnostics(tab.diags.len());
        }
    }

    /// The editor's own edits: diagnostics follow the text; those an edit touched go
    /// (the editor dropped all of them already; they are put back here).
    pub(super) fn diags_follow_edits(
        &mut self,
        ix: usize,
        edits: &[(
            gpui_kit::component::input::InputEdit,
            gpui_kit::component::input::Rope,
        )],
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.tabs[ix];
        if tab.diags.is_empty() {
            return;
        }
        for (e, _) in edits {
            let n = e.new_end_byte - e.start_byte;
            tab.diags.retain_mut(
                |d| match map_range(&d.range, e.start_byte, e.old_end_byte, n) {
                    Some(r) => {
                        d.range = r;
                        true
                    }
                    None => false,
                },
            );
        }
        tab.diags_moved = true;
        self.apply_diags(ix, cx);
    }

    /// Typing paused: Problems follows the editor's diagnostics of tab `ix`.
    pub(super) fn diags_pause(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[ix];
        if !tab.diags_moved {
            return;
        }
        tab.diags_moved = false;
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        let mut changed = false;
        for producer in Producer::ALL {
            let Some(f) = self.problems.get_mut(&tab.path, producer) else {
                continue;
            };
            changed = true;
            f.items = tab
                .diags
                .iter()
                .filter(|d| d.producer == producer)
                .map(|d| problem_of(d, doc))
                .collect();
            f.edited = true;
            if f.items.is_empty() {
                let path = tab.path.clone();
                let display = f.display.clone();
                self.problems.set(FileProblems {
                    path,
                    display,
                    producer,
                    items: Vec::new(),
                    received: Instant::now(),
                    edited: true,
                });
            }
        }
        if changed {
            cx.emit(EditorsEvent::Problems);
        }
    }

    /// The Problems store.
    pub fn problems(&self) -> &crate::problems::Store {
        &self.problems
    }
}

pub(super) fn problem_of(d: &Diag, doc: &ide_doc::Document) -> Problem {
    let p = doc.pos(d.range.start);
    Problem {
        severity: d.severity,
        message: d.message.clone(),
        source: d.source.clone(),
        start: TextPos::new(p.line, p.col),
        lint: d.lint.clone(),
    }
}

/// Replaces `producer`'s diagnostics in `all` with `new`, keeping the others; sorted by
/// position.
pub(super) fn replace_producer(all: &mut Vec<Diag>, producer: Producer, new: Vec<Diag>) {
    all.retain(|d| d.producer != producer);
    all.extend(new);
    all.sort_by_key(|d| (d.range.start, d.range.end));
}
