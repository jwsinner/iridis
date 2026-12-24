//! Project search and replace (navigator tab SEARCH, Ctrl+Shift+F; B-05 GUI, ADR 0195).
//!
//! **Search** runs `ide_search::ProjectSearch` on its own thread over the project tree's
//! files, with every open document as an overlay (unsaved text is what is searched). Batches
//! stream back over a channel as they are found; a new query cancels the running search
//! (`CancelToken`) and drops its late batches (generation counter). Results are grouped by
//! file in path order and rendered through `uniform_list`, so only visible rows are built.
//!
//! **Replace** is two steps. *Preview* builds an `ide_search::ReplacePlan` off the UI
//! thread (it re-reads every target and refuses files changed since the search: the
//! conflict list), then shows one row per edit with a checkbox, and one per file. *Replace*
//! applies the enabled edits: files open in an editor through the editor, as one edit (one
//! undo step) per file, after `FilePlan::check_buffer`; closed files with
//! `FilePlan::apply_to_disk` (re-checks the disk, atomic write) on the background executor.
//! Refusals join the conflict list, and the search runs again.

use crate::design::TypeScale as _;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_fs::ProjectTree;
use ide_search::{
    CancelToken, Case, CompiledQuery, ConflictReason, FilePlan, Overlay, PathFilter, ProjectSearch,
    ReplacePlan, ReplaceTarget, SearchBatch, SearchQuery, SearchSummary, Source,
};

use crate::editor::Editors;

/// Typing pause before a search starts.
const DEBOUNCE: Duration = Duration::from_millis(200);
const ROW_H: f32 = 24.;

/// What the panel asks the workspace to do.
pub enum SearchEvent {
    /// Open a file at a 0-based line.
    Open(PathBuf, u32),
    /// A status-bar notice.
    Notice(SharedString),
}

struct FileResult {
    file: u32,
    source: Source,
    name: SharedString,
    dir: SharedString,
    lines: Vec<LineResult>,
    collapsed: bool,
}

struct LineResult {
    line: u32,
    text: SharedString,
    hl: Vec<Range<usize>>,
}

/// One edit of the replace preview, as shown.
struct EditView {
    line: u32,
    text: SharedString,
    removed: Option<Range<usize>>,
    inserted: Option<Range<usize>>,
}

struct PlanUi {
    plan: ReplacePlan,
    files: Arc<[PathBuf]>,
    names: Vec<SharedString>,
    edits: Vec<Vec<EditView>>,
}

#[derive(Clone, Copy)]
enum Row {
    File(u32),
    Line(u32, u32),
    Conflict(u32),
    PlanFile(u32),
    PlanEdit(u32, u32),
}

enum Msg {
    Files(Arc<[PathBuf]>),
    Batch(SearchBatch),
    Done(SearchSummary),
}

/// The SEARCH navigator tab.
pub struct SearchPanel {
    editors: Entity<Editors>,
    query: Entity<InputState>,
    replace: Entity<InputState>,
    include: Entity<InputState>,
    regex: bool,
    match_case: bool,
    whole_word: bool,
    deps: bool,
    tree: Option<(Arc<ProjectTree>, PathBuf)>,
    /// The query of the shown results (replace uses it).
    compiled: Option<CompiledQuery>,
    files: Arc<[PathBuf]>,
    results: Vec<FileResult>,
    matches: usize,
    summary: Option<SearchSummary>,
    error: Option<SharedString>,
    running: Option<CancelToken>,
    generation: u64,
    plan: Option<PlanUi>,
    planning: bool,
    /// Files refused by the last preview or replace: (name, reason).
    conflicts: Vec<(SharedString, SharedString)>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    debounce: Option<Task<()>>,
    search_task: Option<Task<()>>,
    work_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchPanel {}

impl Drop for SearchPanel {
    fn drop(&mut self) {
        // Stop the search thread's workers; it exits once `run` returns.
        self.cancel();
    }
}

impl SearchPanel {
    /// An empty panel; `editors` supplies overlays and applies replacements to open files.
    pub fn new(editors: Entity<Editors>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let replace = cx.new(|cx| InputState::new(window, cx).placeholder("Replace"));
        let include = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Files to include (e.g. lib/**, *.ex)")
        });
        let subs = vec![
            cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => this.schedule(cx),
                InputEvent::PressEnter { .. } => this.start(cx),
                _ => {}
            }),
            cx.subscribe_in(
                &include,
                window,
                |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => this.schedule(cx),
                    InputEvent::PressEnter { .. } => this.start(cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(&replace, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.preview(cx);
                } else if let InputEvent::Change = ev
                    && this.plan.is_some()
                {
                    // The preview shows the old replacement: drop it.
                    this.plan = None;
                    this.rebuild_rows();
                    cx.notify();
                }
            }),
        ];
        Self {
            editors,
            query,
            replace,
            include,
            regex: false,
            match_case: false,
            whole_word: false,
            deps: false,
            tree: None,
            compiled: None,
            files: Arc::from(Vec::new()),
            results: Vec::new(),
            matches: 0,
            summary: None,
            error: None,
            running: None,
            generation: 0,
            plan: None,
            planning: false,
            conflicts: Vec::new(),
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            debounce: None,
            search_task: None,
            work_task: None,
            _subs: subs,
        }
    }

    /// The project's files changed (a new snapshot) or another folder was opened.
    /// Files and matching lines in the results (the journey probe; ADR 0620).
    pub fn journey_counts(&self) -> (usize, usize) {
        (
            self.results.len(),
            self.results.iter().map(|f| f.lines.len()).sum(),
        )
    }

    pub fn set_tree(&mut self, tree: Arc<ProjectTree>, root: PathBuf) {
        let same_root = self.tree.as_ref().is_some_and(|(_, r)| *r == root);
        self.tree = Some((tree, root));
        if !same_root {
            self.cancel();
            self.clear_results();
        }
    }

    /// Focus the query field (and select it).
    pub fn focus(panel: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let query = panel.read(cx).query.clone();
        query.update(cx, |s, cx| s.focus(window, cx));
    }

    fn cancel(&mut self) {
        if let Some(c) = self.running.take() {
            c.cancel();
        }
        self.search_task = None;
        self.generation += 1;
    }

    fn clear_results(&mut self) {
        self.results.clear();
        self.matches = 0;
        self.summary = None;
        self.compiled = None;
        self.plan = None;
        self.conflicts.clear();
        self.rows.clear();
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.start(cx)).ok();
        }));
    }

    fn compile(&self, cx: &App) -> Result<Option<(CompiledQuery, PathFilter)>, String> {
        let text = self.query.read(cx).value();
        if text.is_empty() {
            return Ok(None);
        }
        let q = if self.regex {
            SearchQuery::regex(text.to_string())
        } else {
            SearchQuery::literal(text.to_string())
        };
        let q = q
            .case(if self.match_case {
                Case::Sensitive
            } else {
                Case::Smart
            })
            .whole_word(self.whole_word)
            .compile()
            .map_err(|e| e.to_string())?;
        let include = self.include.read(cx).value();
        let filter = PathFilter::new(&include, "")
            .map_err(|e| e.to_string())?
            .with_deps(self.deps);
        Ok(Some((q, filter)))
    }

    /// Start (or restart) the search with the current query and options.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.debounce = None;
        self.cancel();
        self.clear_results();
        self.error = None;
        let (q, filter) = match self.compile(cx) {
            Ok(Some(v)) => v,
            Ok(None) => {
                cx.notify();
                return;
            }
            Err(e) => {
                self.error = Some(e.into());
                cx.notify();
                return;
            }
        };
        let Some((tree, root)) = self.tree.clone() else {
            return;
        };
        let snapshots = self.editors.read(cx).open_snapshots();
        let cancel = CancelToken::new();
        self.running = Some(cancel.clone());
        self.compiled = Some(q.clone());
        let generation = self.generation;
        let (tx, rx) = async_channel::unbounded();
        let spawned = std::thread::Builder::new()
            .name("iridis-search".into())
            .spawn(move || {
                let files: Arc<[PathBuf]> = tree.file_rel_paths().map(|r| root.join(r)).collect();
                let overlays = overlays_for(&files, snapshots);
                let _ = tx.send_blocking(Msg::Files(files.clone()));
                let summary = ProjectSearch::new(&q, &files)
                    .root(&root)
                    .filter(&filter)
                    .overlays(&overlays)
                    .run(&cancel, |b| {
                        let _ = tx.send_blocking(Msg::Batch(b));
                    });
                let _ = tx.send_blocking(Msg::Done(summary));
            });
        if let Err(e) = spawned {
            self.error = Some(format!("could not start the search: {e}").into());
            self.running = None;
            cx.notify();
            return;
        }
        self.search_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(m) = rx.recv().await {
                if this
                    .update(cx, |this, cx| this.on_msg(generation, m, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn on_msg(&mut self, generation: u64, m: Msg, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        match m {
            Msg::Files(f) => self.files = f,
            Msg::Batch(b) => self.add_batch(&b),
            Msg::Done(s) => {
                self.running = None;
                self.summary = Some(s);
            }
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn add_batch(&mut self, b: &SearchBatch) {
        for f in &b.files {
            let path = self.files.get(f.file as usize);
            let rel = path
                .and_then(|p| {
                    let root = &self.tree.as_ref()?.1;
                    p.strip_prefix(root).ok()
                })
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let base = rel.rfind('/').map_or(0, |i| i + 1);
            let lines = b
                .lines_of(f)
                .iter()
                .map(|l| {
                    let (text, hl) = line_view(
                        b.preview_of(l),
                        l.offset + l.preview_col,
                        b.submatches_of(l),
                    );
                    LineResult {
                        line: l.line,
                        text,
                        hl,
                    }
                })
                .collect::<Vec<_>>();
            self.matches += b
                .lines_of(f)
                .iter()
                .map(|l| l.submatches.len())
                .sum::<usize>();
            let r = FileResult {
                file: f.file,
                source: f.source,
                name: rel[base..].to_owned().into(),
                dir: rel[..base.saturating_sub(1)].to_owned().into(),
                lines,
                collapsed: false,
            };
            let key = (r.dir.clone(), r.name.clone());
            let at = self.results.partition_point(|x| {
                (x.dir.as_ref(), x.name.as_ref()) < (key.0.as_ref(), key.1.as_ref())
            });
            self.results.insert(at, r);
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        for i in 0..self.conflicts.len() {
            self.rows.push(Row::Conflict(i as u32));
        }
        if let Some(p) = &self.plan {
            for (fi, edits) in p.edits.iter().enumerate() {
                self.rows.push(Row::PlanFile(fi as u32));
                for ei in 0..edits.len() {
                    self.rows.push(Row::PlanEdit(fi as u32, ei as u32));
                }
            }
            return;
        }
        for (fi, f) in self.results.iter().enumerate() {
            self.rows.push(Row::File(fi as u32));
            if !f.collapsed {
                for li in 0..f.lines.len() {
                    self.rows.push(Row::Line(fi as u32, li as u32));
                }
            }
        }
    }

    fn toggle(&mut self, which: u8, cx: &mut Context<Self>) {
        match which {
            0 => self.regex = !self.regex,
            1 => self.match_case = !self.match_case,
            2 => self.whole_word = !self.whole_word,
            _ => self.deps = !self.deps,
        }
        self.start(cx);
    }

    /// Build the replace plan off the UI thread and show it.
    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() || self.planning || self.results.is_empty() {
            return;
        }
        let Some(q) = self.compiled.clone() else {
            return;
        };
        let replacement = self.replace.read(cx).value().to_string();
        let targets: Vec<ReplaceTarget> = self
            .results
            .iter()
            .map(|r| ReplaceTarget {
                file: r.file,
                source: r.source,
            })
            .collect();
        let files = self.files.clone();
        let snapshots = self.editors.read(cx).open_snapshots();
        let root = self.tree.as_ref().map(|t| t.1.clone()).unwrap_or_default();
        self.planning = true;
        cx.notify();
        self.work_task = Some(cx.spawn(async move |this, cx| {
            let ui = cx
                .background_executor()
                .spawn(async move {
                    let overlays = overlays_for(&files, snapshots);
                    let plan = ReplacePlan::new(&q, &replacement, &files, &targets, &overlays);
                    plan_ui(plan, files, &root)
                })
                .await;
            this.update(cx, |this, cx| {
                this.planning = false;
                this.conflicts = ui
                    .plan
                    .conflicts
                    .iter()
                    .map(|c| {
                        (
                            name_of(&ui.files, c.file, &this.root()),
                            reason_text(c.reason),
                        )
                    })
                    .collect();
                this.plan = Some(ui);
                this.rebuild_rows();
                cx.notify();
            })
            .ok();
        }));
    }

    fn root(&self) -> PathBuf {
        self.tree.as_ref().map(|t| t.1.clone()).unwrap_or_default()
    }

    fn set_edit(&mut self, fi: u32, ei: Option<u32>, on: bool, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.plan
            && let Some(fp) = p.plan.files.get_mut(fi as usize)
        {
            match ei {
                Some(e) => fp.set_enabled(e as usize, on),
                None => {
                    for e in 0..fp.edits().len() {
                        fp.set_enabled(e, on);
                    }
                }
            }
            cx.notify();
        }
    }

    /// Apply the enabled edits of the shown plan.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.plan.take() else { return };
        let files = p.files.clone();
        let root = self.root();
        let mut refused: Vec<(SharedString, SharedString)> = Vec::new();
        let (mut edits, mut files_done) = (0usize, 0usize);
        let mut disk: Vec<(PathBuf, FilePlan)> = Vec::new();
        for fp in p.plan.files {
            let n = fp.edits().iter().filter(|e| e.enabled).count();
            if n == 0 {
                continue;
            }
            let path = files[fp.file as usize].clone();
            if self.editors.read(cx).is_open(&path) {
                let r = self
                    .editors
                    .update(cx, |e, cx| e.apply_file_plan(&path, &fp, window, cx));
                match r {
                    Ok(()) => {
                        edits += n;
                        files_done += 1;
                    }
                    Err(why) => refused.push((name_of(&files, fp.file, &root), why.into())),
                }
            } else {
                disk.push((path, fp));
            }
        }
        self.planning = true;
        self.rebuild_rows();
        cx.notify();
        self.work_task =
            Some(cx.spawn(async move |this, cx| {
                let results = cx
                    .background_executor()
                    .spawn(async move {
                        disk.into_iter()
                            .map(|(path, fp)| {
                                let n = fp.edits().iter().filter(|e| e.enabled).count();
                                (fp.file, n, fp.apply_to_disk(&path).map_err(|c| c.reason))
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                this.update(cx, |this, cx| {
                this.planning = false;
                for (file, n, r) in results {
                    match r {
                        Ok(_) => {
                            edits += n;
                            files_done += 1;
                        }
                        Err(reason) => {
                            refused.push((name_of(&files, file, &root), reason_text(reason)))
                        }
                    }
                }
                let msg = match refused.len() {
                    0 => format!("Replaced {edits} in {files_done} file{}", plural(files_done)),
                    k => format!(
                        "Replaced {edits} in {files_done} file{}; {k} not replaced (see Search)",
                        plural(files_done)
                    ),
                };
                cx.emit(SearchEvent::Notice(msg.into()));
                this.start(cx);
                this.conflicts = refused;
                this.rebuild_rows();
                cx.notify();
            })
            .ok();
            }));
    }

    fn status_line(&self) -> SharedString {
        if let Some(e) = &self.error {
            return e.clone();
        }
        if self.planning {
            return "Working…".into();
        }
        if let Some(p) = &self.plan {
            let n = p.plan.edit_count();
            let f = p
                .plan
                .files
                .iter()
                .filter(|f| f.edits().iter().any(|e| e.enabled))
                .count();
            return format!("{n} replacement{} in {f} file{}", plural(n), plural(f)).into();
        }
        let files = self.results.len();
        match &self.summary {
            None if self.running.is_some() => {
                format!("{} matches in {files} files…", self.matches).into()
            }
            None => SharedString::new_static(""),
            Some(s) => summary_text(s, files).into(),
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, hover, warn) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.warning,
        );
        let (red, green) = (theme.red, theme.green);
        let mono = theme.mono_font_family.clone();
        let hl_match = HighlightStyle {
            background_color: Some(theme.yellow.opacity(0.3)),
            ..Default::default()
        };
        let hl_removed = HighlightStyle {
            background_color: Some(red.opacity(0.3)),
            strikethrough: Some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(red),
            }),
            ..Default::default()
        };
        let hl_inserted = HighlightStyle {
            background_color: Some(green.opacity(0.3)),
            ..Default::default()
        };
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(row) = self.rows.get(ix).copied() else {
                continue;
            };
            let base = div()
                .id(("sr", ix))
                .role(Role::ListItem)
                .h(px(ROW_H))
                .w_full()
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .text_ui()
                .overflow_hidden()
                .whitespace_nowrap();
            let el = match row {
                Row::Conflict(i) => {
                    let (name, why) = &self.conflicts[i as usize];
                    base.child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warn))
                        .child(div().flex_none().text_color(fg).child(name.clone()))
                        .child(div().text_small().text_color(muted).child(why.clone()))
                        .into_any_element()
                }
                Row::File(fi) => {
                    let f = &self.results[fi as usize];
                    base.cursor_pointer()
                        .hover(|d| d.bg(hover))
                        .child(
                            Icon::new(if f.collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .xsmall()
                            .text_color(muted),
                        )
                        .child(div().flex_none().text_color(fg).child(f.name.clone()))
                        .child(
                            div()
                                .flex_1()
                                .text_small()
                                .text_color(muted)
                                .child(f.dir.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_small()
                                .text_color(muted)
                                .child(f.lines.len().to_string()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.results.get_mut(fi as usize) {
                                f.collapsed = !f.collapsed;
                            }
                            this.rebuild_rows();
                            cx.notify();
                        }))
                        .into_any_element()
                }
                Row::Line(fi, li) => {
                    let f = &self.results[fi as usize];
                    let l = &f.lines[li as usize];
                    let (file, line) = (f.file, l.line);
                    let hl: Vec<_> = l.hl.iter().map(|r| (r.clone(), hl_match)).collect();
                    base.pl(px(26.))
                        .cursor_pointer()
                        .hover(|d| d.bg(hover))
                        .child(
                            div()
                                .flex_none()
                                .w(px(34.))
                                .text_small()
                                .text_color(muted)
                                .child((line + 1).to_string()),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_small()
                                .text_color(fg)
                                .child(StyledText::new(l.text.clone()).with_highlights(hl)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.files.get(file as usize) {
                                cx.emit(SearchEvent::Open(p.clone(), line));
                            }
                        }))
                        .into_any_element()
                }
                Row::PlanFile(fi) => {
                    let Some(p) = &self.plan else { continue };
                    let fp = &p.plan.files[fi as usize];
                    let total = fp.edits().len();
                    let on = fp.edits().iter().filter(|e| e.enabled).count();
                    base.child(
                        Checkbox::new(("spf", ix))
                            .checked(on == total)
                            .indeterminate(on > 0 && on < total)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                this.set_edit(fi, None, *checked, cx)
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(fg)
                            .child(p.names[fi as usize].clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_small()
                            .text_color(muted)
                            .child(format!("{on} of {total}")),
                    )
                    .into_any_element()
                }
                Row::PlanEdit(fi, ei) => {
                    let Some(p) = &self.plan else { continue };
                    let fp = &p.plan.files[fi as usize];
                    let on = fp.edits()[ei as usize].enabled;
                    let v = &p.edits[fi as usize][ei as usize];
                    let mut hl = Vec::new();
                    if let Some(r) = v.removed.clone() {
                        hl.push((r, hl_removed));
                    }
                    if let Some(r) = v.inserted.clone() {
                        hl.push((r, hl_inserted));
                    }
                    base.pl(px(26.))
                        .child(Checkbox::new(("spe", ix)).checked(on).on_click(cx.listener(
                            move |this, checked: &bool, _, cx| {
                                this.set_edit(fi, Some(ei), *checked, cx)
                            },
                        )))
                        .child(
                            div()
                                .flex_none()
                                .w(px(34.))
                                .text_small()
                                .text_color(muted)
                                .child((v.line + 1).to_string()),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_small()
                                .text_color(if on { fg } else { muted })
                                .child(StyledText::new(v.text.clone()).with_highlights(hl)),
                        )
                        .into_any_element()
                }
            };
            out.push(el);
        }
        out
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, danger) = (theme.muted_foreground, theme.border, theme.danger);
        let toggle =
            |id: &'static str, label: &'static str, tip: &'static str, on: bool, which: u8| {
                Button::new(id)
                    .label(label)
                    .xsmall()
                    .ghost()
                    .compact()
                    .selected(on)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(which, cx)))
            };
        let has_replace = !self.replace.read(cx).value().is_empty();
        let can_preview = has_replace && !self.results.is_empty() && self.running.is_none();
        // Preview, then a confirm step whose actions stay visible below the edits, however
        // many there are (the primary-action rule, ADR 0453).
        let footer = self.plan.as_ref().map(|p| {
            let n = p.plan.edit_count();
            let files = p.files.len();
            crate::design::ui::footer(cx)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(format!(
                            "{n} replacement{} in {files} file{}",
                            plural(n),
                            plural(files)
                        )),
                )
                .child(
                    Button::new("search-cancel-plan")
                        .label("Cancel")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.plan = None;
                            this.conflicts.clear();
                            this.rebuild_rows();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("search-apply")
                        .label(format!("Replace {n}"))
                        .small()
                        .primary()
                        .disabled(n == 0 || self.planning)
                        .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                )
        });
        let actions = Button::new("search-preview")
            .label("Preview Replace")
            .xsmall()
            .outline()
            .disabled(!can_preview || self.planning || self.plan.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.preview(cx)));
        let busy = self.running.is_some() || self.planning;
        let status = self.status_line();
        let body = if self.rows.is_empty() {
            div().flex_1().into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "search-rows",
                        self.rows.len(),
                        cx.processor(Self::render_rows),
                    )
                    .size_full()
                    .track_scroll(&self.scroll),
                )
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };
        div()
            .id("search-panel")
            .key_context("SearchPanel")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        Input::new(&self.query).small().suffix(
                            div()
                                .flex()
                                .child(toggle(
                                    "search-case",
                                    "Aa",
                                    "Match case",
                                    self.match_case,
                                    1,
                                ))
                                .child(toggle("search-word", "W", "Whole word", self.whole_word, 2))
                                .child(toggle(
                                    "search-regex",
                                    ".*",
                                    "Regular expression",
                                    self.regex,
                                    0,
                                )),
                        ),
                    )
                    .child(Input::new(&self.replace).small())
                    .child(Input::new(&self.include).small())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Checkbox::new("search-deps")
                                    .label("Include deps/")
                                    .checked(self.deps)
                                    .on_click(
                                        cx.listener(|this, _: &bool, _, cx| this.toggle(3, cx)),
                                    ),
                            )
                            .child(actions),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_small()
                            .text_color(if self.error.is_some() { danger } else { muted })
                            .when(busy, |d| d.child(Spinner::new().xsmall().color(muted)))
                            .child(status),
                    ),
            )
            .child(body)
            .children(footer)
    }
}

/// Overlays for the open documents among `files`.
fn overlays_for(files: &[PathBuf], snapshots: Vec<(PathBuf, ide_doc::Snapshot)>) -> Vec<Overlay> {
    if snapshots.is_empty() {
        return Vec::new();
    }
    let mut by_path: HashMap<PathBuf, ide_doc::Snapshot> = snapshots.into_iter().collect();
    let mut out = Vec::with_capacity(by_path.len());
    for (i, p) in files.iter().enumerate() {
        if let Some(s) = by_path.remove(p) {
            out.push(Overlay::from_snapshot(i as u32, &s));
            if by_path.is_empty() {
                break;
            }
        }
    }
    out
}

/// A result line for display: leading whitespace trimmed, match ranges relative to the
/// shown text (none if the preview is not valid UTF-8).
fn line_view(
    preview: &[u8],
    preview_start: u32,
    submatches: &[ide_search::Span],
) -> (SharedString, Vec<Range<usize>>) {
    let Ok(s) = std::str::from_utf8(preview) else {
        return (
            String::from_utf8_lossy(preview).trim().to_owned().into(),
            Vec::new(),
        );
    };
    let trimmed = s.trim_start();
    let cut = s.len() - trimmed.len();
    let text = trimmed.trim_end();
    let hl = submatches
        .iter()
        .filter_map(|m| {
            let start = (m.start.checked_sub(preview_start)? as usize).checked_sub(cut)?;
            let end = ((m.end.saturating_sub(preview_start) as usize).saturating_sub(cut))
                .min(text.len());
            (start < end && text.is_char_boundary(start) && text.is_char_boundary(end))
                .then_some(start..end)
        })
        .collect();
    (text.to_owned().into(), hl)
}

/// Builds the preview rows of a plan (background executor).
fn plan_ui(plan: ReplacePlan, files: Arc<[PathBuf]>, root: &Path) -> PlanUi {
    let names = plan
        .files
        .iter()
        .map(|f| name_of(&files, f.file, root))
        .collect();
    let edits = plan
        .files
        .iter()
        .map(|fp| {
            let src = fp.original();
            fp.edits()
                .iter()
                .map(|e| {
                    edit_view(
                        src,
                        e.range.start as usize,
                        e.range.end as usize,
                        e.line,
                        fp.replacement(e),
                    )
                })
                .collect()
        })
        .collect();
    PlanUi {
        plan,
        files,
        names,
        edits,
    }
}

/// One edit as "…prefix [removed][inserted] suffix" on the edit's first line.
fn edit_view(src: &[u8], start: usize, end: usize, line: u32, replacement: &[u8]) -> EditView {
    let ls = src[..start]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |p| p + 1);
    let le = src[start..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(src.len(), |p| start + p);
    let cut = end.min(le);
    let as_str = |b: &[u8]| std::str::from_utf8(b).ok().map(str::to_owned);
    let (Some(prefix), Some(removed), Some(inserted), Some(suffix)) = (
        as_str(&src[ls..start]),
        as_str(&src[start..cut]),
        as_str(replacement),
        as_str(&src[cut..le]),
    ) else {
        let text = String::from_utf8_lossy(&src[ls..le]).trim().to_owned();
        return EditView {
            line,
            text: text.into(),
            removed: None,
            inserted: None,
        };
    };
    let full = prefix.trim_start();
    let prefix = tail(full, 40);
    let inserted = inserted.split('\n').next().unwrap_or("");
    let suffix = head(suffix.trim_end_matches('\r'), 60);
    let mut text =
        String::with_capacity(prefix.len() + removed.len() + inserted.len() + suffix.len() + 1);
    if prefix.len() < full.len() {
        text.push('…');
    }
    text.push_str(prefix);
    let r0 = text.len();
    text.push_str(&removed);
    let r1 = text.len();
    text.push_str(inserted);
    let i1 = text.len();
    text.push_str(suffix);
    EditView {
        line,
        text: text.into(),
        removed: (r1 > r0).then_some(r0..r1),
        inserted: (i1 > r1).then_some(r1..i1),
    }
}

/// The last `n` bytes of `s` (on a char boundary).
fn tail(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut i = s.len() - n;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    &s[i..]
}

/// The first `n` bytes of `s` (on a char boundary).
fn head(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut i = n;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

fn name_of(files: &[PathBuf], file: u32, root: &Path) -> SharedString {
    files
        .get(file as usize)
        .map(|p| {
            p.strip_prefix(root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .unwrap_or_default()
        .into()
}

fn reason_text(r: ConflictReason) -> SharedString {
    match r {
        ConflictReason::ChangedOnDisk => "changed on disk since the search".into(),
        ConflictReason::BufferChanged { .. } => "edited since the search".into(),
        ConflictReason::Deleted => "deleted".into(),
        ConflictReason::Io(std::io::ErrorKind::StorageFull) => {
            "not written: the disk is full (the file is unchanged)".into()
        }
        ConflictReason::Io(std::io::ErrorKind::QuotaExceeded) => {
            "not written: the disk quota is used up (the file is unchanged)".into()
        }
        ConflictReason::Io(k) => format!("could not be read or written ({k})").into(),
        ConflictReason::ReadOnly => "read-only: make it writable to replace".into(),
        ConflictReason::WrongSource => "opened or closed since the search".into(),
    }
}

/// The finished search's status line. Files left out are counted, so a search that
/// skipped UTF-16 or unreadable files does not look like it found everything (VSC-20).
fn summary_text(s: &SearchSummary, files: usize) -> String {
    let mut t = if s.matches == 0 {
        "No results".to_owned()
    } else {
        format!(
            "{} result{} in {} file{}{}",
            s.matches,
            plural(s.matches),
            files,
            plural(files),
            if s.truncated {
                " (stopped at the limit)"
            } else {
                ""
            }
        )
    };
    let skipped = [
        (
            s.skipped_binary,
            "binary or UTF-16 file",
            "binary or UTF-16 files",
            "skipped",
        ),
        (
            s.skipped_large,
            "file over the size limit",
            "files over the size limit",
            "skipped",
        ),
        (s.error_count, "file", "files", "could not be read"),
    ];
    for (n, one, many, why) in skipped {
        if n > 0 {
            let what = if n == 1 { one } else { many };
            t.push_str(&format!(" · {n} {what} {why}"));
        }
    }
    t
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::{edit_view, line_view, summary_text};
    use ide_search::{SearchSummary, Span};

    /// VSC-20: files the search left out are counted in the status line.
    #[test]
    fn the_status_line_counts_files_left_out() {
        let mut s = SearchSummary {
            matches: 3,
            ..SearchSummary::default()
        };
        assert_eq!(summary_text(&s, 2), "3 results in 2 files");
        s.skipped_binary = 1;
        s.error_count = 2;
        assert_eq!(
            summary_text(&s, 2),
            "3 results in 2 files · 1 binary or UTF-16 file skipped · 2 files could not be read"
        );
        s.matches = 0;
        s.skipped_binary = 0;
        s.skipped_large = 4;
        assert_eq!(
            summary_text(&s, 0),
            "No results · 4 files over the size limit skipped · 2 files could not be read"
        );
    }

    #[test]
    fn line_view_trims_and_shifts_highlights() {
        let (t, hl) = line_view(
            b"    def deposit(x)",
            100,
            &[Span {
                start: 108,
                end: 115,
            }],
        );
        assert_eq!(t.as_ref(), "def deposit(x)");
        assert_eq!(&t[hl[0].clone()], "deposit");
    }

    #[test]
    fn edit_view_shows_removed_then_inserted() {
        let src = b"a\n  x = deposit(1)\nb";
        let start = 8;
        let v = edit_view(src, start, start + 7, 1, b"credit");
        assert_eq!(v.text.as_ref(), "x = depositcredit(1)");
        assert_eq!(&v.text[v.removed.clone().unwrap()], "deposit");
        assert_eq!(&v.text[v.inserted.clone().unwrap()], "credit");
    }
}
