//! The RUNTIME view in the editor area (ADR 0321's aux view; ADR 0343): the RT-01 header,
//! then Supervision (applications → supervision tree), Processes (the searchable table) and
//! Nodes (RT-04), with the selected process and its state inspector on the right.
//!
//! Every list is virtualized (`uniform_list`: only visible rows are built). The views read
//! the service's models through `Arc`s that a refresh swaps; the search runs over the
//! interned table into a reused index vector, and only when the query or the table changed.

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_runtime::helper::inspect::RowKind;
use ide_runtime::helper::model::{ChildState, NodeKind, PidKey, ProcRow, ProcessTable, TreeNodeId};
use ide_runtime::helper::{Connection, OwnedPid, PeerKind, RunState, StateOptions, Target};

use super::graph::{GraphEvent, GraphView};
use super::inspector::{InspectTarget, PaneState, error_text};
use super::rows::{self, TreeRow};
use super::{RunKind, RuntimeService, Slot, TreeOp};

const ROW_H: f32 = 22.;
/// Process table columns (Name and Current function share the rest).
const COL_PID: f32 = 84.;
const COL_MEM: f32 = 64.;
const COL_MBOX: f32 = 52.;
const COL_REDS: f32 = 84.;
/// The details pane's key column.
const DETAIL_KEY_W: f32 = 110.;

actions!(runtime_view, [CloseRuntime]);

/// Escape closes the view.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseRuntime, Some("RuntimeView"))]);
}

/// What the view asks the workspace for.
pub enum RuntimeViewEvent {
    Close,
    Run(RunKind),
    /// The trust prompt (untrusted folder: Run is disabled).
    Trust,
    /// Runtime → source for `module` (and a function).
    Source {
        module: String,
        function: Option<(String, u8)>,
    },
    ShowConsole,
    /// Kill a process of the dev run (the graph confirmed it; the workspace has the trust
    /// token).
    Kill {
        pid: PidKey,
        label: SharedString,
    },
    /// The graph driver's change to the lab (perf runs only).
    DriverEval(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tree,
    Processes,
    Nodes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Selected {
    Tree(TreeNodeId),
    Proc(PidKey),
}

/// See the module docs.
pub struct RuntimeView {
    service: Entity<RuntimeService>,
    tab: Tab,
    search: Entity<InputState>,
    query: String,
    matches: Vec<u32>,
    /// The table and query the matches are for.
    matched: Option<(usize, String)>,
    selected: Option<Selected>,
    tree_scroll: UniformListScrollHandle,
    proc_scroll: UniformListScrollHandle,
    ins_scroll: UniformListScrollHandle,
    trusted: bool,
    blocked: Option<SharedString>,
    focus: FocusHandle,
    /// The supervision graph (E-06), made the first time it is shown.
    graph: Option<(Entity<GraphView>, Subscription)>,
    /// SUPERVISION shows the graph instead of the tree list.
    graph_on: bool,
    root: Option<PathBuf>,
    /// Whether the header's run details were cut at the last layout (ADR 1040).
    header_fit: std::rc::Rc<HeaderFit>,
    _subs: Vec<Subscription>,
}

/// The header's run details wrap onto lines the header clips, so a field that does not fit
/// is dropped whole, last first (ADR 1040). The layout tells whether the last field is on
/// the first line; when it is not, the header shows "…" with the full details in its
/// tooltip, right after the last field shown (ADR 1164): each field's layout reports its
/// right edge when it is on the first line, and the "…" is placed at the furthest one.
/// How far below the header's first line a field must sit to count as cut (rounding).
const CUT_SLACK: Pixels = px(1.);
/// Kept free at the details' right while they are cut, so the "…" always has room.
const MORE_W: Pixels = px(20.);

#[derive(Default)]
pub struct HeaderFit {
    top: std::cell::Cell<Pixels>,
    left: std::cell::Cell<Pixels>,
    cut: std::cell::Cell<bool>,
    /// The right edge of the last field on the first line, from the details' left, at the
    /// last layout: where the "…" goes.
    edge: std::cell::Cell<Pixels>,
    /// The same, being measured in this frame.
    reach: std::cell::Cell<Pixels>,
}

impl HeaderFit {
    /// A field (or the command) was laid out at `b`: on the first line, it may be the
    /// furthest right.
    fn reached(&self, b: Bounds<Pixels>) {
        if b.origin.y <= self.top.get() + CUT_SLACK {
            self.reach
                .set(self.reach.get().max(b.right() - self.left.get()));
        }
    }
}

impl EventEmitter<RuntimeViewEvent> for RuntimeView {}

/// `Running · attached`, for the console and the header.
pub fn state_label(slot: &Slot) -> SharedString {
    if let Some(b) = slot.busy {
        return match b {
            super::Busy::Stopping => "stopping…".into(),
            super::Busy::Detaching => "detaching…".into(),
        };
    }
    match &slot.status.state {
        RunState::Starting => "running · waiting for the runtime helper".into(),
        RunState::Attached => "running · attached".into(),
        RunState::Uninstrumented(ide_runtime::helper::Uninstrumented::Plain) => {
            "running · plain".into()
        }
        RunState::Uninstrumented(_) => "running · not instrumented".into(),
        RunState::Detached => "running · detached".into(),
        RunState::Exited(e) => match e {
            Some(ide_proc::ExitInfo::Code(c)) => format!("exited (status {c})").into(),
            Some(other) => format!("exited ({other:?})").into(),
            None => "exited".into(),
        },
        RunState::Stopped { remaining: 0 } => "stopped · no owned process left".into(),
        RunState::Stopped { remaining } => format!("stopped · {remaining} left").into(),
    }
}

/// A small bordered button (disabled: dimmed, no click).
pub fn button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    hover: Hsla,
    border: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    // A compact outline button (ADR 0453): the control height of a header, tokens only.
    // A button to assistive technology and the journeys' driver (ADR 0622).
    let d = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .h(crate::design::size::ICON_BUTTON)
        .flex()
        .items_center()
        .px(crate::design::space::S2)
        .rounded(radius::MD)
        .border_1()
        .border_color(border)
        .text_small()
        .child(label);
    if enabled {
        d.cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(on_click)
    } else {
        d.opacity(crate::design::opacity::DISABLED)
    }
    .test_support()
    .into_any_element()
}

impl RuntimeView {
    pub fn new(
        service: Entity<RuntimeService>,
        trusted: bool,
        blocked: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search name, PID or function"));
        let subs = vec![
            cx.observe(&service, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, s, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.query = s.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        Self {
            service,
            tab: Tab::Tree,
            search,
            query: String::new(),
            matches: Vec::new(),
            matched: None,
            selected: None,
            tree_scroll: UniformListScrollHandle::new(),
            proc_scroll: UniformListScrollHandle::new(),
            ins_scroll: UniformListScrollHandle::new(),
            trusted,
            blocked,
            focus: cx.focus_handle(),
            graph: None,
            graph_on: false,
            header_fit: Default::default(),
            root: None,
            _subs: subs,
        }
    }

    /// The project (the graph's dragged positions are saved per project).
    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.root = root.clone();
        let trusted = self.trusted;
        if let Some((g, _)) = &self.graph {
            g.update(cx, |g, cx| g.set_project(root, trusted, cx));
        }
    }

    /// Switches SUPERVISION between the tree list and the graph, keeping the selection.
    fn set_graph(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_on = on;
        self.tab = Tab::Tree;
        let sel = match self.selected {
            Some(Selected::Tree(id)) => Some(id),
            _ => None,
        };
        if on {
            let g = self.graph_view(window, cx);
            g.update(cx, |g, cx| {
                g.set_active(true, cx);
                g.select_tree(sel, cx);
            });
            let f = g.read(cx).focus_handle().clone();
            window.focus(&f, cx);
        } else {
            if let Some((g, _)) = &self.graph {
                g.update(cx, |g, cx| g.set_active(false, cx));
            }
            // The tree list scrolls to the node the graph had selected.
            if let Some(id) = sel {
                let rows = self.service.read(cx).tree.rows.clone();
                if let Some(i) = rows
                    .iter()
                    .position(|r| matches!(r, TreeRow::Node { id: x, .. } if *x == id))
                {
                    self.tree_scroll
                        .scroll_to_item(i, gpui_kit::ScrollStrategy::Center);
                }
            }
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// The `IRIDIS_PERF_GRAPH` driver: the graph, then its scenario.
    pub fn drive_graph(
        &mut self,
        mode: super::graph::driver::Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_graph(true, window, cx);
        let g = self.graph_view(window, cx);
        g.update(cx, |g, cx| g.drive(mode, window, cx));
    }

    fn graph_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<GraphView> {
        if let Some((g, _)) = &self.graph {
            return g.clone();
        }
        let svc = self.service.clone();
        let g = cx.new(|cx| GraphView::new(svc, window, cx));
        let (root, trusted) = (self.root.clone(), self.trusted);
        g.update(cx, |g, cx| g.set_project(root, trusted, cx));
        let sub = cx.subscribe(&g, |this, _, ev: &GraphEvent, cx| match ev {
            GraphEvent::Select(id) => {
                this.selected = id.map(Selected::Tree);
                cx.notify();
            }
            GraphEvent::Inspect(id) => {
                this.selected = Some(Selected::Tree(*id));
                this.inspect_selected(StateOptions::default(), cx);
                cx.notify();
            }
            GraphEvent::Source(id) => {
                this.selected = Some(Selected::Tree(*id));
                if let Some((module, function)) = this.selected_module(cx) {
                    cx.emit(RuntimeViewEvent::Source { module, function });
                }
                cx.notify();
            }
            GraphEvent::Kill { pid, label } => cx.emit(RuntimeViewEvent::Kill {
                pid: *pid,
                label: label.clone(),
            }),
            GraphEvent::DriverEval(src) => cx.emit(RuntimeViewEvent::DriverEval(src.clone())),
        });
        self.graph = Some((g.clone(), sub));
        g
    }

    /// Tree | Graph, at the end of the tab strip while SUPERVISION is shown.
    fn mode_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *crate::design::colors(cx);
        let seg = |id: &'static str,
                   label: &'static str,
                   on: bool,
                   graph: bool,
                   cx: &mut Context<Self>| {
            div()
                .id(id)
                .role(Role::Tab)
                .aria_selected(on)
                .aria_label(label)
                .h_full()
                .px(crate::design::space::S2)
                .flex()
                .items_center()
                .rounded(radius::SM)
                .text_small()
                .cursor_pointer()
                .text_color(if on { p.text } else { p.text_muted })
                .when(on, |d| d.bg(p.selected_inactive))
                .when(!on, |d| d.hover(move |s| s.bg(p.hover)))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.set_graph(graph, window, cx)))
                .test_support()
        };
        div()
            .id("rt-tree-mode")
            .role(Role::TabList)
            .aria_label("Supervision view")
            .h(crate::design::size::ICON_BUTTON)
            .mx(crate::design::space::S2)
            .p(crate::design::space::S0_5)
            .flex()
            .items_center()
            .gap(crate::design::space::S0_5)
            .rounded(radius::MD)
            .border_1()
            .border_color(p.border)
            .child(seg("rt-mode-tree", "Tree", !self.graph_on, false, cx))
            .child(seg("rt-mode-graph", "Graph", self.graph_on, true, cx))
            .into_any_element()
    }

    /// The SUPERVISION tab's mode and the graph, for the journey probe (ADR 0950).
    pub fn journey_graph(&self, cx: &App) -> serde_json::Value {
        serde_json::json!({
            "on": self.graph_on,
            "graph": self.graph.as_ref().map(|(g, _)| g.read(cx).journey_json()),
        })
    }

    /// Trust or the toolchain changed.
    pub fn set_runnable(
        &mut self,
        trusted: bool,
        blocked: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.trusted = trusted;
        self.blocked = blocked;
        if let Some((g, _)) = &self.graph {
            g.update(cx, |g, cx| g.set_trusted(trusted, cx));
        }
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Shows process `name` (a readable-output crash card's Show Process; O-01): the
    /// process table, searched for it.
    pub fn show_process(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_processes(cx);
        let q = SharedString::from(name.to_owned());
        self.search.update(cx, |s, cx| s.set_value(q, window, cx));
        self.query = name.to_owned();
        cx.notify();
    }

    /// Shows the process table and loads it the first time (an explicit user action).
    fn show_processes(&mut self, cx: &mut Context<Self>) {
        self.tab = Tab::Processes;
        let svc = self.service.clone();
        svc.update(cx, |s, cx| {
            if !s.procs.loaded {
                s.refresh_procs(cx);
            }
        });
        cx.notify();
    }

    fn update_matches(&mut self, table: &Arc<ProcessTable>) {
        let key = (Arc::as_ptr(table) as usize, self.query.clone());
        if self.matched.as_ref() == Some(&key) {
            return;
        }
        if self.query.trim().is_empty() {
            self.matches.clear();
            self.matches.extend(0..table.rows().len() as u32);
        } else {
            table.search(self.query.trim(), &mut self.matches);
        }
        self.matched = Some(key);
    }

    fn target_of(&self, pid: PidKey, label: SharedString, cx: &App) -> InspectTarget {
        let node = self
            .service
            .read(cx)
            .node_name()
            .unwrap_or_else(|| "nonode@nohost".to_owned());
        InspectTarget {
            label,
            target: Target::Pid(OwnedPid {
                node: node.into(),
                id: pid.id,
                serial: pid.serial,
                creation: pid.creation,
            }),
        }
    }

    fn inspect_selected(&mut self, opts: StateOptions, cx: &mut Context<Self>) {
        let Some((pid, label)) = self.selected_pid(cx) else {
            return;
        };
        let target = self.target_of(pid, label, cx);
        self.service.update(cx, |s, cx| s.inspect(target, opts, cx));
    }

    /// The selected process and a label for it.
    fn selected_pid(&self, cx: &App) -> Option<(PidKey, SharedString)> {
        let s = self.service.read(cx);
        match self.selected? {
            Selected::Tree(id) => {
                let t = &s.tree.tree;
                let n = t.get(id)?;
                let pid = n.pid?;
                let mut label = String::new();
                match n.name {
                    Some(name) => rows::module_text(t.sym(name), &mut label),
                    None => label.push_str(t.sym(n.label)),
                }
                label.push(' ');
                pid.write(&mut label);
                Some((pid, label.into()))
            }
            Selected::Proc(pid) => {
                let t = &s.procs.table;
                let r = t.get(pid)?;
                let mut label = String::new();
                proc_name(t, r, &mut label);
                label.push(' ');
                pid.write(&mut label);
                Some((pid, label.into()))
            }
        }
    }

    /// The module behind the selection (child spec module, else the initial call's).
    fn selected_module(&self, cx: &App) -> Option<(String, Option<(String, u8)>)> {
        let s = self.service.read(cx);
        let (pid, tree_module) = match self.selected? {
            Selected::Tree(id) => {
                let t = &s.tree.tree;
                let n = t.get(id)?;
                (n.pid, n.module.map(|m| t.sym(m).to_owned()))
            }
            Selected::Proc(pid) => (Some(pid), None),
        };
        let row = pid.and_then(|p| s.procs.table.get(p).map(|r| (r, &s.procs.table)));
        if let Some(m) = tree_module {
            return Some((m, None));
        }
        let (r, t) = row?;
        let i = r.initial.or(r.current)?;
        Some((
            t.sym(i.module).to_owned(),
            Some((t.sym(i.function).to_owned(), i.arity)),
        ))
    }

    // ---- header -------------------------------------------------------------------------

    fn header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, border, hover) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
        );
        let (ok, warn, bad) = (theme.success, theme.warning, theme.danger);
        let svc = self.service.read(cx);
        let close =
            crate::design::ui::icon_button("runtime-close", IconName::Close, "Close (Escape)", cx)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RuntimeViewEvent::Close)));
        let mut bar = crate::design::ui::panel_header(cx)
            .gap(crate::design::space::S2)
            .text_small()
            .font_weight(FontWeight::NORMAL)
            .child(
                Icon::new(gpui_kit::assets::IconName::Activity)
                    .size(crate::design::icon::SM)
                    .text_color(fg),
            )
            .child(div().text_title().text_color(fg).child("Runtime"));
        let Some(slot) = svc.slot.as_ref() else {
            let text: SharedString = match svc.starting {
                Some(k) => format!("Starting ({})…", k.label()).into(),
                None => "Nothing running".into(),
            };
            return bar
                .child(div().text_color(muted).child(text))
                .child(div().flex_1())
                .child(close)
                .into_any_element();
        };
        let st = &slot.status;
        let dot = match st.connection {
            Connection::Connected => ok,
            Connection::Connecting => warn,
            Connection::NotConnected => muted,
            Connection::Ended => bad,
        };
        let conn = match st.connection {
            Connection::Connected => "connected",
            Connection::Connecting => "connecting",
            Connection::NotConnected => "not connected",
            Connection::Ended => "ended",
        };
        let node: SharedString = if st.distribution_disabled {
            "distribution disabled".into()
        } else {
            st.node
                .clone()
                .unwrap_or_else(|| "node unknown".into())
                .into()
        };
        // Run details in priority order (ADR 1040): each field after the command carries
        // its own separator, so a field that wraps away takes it along.
        let mut fields: Vec<(SharedString, Hsla)> = Vec::with_capacity(8);
        fields.push((state_label(slot), muted));
        fields.push((node.clone(), fg));
        if let Some(o) = &st.otp {
            fields.push((format!("OTP {o}").into(), muted));
        }
        if let Some(e) = &st.elixir {
            fields.push((format!("Elixir {e}").into(), muted));
        }
        if let Some(e) = &st.erts {
            fields.push((format!("ERTS {e}").into(), muted));
        }
        if let Some(u) = st.uptime {
            fields.push((format!("up {}", rows::uptime_text(u)).into(), muted));
        }
        let mut pid = String::from("VM pid ");
        pid.push_str(st.os_pid.as_deref().unwrap_or("?"));
        fields.push((pid.into(), muted));
        let mut run = String::from("run ");
        rows::push_u64(&mut run, slot.serial);
        fields.push((run.into(), muted));
        let attached = slot.attached();
        let alive = slot.alive() && slot.busy.is_none();
        let s1 = self.service.clone();
        let s2 = self.service.clone();
        let s3 = self.service.clone();
        // The tooltip: everything, one group per line, built when shown (design rule 7).
        let tip = {
            let command = slot.command.clone();
            let parts: Vec<SharedString> = fields.iter().map(|(f, _)| f.clone()).collect();
            let identity = (
                st.identity.session,
                format!("{:?}", st.identity.run_id),
                st.identity.root_pid,
            );
            let versions = usize::from(st.otp.is_some())
                + usize::from(st.elixir.is_some())
                + usize::from(st.erts.is_some());
            std::rc::Rc::new(move || -> SharedString {
                // parts: state, node, versions…, then uptime, VM pid and run.
                let mut t = String::with_capacity(200);
                t.push_str(&command);
                t.push_str(" — ");
                t.push_str(&parts[0]);
                t.push('\n');
                t.push_str(&parts[1]);
                t.push_str(" (");
                t.push_str(conn);
                t.push(')');
                for (i, p) in parts[2..].iter().enumerate() {
                    t.push_str(if i == 0 || i == versions {
                        "\n"
                    } else {
                        " · "
                    });
                    t.push_str(p);
                }
                t.push_str(&format!(
                    "\nSession {:016x} · ide-proc run {} · root OS pid {}",
                    identity.0, identity.1, identity.2
                ));
                t.into()
            })
        };
        let fit = self.header_fit.clone();
        let cut = fit.cut.get();
        let last = fields.len() - 1;
        let sep = |color: Hsla| div().flex_none().text_color(color).child("·");
        let info = div()
            .id("runtime-info")
            .relative()
            .flex_1()
            .min_w_0()
            .h(crate::design::size::ROW)
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(crate::design::space::S1_5)
            .overflow_hidden()
            .when(cut, |d| d.pr(MORE_W))
            .child({
                let fit = fit.clone();
                canvas(
                    move |b, _, _| {
                        fit.top.set(b.origin.y);
                        fit.left.set(b.origin.x);
                        fit.reach.set(Pixels::ZERO);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            })
            .child(
                div()
                    .h(crate::design::size::ROW)
                    .min_w_0()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(crate::design::space::S2)
                    .child({
                        let fit = fit.clone();
                        canvas(move |b, _, _| fit.reached(b), |_, _, _, _| {})
                            .absolute()
                            .size_full()
                    })
                    .child(
                        div()
                            .size(crate::design::size::DOT)
                            .rounded_full()
                            .bg(dot)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(fg)
                            .child(slot.command.clone()),
                    ),
            )
            .children(fields.into_iter().enumerate().map(|(i, (text, color))| {
                div()
                    .h(crate::design::size::ROW)
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .gap_x(crate::design::space::S1_5)
                    .when(i > 0, |d| d.child(sep(muted)))
                    .child(div().text_color(color).child(text))
                    .when(i < last, |d| {
                        let fit = fit.clone();
                        d.child(
                            canvas(move |b, _, _| fit.reached(b), |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                        )
                    })
                    .when(i == last, |d| {
                        let (fit, view) = (fit.clone(), cx.entity().downgrade());
                        d.child(
                            canvas(
                                move |b, window, _| {
                                    fit.reached(b);
                                    let now = b.origin.y > fit.top.get() + CUT_SLACK;
                                    let reach = fit.reach.get();
                                    let moved = now && (reach - fit.edge.get()).abs() > CUT_SLACK;
                                    if moved {
                                        fit.edge.set(reach);
                                    }
                                    if now != fit.cut.replace(now) || moved {
                                        // Redraw once with the "…" (a notify from inside
                                        // the frame being drawn would wait for the next
                                        // event).
                                        let view = view.clone();
                                        window.on_next_frame(move |_, cx| {
                                            view.update(cx, |_, cx| cx.notify()).ok();
                                        });
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                    })
            }))
            .when(cut, |d| {
                let tip = tip.clone();
                d.child(
                    div()
                        .id("runtime-info-more")
                        .absolute()
                        .top_0()
                        .left(fit.edge.get())
                        .ml(crate::design::space::S0_5)
                        .h(crate::design::size::ROW)
                        .flex()
                        .items_center()
                        .px(crate::design::space::S1)
                        .rounded(radius::SM)
                        .text_color(muted)
                        .hover(move |s| s.bg(hover))
                        .child("…")
                        .tooltip(move |w, cx| Tooltip::new(tip()).build(w, cx)),
                )
            })
            .tooltip(move |w, cx| Tooltip::new(tip()).build(w, cx));
        bar = bar
            .child(info)
            .child(button(
                "runtime-refresh",
                "Refresh",
                attached,
                hover,
                border,
                move |_, _, cx| s1.update(cx, |s, cx| s.refresh_all(cx)),
            ))
            .child(button(
                "runtime-console",
                "Console",
                true,
                hover,
                border,
                cx.listener(|_, _, _, cx| cx.emit(RuntimeViewEvent::ShowConsole)),
            ))
            .child(button(
                "runtime-detach",
                "Detach",
                attached,
                hover,
                border,
                move |_, _, cx| s2.update(cx, |s, cx| s.detach(cx)),
            ))
            .child(button(
                "runtime-stop",
                "Stop",
                alive,
                hover,
                border,
                move |_, _, cx| s3.update(cx, |s, cx| s.stop(cx)),
            ))
            .child(close);
        bar.into_any_element()
    }

    fn banners(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (warn, muted, border) = (theme.warning, theme.muted_foreground, theme.border);
        let svc = self.service.read(cx);
        let mut out = Vec::new();
        let Some(slot) = svc.slot.as_ref() else {
            return out;
        };
        let line = |text: String, color: Hsla| {
            div()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_small()
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        if let Some(why) = slot.uninstrumented_reason() {
            out.push(line(why, warn));
        }
        if slot.status.state == RunState::Detached {
            out.push(line(
                "Detached: the helper is removed and the app keeps running (Stop ends it)."
                    .to_owned(),
                muted,
            ));
        }
        if !slot.remaining.is_empty() {
            out.push(line(
                format!("Still running after Stop: {}", slot.remaining.join(", ")),
                warn,
            ));
        }
        if let Some(e) = &slot.stop_error {
            out.push(line(e.to_string(), warn));
        }
        out
    }

    /// The start buttons (no run, or the last one ended).
    fn start_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, hover, warning) = (
            theme.muted_foreground,
            theme.border,
            theme.list_hover,
            theme.warning,
        );
        let can = self.trusted && self.blocked.is_none();
        let starting = self.service.read(cx).starting.is_some();
        let run = |id, kind: RunKind, cx: &mut Context<Self>| {
            button(
                id,
                kind.label(),
                can && !starting,
                hover,
                border,
                cx.listener(move |_, _, _, cx| cx.emit(RuntimeViewEvent::Run(kind))),
            )
        };
        let why: Option<SharedString> = if !self.trusted {
            Some(crate::exunit_ui::UNTRUSTED.into())
        } else {
            self.blocked.clone()
        };
        use crate::design::{TypeScale as _, icon, space};
        let _ = muted;
        let p = *crate::design::colors(cx);
        div()
            .p(space::S8)
            .flex()
            .flex_col()
            .items_center()
            .gap(space::S2)
            .text_ui()
            .text_center()
            .child(
                Icon::new(gpui_kit::assets::IconName::Activity)
                    .size(icon::LG)
                    .text_color(p.text_subtle),
            )
            .child(div().text_title().child("Nothing Running"))
            .child(
                div()
                    .max_w(rems(30.))
                    .text_color(p.text_muted)
                    .child("Run the app to see its applications, supervision tree, processes and nodes."),
            )
            .child(
                div()
                    .pt(space::S2)
                    .flex()
                    .gap(space::S2)
                    .child(run("runtime-run", RunKind::Run, cx))
                    .child(run("runtime-run-iex", RunKind::Iex, cx))
                    .child(run("runtime-run-plain", RunKind::Plain, cx)),
            )
            .child(
                div()
                    .max_w(rems(30.))
                    .text_small()
                    .text_color(p.text_muted)
                    .child("Run and Run in IEx load the runtime helper into the VM (read-only); Run Plain starts the same command without it."),
            )
            .when_some(why, |d, why| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .text_small()
                        .child(div().text_color(warning).child(why))
                        .when(!self.trusted, |d| {
                            d.child(button(
                                "runtime-trust",
                                "Trust Folder…",
                                true,
                                hover,
                                border,
                                cx.listener(|_, _, _, cx| cx.emit(RuntimeViewEvent::Trust)),
                            ))
                        }),
                )
            })
            .into_any_element()
    }

    fn tabs(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use crate::design::{size, space};
        let p = *crate::design::colors(cx);
        let muted = p.text_muted;
        let border = p.border;
        let svc = self.service.read(cx);
        // Title Case tabs with their count after the name, as the Phoenix view's (ADR 1022).
        let procs_count = svc.procs.loaded.then(|| {
            let t = &svc.procs.table;
            if t.omitted() > 0 {
                format!(
                    "{} of {}",
                    rows::grouped(t.rows().len() as u64),
                    rows::grouped(t.total())
                )
            } else {
                rows::grouped(t.rows().len() as u64).to_string()
            }
        });
        let nodes_count = (!svc.nodes.peers.is_empty()).then(|| svc.nodes.peers.len().to_string());
        let busy = svc.tree.busy || svc.procs.busy || svc.nodes.busy;
        let tab = |id: &'static str,
                   label: &'static str,
                   count: Option<String>,
                   which: Tab,
                   this: &Self,
                   cx: &mut Context<Self>| {
            let on = this.tab == which;
            div()
                .id(id)
                .role(Role::Tab)
                .aria_selected(on)
                .h(size::ICON_BUTTON)
                .px(space::S2)
                .flex()
                .items_center()
                .gap(space::S1_5)
                .rounded(radius::SM)
                .text_ui()
                .cursor_pointer()
                .text_color(if on { p.text } else { p.text_muted })
                .when(on, |d| d.bg(p.selected_inactive))
                .when(!on, |d| d.hover(move |s| s.bg(p.hover)))
                .child(label)
                .children(count.map(|n| {
                    div()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .child(SharedString::from(n))
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((g, _)) = &this.graph {
                        let on = which == Tab::Tree && this.graph_on;
                        g.update(cx, |g, cx| g.set_active(on, cx));
                    }
                    match which {
                        Tab::Processes => this.show_processes(cx),
                        _ => {
                            this.tab = which;
                            cx.notify();
                        }
                    }
                }))
                .test_support()
        };
        div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S0_5)
            .px(space::S1_5)
            .border_b_1()
            .border_color(border)
            .child(tab("rt-tab-tree", "Supervision", None, Tab::Tree, self, cx))
            .child(tab(
                "rt-tab-procs",
                "Processes",
                procs_count,
                Tab::Processes,
                self,
                cx,
            ))
            .child(tab(
                "rt-tab-nodes",
                "Nodes",
                nodes_count,
                Tab::Nodes,
                self,
                cx,
            ))
            .child(div().flex_1())
            .when(busy, |d| {
                d.child(
                    div()
                        .px_2()
                        .text_small()
                        .text_color(muted)
                        .child("refreshing…"),
                )
            })
            .when(self.tab == Tab::Tree, |d| d.child(self.mode_toggle(cx)))
            .when(self.tab == Tab::Processes, |d| {
                d.child(
                    div()
                        .w(px(260.))
                        .px_1()
                        .child(Input::new(&self.search).small()),
                )
            })
            .into_any_element()
    }

    // ---- supervision tree -------------------------------------------------------------

    fn render_tree_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, warn, bad, active, hover, changed_bg) = (
            theme.foreground,
            theme.muted_foreground,
            theme.warning,
            theme.danger,
            theme.list_active,
            theme.list_hover,
            theme.warning.opacity(0.12),
        );
        let mono = theme.mono_font_family.clone();
        let svc = self.service.read(cx);
        let tree = svc.tree.tree.clone();
        let rows_ = svc.tree.rows.clone();
        let refresh = tree.refreshes();
        let selected = self.selected;
        let mut out = Vec::with_capacity(range.len());
        for i in range {
            let Some(row) = rows_.get(i).copied() else {
                break;
            };
            let indent = px(10. + 16. * row.depth() as f32);
            let base = div()
                .id(("rt-tree-row", i))
                .role(Role::TreeItem)
                .w_full()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .gap_1()
                .pl(indent)
                .pr_2()
                .text_small()
                .whitespace_nowrap();
            let el = match row {
                TreeRow::Node { id, .. } => {
                    let Some(n) = tree.get(id) else {
                        out.push(base.into_any_element());
                        continue;
                    };
                    let expandable = n.is_supervisor && n.kind != NodeKind::Application;
                    let arrow = if n.kind == NodeKind::Application || n.expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    };
                    let mut label = String::new();
                    match n.kind {
                        NodeKind::Application => label.push_str(tree.sym(n.label)),
                        // The registered name (an atom), else the child ID as rendered.
                        _ => match n.name {
                            Some(name) => rows::module_text(tree.sym(name), &mut label),
                            None => label.push_str(tree.sym(n.label)),
                        },
                    }
                    let pid = n.pid.map(rows::pid_text).unwrap_or_default();
                    let state = n.state;
                    let is_sel = selected == Some(Selected::Tree(id));
                    let recent = refresh > 1 && n.changed == refresh;
                    let restarts = n.restarts;
                    let prev = n.previous_pid.map(rows::pid_text);
                    let kind_text = match n.kind {
                        NodeKind::Application
                            if n.pid.is_none() && tree.children(id).is_empty() =>
                        {
                            "library"
                        }
                        NodeKind::Application => "application",
                        _ if n.is_supervisor => "supervisor",
                        _ => "",
                    };
                    base.cursor_pointer()
                        .when(is_sel, |d| d.bg(active))
                        .when(!is_sel && recent, |d| d.bg(changed_bg))
                        .hover(move |s| s.bg(hover))
                        .child(
                            div()
                                .w(px(14.))
                                .flex_none()
                                .text_color(muted)
                                .when(expandable || n.kind == NodeKind::Application, |d| {
                                    d.child(Icon::new(arrow).xsmall())
                                }),
                        )
                        .child(
                            div()
                                .text_color(if state == ChildState::Exited {
                                    muted
                                } else {
                                    fg
                                })
                                .when(state == ChildState::Exited, |d| d.line_through())
                                .child(label),
                        )
                        .when(!pid.is_empty(), |d| {
                            d.child(div().font_family(mono.clone()).text_color(muted).child(pid))
                        })
                        .when(!kind_text.is_empty(), |d| {
                            d.child(div().text_color(muted).child(kind_text))
                        })
                        .when(state != ChildState::Running, |d| {
                            d.child(
                                div()
                                    .text_color(if state == ChildState::Exited {
                                        bad
                                    } else {
                                        warn
                                    })
                                    .child(rows::state_text(state)),
                            )
                        })
                        .when(restarts > 0, |d| {
                            let tip = match prev {
                                Some(p) => {
                                    format!("Restarted {restarts}× this session; previous PID {p}")
                                }
                                None => format!("Restarted {restarts}× this session"),
                            };
                            d.child(
                                div()
                                    .id(("rt-restart", i))
                                    .px_1()
                                    .rounded(radius::SM)
                                    .bg(warn.opacity(0.18))
                                    .text_color(warn)
                                    .child(format!("↻ {restarts}"))
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                            )
                        })
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            this.selected = Some(Selected::Tree(id));
                            let toggle = ev.click_count() > 1 || ev.position().x < indent + px(16.);
                            if toggle && expandable {
                                let op = if this
                                    .service
                                    .read(cx)
                                    .tree
                                    .tree
                                    .get(id)
                                    .is_some_and(|n| n.expanded)
                                {
                                    TreeOp::Collapse(id)
                                } else {
                                    TreeOp::Expand(id)
                                };
                                this.service
                                    .update(cx, |s, cx| s.tree_job(vec![op], false, None, cx));
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }
                TreeRow::Loading { .. } => base
                    .text_color(muted)
                    .child("loading children…")
                    .into_any_element(),
                TreeRow::More { omitted, .. } => base
                    .text_color(muted)
                    .child(format!(
                        "… {} more (the first 500 children are listed)",
                        rows::grouped(omitted)
                    ))
                    .into_any_element(),
                TreeRow::Refused {
                    parent,
                    count,
                    limit,
                    ..
                } => base
                    .child(div().text_color(warn).child(format!(
                        "{} children (more than {}): listing them is expensive for the VM",
                        rows::grouped(count),
                        rows::grouped(limit)
                    )))
                    .child(
                        div()
                            .id(("rt-confirm", i))
                            .px_1()
                            .rounded(radius::SM)
                            .border_1()
                            .border_color(warn)
                            .cursor_pointer()
                            .child("Confirm to list")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.service.update(cx, |s, cx| {
                                    s.tree_job(vec![TreeOp::Confirm(parent)], true, None, cx)
                                })
                            })),
                    )
                    .into_any_element(),
                TreeRow::Failed { parent, .. } => {
                    let msg = match tree.get(parent).map(|n| &n.expansion) {
                        Some(ide_runtime::helper::model::Expansion::Failed(m)) => m.clone(),
                        _ => "failed".to_owned(),
                    };
                    base.text_color(bad)
                        .child(format!("could not list children: {msg}"))
                        .into_any_element()
                }
            };
            out.push(el);
        }
        out
    }

    fn tree_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let svc = self.service.read(cx);
        let n = svc.tree.rows.len();
        let note = match (&svc.tree.error, svc.tree.last) {
            (Some(e), _) => Some(format!("Refresh failed: {e}")),
            (None, Some(r)) => Some(format!(
                "Refreshed in {:.1} ms · {} answers, {} unchanged · {} rows · {} restarted, {} new, {} exited",
                r.elapsed.as_secs_f64() * 1e3,
                r.stats.answers,
                r.stats.unchanged,
                r.stats.rows,
                r.stats.restarted,
                r.stats.added,
                r.stats.exited
            )),
            _ => None,
        };
        if n == 0 {
            let waiting = svc
                .slot
                .as_ref()
                .filter(|s| s.waiting_for_app)
                .and_then(|s| s.app.as_deref());
            let text: SharedString = if let Some(app) = waiting {
                format!("Waiting for :{app} to start…").into()
            } else if svc.tree.busy {
                "Loading applications…".into()
            } else if svc.client().is_some() {
                "No applications yet: Refresh.".into()
            } else {
                "The supervision tree needs the runtime helper (Run or Run in IEx).".into()
            };
            return div()
                .p_3()
                .text_small()
                .text_color(muted)
                .child(text)
                .into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("rt-tree", n, cx.processor(Self::render_tree_rows))
                            .size_full()
                            .track_scroll(&self.tree_scroll),
                    )
                    .vertical_scrollbar(&self.tree_scroll),
            )
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_small()
                        .text_color(muted)
                        .child(note),
                )
            })
            .into_any_element()
    }

    // ---- process table -------------------------------------------------------------------

    fn render_proc_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, active, hover, changed_bg, link) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
            theme.warning.opacity(0.12),
            theme.link,
        );
        let mono = theme.mono_font_family.clone();
        let table = self.service.read(cx).procs.table.clone();
        let refresh = table.refreshes();
        let mut out = Vec::with_capacity(range.len());
        for i in range {
            let Some(&ri) = self.matches.get(i) else {
                break;
            };
            let Some(r) = table.rows().get(ri as usize) else {
                break;
            };
            let pid = r.pid;
            let mut name = String::new();
            proc_name(&table, r, &mut name);
            let mut current = String::new();
            if let Some(m) = r.current {
                rows::sym_mfa_text(&m, |s| table.sym(s), &mut current);
            }
            let cur_link = r.current.map(|m| {
                (
                    table.sym(m.module).to_owned(),
                    table.sym(m.function).to_owned(),
                    m.arity,
                )
            });
            let is_sel = self.selected == Some(Selected::Proc(pid));
            let recent = refresh > 1 && r.changed == refresh;
            let cell = |w: f32, text: String, right: bool| {
                div()
                    .w(px(w))
                    .flex_none()
                    .truncate()
                    .when(right, |d| d.text_right())
                    .child(text)
            };
            out.push(
                div()
                    .id(("rt-proc", i))
                    .role(Role::Row)
                    .w_full()
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .text_small()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(active))
                    .when(!is_sel && recent, |d| d.bg(changed_bg))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(fg)
                            .child(name),
                    )
                    .child(
                        cell(COL_PID, rows::pid_text(pid), false)
                            .font_family(mono.clone())
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .id(("rt-proc-fn", i))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(link)
                            .child(current)
                            .when_some(cur_link, |d, (m, f, a)| {
                                d.on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(RuntimeViewEvent::Source {
                                        module: m.clone(),
                                        function: Some((f.clone(), a)),
                                    })
                                }))
                            }),
                    )
                    .child(cell(COL_MEM, rows::bytes_text(r.memory), true))
                    .child(cell(COL_MBOX, rows::grouped(r.message_queue_len), true))
                    .child(cell(COL_REDS, rows::grouped(r.reductions), true))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(Selected::Proc(pid));
                        cx.notify();
                    }))
                    .test_support()
                    .into_any_element(),
            );
        }
        out
    }

    fn procs_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let svc = self.service.read(cx);
        let table = svc.procs.table.clone();
        let loaded = svc.procs.loaded;
        let note = match (&svc.procs.error, svc.procs.last) {
            (Some(e), _) => Some(format!("Refresh failed: {e}")),
            (None, Some((s, took))) => {
                let mut t = format!(
                    "Refreshed in {:.1} ms · {} rows received, {} unchanged, {} new, {} gone",
                    took.as_secs_f64() * 1e3,
                    s.received,
                    s.same,
                    s.added,
                    s.removed
                );
                if s.delta {
                    t.push_str(" (incremental)");
                }
                Some(t)
            }
            _ => None,
        };
        let omitted = table.omitted();
        let total = table.total();
        let attached = svc.client().is_some();
        let busy = svc.procs.busy;
        let _ = svc;
        if !loaded || (table.rows().is_empty() && busy) {
            let text = if busy || (loaded && attached) {
                "Loading processes…"
            } else if attached {
                "Refresh to list processes (never sampled automatically)."
            } else {
                "The process table needs the runtime helper (Run or Run in IEx)."
            };
            return div()
                .p_3()
                .text_small()
                .text_color(muted)
                .child(text)
                .into_any_element();
        }
        self.update_matches(&table);
        let n = self.matches.len();
        let head = |w: f32, t: &'static str, right: bool| {
            div()
                .w(px(w))
                .flex_none()
                .when(right, |d| d.text_right())
                .child(t)
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .text_small()
                    .text_color(muted)
                    .border_b_1()
                    .border_color(border)
                    .child(div().flex_1().min_w_0().truncate().child("Name"))
                    .child(head(COL_PID, "PID", false))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("Current function"),
                    )
                    .child(head(COL_MEM, "Memory", true))
                    .child(head(COL_MBOX, "Mailbox", true))
                    .child(head(COL_REDS, "Reductions", true)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("rt-procs", n, cx.processor(Self::render_proc_rows))
                            .size_full()
                            .track_scroll(&self.proc_scroll),
                    )
                    .vertical_scrollbar(&self.proc_scroll),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_small()
                    .text_color(muted)
                    .child(if omitted > 0 {
                        format!(
                            "{} of {} processes shown (limit 2,000 per refresh; {} omitted){}",
                            rows::grouped(table.rows().len() as u64),
                            rows::grouped(total),
                            rows::grouped(omitted),
                            if self.query.trim().is_empty() {
                                String::new()
                            } else {
                                format!(" · {} match", rows::grouped(n as u64))
                            }
                        )
                    } else if self.query.trim().is_empty() {
                        format!("{} processes", rows::grouped(table.rows().len() as u64))
                    } else {
                        format!(
                            "{} of {} match",
                            rows::grouped(n as u64),
                            rows::grouped(total)
                        )
                    }),
            )
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .px_3()
                        .pb_1()
                        .text_small()
                        .text_color(muted)
                        .child(note),
                )
            })
            .into_any_element()
    }

    // ---- nodes -------------------------------------------------------------------------

    fn nodes_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, border, hover) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
        );
        let svc = self.service.read(cx);
        let status = svc.slot.as_ref().map(|s| s.status.clone());
        let own_line = match &status {
            Some(st) if st.distribution_disabled => {
                "This VM: distribution disabled (unnamed node; nothing can connect to it)."
                    .to_owned()
            }
            Some(st) => format!(
                "This VM: {}",
                st.node.clone().unwrap_or_else(|| "unknown".into())
            ),
            None => "No run.".to_owned(),
        };
        let now = SystemTime::now();
        let ago = |t: SystemTime| -> String {
            let d = now.duration_since(t).unwrap_or(Duration::ZERO);
            let mut s = rows::uptime_text(d);
            s.push_str(" ago");
            s
        };
        let head = |w: f32, t: &'static str| div().w(px(w)).flex_none().child(t);
        let mut table = div().flex().flex_col().text_small().child(
            div()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .text_color(muted)
                .border_b_1()
                .border_color(border)
                .child(div().flex_1().min_w_0().truncate().child("Peer"))
                .child(head(56., "Visibility"))
                .child(head(84., "Connection"))
                .child(head(76., "First seen"))
                .child(head(80., "Last change"))
                .child(head(72., "Generation"))
                .child(head(84., "Metrics")),
        );
        for (i, p) in svc.nodes.peers.iter().enumerate() {
            let reason = p.last_down_reason.clone();
            table = table.child(
                div()
                    .id(("rt-node", i))
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(fg)
                            .child(p.name.clone()),
                    )
                    .child(head(
                        56.,
                        match p.kind {
                            PeerKind::Visible => "visible",
                            PeerKind::Hidden => "hidden",
                        },
                    ))
                    .child(
                        div()
                            .w(px(84.))
                            .flex_none()
                            .text_color(if p.connected { fg } else { muted })
                            .child(if p.connected {
                                "connected"
                            } else {
                                "disconnected"
                            }),
                    )
                    .child(div().w(px(76.)).flex_none().child(ago(p.first_seen)))
                    .child(div().w(px(80.)).flex_none().child(ago(p.last_change)))
                    .child(
                        div()
                            .w(px(72.))
                            .flex_none()
                            .child(rows::grouped(p.generation as u64)),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .flex_none()
                            .text_color(muted)
                            .child("not sampled"),
                    )
                    .when_some(reason, |d, r| {
                        d.tooltip(move |w, cx| {
                            Tooltip::new(format!(
                                "nodedown: {r} (connectivity lost; the peer may still run)"
                            ))
                            .build(w, cx)
                        })
                    }),
            );
        }
        let empty = svc.nodes.peers.is_empty();
        let err = svc.nodes.error.clone();
        let loaded = svc.nodes.loaded;
        let omitted = svc.nodes.omitted;
        let s = self.service.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_small()
                    .child(div().text_color(fg).child(own_line))
                    .child(div().flex_1())
                    .child(button(
                        "rt-nodes-refresh",
                        "Refresh nodes",
                        svc.client().is_some(),
                        hover,
                        border,
                        move |_, _, cx| s.update(cx, |s, cx| s.refresh_nodes(cx)),
                    )),
            )
            .child(table)
            .when(empty, |d| {
                d.child(div().px_3().py_2().text_small().text_color(muted).child(if loaded {
                    "No connected peers. The IDE never starts distribution, connects to nodes or reads cookies."
                } else {
                    "Not loaded yet: Refresh."
                }))
            })
            .when(omitted > 0, |d| {
                d.child(div().px_3().text_small().text_color(muted).child(format!("… {omitted} more peers")))
            })
            .when_some(err, |d, e| {
                d.child(div().px_3().text_small().text_color(theme.danger).child(format!("Refresh failed: {e}")))
            })
            .into_any_element()
    }

    // ---- selection and inspector ----------------------------------------------------

    fn details(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, border, hover, link) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
            theme.link,
        );
        let Some((pid, label)) = self.selected_pid(cx) else {
            return div()
                .p_3()
                .text_small()
                .text_color(muted)
                .child("Select a process in the tree or the table.")
                .into_any_element();
        };
        let svc = self.service.read(cx);
        let row = svc.procs.table.get(pid).copied();
        let table = svc.procs.table.clone();
        let attached = svc.client().is_some();
        let module = self.selected_module(cx);
        let mut lines: Vec<(&'static str, String)> = Vec::new();
        // A note in place of the process table's values (wrapped, muted; never cut).
        let mut note: Option<(&'static str, &'static str)> = None;
        if let Some(Selected::Tree(id)) = self.selected
            && let Some(n) = svc.tree.tree.get(id)
        {
            lines.push(("State", rows::state_text(n.state).to_owned()));
            if n.restarts > 0 {
                let mut s = String::new();
                rows::push_u64(&mut s, n.restarts as u64);
                if let Some(p) = n.previous_pid {
                    s.push_str(" · previous ");
                    p.write(&mut s);
                }
                lines.push(("Restarts", s));
            }
        }
        if let Some(r) = row {
            lines.push(("Status", format!("{:?}", r.status).to_lowercase()));
            if let Some(m) = r.initial {
                let mut s = String::new();
                rows::sym_mfa_text(&m, |x| table.sym(x), &mut s);
                lines.push(("Initial call", s));
            }
            lines.push(("Memory", rows::bytes_text(r.memory)));
            lines.push(("Mailbox", rows::grouped(r.message_queue_len)));
            lines.push(("Reductions", rows::grouped(r.reductions)));
            lines.push(("Links / monitors", format!("{} / {}", r.links, r.monitors)));
        } else {
            note = Some((
                "Metrics",
                "Not in the process table yet. Open Processes to load memory, mailbox and \
                 reductions.",
            ));
        }
        let can_source = attached && module.is_some();
        let src_label = module.as_ref().map(|(m, f)| {
            let mut s = String::from("Source: ");
            match f {
                Some((f, a)) => rows::mfa_text(m, f, *a, &mut s),
                None => rows::module_text(m, &mut s),
            }
            s
        });
        div()
            .flex_none()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .text_small()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .text_ui()
                    .text_color(fg)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .children(lines.into_iter().map(|(k, v)| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(DETAIL_KEY_W))
                            .flex_none()
                            .text_color(muted)
                            .child(k),
                    )
                    .child(div().flex_1().min_w_0().text_color(fg).truncate().child(v))
            }))
            .when_some(note, |d, (k, v)| {
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(DETAIL_KEY_W))
                                .flex_none()
                                .text_color(muted)
                                .child(k),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_color(muted)
                                .child(v),
                        ),
                )
            })
            .when_some(src_label, |d, s| {
                d.child(div().text_color(link).truncate().child(s))
            })
            .child(
                div()
                    .pt_1()
                    .flex()
                    .gap_2()
                    .child(button(
                        "rt-inspect",
                        "Inspect State",
                        attached,
                        hover,
                        border,
                        cx.listener(|this, _, _, cx| {
                            this.inspect_selected(StateOptions::default(), cx)
                        }),
                    ))
                    .child(button(
                        "rt-open-source",
                        "Open Source",
                        can_source,
                        hover,
                        border,
                        cx.listener(|this, _, _, cx| {
                            if let Some((module, function)) = this.selected_module(cx) {
                                cx.emit(RuntimeViewEvent::Source { module, function });
                            }
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_ins_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, link, bad, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.link,
            theme.danger,
            theme.list_hover,
        );
        let mono = theme.mono_font_family.clone();
        let svc = self.service.read(cx);
        let ins = &svc.inspector;
        let Some(view) = ins.view() else {
            return Vec::new();
        };
        let fetching = ins.fetching;
        let part_error = ins.part_error.clone();
        let mut out = Vec::with_capacity(range.len());
        let mut text = String::new();
        for i in range {
            let Some(row) = view.rows().get(i).copied() else {
                break;
            };
            text.clear();
            view.write_row(i, &mut text);
            let module = view.row_module(i).map(str::to_owned);
            let arrow = if row.expandable {
                Some(if row.expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
            } else {
                None
            };
            let fetchable = row.fetchable;
            let loading = fetching == Some(i);
            let err = part_error
                .as_ref()
                .filter(|(r, _)| *r == i)
                .map(|(_, e)| error_text(e));
            let kind = row.kind;
            out.push(
                div()
                    .id(("rt-ins", i))
                    .role(Role::TreeItem)
                    .w_full()
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(6. + 14. * row.depth as f32))
                    .pr_2()
                    .text_small()
                    .font_family(mono.clone())
                    .whitespace_nowrap()
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .w(px(12.))
                            .flex_none()
                            .text_color(muted)
                            .when_some(arrow, |d, a| d.child(Icon::new(a).xsmall())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(match kind {
                                RowKind::Value => fg,
                                _ => muted,
                            })
                            .child(SharedString::from(text.clone())),
                    )
                    .when(fetchable, |d| {
                        d.child(
                            div()
                                .id(("rt-ins-load", i))
                                .flex_none()
                                .px_1()
                                .text_color(link)
                                .cursor_pointer()
                                .child(if loading { "loading…" } else { "load" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.service.update(cx, |s, cx| s.inspect_fetch(i, cx))
                                })),
                        )
                    })
                    .when_some(module, |d, m| {
                        d.child(
                            div()
                                .id(("rt-ins-src", i))
                                .flex_none()
                                .px_1()
                                .text_color(link)
                                .cursor_pointer()
                                .child("source")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(RuntimeViewEvent::Source {
                                        module: m.clone(),
                                        function: None,
                                    })
                                })),
                        )
                    })
                    .when_some(err, |d, e| {
                        d.child(div().flex_none().text_color(bad).child(e))
                    })
                    .when(row.expandable, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.service.update(cx, |s, cx| s.inspect_toggle(i, cx))
                            }))
                    })
                    .test_support()
                    .into_any_element(),
            );
        }
        out
    }

    fn inspector(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, border, hover, warn, bad) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
            theme.warning,
            theme.danger,
        );
        let svc = self.service.read(cx);
        let ins = &svc.inspector;
        let Some(target) = ins.target.clone() else {
            return div()
                .p_3()
                .text_small()
                .text_color(muted)
                .child("State snapshots are taken only when you click Inspect State. They are bounded, read-only, never logged or saved.")
                .into_any_element();
        };
        let opts = ins.opts;
        let mut head = div()
            .px_3()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .text_small()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(fg)
                    .child(format!("State of {}", target.label)),
            );
        let body: AnyElement = match &ins.state {
            PaneState::Idle => div().into_any_element(),
            PaneState::Loading { since } => {
                let text = if since.elapsed() >= Duration::from_millis(100) {
                    "Taking a snapshot…"
                } else {
                    ""
                };
                div()
                    .p_3()
                    .text_small()
                    .text_color(muted)
                    .child(text)
                    .into_any_element()
            }
            PaneState::Failed(e) => {
                let too_large = matches!(
                    e,
                    ide_runtime::helper::inspect::InspectError::TooLarge { .. }
                );
                let t2 = target.clone();
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_small()
                    .child(div().text_color(bad).child(error_text(e)))
                    .when(too_large, |d| {
                        d.child(button(
                            "rt-snapshot-anyway",
                            "Snapshot anyway",
                            true,
                            hover,
                            border,
                            cx.listener(move |this, _, _, cx| {
                                let opts = StateOptions {
                                    confirm: true,
                                    ..opts
                                };
                                let t = t2.clone();
                                this.service.update(cx, |s, cx| s.inspect(t, opts, cx))
                            }),
                        ))
                    })
                    .into_any_element()
            }
            PaneState::Ready(view) => {
                let n = view.rows().len();
                let snap = view.snapshot();
                let masked = view.masked();
                let mut info = format!(
                    "{} · {} · sys:get_state {:.1} ms",
                    snap_behaviour(snap.behaviour),
                    rows::bytes_text(snap.memory),
                    snap.elapsed.as_secs_f64() * 1e3
                );
                if let Some(l) = ins.latency {
                    info.push_str(&format!(" · shown in {:.1} ms", l.as_secs_f64() * 1e3));
                }
                if snap.truncated {
                    info.push_str(" · bounded (depth 8, 100 per collection, 4 KiB binaries)");
                }
                let t3 = target.clone();
                head = head
                    .child(button(
                        "rt-ins-expand",
                        "Expand all",
                        true,
                        hover,
                        border,
                        cx.listener(|this, _, _, cx| {
                            this.service.update(cx, |s, cx| s.inspect_expand_all(cx))
                        }),
                    ))
                    .child(button(
                        "rt-ins-copy",
                        "Copy",
                        true,
                        hover,
                        border,
                        cx.listener(|this, _, _, cx| {
                            let text = this.copy_text(cx);
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }),
                    ));
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .text_small()
                            .text_color(muted)
                            .child(info),
                    )
                    .when(masked > 0 && !opts.unmask, |d| {
                        d.child(
                            div()
                                .px_3()
                                .pb_1()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_small()
                                .child(div().text_color(warn).child(format!(
                                    "{masked} value{} masked (best-effort)",
                                    if masked == 1 { "" } else { "s" }
                                )))
                                .child(button(
                                    "rt-reveal",
                                    "Reveal",
                                    true,
                                    hover,
                                    border,
                                    cx.listener(move |this, _, _, cx| {
                                        let opts = StateOptions {
                                            unmask: true,
                                            ..opts
                                        };
                                        let t = t3.clone();
                                        this.service.update(cx, |s, cx| s.inspect(t, opts, cx))
                                    }),
                                )),
                        )
                    })
                    .when(opts.unmask, |d| {
                        d.child(div().px_3().pb_1().text_small().text_color(warn).child(
                            "Secrets revealed for this snapshot (not saved; inspect again to mask)",
                        ))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                uniform_list("rt-ins-rows", n, cx.processor(Self::render_ins_rows))
                                    .size_full()
                                    .track_scroll(&self.ins_scroll),
                            )
                            .vertical_scrollbar(&self.ins_scroll),
                    )
                    .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(head)
            .child(body)
            .into_any_element()
    }

    /// The inspector's rows as indented text (masked values stay masked).
    fn copy_text(&self, cx: &App) -> String {
        let svc = self.service.read(cx);
        let Some(v) = svc.inspector.view() else {
            return String::new();
        };
        let mut s = String::new();
        for (i, r) in v.rows().iter().enumerate() {
            for _ in 0..r.depth {
                s.push_str("  ");
            }
            v.write_row(i, &mut s);
            s.push('\n');
        }
        s
    }
}

fn snap_behaviour(b: ide_runtime::helper::Behaviour) -> &'static str {
    match b {
        ide_runtime::helper::Behaviour::GenServer => "gen_server",
        ide_runtime::helper::Behaviour::GenStatem => "gen_statem",
        ide_runtime::helper::Behaviour::GenEvent => "gen_event",
        ide_runtime::helper::Behaviour::Supervisor => "supervisor",
    }
}

/// Registered name, else the initial call's module, else `—`.
fn proc_name(t: &ProcessTable, r: &ProcRow, out: &mut String) {
    if let Some(n) = r.name {
        rows::module_text(t.sym(n), out);
    } else if let Some(m) = r.initial {
        rows::module_text(t.sym(m.module), out);
    } else {
        out.push('—');
    }
}

impl Render for RuntimeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border) = (theme.background, theme.border);
        let header = self.header(cx);
        let banners = self.banners(cx);
        let svc = self.service.read(cx);
        let show_start = svc.slot.as_ref().is_none_or(|s| !s.alive());
        let has_models = !svc.tree.rows.is_empty() || svc.procs.loaded || svc.nodes.loaded;
        let main: AnyElement = if show_start && !has_models {
            self.start_panel(cx)
        } else {
            let tabs = self.tabs(cx);
            let graph = (self.tab == Tab::Tree && self.graph_on)
                .then(|| self.graph.as_ref().map(|(g, _)| g.clone()))
                .flatten();
            let content = match self.tab {
                Tab::Tree if graph.is_some() => graph
                    .map(|g| g.into_any_element())
                    .unwrap_or_else(|| div().into_any_element()),
                Tab::Tree => self.tree_panel(cx),
                Tab::Processes => self.procs_panel(cx),
                Tab::Nodes => self.nodes_panel(cx),
            };
            let details = self.details(cx);
            let inspector = self.inspector(cx);
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .when(show_start, |d| d.child(self.start_panel(cx)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(tabs)
                                .child(content),
                        )
                        .child(
                            div()
                                .w(px(400.))
                                .flex_none()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .border_l_1()
                                .border_color(border)
                                .child(details)
                                .child(inspector),
                        ),
                )
                .into_any_element()
        };
        div()
            .id("runtime-view")
            .key_context("RuntimeView")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .on_action(cx.listener(|_, _: &CloseRuntime, _, cx| cx.emit(RuntimeViewEvent::Close)))
            .child(header)
            .children(banners)
            .child(main)
    }
}
