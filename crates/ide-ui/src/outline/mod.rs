//! Application view (spec §3.2, NV-01): applications → Modules and Tests → modules →
//! functions/arity (with clause counts) → clauses, all labeled *syntactic*. Click jumps to the
//! line.
//!
//! Two inputs: the structural outline per file ([`adapter`]) and the project's application
//! model ([`ProjectModel`], C-02), which says which apps exist and which directories are
//! sources and tests. The model is provisional (from files) first and probed (Mix) once a
//! trusted project's probe answers; the header says which (ADR 0135), and swapping one model
//! for the other keeps expansion (keyed by app directory and module name). Without a model,
//! or with no apps, modules are grouped as before (Modules / Tests).
//!
//! This module is presentation. Rows are a flat `Vec<Row>` rebuilt on expand/collapse,
//! rendered with `uniform_list`; labels are `SharedString`s built once per update.

pub mod adapter;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use adapter::{DefKind, FileOutline};
use ide_mix::project::{App, FileModeReason, Origin, ProjectModel};

/// Emitted when the user picks an entry or a project-state action.
pub enum OutlineEvent {
    /// Open `path` at 0-based `line`.
    Jump(PathBuf, u32),
    /// "Open `<candidate>`" (no `mix.exs` in the folder): open that subfolder instead.
    OpenFolder(PathBuf),
    /// "Retry" after a failed probe.
    RetryProbe,
    /// "Show details" after a failed probe: the message and the raw output.
    ProbeDetails(SharedString, SharedString),
}

/// The spinner for a running probe appears only after this, so a fast probe never flashes
/// (ADR 0135).
const SPINNER_DELAY: Duration = Duration::from_millis(150);

/// A symbol for go-to-symbol.
#[derive(Clone)]
pub struct Symbol {
    /// `Module` or `Module.fun/arity`.
    pub label: SharedString,
    /// `path:line`.
    pub detail: SharedString,
    /// File.
    pub path: PathBuf,
    /// 0-based line.
    pub line: u32,
    /// Module or function kind.
    pub kind: Option<DefKind>,
}

struct FnEntry {
    label: SharedString,
    kind: DefKind,
    clause_label: SharedString,
    clauses: Vec<(u32, SharedString)>,
}

struct ModEntry {
    name: SharedString,
    file: u32,
    line: u32,
    /// Index into `slots`.
    slot: u32,
    is_test: bool,
    functions: Vec<FnEntry>,
}

/// A top-level entry: one application of the model, or "Other files" for modules outside
/// every app (an umbrella's root, a folder without `mix.exs`).
struct Slot {
    name: SharedString,
    /// Version, or the directory relative to the root.
    detail: SharedString,
    /// The app's directory: the expansion key across model swaps (`None`: "Other files").
    dir: Option<PathBuf>,
    /// Tooltip naming what was guessed (provisional models only).
    guessed: Option<SharedString>,
    test_dirs: Vec<PathBuf>,
    expanded: bool,
    /// Modules / Tests expanded under this slot.
    groups: [bool; 2],
}

/// The model the view shows and its state line.
struct ProjectState {
    model: Arc<ProjectModel>,
    /// A probe is running since then (the spinner shows after [`SPINNER_DELAY`]).
    probing_since: Option<Instant>,
    /// "Provisional · read from files", "Mix · dev", ...
    label: SharedString,
    /// File mode, no `mix.exs`: subfolders that have one (path, label).
    candidates: Vec<(PathBuf, SharedString)>,
    /// File mode, probe failed: message and raw detail.
    error: Option<(SharedString, SharedString)>,
}

/// Expansion state captured before a rebuild, restored after it.
struct Expansion {
    /// Expanded modules (sorted by name) and their expanded functions.
    modules: Vec<(SharedString, Vec<SharedString>)>,
    /// Per slot key: expanded, groups.
    slots: Vec<(Option<PathBuf>, bool, [bool; 2])>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Slot(u32),
    Group(u32, bool),
    Module(u32),
    Function(u32, u32),
    Clause(u32, u32, u32),
}

/// The Application view.
pub struct OutlineView {
    /// (project-relative path, absolute path, file name)
    files: Vec<(SharedString, PathBuf, SharedString)>,
    modules: Vec<ModEntry>,
    /// Top-level entries; exactly one hidden slot when there is no model with apps.
    slots: Vec<Slot>,
    /// Whether slot rows are shown (the model has apps).
    show_slots: bool,
    project: Option<ProjectState>,
    spinner_timer: Option<Task<()>>,
    mod_expanded: Vec<bool>,
    fn_expanded: Vec<Vec<bool>>,
    rows: Vec<Row>,
    selected: Option<Row>,
    scroll: UniformListScrollHandle,
    loaded: bool,
    function_count: usize,
    source_name: &'static str,
    index_ms: f64,
}

impl EventEmitter<OutlineEvent> for OutlineView {}

const ROW_H: f32 = 24.;
const INDENT: f32 = 14.;

impl OutlineView {
    /// Empty view (shows "Indexing…").
    pub fn new() -> Self {
        Self {
            files: Vec::new(),
            modules: Vec::new(),
            slots: vec![Slot::other()],
            show_slots: false,
            project: None,
            spinner_timer: None,
            mod_expanded: Vec::new(),
            fn_expanded: Vec::new(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            loaded: false,
            function_count: 0,
            source_name: "",
            index_ms: 0.0,
        }
    }

    /// Forget the current project.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self::new();
        cx.notify();
    }

    /// Number of modules and functions.
    pub fn counts(&self) -> (usize, usize) {
        (self.modules.len(), self.function_count)
    }

    /// Whether the outline has been built.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// How long the last full build took and which source produced it.
    pub fn build_info(&self) -> (&'static str, f64) {
        (self.source_name, self.index_ms)
    }

    /// Replace the outline. `files` are `(project-relative path, absolute path, outline)`.
    pub fn set_outline(
        &mut self,
        files: Vec<(String, PathBuf, FileOutline)>,
        source_name: &'static str,
        index_ms: f64,
        cx: &mut Context<Self>,
    ) {
        self.load(files, source_name, index_ms);
        cx.notify();
    }

    fn load(
        &mut self,
        files: Vec<(String, PathBuf, FileOutline)>,
        source_name: &'static str,
        index_ms: f64,
    ) {
        // Keep expansion state across rebuilds (e.g. after a save), keyed by module name.
        let was = self.capture();
        self.files.clear();
        self.modules.clear();
        self.function_count = 0;
        for (fi, (rel, path, outline)) in files.into_iter().enumerate() {
            for m in outline.modules {
                self.function_count += m.functions.len();
                let functions = m
                    .functions
                    .into_iter()
                    .map(|f| FnEntry {
                        label: if f.arity_min < f.arity {
                            format!("{}/{}..{}", f.name, f.arity_min, f.arity).into()
                        } else {
                            format!("{}/{}", f.name, f.arity).into()
                        },
                        kind: f.kind,
                        clause_label: match f.clauses.len() {
                            1 => SharedString::new_static(""),
                            n => format!("{n} clauses").into(),
                        },
                        clauses: f
                            .clauses
                            .into_iter()
                            .map(|c| (c.line, c.head.into()))
                            .collect(),
                    })
                    .collect();
                self.modules.push(ModEntry {
                    name: m.name.into(),
                    file: fi as u32,
                    line: m.line,
                    slot: 0,
                    is_test: false,
                    functions,
                });
            }
            let base = SharedString::from(rel.rsplit('/').next().unwrap_or(&rel).to_owned());
            self.files.push((rel.into(), path, base));
        }
        self.loaded = true;
        self.source_name = source_name;
        self.index_ms = index_ms;
        self.regroup(was);
    }

    /// Replace the application model (provisional, probed or file mode); `probing`: a probe
    /// is running. Expansion and the tree are kept: only grouping and the header change.
    pub fn set_project(&mut self, model: Arc<ProjectModel>, probing: bool, cx: &mut Context<Self>) {
        let since = match &self.project {
            Some(p) if probing => p.probing_since.or_else(|| Some(Instant::now())),
            _ if probing => Some(Instant::now()),
            _ => None,
        };
        if since.is_some() && self.spinner_timer.is_none() {
            // Re-render when the spinner may appear.
            self.spinner_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SPINNER_DELAY).await;
                this.update(cx, |this, cx| {
                    this.spinner_timer = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        self.apply_project(model, since);
        cx.notify();
    }

    fn apply_project(&mut self, model: Arc<ProjectModel>, since: Option<Instant>) {
        let same = self.project.as_ref().is_some_and(|p| p.model == model);
        self.project = Some(ProjectState::new(model, since));
        if !same {
            let was = self.capture();
            self.regroup(was);
        }
    }

    fn capture(&self) -> Expansion {
        let mut modules: Vec<(SharedString, Vec<SharedString>)> = self
            .modules
            .iter()
            .zip(&self.mod_expanded)
            .zip(&self.fn_expanded)
            .filter(|((_, open), fns)| **open || fns.iter().any(|f| *f))
            .map(|((m, _), fns)| {
                let open_fns = m
                    .functions
                    .iter()
                    .zip(fns)
                    .filter(|(_, o)| **o)
                    .map(|(f, _)| f.label.clone())
                    .collect();
                (m.name.clone(), open_fns)
            })
            .collect();
        modules.sort_by(|a, b| a.0.cmp(&b.0));
        // The hidden slot of a view without apps is not carried over: its defaults would
        // expand "Other files" once the model arrives.
        let slots = self
            .slots
            .iter()
            .filter(|_| self.show_slots)
            .map(|s| (s.dir.clone(), s.expanded, s.groups))
            .collect();
        Expansion { modules, slots }
    }

    /// Rebuilds slots from the model, assigns each module to its app and Modules/Tests,
    /// sorts, and restores `was`.
    fn regroup(&mut self, was: Expansion) {
        let model = self.project.as_ref().map(|p| p.model.clone());
        let apps: &[App] = model.as_ref().map_or(&[], |m| &m.apps);
        let root = model.as_ref().map(|m| m.root.as_path());
        self.slots = apps.iter().map(|a| Slot::app(a, root)).collect();
        self.show_slots = !self.slots.is_empty();
        let other = self.slots.len() as u32;
        let mut other_used = false;
        for m in &mut self.modules {
            let (rel, path, _) = &self.files[m.file as usize];
            let app = model
                .as_ref()
                .and_then(|md| md.app_for(path))
                .and_then(|a| apps.iter().position(|b| b.dir == a.dir));
            m.slot = match app {
                Some(i) => i as u32,
                None => {
                    other_used = true;
                    other
                }
            };
            m.is_test = match app {
                Some(i) => {
                    self.slots[i].test_dirs.iter().any(|d| path.starts_with(d))
                        || rel.ends_with("_test.exs")
                }
                None => is_test_path(rel),
            };
        }
        if other_used || self.slots.is_empty() {
            self.slots.push(Slot::other());
        }
        for (i, s) in self.slots.iter_mut().enumerate() {
            match was.slots.iter().find(|w| w.0 == s.dir) {
                Some(w) => (s.expanded, s.groups) = (w.1, w.2),
                // A single app opens expanded; an umbrella's apps start collapsed.
                None => s.expanded = i == 0 && apps.len() <= 1,
            }
        }
        self.modules
            .sort_by(|a, b| (a.slot, a.is_test, &a.name).cmp(&(b.slot, b.is_test, &b.name)));
        self.mod_expanded = vec![false; self.modules.len()];
        self.fn_expanded = self
            .modules
            .iter()
            .map(|m| vec![false; m.functions.len()])
            .collect();
        for (mi, m) in self.modules.iter().enumerate() {
            if let Ok(w) = was.modules.binary_search_by(|e| e.0.cmp(&m.name)) {
                self.mod_expanded[mi] = true;
                for (fi, f) in m.functions.iter().enumerate() {
                    self.fn_expanded[mi][fi] = was.modules[w].1.contains(&f.label);
                }
            }
        }
        // Indices moved: drop the selection rather than point at another entry.
        self.selected = None;
        self.rebuild_rows();
    }

    /// All modules and functions, for go-to-symbol.
    pub fn symbols(&self) -> Vec<Symbol> {
        let mut out = Vec::with_capacity(self.modules.len() + self.function_count);
        for m in &self.modules {
            let (rel, path, _) = &self.files[m.file as usize];
            out.push(Symbol {
                label: m.name.clone(),
                detail: format!("{rel}:{}", m.line + 1).into(),
                path: path.clone(),
                line: m.line,
                kind: None,
            });
            for f in &m.functions {
                let line = f.clauses.first().map_or(m.line, |c| c.0);
                out.push(Symbol {
                    label: format!("{}.{}", m.name, f.label).into(),
                    detail: format!("{rel}:{}", line + 1).into(),
                    path: path.clone(),
                    line,
                    kind: Some(f.kind),
                });
            }
        }
        out
    }

    /// Modules are sorted by (slot, is_test, name), so each group is one contiguous range.
    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let mut at = 0;
        for (si, slot) in self.slots.iter().enumerate() {
            let si = si as u32;
            let end = at + self.modules[at..].partition_point(|m| m.slot == si);
            if self.show_slots {
                if slot.dir.is_none() && at == end {
                    continue; // "Other files" with nothing in it
                }
                self.rows.push(Row::Slot(si));
                if !slot.expanded {
                    at = end;
                    continue;
                }
            }
            let split = at + self.modules[at..end].partition_point(|m| !m.is_test);
            for (is_test, range) in [(false, at..split), (true, split..end)] {
                if range.is_empty() {
                    continue;
                }
                self.rows.push(Row::Group(si, is_test));
                if !slot.groups[is_test as usize] {
                    continue;
                }
                for mi in range {
                    self.rows.push(Row::Module(mi as u32));
                    if !self.mod_expanded[mi] {
                        continue;
                    }
                    for (fi, f) in self.modules[mi].functions.iter().enumerate() {
                        self.rows.push(Row::Function(mi as u32, fi as u32));
                        if self.fn_expanded[mi][fi] && f.clauses.len() > 1 {
                            for ci in 0..f.clauses.len() {
                                self.rows.push(Row::Clause(mi as u32, fi as u32, ci as u32));
                            }
                        }
                    }
                }
            }
            at = end;
        }
    }

    fn jump(&self, mi: u32, line: u32, cx: &mut Context<Self>) {
        let m = &self.modules[mi as usize];
        cx.emit(OutlineEvent::Jump(
            self.files[m.file as usize].1.clone(),
            line,
        ));
    }

    fn click(&mut self, row: Row, cx: &mut Context<Self>) {
        self.selected = Some(row);
        match row {
            Row::Slot(si) => {
                let s = &mut self.slots[si as usize];
                s.expanded = !s.expanded;
                self.rebuild_rows();
            }
            Row::Group(si, t) => {
                let g = &mut self.slots[si as usize].groups[t as usize];
                *g = !*g;
                self.rebuild_rows();
            }
            Row::Module(mi) => {
                self.mod_expanded[mi as usize] = !self.mod_expanded[mi as usize];
                self.rebuild_rows();
                self.jump(mi, self.modules[mi as usize].line, cx);
            }
            Row::Function(mi, fi) => {
                let f = &self.modules[mi as usize].functions[fi as usize];
                let line = f.clauses[0].0;
                if f.clauses.len() > 1 {
                    let e = &mut self.fn_expanded[mi as usize][fi as usize];
                    *e = !*e;
                    self.rebuild_rows();
                }
                self.jump(mi, line, cx);
            }
            Row::Clause(mi, fi, ci) => {
                let line = self.modules[mi as usize].functions[fi as usize].clauses[ci as usize].0;
                self.jump(mi, line, cx);
            }
        }
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, sel_bg, hover_bg) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
        );
        let (c_mod, c_def, c_defp, c_macro) = (
            theme.cyan,
            theme.blue,
            theme.muted_foreground,
            theme.magenta,
        );
        let mono = theme.mono_font_family.clone();
        let c_app = theme.green;
        let s = self.show_slots as usize;
        range
            .filter_map(|ix| {
                let row = *self.rows.get(ix)?;
                let selected = self.selected == Some(row);
                let (depth, chevron, badge, badge_color, label, detail, detail_mono): (
                    usize,
                    Option<bool>,
                    &'static str,
                    Hsla,
                    SharedString,
                    SharedString,
                    bool,
                ) = match row {
                    Row::Slot(si) => {
                        let slot = &self.slots[si as usize];
                        (
                            0,
                            Some(slot.expanded),
                            if slot.dir.is_some() { "A" } else { "" },
                            c_app,
                            slot.name.clone(),
                            slot.detail.clone(),
                            false,
                        )
                    }
                    Row::Group(si, t) => (
                        s,
                        Some(self.slots[si as usize].groups[t as usize]),
                        "",
                        fg,
                        SharedString::new_static(if t { "Tests" } else { "Modules" }),
                        SharedString::new_static(""),
                        false,
                    ),
                    Row::Module(mi) => {
                        let m = &self.modules[mi as usize];
                        (
                            1 + s,
                            Some(self.mod_expanded[mi as usize]),
                            "M",
                            c_mod,
                            m.name.clone(),
                            self.files[m.file as usize].2.clone(),
                            false,
                        )
                    }
                    Row::Function(mi, fi) => {
                        let f = &self.modules[mi as usize].functions[fi as usize];
                        let multi = f.clauses.len() > 1;
                        let (b, c) = match f.kind {
                            DefKind::Def | DefKind::Defdelegate => ("f", c_def),
                            DefKind::Defp => ("p", c_defp),
                            DefKind::Defmacro | DefKind::Defmacrop => ("m", c_macro),
                            DefKind::Defguard | DefKind::Defguardp => ("g", c_macro),
                        };
                        (
                            2 + s,
                            multi.then_some(self.fn_expanded[mi as usize][fi as usize]),
                            b,
                            c,
                            f.label.clone(),
                            f.clause_label.clone(),
                            false,
                        )
                    }
                    Row::Clause(mi, fi, ci) => {
                        let (line, head) =
                            &self.modules[mi as usize].functions[fi as usize].clauses[ci as usize];
                        let _ = line;
                        (
                            3 + s,
                            None,
                            "",
                            fg,
                            head.clone(),
                            SharedString::new_static(""),
                            true,
                        )
                    }
                };
                let guessed = match row {
                    Row::Slot(si) => self.slots[si as usize].guessed.clone(),
                    _ => None,
                };
                Some(
                    div()
                        .id(("ol", ix))
                        .h(px(ROW_H))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(px(6. + depth as f32 * INDENT))
                        .pr_2()
                        .text_sm()
                        .text_color(fg)
                        .when(selected, |d| d.bg(sel_bg))
                        .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
                        .child(div().w(px(14.)).flex_none().children(chevron.map(|open| {
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(muted)
                        })))
                        .when(!badge.is_empty(), |d| {
                            d.child(
                                div()
                                    .w(px(16.))
                                    .flex_none()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(badge_color)
                                    .child(badge),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(detail_mono, |d| {
                                    d.font_family(mono.clone()).text_xs().text_color(muted)
                                })
                                .when(matches!(row, Row::Group(..) | Row::Slot(_)), |d| {
                                    d.font_weight(FontWeight::SEMIBOLD)
                                })
                                .child(label),
                        )
                        .when(guessed.is_some(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("guessed"),
                            )
                        })
                        .when_some(guessed, |d, text| {
                            d.tooltip(move |window, cx| {
                                Tooltip::new(text.clone()).build(window, cx)
                            })
                        })
                        .when(!detail.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(120.))
                                    .pl_2()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(detail),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.click(row, cx)))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for OutlineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, accent_fg) = (theme.muted_foreground, theme.border, theme.yellow);
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(muted)
            .border_b_1()
            .border_color(border)
            .child(if self.loaded {
                format!(
                    "{} modules · {} functions",
                    self.modules.len(),
                    self.function_count
                )
            } else {
                "Indexing…".to_owned()
            })
            .child(
                div()
                    .ml_auto()
                    .px_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(accent_fg)
                    .text_color(accent_fg)
                    .child(adapter::ORIGIN_LABEL),
            );
        let state = self.render_project_state(cx);
        let body = if self.loaded && self.modules.is_empty() && !self.show_slots {
            div()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child("No Elixir modules found")
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "outline-rows",
                        self.rows.len(),
                        cx.processor(Self::render_rows),
                    )
                    .size_full()
                    .py_1()
                    .track_scroll(&self.scroll),
                )
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(state)
            .child(body)
    }
}

impl OutlineView {
    /// The model's state line under the header (ADR 0135): origin label or spinner, the
    /// no-`mix.exs` candidates, or the probe-failed warning with Show details / Retry.
    fn render_project_state(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.project.as_ref()?;
        let theme = cx.theme();
        let (muted, border, warn) = (theme.muted_foreground, theme.border, theme.warning);
        let line = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(muted)
            .border_b_1()
            .border_color(border);
        if let Some((message, detail)) = &p.error {
            let (message, detail) = (message.clone(), detail.clone());
            let m2 = message.clone();
            return Some(
                line.flex_col()
                    .items_start()
                    .child(p.label.clone())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap_1()
                            .text_color(warn)
                            .child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warn))
                            .child(div().flex_1().min_w_0().child(message)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("probe-details")
                                    .label("Show details")
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(OutlineEvent::ProbeDetails(
                                            m2.clone(),
                                            detail.clone(),
                                        ))
                                    })),
                            )
                            .child(
                                Button::new("probe-retry")
                                    .label("Retry")
                                    .ghost()
                                    .xsmall()
                                    .on_click(
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(OutlineEvent::RetryProbe)
                                        }),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if matches!(
            p.model.origin,
            Origin::FileMode(FileModeReason::NoMixProject { .. })
        ) {
            let mut col = line
                .flex_col()
                .items_start()
                .child("No mix.exs in this folder.");
            for (i, (path, label)) in p.candidates.iter().enumerate() {
                let path = path.clone();
                col = col.child(
                    Button::new(("open-candidate", i))
                        .label(label.clone())
                        .link()
                        .xsmall()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(OutlineEvent::OpenFolder(path.clone()))
                        })),
                );
            }
            return Some(col.into_any_element());
        }
        let spinning = p
            .probing_since
            .is_some_and(|t| t.elapsed() >= SPINNER_DELAY);
        Some(if spinning {
            line.child(Spinner::new().xsmall().color(muted))
                .child("Reading project with Mix…")
                .into_any_element()
        } else {
            line.child(p.label.clone()).into_any_element()
        })
    }
}

impl Slot {
    fn other() -> Self {
        Slot {
            name: SharedString::new_static("Other files"),
            detail: SharedString::new_static(""),
            dir: None,
            guessed: None,
            test_dirs: Vec::new(),
            expanded: true,
            groups: [true, false],
        }
    }

    fn app(a: &App, root: Option<&Path>) -> Self {
        let mut guesses = Vec::new();
        if !a.name_declared {
            guesses.push("the name (from the folder)");
        }
        if !a.paths_exact {
            guesses.push("the source and test paths");
        }
        if !a.deps_exact {
            guesses.push("the dependencies");
        }
        let detail = match (&a.version, root.and_then(|r| a.dir.strip_prefix(r).ok())) {
            (Some(v), _) => SharedString::from(v.clone()),
            (None, Some(rel)) if !rel.as_os_str().is_empty() => {
                rel.to_string_lossy().replace('\\', "/").into()
            }
            _ => SharedString::new_static(""),
        };
        Slot {
            name: a.name.clone().into(),
            detail,
            dir: Some(a.dir.clone()),
            guessed: (!guesses.is_empty()).then(|| {
                format!(
                    "Read from files without running mix.exs; guessed: {}.",
                    guesses.join(", ")
                )
                .into()
            }),
            test_dirs: a.test_dirs().collect(),
            expanded: false,
            groups: [true, false],
        }
    }
}

impl ProjectState {
    fn new(model: Arc<ProjectModel>, probing_since: Option<Instant>) -> Self {
        let label = match &model.origin {
            Origin::Probed => {
                let env = model.probe.as_ref().map_or("dev", |f| f.mix_env.as_str());
                SharedString::from(format!("Mix · {env}"))
            }
            _ => SharedString::new_static("Provisional · read from files"),
        };
        let candidates = match &model.origin {
            Origin::FileMode(FileModeReason::NoMixProject { candidates }) => candidates
                .iter()
                .map(|c| {
                    let name = c.file_name().map_or_else(
                        || c.to_string_lossy().into_owned(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    (c.clone(), SharedString::from(format!("Open {name}")))
                })
                .collect(),
            _ => Vec::new(),
        };
        let error = match &model.origin {
            Origin::FileMode(FileModeReason::ProbeFailed(e)) => {
                Some((e.to_string().into(), e.detail().to_owned().into()))
            }
            _ => None,
        };
        ProjectState {
            model,
            probing_since,
            label,
            candidates,
            error,
        }
    }
}

/// Without an application model: test files by path convention.
fn is_test_path(rel: &str) -> bool {
    rel.starts_with("test/") || rel.contains("/test/") || rel.ends_with("_test.exs")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use ide_mix::project::{App, FileModeReason, Origin, ProjectModel};

    use super::adapter::{ClauseItem, DefKind, FileOutline, FunctionItem, ModuleItem};
    use super::{OutlineView, Row};

    fn file(root: &Path, rel: &str, module: &str) -> (String, PathBuf, FileOutline) {
        let f = FunctionItem {
            name: "run".into(),
            arity: 0,
            arity_min: 0,
            kind: DefKind::Def,
            clauses: vec![ClauseItem {
                line: 1,
                head: "run()".into(),
            }],
        };
        let outline = FileOutline {
            modules: vec![ModuleItem {
                name: module.into(),
                line: 0,
                functions: vec![f],
            }],
        };
        (rel.into(), root.join(rel), outline)
    }

    fn app(root: &Path, name: &str, exact: bool) -> App {
        App {
            name: name.into(),
            name_declared: exact,
            dir: root.join("apps").join(name),
            version: Some("0.1.0".into()),
            source_paths: vec!["lib".into()],
            erlang_paths: Vec::new(),
            test_paths: vec!["test".into()],
            paths_exact: exact,
            deps: Vec::new(),
            deps_exact: exact,
        }
    }

    fn umbrella(root: &Path, origin: Origin) -> Arc<ProjectModel> {
        let exact = origin == Origin::Probed;
        Arc::new(ProjectModel {
            root: root.into(),
            origin,
            umbrella: true,
            apps_path: Some("apps".into()),
            apps: vec![app(root, "ledger", exact), app(root, "notify", exact)],
            probe: None,
        })
    }

    fn labels(v: &OutlineView) -> Vec<String> {
        v.rows
            .iter()
            .map(|r| match *r {
                Row::Slot(s) => format!("app {}", v.slots[s as usize].name),
                Row::Group(_, t) => if t { "Tests" } else { "Modules" }.to_owned(),
                Row::Module(m) => format!("mod {}", v.modules[m as usize].name),
                Row::Function(m, f) => {
                    format!("fn {}", v.modules[m as usize].functions[f as usize].label)
                }
                Row::Clause(..) => "clause".to_owned(),
            })
            .collect()
    }

    fn row_of(v: &OutlineView, label: &str) -> Row {
        let i = labels(v).iter().position(|l| l == label).unwrap();
        v.rows[i]
    }

    #[test]
    fn modules_group_by_app_and_keep_expansion_from_provisional_to_probed() {
        let root = Path::new("/p");
        let mut v = OutlineView::new();
        v.load(
            vec![
                file(root, "apps/ledger/lib/ledger.ex", "Ledger"),
                file(root, "apps/ledger/test/ledger_test.exs", "LedgerTest"),
                file(root, "apps/notify/lib/notify.ex", "Notify"),
                file(root, "mix.exs", "Umbrella.MixProject"),
            ],
            "test",
            0.0,
        );
        // No model yet: the flat Modules / Tests grouping.
        assert_eq!(
            labels(&v),
            [
                "Modules",
                "mod Ledger",
                "mod Notify",
                "mod Umbrella.MixProject",
                "Tests"
            ]
        );

        v.apply_project(umbrella(root, Origin::Provisional), None);
        assert_eq!(
            labels(&v),
            ["app ledger", "app notify", "app Other files"],
            "umbrella apps and other files start collapsed"
        );
        assert!(v.slots[0].guessed.as_ref().unwrap().contains("guessed"));
        let ledger = row_of(&v, "app ledger");
        v.rebuild_rows();
        let Row::Slot(si) = ledger else { panic!() };
        v.slots[si as usize].expanded = true;
        v.slots[si as usize].groups = [true, true];
        v.rebuild_rows();
        assert_eq!(
            labels(&v),
            [
                "app ledger",
                "Modules",
                "mod Ledger",
                "Tests",
                "mod LedgerTest",
                "app notify",
                "app Other files"
            ]
        );
        let Row::Module(mi) = row_of(&v, "mod Ledger") else {
            panic!()
        };
        v.mod_expanded[mi as usize] = true;
        v.rebuild_rows();

        // The probe answers: same apps, exact facts. Nothing collapses.
        let before = labels(&v);
        v.apply_project(umbrella(root, Origin::Probed), None);
        assert_eq!(labels(&v), before);
        assert!(v.slots.iter().all(|s| s.guessed.is_none()));
        assert_eq!(
            v.project.as_ref().unwrap().label.as_ref(),
            "Mix · dev",
            "probed label"
        );

        // A failed re-probe keeps the provisional apps and shows the error.
        let failed = (*umbrella(root, Origin::Provisional))
            .clone()
            .into_file_mode(ide_mix::ProbeError::NoElixir);
        v.apply_project(Arc::new(failed), None);
        assert_eq!(labels(&v), before);
        let p = v.project.as_ref().unwrap();
        assert!(p.error.as_ref().unwrap().0.contains("Elixir"));
        assert_eq!(p.label.as_ref(), "Provisional · read from files");
    }

    #[test]
    fn single_app_opens_expanded_and_no_mix_project_offers_candidates() {
        let root = Path::new("/s");
        let mut v = OutlineView::new();
        v.load(
            vec![
                file(root, "lib/a.ex", "A"),
                file(root, "test/a_test.exs", "ATest"),
            ],
            "test",
            0.0,
        );
        let mut one = app(root, "a", true);
        one.dir = root.into();
        let model = ProjectModel {
            root: root.into(),
            origin: Origin::Provisional,
            umbrella: false,
            apps_path: None,
            apps: vec![one],
            probe: None,
        };
        v.apply_project(Arc::new(model), None);
        assert_eq!(labels(&v), ["app a", "Modules", "mod A", "Tests"]);

        let none = ProjectModel {
            root: root.into(),
            origin: Origin::FileMode(FileModeReason::NoMixProject {
                candidates: vec![root.join("server")],
            }),
            umbrella: false,
            apps_path: None,
            apps: Vec::new(),
            probe: None,
        };
        v.apply_project(Arc::new(none), None);
        assert_eq!(labels(&v), ["Modules", "mod A", "Tests"]);
        let p = v.project.as_ref().unwrap();
        assert_eq!(p.candidates[0].1.as_ref(), "Open server");
    }
}
