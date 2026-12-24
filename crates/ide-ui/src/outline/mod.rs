//! Application view (spec §3.2, NV-01; C-03): applications → Modules and Tests → modules →
//! functions/arity (with clause counts) → clauses, labelled *syntactic*, plus what Expert
//! reports that the source does not show, labelled *macro*. Selecting an entry opens its
//! source.
//!
//! The data is an immutable [`BrowserModel`] built off the UI thread from the workspace
//! index (ADR 0420) and swapped in by pointer ([`OutlineView::set_model`]); this view keeps
//! only the user's expansion (by app directory, module name and function label, so it
//! survives every swap), the filter and the selection, and flattens them into a row list
//! rendered with `uniform_list`. Nothing is allocated per frame: labels are built with the
//! model. A module's clauses come from parsing its file the first time it is expanded
//! ([`OutlineEvent::NeedDetail`], ADR 0421).
//!
//! The header line says which application model is shown (provisional, Mix, file mode)
//! and offers its actions (ADR 0135).

pub mod adapter;

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use adapter::DefKind;
use ide_mix::project::{FileModeReason, Origin, ProjectModel};

use crate::app_browser::model::{self, BrowserModel, Expansion, Filter, Origin as From, Row};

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
    /// A module of this file was expanded and its clauses are not known yet: parse it.
    NeedDetail(PathBuf),
    /// The header's Generate button (C-17).
    Generate,
}

/// The spinner for a running probe appears only after this, so a fast probe never flashes
/// (ADR 0135).
const SPINNER_DELAY: Duration = Duration::from_millis(150);

actions!(
    app_browser,
    [Up, Down, Left, Right, Open, FocusFilter, ClearFilter]
);

/// Key bindings (context `AppBrowser` for the rows, `AppBrowserFilter` for the filter).
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("AppBrowser");
    cx.bind_keys([
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("enter", Open, ctx),
        KeyBinding::new("escape", ClearFilter, ctx),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
            FocusFilter,
            ctx,
        ),
        KeyBinding::new("down", Down, Some("AppBrowserFilter")),
        KeyBinding::new("escape", ClearFilter, Some("AppBrowserFilter")),
    ]);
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

/// A row's identity across model swaps (for keeping the selection).
#[derive(Clone, PartialEq, Eq)]
enum Key {
    Slot(Option<PathBuf>),
    Group(Option<PathBuf>, bool),
    Module(SharedString),
    Function(SharedString, SharedString),
    Clause(SharedString, SharedString, u32),
}

/// The Application view.
pub struct OutlineView {
    model: Arc<BrowserModel>,
    /// A model from the index was set.
    loaded: bool,
    expansion: Expansion,
    filter: Filter,
    filter_input: Entity<InputState>,
    project: Option<ProjectState>,
    spinner_timer: Option<Task<()>>,
    rows: Vec<Row>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OutlineEvent> for OutlineView {}

const ROW_H: f32 = 24.;
const INDENT: f32 = 14.;

impl OutlineView {
    /// Empty view (shows "Indexing…").
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter modules and functions"));
        let subs = vec![cx.subscribe_in(
            &filter_input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let text = input.read(cx).value();
                    this.set_filter(&text, cx);
                }
                InputEvent::PressEnter { .. } => {
                    // To the first entry below the groups.
                    this.selected = this
                        .rows
                        .iter()
                        .position(|r| matches!(r, Row::Module(_) | Row::Function(_)));
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
                _ => {}
            },
        )];
        Self {
            model: Arc::new(BrowserModel::default()),
            loaded: false,
            expansion: Expansion::default(),
            filter: Filter::default(),
            filter_input,
            project: None,
            spinner_timer: None,
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The rows' focus handle.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Forget the current project.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model = Arc::new(BrowserModel::default());
        self.loaded = false;
        self.expansion = Expansion::default();
        self.project = None;
        self.rows.clear();
        self.selected = None;
        if !self.filter.is_empty() {
            self.filter = Filter::default();
            self.filter_input
                .update(cx, |i, cx| i.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Whether a model from the index is shown.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The model shown.
    pub fn model(&self) -> &Arc<BrowserModel> {
        &self.model
    }

    /// Swaps in a new model: expansion and the selected entry are kept by name.
    pub fn set_model(
        &mut self,
        model: Arc<BrowserModel>,
        cx: &mut Context<Self>,
    ) -> Arc<BrowserModel> {
        let key = self
            .selected
            .and_then(|i| self.rows.get(i))
            .map(|r| self.key(*r));
        let old = std::mem::replace(&mut self.model, model);
        self.loaded = true;
        self.rebuild_rows();
        self.selected = key.and_then(|k| self.rows.iter().position(|r| self.key(*r) == k));
        cx.notify();
        old
    }

    fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        let f = Filter::new(text);
        if f.all == self.filter.all {
            return;
        }
        self.filter = f;
        self.rebuild_rows();
        self.selected = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Replace the application model (provisional, probed or file mode) for the header;
    /// `probing`: a probe is running. The tree regroups when the workspace rebuilds the
    /// browser model with it.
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
        self.project = Some(ProjectState::new(model, since));
        cx.notify();
    }

    fn rebuild_rows(&mut self) {
        let mut rows = std::mem::take(&mut self.rows);
        model::flatten(&self.model, &self.expansion, &self.filter, &mut rows);
        self.rows = rows;
    }

    fn key(&self, row: Row) -> Key {
        let m = &self.model;
        match row {
            Row::Slot(s) => Key::Slot(m.slots[s as usize].dir.clone()),
            Row::Group(s, t) => Key::Group(m.slots[s as usize].dir.clone(), t),
            Row::Module(i) => Key::Module(m.modules[i as usize].name.clone()),
            Row::Function(f) => {
                let f = &m.functions[f as usize];
                Key::Function(m.modules[f.module as usize].name.clone(), f.label.clone())
            }
            Row::Clause(f, c) => {
                let f = &m.functions[f as usize];
                Key::Clause(
                    m.modules[f.module as usize].name.clone(),
                    f.label.clone(),
                    c - f.clause_start,
                )
            }
        }
    }

    /// Whether `row` is open (`None`: it cannot open).
    fn is_open(&self, row: Row) -> Option<bool> {
        let m = &self.model;
        match row {
            Row::Slot(s) => Some(self.expansion.slot(m, s).0),
            Row::Group(s, t) => Some(self.expansion.slot(m, s).1[t as usize]),
            Row::Module(i) => Some(self.expansion.modules.contains(&m.modules[i as usize].name)),
            Row::Function(fi) => {
                let f = &m.functions[fi as usize];
                (f.clause_count() > 1).then(|| {
                    let mn = &m.modules[f.module as usize].name;
                    self.expansion
                        .functions
                        .contains(&(mn.clone(), f.label.clone()))
                })
            }
            Row::Clause(..) => None,
        }
    }

    /// Opens or closes `row`; asks for the clauses of a module opened for the first time.
    fn toggle(&mut self, row: Row, cx: &mut Context<Self>) {
        let Some(open) = self.is_open(row) else {
            return;
        };
        let m = self.model.clone();
        match row {
            Row::Slot(s) | Row::Group(s, _) => {
                let dir = m.slots[s as usize].dir.clone();
                let mut st = self.expansion.slot(&m, s);
                match row {
                    Row::Slot(_) => st.0 = !open,
                    Row::Group(_, t) => st.1[t as usize] = !open,
                    _ => {}
                }
                self.expansion.slots.insert(dir, st);
            }
            Row::Module(i) => {
                let md = &m.modules[i as usize];
                if open {
                    self.expansion.modules.remove(&md.name);
                } else {
                    self.expansion.modules.insert(md.name.clone());
                    if !md.detailed && md.origin == From::Syntactic {
                        cx.emit(OutlineEvent::NeedDetail(
                            m.files[md.file as usize].path.clone(),
                        ));
                    }
                }
            }
            Row::Function(fi) => {
                let f = &m.functions[fi as usize];
                let k = (m.modules[f.module as usize].name.clone(), f.label.clone());
                if open {
                    self.expansion.functions.remove(&k);
                } else {
                    self.expansion.functions.insert(k);
                }
            }
            Row::Clause(..) => {}
        }
        let key = self
            .selected
            .and_then(|i| self.rows.get(i))
            .map(|r| self.key(*r));
        self.rebuild_rows();
        self.selected = key.and_then(|k| self.rows.iter().position(|r| self.key(*r) == k));
    }

    /// Where `row` points: (file, line).
    fn target(&self, row: Row) -> Option<(PathBuf, u32)> {
        let m = &self.model;
        let at = |mi: u32, line: u32| {
            (
                m.files[m.modules[mi as usize].file as usize].path.clone(),
                line,
            )
        };
        match row {
            Row::Module(i) => Some(at(i, m.modules[i as usize].line)),
            Row::Function(fi) => {
                let f = &m.functions[fi as usize];
                Some(at(f.module, f.line))
            }
            Row::Clause(fi, ci) => {
                let f = &m.functions[fi as usize];
                Some(at(f.module, m.clauses[ci as usize].line))
            }
            Row::Slot(_) | Row::Group(..) => None,
        }
    }

    fn click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(&row) = self.rows.get(ix) else {
            return;
        };
        self.selected = Some(ix);
        self.toggle(row, cx);
        if let Some((path, line)) = self.target(row) {
            cx.emit(OutlineEvent::Jump(path, line));
        }
        cx.notify();
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let ix = ix.min(self.rows.len() - 1);
        self.selected = Some(ix);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn on_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        let ix = self.selected.map_or(0, |i| i.saturating_sub(1));
        self.select(ix, cx);
    }

    fn on_down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            // From the filter: into the list.
            window.focus(&self.focus, cx);
            self.select(0, cx);
            return;
        }
        let ix = self.selected.map_or(0, |i| i + 1);
        self.select(ix, cx);
    }

    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        let row = self.rows[ix];
        if self.is_open(row) == Some(true) {
            self.toggle(row, cx);
            cx.notify();
            return;
        }
        // To the parent: the nearest row above with a smaller depth.
        let d = self.depth(row);
        if let Some(p) = (0..ix).rev().find(|&i| self.depth(self.rows[i]) < d) {
            self.select(p, cx);
        }
    }

    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        let row = self.rows[ix];
        match self.is_open(row) {
            Some(false) => {
                self.toggle(row, cx);
                cx.notify();
            }
            Some(true) => self.select(ix + 1, cx),
            None => {}
        }
    }

    fn on_open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        let row = self.rows[ix];
        match self.target(row) {
            Some((path, line)) => cx.emit(OutlineEvent::Jump(path, line)),
            None => {
                self.toggle(row, cx);
                cx.notify();
            }
        }
    }

    fn on_focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_input.update(cx, |i, cx| i.focus(window, cx));
    }

    fn on_clear_filter(&mut self, _: &ClearFilter, window: &mut Window, cx: &mut Context<Self>) {
        // Escape on the rows with no filter goes on to the navigator's: back to the editor
        // (ADR 1020).
        if self.filter.is_empty() && self.focus.is_focused(window) {
            cx.propagate();
            return;
        }
        if !self.filter.is_empty() {
            self.filter_input
                .update(cx, |i, cx| i.set_value("", window, cx));
            self.set_filter("", cx);
        }
        window.focus(&self.focus, cx);
    }

    fn depth(&self, row: Row) -> usize {
        let s = self.model.show_slots as usize;
        match row {
            Row::Slot(_) => 0,
            Row::Group(..) => s,
            Row::Module(_) => 1 + s,
            Row::Function(_) => 2 + s,
            Row::Clause(..) => 3 + s,
        }
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, sel_bg, hover_bg, ring) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
            theme.ring,
        );
        let (c_mod, c_def, c_defp, c_macro, c_app, c_gen) = (
            theme.cyan,
            theme.blue,
            theme.muted_foreground,
            theme.magenta,
            theme.green,
            theme.yellow,
        );
        let mono = theme.mono_font_family.clone();
        let focused = self.focus.contains_focused(window, cx);
        let m = self.model.clone();
        range
            .filter_map(|ix| {
                let row = *self.rows.get(ix)?;
                let selected = self.selected == Some(ix);
                let chevron = self.is_open(row);
                let depth = self.depth(row);
                let mut generated = false;
                let mut tip: Option<SharedString> = None;
                let (badge, badge_color, label, detail, mono_label): (
                    &'static str,
                    Hsla,
                    SharedString,
                    SharedString,
                    bool,
                ) = match row {
                    Row::Slot(si) => {
                        let slot = &m.slots[si as usize];
                        tip = slot.guessed.clone();
                        (
                            if slot.dir.is_some() { "A" } else { "" },
                            c_app,
                            slot.name.clone(),
                            slot.detail.clone(),
                            false,
                        )
                    }
                    Row::Group(_, t) => (
                        "",
                        fg,
                        SharedString::new_static(if t { "Tests" } else { "Modules" }),
                        SharedString::new_static(""),
                        false,
                    ),
                    Row::Module(mi) => {
                        let md = &m.modules[mi as usize];
                        generated = md.origin == From::Macro;
                        (
                            "M",
                            c_mod,
                            md.name.clone(),
                            if md.file_hint {
                                m.files[md.file as usize].name.clone()
                            } else {
                                SharedString::new_static("")
                            },
                            false,
                        )
                    }
                    Row::Function(fi) => {
                        let f = &m.functions[fi as usize];
                        generated = f.origin == From::Macro;
                        let (b, c) = match f.kind {
                            DefKind::Def | DefKind::Defdelegate => ("f", c_def),
                            DefKind::Defp => ("p", c_defp),
                            DefKind::Defmacro | DefKind::Defmacrop => ("m", c_macro),
                            DefKind::Defguard | DefKind::Defguardp => ("g", c_macro),
                        };
                        (b, c, f.label.clone(), f.count.clone(), false)
                    }
                    Row::Clause(_, ci) => (
                        "",
                        fg,
                        m.clauses[ci as usize].head.clone(),
                        SharedString::new_static(""),
                        true,
                    ),
                };
                if generated {
                    tip = Some(SharedString::new_static(
                        "Reported by Expert from compilation; not in the source as parsed \
                         (generated by a macro, or written in a way the syntactic index does \
                         not resolve). Opens the macro call.",
                    ));
                }
                let guessed = matches!(row, Row::Slot(_)) && tip.is_some();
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
                        .text_ui()
                        .text_color(fg)
                        .when(selected, |d| d.bg(sel_bg))
                        .when(selected && focused, |d| d.border_1().border_color(ring))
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
                                    .text_small()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(badge_color)
                                    .child(badge),
                            )
                        })
                        // The name keeps its width; the detail (file name, clause count)
                        // takes what is left, at least a few letters, and is cut first.
                        .child(
                            div()
                                .flex_shrink(1.)
                                .min_w_0()
                                .truncate()
                                .when(mono_label, |d| {
                                    d.font_family(mono.clone()).text_small().text_color(muted)
                                })
                                .when(generated, |d| d.italic())
                                .when(matches!(row, Row::Group(..) | Row::Slot(_)), |d| {
                                    d.font_weight(FontWeight::SEMIBOLD)
                                })
                                .child(label),
                        )
                        .when(guessed, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_small()
                                    .text_color(muted)
                                    .child("guessed"),
                            )
                        })
                        .when(generated, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px_1()
                                    .rounded(radius::SM)
                                    .border_1()
                                    .border_color(c_gen)
                                    .text_small()
                                    .text_color(c_gen)
                                    .child("macro"),
                            )
                        })
                        .when_some(tip, |d, text| {
                            d.tooltip(move |window, cx| {
                                Tooltip::new(text.clone()).build(window, cx)
                            })
                        })
                        .when(!detail.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    // Enough for a few letters, never a lone "…".
                                    .min_w(px(56.))
                                    .pl_2()
                                    .text_small()
                                    .text_color(muted)
                                    .text_right()
                                    .truncate()
                                    .child(detail),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            this.click(ix, cx)
                        }))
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
            .py_0p5()
            .text_small()
            .text_color(muted)
            .border_b_1()
            .border_color(border)
            .child({
                let summary = if self.loaded {
                    self.model.summary.clone()
                } else {
                    SharedString::new_static("Indexing…")
                };
                // A narrow navigator drops whole counts, last first, never a word cut in two
                // (ADR 1040); the tooltip has it all.
                let parts: Vec<SharedString> = summary
                    .split(" · ")
                    .map(|p| SharedString::from(p.to_owned()))
                    .collect();
                div()
                    .id("app-summary")
                    .flex_1()
                    .min_w_0()
                    .h(crate::design::size::ROW)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(crate::design::space::S1)
                    .overflow_hidden()
                    .children(parts.into_iter().enumerate().map(|(i, part)| {
                        div()
                            .h(crate::design::size::ROW)
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_x(crate::design::space::S1)
                            .when(i > 0, |d| d.child("·"))
                            .child(part)
                    }))
                    .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
            })
            .child(
                div()
                    .flex_none()
                    .px_1()
                    .rounded(radius::SM)
                    .border_1()
                    .border_color(accent_fg)
                    .text_color(accent_fg)
                    .child(adapter::ORIGIN_LABEL),
            )
            .child(
                crate::design::ui::icon_button(
                    "app-generate",
                    gpui_kit::assets::IconName::WandSparkles,
                    "Generate… (LiveView, context, schema, auth, migration, Igniter)",
                    cx,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OutlineEvent::Generate))),
            );
        let state = self.render_project_state(cx);
        let filter = div()
            .key_context("AppBrowserFilter")
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(border)
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_clear_filter))
            .child(Input::new(&self.filter_input).small().cleanable(true));
        let body = if self.loaded && self.rows.is_empty() {
            div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child(if self.filter.is_empty() {
                    "No Elixir modules found"
                } else {
                    "No matches"
                })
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
            .id("app-browser")
            .key_context("AppBrowser")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_open))
            .on_action(cx.listener(Self::on_focus_filter))
            .on_action(cx.listener(Self::on_clear_filter))
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(state)
            .child(filter)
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
            .text_small()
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
                    // Relative to the folder: candidates can be a few levels down (ADR 1085).
                    let name = c.strip_prefix(&model.root).map_or_else(
                        |_| c.to_string_lossy().into_owned(),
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use ide_mix::project::{App, FileModeReason, Origin, ProjectModel};

    use super::ProjectState;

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

    fn umbrella(root: &Path, origin: Origin) -> ProjectModel {
        let exact = origin == Origin::Probed;
        ProjectModel {
            root: root.into(),
            origin,
            umbrella: true,
            apps_path: Some("apps".into()),
            apps: vec![app(root, "ledger", exact), app(root, "notify", exact)],
            probe: None,
        }
    }

    #[test]
    fn header_says_which_model_and_offers_its_actions() {
        let root = Path::new("/p");
        let p = ProjectState::new(Arc::new(umbrella(root, Origin::Provisional)), None);
        assert_eq!(p.label.as_ref(), "Provisional · read from files");
        let p = ProjectState::new(Arc::new(umbrella(root, Origin::Probed)), None);
        assert_eq!(p.label.as_ref(), "Mix · dev");
        let failed =
            umbrella(root, Origin::Provisional).into_file_mode(ide_mix::ProbeError::NoElixir);
        let p = ProjectState::new(Arc::new(failed), None);
        assert!(p.error.as_ref().unwrap().0.contains("Elixir"));
        let none = ProjectModel {
            root: root.into(),
            origin: Origin::FileMode(FileModeReason::NoMixProject {
                candidates: vec![root.join("server"), root.join("services/api")],
            }),
            umbrella: false,
            apps_path: None,
            apps: Vec::new(),
            probe: None,
        };
        let p = ProjectState::new(Arc::new(none), None);
        assert_eq!(p.candidates[0].1.as_ref(), "Open server");
        assert_eq!(p.candidates[1].1.as_ref(), "Open services/api");
    }
}
