//! The TESTS navigator (TE-01, D-01/D-02 GUI; ADR 0270): the catalog's tree (apps → files
//! → modules → describes → tests), shown from source before any run and before trust,
//! then updated live as results stream in.
//!
//! Rows are `Catalog::tree` rows minus collapsed subtrees, rebuilt only when the catalog's
//! structure changes or a node is collapsed. Results repaint without a rebuild: a row reads
//! its node's state from the shared catalog when it is drawn (visible rows only,
//! `uniform_list`), and module/describe/file statuses come from one aggregation pass per
//! change ([`super::gutter::aggregate`]).
//!
//! Labels follow the catalog: *runtime-discovered* tests, generated placeholders ("names
//! known after a run"), tests a run no longer reported, results from an older version of
//! the file ("outdated"), and results of stale runs. Never-run static tests are dimmed.

use crate::design::{TypeScale as _, radius, size, space};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_exunit::{
    Catalog, FileId, Location, NodeId, NodeKind, Origin, Row, RunReason, StaticKind, Target,
};

use super::gutter::{self, Mark};
use super::shared::{SharedRef, lock};

const ROW_H: f32 = 22.;
const INDENT: f32 = 14.;
/// Left padding of a depth-0 row, inside the row's inset pill.
const ROW_PAD: f32 = 6.;
/// Columns of the chevron, the status icon and the kind letter.
const CHEVRON_W: f32 = 14.;
const STATUS_W: f32 = 16.;
const KIND_W: f32 = 14.;

/// What the navigator asks the workspace to do.
pub enum NavEvent {
    /// Open the file at this (one-based) line.
    Open(PathBuf, u32),
    /// Run this target; the title names it in the run dock.
    Run(Target, SharedString),
    /// Debug this target (DBG-08): the title names it in the run dock and the Debug view.
    Debug(Target, SharedString),
    /// A test row was selected: show its result in the cockpit.
    Select(NodeId),
    /// Rerun every failing test.
    RerunFailed,
    /// Stop the active run.
    Stop,
    /// Turn stale runs on save on or off.
    SetStale(bool),
}

/// The navigator.
pub struct TestsNav {
    shared: SharedRef,
    all: Vec<Row>,
    rows: Rc<[Row]>,
    collapsed_files: Vec<FileId>,
    collapsed_nodes: Vec<NodeId>,
    agg: Vec<Option<Mark>>,
    file_marks: Vec<Option<Mark>>,
    selected: Option<Row>,
    scroll: UniformListScrollHandle,
    /// Why runs are disabled (`None`: they can start).
    blocked: Option<SharedString>,
    trusted: bool,
    stale: bool,
    loaded: bool,
    tests: usize,
    files: usize,
    failing: usize,
    active_run: bool,
    /// Changes not folded in yet (`Some(structure)`), applied once at the next render.
    dirty: Option<bool>,
    /// Some test has a result (the tree is no longer only from source).
    has_results: bool,
    /// The Learn Elixir exercises' progress, in a learning project (N-01).
    learn: Option<crate::learn_ui::progress::LearnProgress>,
    /// The exercise list under the progress strip is shown.
    learn_open: bool,
    focus: FocusHandle,
}

impl EventEmitter<NavEvent> for TestsNav {}

impl Focusable for TestsNav {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TestsNav {
    /// An empty navigator over `shared`.
    pub fn new(shared: SharedRef, cx: &mut Context<Self>) -> Self {
        Self {
            shared,
            all: Vec::new(),
            rows: Rc::from(Vec::new()),
            collapsed_files: Vec::new(),
            collapsed_nodes: Vec::new(),
            agg: Vec::new(),
            file_marks: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            blocked: Some(super::UNTRUSTED.into()),
            trusted: false,
            stale: false,
            loaded: false,
            tests: 0,
            files: 0,
            failing: 0,
            active_run: false,
            dirty: None,
            has_results: false,
            learn: None,
            learn_open: true,
            focus: cx.focus_handle(),
        }
    }

    /// Run availability and the stale setting.
    pub fn set_state(
        &mut self,
        trusted: bool,
        blocked: Option<SharedString>,
        stale: bool,
        loaded: bool,
        cx: &mut Context<Self>,
    ) {
        if (self.trusted, &self.blocked, self.stale, self.loaded)
            != (trusted, &blocked, stale, loaded)
        {
            self.trusted = trusted;
            self.blocked = blocked;
            self.stale = stale;
            self.loaded = loaded;
            cx.notify();
        }
    }

    /// The catalog changed: the next frame rebuilds rows (when `structure`) and
    /// re-aggregates statuses, once however many changes arrive before it.
    pub fn refresh(&mut self, structure: bool, cx: &mut Context<Self>) {
        self.dirty = Some(self.dirty.unwrap_or(false) | structure);
        cx.notify();
    }

    fn recompute(&mut self, structure: bool) {
        {
            let s = lock(&self.shared);
            let c = &s.catalog;
            if structure || self.all.is_empty() {
                c.tree(&mut self.all);
                self.tests = c.nodes().iter().filter(|n| n.alive && n.is_test()).count();
                self.files = c.files().iter().filter(|f| f.discovered).count();
            }
            gutter::aggregate(c, &mut self.agg);
            self.file_marks.clear();
            self.file_marks.resize(c.files().len(), None);
            self.failing = 0;
            self.has_results = false;
            for (i, n) in c.nodes().iter().enumerate() {
                if !n.alive {
                    continue;
                }
                self.has_results |= n.result.is_some();
                if n.is_test() && n.result.as_ref().is_some_and(|r| r.status.is_failure()) {
                    self.failing += 1;
                }
                if n.parent.is_none()
                    && let (Some(f), Some(m)) = (n.file(), self.agg[i])
                {
                    let slot = &mut self.file_marks[f.0 as usize];
                    *slot = Some(slot.map_or(m, |x| worse(x, m)));
                }
            }
            self.active_run = s.runs.iter().any(|r| !r.phase.is_over());
            self.learn = crate::learn_ui::progress::compute(c);
        }
        if structure || self.rows.is_empty() {
            self.filter_rows();
        }
    }

    fn filter_rows(&mut self) {
        let mut out = Vec::with_capacity(self.all.len());
        let mut skip_file = false;
        let mut skip_below: Option<u8> = None;
        for &r in &self.all {
            match r {
                Row::App(_) | Row::Unmapped(_) => {
                    skip_file = false;
                    skip_below = None;
                    out.push(r);
                }
                Row::File(f) => {
                    skip_below = None;
                    skip_file = self.collapsed_files.binary_search(&f).is_ok();
                    out.push(r);
                }
                Row::Node(n, d) => {
                    if skip_file {
                        continue;
                    }
                    if let Some(b) = skip_below {
                        if d > b {
                            continue;
                        }
                        skip_below = None;
                    }
                    if self.collapsed_nodes.binary_search(&n).is_ok() {
                        skip_below = Some(d);
                    }
                    out.push(r);
                }
            }
        }
        self.rows = Rc::from(out);
    }

    fn toggle(&mut self, row: Row, cx: &mut Context<Self>) {
        match row {
            Row::File(f) => toggle_in(&mut self.collapsed_files, f),
            Row::Node(n, _) => toggle_in(&mut self.collapsed_nodes, n),
            _ => return,
        }
        self.filter_rows();
        cx.notify();
    }

    fn click(&mut self, row: Row, ev: &ClickEvent, cx: &mut Context<Self>) {
        self.selected = Some(row);
        let s = lock(&self.shared);
        let c = &s.catalog;
        let open = match row {
            Row::File(f) => Some((c.file(f).path.clone(), 1)),
            Row::Node(n, _) => {
                let node = c.node(n);
                node.file()
                    .map(|f| (c.file(f).path.clone(), node.line().unwrap_or(1)))
            }
            _ => None,
        };
        let select = match row {
            Row::Node(n, _) if c.node(n).is_test() && c.node(n).result.is_some() => Some(n),
            _ => None,
        };
        drop(s);
        if let Some(n) = select {
            cx.emit(NavEvent::Select(n));
        }
        if ev.click_count() >= 2
            && let Some((p, l)) = open
        {
            cx.emit(NavEvent::Open(p, l));
        }
        cx.notify();
    }

    fn target_of(c: &Catalog, row: Row) -> Option<(Target, SharedString)> {
        Some(match row {
            Row::App(a) if c.is_umbrella() => {
                (Target::App(a), format!("Run app {}", c.app(a).name).into())
            }
            Row::App(_) => (Target::Suite, "Run all tests".into()),
            Row::File(f) => (Target::File(f), format!("Run {}", c.file(f).rel).into()),
            Row::Node(n, _) => {
                let node = c.node(n);
                let what = match node.kind {
                    NodeKind::Module => "module",
                    NodeKind::Describe => "describe",
                    NodeKind::Doctest => "doctests",
                    NodeKind::Generated => "generated tests",
                    NodeKind::Test => "test",
                };
                (
                    Target::Node(n),
                    format!("Run {what} {}", c.str(node.label)).into(),
                )
            }
            Row::Unmapped(_) => return None,
        })
    }

    /// The tooltip of a run button: the exact command (and its note), or why not.
    fn run_tooltip(&self, target: Target) -> SharedString {
        run_tip(&self.shared, self.blocked.as_ref(), target)
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, sel_bg, hover_bg, warn, danger, success, info) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
            theme.warning,
            theme.danger,
            theme.success,
            theme.info,
        );
        let (c_mod, c_app) = (theme.cyan, theme.green);
        let rows = self.rows.clone();
        let s = lock(&self.shared);
        let c = &s.catalog;
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(&row) = rows.get(ix) else { break };
            let selected = self.selected == Some(row);
            let mut badges: Vec<(&'static str, Hsla)> = Vec::new();
            let mut detail = SharedString::new_static("");
            let (depth, chevron, kind_badge, kind_color, label, mark, dim) = match row {
                Row::App(a) => (
                    0usize,
                    None,
                    "A",
                    c_app,
                    SharedString::from(c.app(a).name.clone()),
                    None,
                    false,
                ),
                Row::Unmapped(_) => (
                    0,
                    None,
                    "",
                    fg,
                    SharedString::new_static("No source location (seen at runtime)"),
                    None,
                    true,
                ),
                Row::File(f) => (
                    1,
                    Some(self.collapsed_files.binary_search(&f).is_err()),
                    "",
                    fg,
                    SharedString::from(c.file(f).rel.clone()),
                    self.file_marks.get(f.0 as usize).copied().flatten(),
                    false,
                ),
                Row::Node(n, d) => {
                    let node = c.node(n);
                    let has_children = matches!(node.kind, NodeKind::Module | NodeKind::Describe);
                    let (b, col) = match node.kind {
                        NodeKind::Module => ("M", c_mod),
                        NodeKind::Describe => ("D", muted),
                        _ => ("", fg),
                    };
                    if node.origin == Origin::Runtime {
                        badges.push(("runtime", info));
                    }
                    match node.static_kind {
                        Some(StaticKind::Generated) if node.origin == Origin::Static => {
                            badges.push(("generated: names known after a run", muted))
                        }
                        Some(StaticKind::Inexact) if node.origin == Origin::Static => {
                            badges.push(("name known after a run", muted))
                        }
                        _ => {}
                    }
                    if node.kind == NodeKind::Doctest {
                        badges.push(("doctest", muted));
                    }
                    if node.missing_at_runtime {
                        badges.push(("not in the last run", warn));
                    }
                    if node.location == Location::Unmapped {
                        badges.push(("no source location", warn));
                    }
                    if let Some(r) = &node.result {
                        if c.result_outdated(n) {
                            badges.push(("outdated", warn));
                        }
                        if c.run(r.run).reason == RunReason::Stale {
                            badges.push(("stale run", muted));
                        }
                        if node.is_test() && r.time_us > 0 {
                            detail = fmt_us(r.time_us).into();
                        }
                    }
                    let dim = node.origin == Origin::Static
                        && node.result.is_none()
                        && node.live.is_none();
                    (
                        2 + d as usize,
                        has_children.then(|| self.collapsed_nodes.binary_search(&n).is_err()),
                        b,
                        col,
                        SharedString::from(c.str(node.label).to_owned()),
                        self.agg.get(n.0 as usize).copied().flatten(),
                        dim,
                    )
                }
            };
            let target = Self::target_of(c, row);
            let status = mark.map(|m| {
                let (icon, color) = match m {
                    Mark::Run => (IconName::Circle, muted),
                    Mark::Pending => (IconName::CircleDashed, muted),
                    Mark::Running => (IconName::LoaderCircle, info),
                    Mark::Passed => (IconName::CircleCheck, success),
                    Mark::Failed => (IconName::CircleX, danger),
                    Mark::Other => (IconName::CircleMinus, warn),
                };
                Icon::new(icon).xsmall().text_color(color)
            });
            let weak = cx.entity().downgrade();
            let menu_target = target.clone();
            let blocked = self.blocked.clone();
            let open_at = match row {
                Row::File(f) => Some((c.file(f).path.clone(), 1)),
                Row::Node(n, _) => c
                    .node(n)
                    .file()
                    .map(|f| (c.file(f).path.clone(), c.node(n).line().unwrap_or(1))),
                _ => None,
            };
            let el = div()
                .id(("test-row", ix))
                .group("test-row")
                .h(px(ROW_H))
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .pl(px(ROW_PAD + depth as f32 * INDENT))
                .pr_1()
                .rounded(radius::SM)
                .text_ui()
                .text_color(if dim { muted } else { fg })
                .when(selected, |d| d.bg(sel_bg))
                .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
                .child(
                    div()
                        .id(("test-chev", ix))
                        .w(px(CHEVRON_W))
                        .flex_none()
                        .children(chevron.map(|open| {
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(muted)
                        }))
                        .when(chevron.is_some(), |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle(row, cx)
                            }))
                        }),
                )
                .child(div().w(px(STATUS_W)).flex_none().children(status))
                .when(!kind_badge.is_empty(), |d| {
                    d.child(
                        div()
                            .w(px(KIND_W))
                            .flex_none()
                            .text_small()
                            .font_weight(FontWeight::BOLD)
                            .text_color(kind_color)
                            .child(kind_badge),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(matches!(row, Row::App(_)), |d| d.font_semibold())
                        .child(label),
                )
                .children(badges.into_iter().map(|(b, color)| {
                    div()
                        .flex_none()
                        .px_1()
                        .text_small()
                        .text_color(color)
                        .child(b)
                }))
                .when(!detail.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(muted)
                            .child(detail),
                    )
                })
                .when_some(target.clone(), |d, (t, title)| {
                    let (tip_shared, tip_blocked) = (self.shared.clone(), self.blocked.clone());
                    let disabled = self.blocked.is_some();
                    d.child(
                        div()
                            .id(("test-run", ix))
                            .flex_none()
                            .px_1()
                            .cursor_pointer()
                            .child(Icon::new(IconName::Play).xsmall().text_color(if disabled {
                                muted.opacity(0.5)
                            } else {
                                success
                            }))
                            .tooltip(move |window, cx| {
                                let tip = run_tip(&tip_shared, tip_blocked.as_ref(), t);
                                gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(NavEvent::Run(t, title.clone()));
                            })),
                    )
                })
                // Debug (DBG-08): shown on the hovered or selected row, after Run.
                .when_some(
                    target.clone().filter(|(t, _)| super::debuggable(*t)),
                    |d, (t, title)| {
                        let disabled = self.blocked.is_some();
                        let tip: SharedString = match &self.blocked {
                            Some(why) => format!("Disabled: {why}").into(),
                            None => {
                                let mut s = String::from("Debug: ");
                                // From the catalog this function already holds locked:
                                // `run_tip` would lock it again and hang the window
                                // (ADR 0957).
                                s.push_str(&command_tip(c, t));
                                s.push_str("\nwith +D and the debugger (OTP 29+)");
                                s.into()
                            }
                        };
                        let title = debug_title(&title);
                        d.child(
                            div()
                                .id(("test-debug", ix))
                                .flex_none()
                                .px_1()
                                .cursor_pointer()
                                .when(!selected, |d| {
                                    d.invisible().group_hover("test-row", |s| s.visible())
                                })
                                .child(Icon::new(IconName::Bug).xsmall().text_color(if disabled {
                                    muted.opacity(crate::design::opacity::DISABLED)
                                } else {
                                    fg
                                }))
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                        .build(window, cx)
                                })
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(NavEvent::Debug(t, title.clone()));
                                })),
                        )
                    },
                )
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click(row, ev, cx)))
                .context_menu(move |menu, _, _| {
                    let mut menu = menu;
                    if let Some((t, title)) = menu_target.clone() {
                        let w = weak.clone();
                        let label = match &blocked {
                            Some(why) => format!("{title} — {why}"),
                            None => title.to_string(),
                        };
                        let debug = super::debuggable(t).then(|| {
                            let title = debug_title(&title);
                            let label = match &blocked {
                                Some(why) => format!("{title} — {why}"),
                                None => title.to_string(),
                            };
                            (title, label)
                        });
                        let title_run = title.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .disabled(blocked.is_some())
                                .on_click(move |_, _, cx| {
                                    w.update(cx, |_, cx| {
                                        cx.emit(NavEvent::Run(t, title_run.clone()))
                                    })
                                    .ok();
                                }),
                        );
                        if let Some((title, label)) = debug {
                            let w = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .icon(IconName::Bug)
                                    .disabled(blocked.is_some())
                                    .on_click(move |_, _, cx| {
                                        w.update(cx, |_, cx| {
                                            cx.emit(NavEvent::Debug(t, title.clone()))
                                        })
                                        .ok();
                                    }),
                            );
                        }
                    }
                    if let Some((p, l)) = open_at.clone() {
                        let w = weak.clone();
                        menu = menu.item(PopupMenuItem::new("Go to Source").on_click(
                            move |_, _, cx| {
                                w.update(cx, |_, cx| cx.emit(NavEvent::Open(p.clone(), l)))
                                    .ok();
                            },
                        ));
                    }
                    let w = weak.clone();
                    menu.item(
                        PopupMenuItem::new(match &blocked {
                            Some(why) => format!("Rerun All Failed — {why}"),
                            None => "Rerun All Failed".to_owned(),
                        })
                        .disabled(blocked.is_some())
                        .on_click(move |_, _, cx| {
                            w.update(cx, |_, cx| cx.emit(NavEvent::RerunFailed)).ok();
                        }),
                    )
                });
            out.push(el.into_any_element());
        }
        out
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, border, fg, success, danger, hover, accent) = (
            theme.muted_foreground,
            theme.border,
            theme.foreground,
            theme.success,
            theme.danger,
            theme.list_hover,
            theme.yellow,
        );
        let disabled = self.blocked.is_some();
        let tip: SharedString = match &self.blocked {
            Some(why) => format!("Disabled: {why}").into(),
            None => self.run_tooltip(Target::Suite),
        };
        let failed_tip: SharedString = match (&self.blocked, self.failing) {
            (Some(why), _) => format!("Disabled: {why}").into(),
            (None, 0) => "Disabled: no test is failing".into(),
            (None, _) => match lock(&self.shared).catalog.command(Target::FailedOnly) {
                Ok(c) => format!("{}\nin {}", c.display(), c.request.cwd.display()).into(),
                Err(e) => e.to_string().into(),
            },
        };
        let button = |id: &'static str,
                      icon: IconName,
                      label: &'static str,
                      color: Hsla,
                      off: bool,
                      tip: SharedString| {
            div()
                .id(id)
                .h(size::ICON_BUTTON)
                .flex()
                .items_center()
                .gap_1()
                .px(space::S1_5)
                .rounded(radius::MD)
                .text_small()
                .text_color(if off { muted } else { fg })
                // Disabled reads as disabled (ADR 1041), not as a muted label.
                .when(off, |d| d.opacity(crate::design::opacity::DISABLED))
                .when(!off, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                .child(
                    Icon::new(icon)
                        .xsmall()
                        .text_color(if off { muted } else { color }),
                )
                .child(label)
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
        };
        let summary = if !self.loaded {
            "Reading test files…".to_owned()
        } else {
            let mut s = format!(
                "{} test{} · {} file{}",
                self.tests,
                if self.tests == 1 { "" } else { "s" },
                self.files,
                if self.files == 1 { "" } else { "s" }
            );
            if self.failing > 0 {
                s.push_str(&format!(" · {} failing", self.failing));
            }
            s
        };
        let stale = self.stale;
        div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .text_small()
                    .text_color(muted)
                    .child(summary)
                    .child(
                        div()
                            .ml_auto()
                            .px_1()
                            .rounded(radius::SM)
                            .border_1()
                            .border_color(accent)
                            .text_color(accent)
                            .child(if self.has_results {
                                "source + last run"
                            } else {
                                "from source"
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .child(
                        button(
                            "tests-run-all",
                            IconName::Play,
                            "Run All",
                            success,
                            disabled,
                            tip,
                        )
                        .when(!disabled, |d| {
                            d.on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(NavEvent::Run(Target::Suite, "Run all tests".into()))
                            }))
                        }),
                    )
                    .child(
                        button(
                            "tests-rerun-failed",
                            IconName::RotateCcw,
                            "Rerun Failed",
                            danger,
                            disabled || self.failing == 0,
                            failed_tip,
                        )
                        .when(!disabled && self.failing > 0, |d| {
                            d.on_click(cx.listener(|_, _, _, cx| cx.emit(NavEvent::RerunFailed)))
                        }),
                    )
                    .child(
                        button(
                            "tests-stop",
                            IconName::CircleStop,
                            "Stop",
                            danger,
                            !self.active_run,
                            "Stop the test run (a stopped run is never a pass)".into(),
                        )
                        .when(self.active_run, |d| {
                            d.on_click(cx.listener(|_, _, _, cx| cx.emit(NavEvent::Stop)))
                        }),
                    )
                    .child(
                        div()
                            .id("tests-stale")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_1()
                            .rounded(radius::SM)
                            .text_small()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_color(if stale { fg } else { muted })
                            .child(
                                Icon::new(if stale {
                                    IconName::SquareCheck
                                } else {
                                    IconName::Square
                                })
                                .xsmall(),
                            )
                            .child("Stale on save")
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(
                                    "Run `mix test --stale` after each save (trusted folders \
                                     only). Off by default; remembered across restarts.",
                                )
                                .build(window, cx)
                            })
                            .on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(NavEvent::SetStale(!stale))),
                            ),
                    ),
            )
            // Restricted Mode: the trust action, not Run buttons a click would refuse
            // (ADR 1041).
            .when(!self.trusted, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .pb_1p5()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_small()
                                .text_color(muted)
                                .child("Restricted Mode: the tree is read from files."),
                        )
                        .child(
                            gpui_kit::component::button::Button::new("tests-trust")
                                .label("Trust Folder…")
                                .small()
                                .on_click(|_, window, cx| {
                                    window
                                        .dispatch_action(Box::new(crate::actions::TrustFolder), cx)
                                }),
                        ),
                )
            })
    }
}

/// The exact command `target` runs (and its note), or why it cannot run. Locks `shared`:
/// call it outside any lock (tooltips build it when shown).
/// "Run test x" → "Debug test x".
fn debug_title(run: &str) -> SharedString {
    let rest = run.strip_prefix("Run").unwrap_or(run);
    let mut s = String::with_capacity(rest.len() + 5);
    s.push_str("Debug");
    if !rest.starts_with(' ') {
        s.push(' ');
    }
    s.push_str(rest);
    s.into()
}

pub fn run_tip(shared: &SharedRef, blocked: Option<&SharedString>, target: Target) -> SharedString {
    if let Some(why) = blocked {
        return format!("Disabled: {why}").into();
    }
    command_tip(&lock(shared).catalog, target)
}

/// The command `target` runs and where, from catalog `c` (for callers that hold the lock).
fn command_tip(c: &Catalog, target: Target) -> SharedString {
    match c.command(target) {
        Ok(cmd) => {
            let mut t = format!("{}\nin {}", cmd.display(), cmd.request.cwd.display());
            if let Some(n) = &cmd.note {
                t.push_str("\nNote: ");
                t.push_str(n);
            }
            t.into()
        }
        Err(e) => format!("Cannot run: {e}").into(),
    }
}

fn toggle_in<T: Ord + Copy>(v: &mut Vec<T>, x: T) {
    match v.binary_search(&x) {
        Ok(i) => {
            v.remove(i);
        }
        Err(i) => v.insert(i, x),
    }
}

fn worse(a: Mark, b: Mark) -> Mark {
    let rank = |m: Mark| match m {
        Mark::Running => 6,
        Mark::Failed => 5,
        Mark::Pending => 4,
        Mark::Other => 3,
        Mark::Passed => 2,
        Mark::Run => 1,
    };
    if rank(b) > rank(a) { b } else { a }
}

/// A test duration ("3 ms", "1.2 s").
pub fn fmt_us(us: u64) -> String {
    if us < 1000 {
        format!("{us} µs")
    } else if us < 1_000_000 {
        format!("{} ms", us / 1000)
    } else {
        format!("{:.1} s", us as f64 / 1e6)
    }
}

impl Render for TestsNav {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(structure) = self.dirty.take() {
            let t0 = std::time::Instant::now();
            self.recompute(structure);
            super::shared::record_recompute(t0.elapsed());
        }
        let header = self.header(cx);
        let learn = self.learn.as_ref().map(|lp| {
            let weak = cx.entity().downgrade();
            let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
                this.learn_open = !this.learn_open;
                cx.notify();
            });
            let open_file = move |path: PathBuf| -> crate::learn_ui::progress::Handler {
                let weak = weak.clone();
                Box::new(move |_, _, cx: &mut App| {
                    let path = path.clone();
                    weak.update(cx, |_, cx| cx.emit(NavEvent::Open(path, 1)))
                        .ok();
                })
            };
            crate::learn_ui::progress::strip(lp, self.learn_open, Box::new(toggle), &open_file, cx)
        });
        let body = if self.loaded && self.rows.is_empty() {
            crate::design::ui::empty_state(
                IconName::FlaskConical,
                "No Tests",
                "No test files (*_test.exs) under the apps' test directories.",
                cx,
            )
            .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "tests-rows",
                        self.rows.len(),
                        cx.processor(Self::render_rows),
                    )
                    .size_full()
                    .p_1()
                    .track_scroll(&self.scroll),
                )
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(learn)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use ide_exunit::{Catalog, Target};

    use super::super::shared::{Shared, lock};
    use super::{command_tip, run_tip};

    #[test]
    fn the_debug_tip_reads_the_catalog_already_locked() {
        // `render_rows` holds the catalog's lock for every row; the Debug button's tip is
        // built there. It must read the held catalog: locking again hung the window as soon
        // as TESTS showed a runnable test row (ADR 0957).
        let shared = Arc::new(Mutex::new(Shared::new(Catalog::new(
            PathBuf::from("/p"),
            false,
            Vec::new(),
        ))));
        let held = command_tip(&lock(&shared).catalog, Target::Suite);
        assert_eq!(held, run_tip(&shared, None, Target::Suite));
        let guard = lock(&shared);
        assert!(shared.try_lock().is_err(), "the guard holds the lock");
        assert_eq!(command_tip(&guard.catalog, Target::Suite), held);
    }
}
