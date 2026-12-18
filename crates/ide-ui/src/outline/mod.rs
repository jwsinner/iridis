//! Application view (spec §3.2, NV-01): Modules and Tests → modules → functions/arity (with
//! clause counts) → clauses, all labeled *syntactic*. Click jumps to the line.
//!
//! Facts come only through [`adapter`]; this module is presentation. Rows are a flat `Vec<Row>`
//! rebuilt on expand/collapse, rendered with `uniform_list`; labels are `SharedString`s built
//! once per outline update.

pub mod adapter;

use std::path::PathBuf;

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use adapter::{DefKind, FileOutline};

/// Emitted when the user picks an entry.
pub enum OutlineEvent {
    /// Open `path` at 0-based `line`.
    Jump(PathBuf, u32),
}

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
    is_test: bool,
    functions: Vec<FnEntry>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Group(bool),
    Module(u32),
    Function(u32, u32),
    Clause(u32, u32, u32),
}

/// The Application view.
pub struct OutlineView {
    /// (project-relative path, absolute path, file name)
    files: Vec<(SharedString, PathBuf, SharedString)>,
    modules: Vec<ModEntry>,
    group_expanded: [bool; 2],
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
            group_expanded: [true, false],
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
        // Keep expansion state across rebuilds (e.g. after a save), keyed by module name.
        let mut was_expanded: Vec<(SharedString, Vec<SharedString>)> = self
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
        was_expanded.sort_by(|a, b| a.0.cmp(&b.0));
        let selected_lost = self.selected.is_some();
        self.files.clear();
        self.modules.clear();
        self.function_count = 0;
        for (fi, (rel, path, outline)) in files.into_iter().enumerate() {
            let is_test = rel.starts_with("test/") || rel.ends_with("_test.exs");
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
                    is_test,
                    functions,
                });
            }
            let base = SharedString::from(rel.rsplit('/').next().unwrap_or(&rel).to_owned());
            self.files.push((rel.into(), path, base));
        }
        self.modules.sort_by(|a, b| a.name.cmp(&b.name));
        self.mod_expanded = vec![false; self.modules.len()];
        self.fn_expanded = self
            .modules
            .iter()
            .map(|m| vec![false; m.functions.len()])
            .collect();
        for (mi, m) in self.modules.iter().enumerate() {
            if let Ok(w) = was_expanded.binary_search_by(|e| e.0.cmp(&m.name)) {
                self.mod_expanded[mi] = true;
                for (fi, f) in m.functions.iter().enumerate() {
                    self.fn_expanded[mi][fi] = was_expanded[w].1.contains(&f.label);
                }
            }
        }
        if selected_lost {
            self.selected = None;
        }
        self.loaded = true;
        self.source_name = source_name;
        self.index_ms = index_ms;
        self.rebuild_rows();
        cx.notify();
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

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        for (g, is_test) in [(0usize, false), (1, true)] {
            if !self.modules.iter().any(|m| m.is_test == is_test) {
                continue;
            }
            self.rows.push(Row::Group(is_test));
            if !self.group_expanded[g] {
                continue;
            }
            for (mi, m) in self
                .modules
                .iter()
                .enumerate()
                .filter(|(_, m)| m.is_test == is_test)
            {
                self.rows.push(Row::Module(mi as u32));
                if !self.mod_expanded[mi] {
                    continue;
                }
                for (fi, f) in m.functions.iter().enumerate() {
                    self.rows.push(Row::Function(mi as u32, fi as u32));
                    if self.fn_expanded[mi][fi] && f.clauses.len() > 1 {
                        for ci in 0..f.clauses.len() {
                            self.rows.push(Row::Clause(mi as u32, fi as u32, ci as u32));
                        }
                    }
                }
            }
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
            Row::Group(t) => {
                let g = t as usize;
                self.group_expanded[g] = !self.group_expanded[g];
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
                    Row::Group(t) => (
                        0,
                        Some(self.group_expanded[t as usize]),
                        "",
                        fg,
                        SharedString::new_static(if t { "Tests" } else { "Modules" }),
                        SharedString::new_static(""),
                        false,
                    ),
                    Row::Module(mi) => {
                        let m = &self.modules[mi as usize];
                        (
                            1,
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
                            2,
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
                            3,
                            None,
                            "",
                            fg,
                            head.clone(),
                            SharedString::new_static(""),
                            true,
                        )
                    }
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
                                .when(matches!(row, Row::Group(_)), |d| {
                                    d.font_weight(FontWeight::SEMIBOLD)
                                })
                                .child(label),
                        )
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
        let body = if self.loaded && self.modules.is_empty() {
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
            .child(body)
    }
}
