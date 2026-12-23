//! The interactive supervision graph (ticket E-06; ADRs 0720–0733): a second view of the
//! RUNTIME view's supervision tree, drawn on a GPUI canvas.
//!
//! - **Same data.** The graph reads the service's [`SupervisionTree`] and process table
//!   (the `Arc`s a refresh swaps); it sends no request of its own except on an explicit
//!   action: expanding a supervisor (the tree view's own request), the links-and-monitors
//!   overlay (one PROCESSES request for the selected process) and Kill.
//! - **Layout.** A tidy tree in linear time ([`layout`]), stable between refreshes: a refresh
//!   that changes no structure moves nothing, and one that does animates nodes to their new
//!   places. Large supervisors are group nodes paged on demand ([`model`]). Dragged nodes are
//!   pinned per project by stable key ([`pins`]).
//! - **Drawing.** [`paint`]: culled to the viewport, cards and text only above a zoom level,
//!   a dot raster below it, nothing allocated in a steady frame.
//! - **Live.** Restarts flash with the count and the previous PID; crashed processes are red
//!   with the reason Logger printed ([`reasons`]); refresh by hand or on an interval (off by
//!   default, at most once a second, incremental).
//! - **Kill** is a write: dev runs of trusted projects only, after a confirmation, through
//!   the run's own helper (C-20's evaluate path): never another VM.

pub mod driver;
pub mod force;
mod journey;
pub mod layout;
pub mod model;
pub mod paint;
pub mod pins;
pub mod reasons;
pub mod scene;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::accesskit::Role;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_runtime::helper::model::{ChildState, PidKey, ProcessTable, SupervisionTree, TreeNodeId};

use super::{RuntimeService, TreeOp, rows};
use crate::design::{self, TypeScale as _, icon, radius, space};
use layout::{NONE, Tidy};
use model::{Filter, GraphModel, Kind, KindFilter, Metric, Metrics, ViewState};
use scene::{Camera, Dir, Orientation, Placement, Pt};

type Lucide = gpui_kit::assets::IconName;

/// "Restarted recently": within this long.
pub const RECENT: Duration = Duration::from_secs(300);
/// How long a restart flashes, and how long its callout stays.
pub const FLASH: Duration = Duration::from_millis(1400);
pub const CALLOUT: Duration = Duration::from_secs(5);
/// How long nodes take to move to their new places after a structure change.
pub const MOVE: Duration = Duration::from_millis(260);
/// Pointer travel (screen pixels) before a press becomes a drag.
const DRAG_SLOP: f32 = 4.;
/// Zoom per wheel line and per key press.
const WHEEL_ZOOM: f32 = 1.12;
const KEY_ZOOM: f32 = 1.25;
/// Pixels per wheel line when panning with a line wheel and Shift.
const WHEEL_LINE: f32 = 20.;
/// Margin around the graph when fitting it.
const FIT_MARGIN: f32 = 32.;
/// The graph opens fitted if that is at least this zoom. Else it opens as wide as the canvas
/// if that is at least this zoom (the tree's depth in view, its breadth scrolls), else at
/// [`FIRST_ZOOM`] from its top left (ADR 1065).
const FIRST_ZOOM_MIN: f32 = 0.6;
const FIRST_ZOOM: f32 = 0.8;
const TOOLBAR_SEARCH_W: f32 = 200.;
const HOVER_W: f32 = 300.;
const HOVER_OFFSET: f32 = 16.;
/// Models of graphs this large are built on a worker on refresh.
const ASYNC_MIN: usize = 1500;
/// Processes asked for in the links overlay: the selected one and its shown subtree's,
/// nearest first, at most (ADR 0936).
const OVERLAY_MAX: usize = 10_000;
/// Processes per PROCESSES request of the overlay (64 references each, [`OVERLAY_BUDGET`]).
const OVERLAY_CHUNK: usize = 1_000;
/// Byte budget of one overlay request.
const OVERLAY_BUDGET: u32 = 1 << 20;

/// OTP's and Elixir's own applications: Kill is refused there (killing one of their
/// processes can stop the VM).
const SYSTEM_APPS: &[&str] = &[
    "kernel",
    "stdlib",
    "elixir",
    "logger",
    "compiler",
    "iex",
    "mix",
    "sasl",
    "crypto",
    "ssl",
    "public_key",
    "asn1",
    "inets",
    "runtime_tools",
    "os_mon",
    "hex",
    "eex",
    "ex_unit",
];

actions!(
    runtime_graph,
    [
        GraphUp,
        GraphDown,
        GraphLeft,
        GraphRight,
        InspectState,
        SearchGraph,
        ZoomIn,
        ZoomOut,
        FitToView,
        FocusThisSubtree,
        ExpandOrCollapse,
        Back,
        CopyPid,
        DoneSearching,
    ]
);

/// The graph's keys (context `RuntimeGraph`, inside the RUNTIME view).
pub fn bind_keys(cx: &mut App) {
    let c = Some("RuntimeGraph");
    cx.bind_keys([
        KeyBinding::new("up", GraphUp, c),
        KeyBinding::new("down", GraphDown, c),
        KeyBinding::new("left", GraphLeft, c),
        KeyBinding::new("right", GraphRight, c),
        KeyBinding::new("enter", InspectState, c),
        KeyBinding::new("/", SearchGraph, c),
        KeyBinding::new("=", ZoomIn, c),
        KeyBinding::new("+", ZoomIn, c),
        KeyBinding::new("-", ZoomOut, c),
        KeyBinding::new("0", FitToView, c),
        KeyBinding::new("f", FocusThisSubtree, c),
        KeyBinding::new("space", ExpandOrCollapse, c),
        KeyBinding::new("escape", Back, c),
        KeyBinding::new("escape", DoneSearching, Some("RuntimeGraphSearch")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
            CopyPid,
            c,
        ),
    ]);
}

/// What the graph asks the RUNTIME view for.
pub enum GraphEvent {
    /// The selection changed (the details panel follows).
    Select(Option<TreeNodeId>),
    /// Open the state inspector for the node (Enter, double-click on a worker).
    Inspect(TreeNodeId),
    /// Go to the node's source (E-04).
    Source(TreeNodeId),
    /// Kill the process (confirmed; the workspace supplies the trust token).
    Kill { pid: PidKey, label: SharedString },
    /// The `measure` driver's change to the lab (`IRIDIS_PERF_GRAPH` only): Elixir run in
    /// the dev VM like Kill.
    DriverEval(String),
}

/// Why Kill is not offered for a node, if it is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KillGate {
    Allowed,
    Refused(&'static str),
}

#[derive(Clone, Copy, Debug)]
enum DragKind {
    Pan { pan0: Pt },
    Node { node: u32, pin0: Pt },
    Minimap,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    start: Pt,
    kind: DragKind,
    moved: bool,
}

/// Nodes moving to new places after a structure change.
#[derive(Debug, Default)]
struct Anim {
    from_x: Vec<f32>,
    from_y: Vec<f32>,
    /// New nodes fade in where they land.
    fresh: Vec<bool>,
    start: Option<Instant>,
}

/// A restart seen by a refresh.
#[derive(Clone, Debug)]
pub struct Flash {
    pub key: u64,
    pub start: Instant,
    pub previous: Option<PidKey>,
    pub count: u32,
}

/// The links-and-monitors overlay.
#[derive(Debug, Default)]
pub struct Overlay {
    pub on: bool,
    /// The node the edges are for, and whether its subtree's processes were included.
    pub for_key: Option<u64>,
    pub loading: bool,
    pub error: Option<SharedString>,
    /// Edges: from node, to node or satellite (`NONE` + index), link or monitor.
    pub edges: Vec<OverlayEdge>,
    /// Processes outside the tree, placed by the force layout.
    pub satellites: Vec<Satellite>,
    /// Non-process targets (ports), counted.
    pub other: u32,
    /// Processes asked for, and how many the shown subtree has (more than asked: capped
    /// at [`OVERLAY_MAX`]).
    pub asked: usize,
    pub subtree: usize,
    serial: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct OverlayEdge {
    pub from: u32,
    pub to: Target,
    pub monitor: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Node(u32),
    Satellite(u32),
}

#[derive(Clone, Debug)]
pub struct Satellite {
    pub label: SharedString,
    pub at: Pt,
}

/// Frame and layout timings (the perf driver reads them; ADR 0730).
#[derive(Clone, Debug, Default)]
pub struct GraphStats {
    /// Prepaint + paint of the canvas per frame, µs (the first 8,192 after a reset).
    pub frame_us: Vec<u32>,
    /// The same as this thread's CPU time (drivers only, Linux).
    pub frame_cpu_us: Vec<u32>,
    /// [`refresh_us`](Self::refresh_us) as this thread's CPU time.
    pub refresh_cpu_us: Vec<u32>,
    /// Model build per new tree, µs (on a worker for large graphs).
    pub build_us: Vec<u32>,
    /// Adopting a new model (flashes, fades, animation, selection), µs.
    pub layout_us: Vec<u32>,
    /// The tidy layout and placement per relayout, µs.
    pub tidy_us: Vec<u32>,
    /// UI-thread work from a new tree to its new places (adopting, layout, colours,
    /// search; the build too for small graphs), µs: the `runtime.graph.layout` metric
    /// (ADR 0730).
    pub refresh_us: Vec<u32>,
    /// Quads and text lines painted in the last frame.
    pub quads: u32,
    pub texts: u32,
    pub shaped: u32,
}

impl GraphStats {
    pub fn push(v: &mut Vec<u32>, d: Duration) {
        if v.len() < 8192 {
            v.push(d.as_micros().min(u32::MAX as u128) as u32);
        }
    }
}

/// The `measure` driver's camera position.
#[derive(Clone, Copy, Debug)]
struct Script {
    phase: usize,
    frame: u32,
}

/// See the module docs.
pub struct GraphView {
    service: Entity<RuntimeService>,
    focus: FocusHandle,
    search: Entity<InputState>,
    tree_ptr: usize,
    table_ptr: usize,
    view_dirty: bool,
    pub model: GraphModel,
    view: ViewState,
    auto_collapsed: std::collections::HashSet<u64>,
    /// The run (by serial) Expand All was sent for.
    expanded_for: Option<u64>,
    /// The model before the current one: its buffers are the next build's.
    spare: GraphModel,
    /// Per node, its index in the model a refresh replaced (`NONE`: new); and per node of
    /// that model, whether one matched it (buffers kept between refreshes, ADR 1065).
    matched: Vec<u32>,
    kept: Vec<bool>,
    /// A worker is building the model of this tree (by pointer).
    building: Option<usize>,
    /// Bumped by every build made here: a worker's older result is dropped.
    generation: u64,
    /// Strings shared by the builds (labels, modules, search text).
    intern: model::Intern,
    /// The first view is taken again when that Expand All arrives (the tree, by pointer,
    /// it was sent on is replaced), unless the camera was moved in between.
    refit: Option<usize>,
    /// The camera is the automatic first view, not moved by the user since: a change of the
    /// canvas's size (the window, the docks, the inspector) takes the first view again.
    cam_auto: bool,
    tidy: Tidy,
    laid: Option<(u64, Orientation, u64)>,
    target: Placement,
    pub shown: Placement,
    anim: Anim,
    /// Nodes that left: their card fades out where it was.
    pub ghosts: Vec<(scene::Rect, Instant)>,
    pins: pins::Layout,
    pin_offsets: HashMap<u64, Pt>,
    pins_path: Option<PathBuf>,
    pins_rev: u64,
    pub orientation: Orientation,
    pub cam: Camera,
    pub size: Pt,
    fitted: bool,
    selected: Option<u64>,
    pub sel: Option<u32>,
    pub hover: Option<u32>,
    hover_at: Pt,
    menu_target: Option<u32>,
    pub path_lit: Vec<bool>,
    query: String,
    pub filter: Filter,
    pub lit: Vec<bool>,
    pub lit_count: usize,
    pub any_dim: bool,
    pub metric: Metric,
    pub metrics: Metrics,
    tables: [Option<(Arc<ProcessTable>, Instant)>; 2],
    pub flashes: Vec<Flash>,
    restarted_at: HashMap<u64, Instant>,
    reasons: reasons::Reasons,
    killed: HashMap<PidKey, Instant>,
    pub overlay: Overlay,
    auto: Option<Duration>,
    ticker: Option<Task<()>>,
    active: bool,
    trusted: bool,
    drag: Option<Drag>,
    pub paint: paint::PaintCache,
    pub stats: GraphStats,
    /// The `measure` driver's scripted camera.
    script: Option<Script>,
    /// This frame's render and prepaint work (the frame time adds the paint).
    pub render_took: Duration,
    pub frame_prepaint: Duration,
    /// The same as this thread's CPU time (drivers only).
    pub render_cpu: Duration,
    pub prepaint_cpu: Duration,
    weak: WeakEntity<GraphView>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<GraphEvent> for GraphView {}

impl GraphView {
    pub fn new(
        service: Entity<RuntimeService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search the graph"));
        let subs = vec![
            cx.observe(&service, |this, _, cx| {
                if this.active {
                    cx.notify();
                }
            }),
            cx.subscribe(&search, |this, s, ev: &InputEvent, cx| match ev {
                InputEvent::Change => {
                    this.query = s.read(cx).value().trim().to_lowercase();
                    this.relight(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.select_first_match(cx),
                _ => {}
            }),
        ];
        GraphView {
            service,
            focus: cx.focus_handle(),
            search,
            tree_ptr: 0,
            table_ptr: 0,
            view_dirty: true,
            model: GraphModel::default(),
            view: ViewState::default(),
            auto_collapsed: Default::default(),
            expanded_for: None,
            spare: GraphModel::default(),
            matched: Vec::new(),
            kept: Vec::new(),
            building: None,
            generation: 0,
            intern: model::Intern::default(),
            refit: None,
            cam_auto: false,
            tidy: Tidy::default(),
            laid: None,
            target: Placement::default(),
            shown: Placement::default(),
            anim: Anim::default(),
            ghosts: Vec::new(),
            pins: pins::Layout::default(),
            pin_offsets: HashMap::new(),
            pins_path: None,
            pins_rev: 0,
            orientation: Orientation::LeftToRight,
            cam: Camera::default(),
            size: Pt::default(),
            fitted: false,
            selected: None,
            sel: None,
            hover: None,
            hover_at: Pt::default(),
            menu_target: None,
            path_lit: Vec::new(),
            query: String::new(),
            filter: Filter::default(),
            lit: Vec::new(),
            lit_count: 0,
            any_dim: false,
            metric: Metric::None,
            metrics: Metrics::default(),
            tables: [None, None],
            flashes: Vec::new(),
            restarted_at: HashMap::new(),
            reasons: reasons::Reasons::default(),
            killed: HashMap::new(),
            overlay: Overlay::default(),
            auto: None,
            ticker: None,
            active: false,
            trusted: false,
            drag: None,
            paint: paint::PaintCache::default(),
            stats: GraphStats::default(),
            script: None,
            render_took: Duration::ZERO,
            frame_prepaint: Duration::ZERO,
            render_cpu: Duration::ZERO,
            prepaint_cpu: Duration::ZERO,
            weak: cx.entity().downgrade(),
            _subs: subs,
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The project: its saved layout is loaded (pins and orientation).
    pub fn set_project(&mut self, root: Option<PathBuf>, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        let path = root
            .as_deref()
            .zip(crate::paths::data_dir())
            .map(|(r, d)| pins::file_for(&d, r));
        if path == self.pins_path {
            return;
        }
        self.pins_path = path.clone();
        let Some(path) = path else { return };
        let task = cx.background_spawn(async move { pins::load(&path) });
        cx.spawn(async move |this, cx| {
            let layout = task.await;
            this.update(cx, |this, cx| {
                this.orientation = layout.orientation;
                this.pin_offsets = layout.offsets();
                this.pins = layout;
                this.pins_rev += 1;
                this.fitted = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Trust changed (Kill needs a trusted folder).
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        cx.notify();
    }

    /// The graph is on screen (or not): only then does it follow refreshes and auto-refresh.
    pub fn set_active(&mut self, on: bool, cx: &mut Context<Self>) {
        self.active = on;
        if on {
            self.maybe_expand_all(cx);
            self.ensure_ticker(cx);
        } else {
            self.ticker = None;
        }
        cx.notify();
    }

    /// Opening the graph is asking for the picture: every supervisor the tree has not
    /// listed yet is listed once per run (depth 8, 500 children each), as Expand All does
    /// in the tree.
    fn maybe_expand_all(&mut self, cx: &mut Context<Self>) {
        let (serial, has_tree, at) = {
            let svc = self.service.read(cx);
            (
                svc.slot.as_ref().map(|s| s.serial),
                svc.client().is_some() && !svc.tree.tree.roots().is_empty() && !svc.tree.busy,
                Arc::as_ptr(&svc.tree.tree) as usize,
            )
        };
        if has_tree && serial.is_some() && self.expanded_for != serial {
            self.expanded_for = serial;
            self.refit = Some(at);
            self.service.update(cx, |s, cx| {
                s.tree_job(vec![TreeOp::ExpandAll], false, None, cx)
            });
        }
    }

    /// Selects the node of tree node `id` (the tree view's selection, kept across the
    /// toggle).
    /// Runs the `IRIDIS_PERF_GRAPH` driver's scenario (see [`driver`]).
    pub fn drive(&mut self, mode: driver::Mode, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("perf: graph: driving {}", mode.name());
        cx.spawn_in(window, async move |this, cx| {
            let ex = cx.background_executor().clone();
            let wait = |ms: u64| ex.timer(Duration::from_millis(ms));
            wait(900).await;
            let want = driver::select();
            let pick = move |this: &mut GraphView, cx: &mut Context<GraphView>| {
                let v = (1..this.model.len() as u32)
                    .find(|&v| this.model.nodes[v as usize].label.as_ref() == want.as_str());
                this.set_sel(v, true, cx);
                v
            };
            let shot = |what: &str| log::info!("perf: graph: shot {what}");
            match mode {
                driver::Mode::Overview => {
                    this.update(cx, |this, cx| pick(this, cx)).ok();
                    wait(500).await;
                    shot("overview");
                }
                driver::Mode::Search => {
                    let q = driver::query();
                    this.update_in(cx, |this, window, cx| {
                        this.search
                            .update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                        this.query = q.to_lowercase();
                        this.relight(cx);
                        cx.notify();
                    })
                    .ok();
                    wait(500).await;
                    shot("search");
                }
                driver::Mode::Metric => {
                    this.update(cx, |this, cx| this.set_metric(Metric::Memory, cx))
                        .ok();
                    for _ in 0..75 {
                        wait(200).await;
                        let ready = this
                            .update(cx, |this, _| {
                                this.tables[1].is_some() && this.metrics.sampled > 0
                            })
                            .unwrap_or(true);
                        if ready {
                            break;
                        }
                    }
                    wait(500).await;
                    shot("metric");
                }
                driver::Mode::Flash => {
                    this.update(cx, |this, cx| {
                        if let Some(v) = pick(this, cx) {
                            let n = &this.model.nodes[v as usize];
                            if let Some(pid) = n.pid {
                                log::info!(
                                    "perf: graph: killing {} {}",
                                    n.label,
                                    rows::pid_text(pid)
                                );
                                let label = n.label.clone();
                                this.killed.insert(pid, Instant::now());
                                cx.emit(GraphEvent::Kill { pid, label });
                            }
                        }
                    })
                    .ok();
                    for _ in 0..100 {
                        wait(50).await;
                        let seen = this
                            .update(cx, |this, _| {
                                for f in &this.flashes {
                                    log::info!(
                                        "perf: graph: flash: {} restart(s), previous {}",
                                        f.count,
                                        f.previous.map(rows::pid_text).unwrap_or_default()
                                    );
                                }
                                this.flashes.len()
                            })
                            .unwrap_or(1);
                        if seen > 0 {
                            log::info!("perf: graph: {seen} node(s) flashed");
                            break;
                        }
                    }
                    wait(250).await;
                    shot("flash");
                }
                driver::Mode::Measure => Self::measure(this, cx).await,
            }
        })
        .detach();
    }

    async fn measure(this: WeakEntity<GraphView>, cx: &mut AsyncWindowContext) {
        let ex = cx.background_executor().clone();
        let wait = |ms: u64| ex.timer(Duration::from_millis(ms));
        // Every page of every group open: the graph holds the whole tree.
        this.update(cx, |this, cx| {
            for n in &this.model.nodes {
                if n.group {
                    this.view.pages.insert(n.key, u32::MAX / model::PAGE);
                }
            }
            this.view_dirty = true;
            this.fitted = false;
            cx.notify();
        })
        .ok();
        wait(1500).await;
        let mut out = String::from("{\n");
        let nodes = this.update(cx, |this, _| this.model.len()).unwrap_or(0);
        // The same tree as the tree view: every process row of the list is a node of the
        // graph, except under the applications the graph folded.
        let (rows, missing, folded) = this
            .update(cx, |this, cx| {
                let svc = this.service.read(cx);
                let tree = &svc.tree.tree;
                let (mut rows, mut missing, mut folded) = (0, 0, 0);
                for r in svc.tree.rows.iter() {
                    let rows::TreeRow::Node { id, .. } = *r else {
                        continue;
                    };
                    rows += 1;
                    if this.model.of_tree(id).is_some() {
                        continue;
                    }
                    let mut app = Some(id);
                    while let Some(a) = app.and_then(|a| tree.get(a)).and_then(|n| n.parent) {
                        app = Some(a);
                    }
                    let under_folded = app
                        .and_then(|a| this.model.of_tree(a))
                        .is_some_and(|v| this.model.nodes[v as usize].collapsed);
                    if under_folded {
                        folded += 1;
                    } else {
                        missing += 1;
                    }
                }
                (rows, missing, folded)
            })
            .unwrap_or_default();
        log::info!(
            "perf: graph: tree view rows {rows}: {} in the graph, {folded} under folded applications, {missing} missing",
            rows - missing - folded
        );
        out.push_str(&format!(
            "  \"nodes\": {nodes},\n  \"tree_rows\": {rows},\n  \"rows_missing\": {missing},\n  \"rows_folded\": {folded},\n  \"phases\": [\n"
        ));
        // perf-e2e samples (ADR 0931): the frames of the camera phase with the worst p95,
        // and the "fifty" refreshes' UI-thread times.
        let mut worst: (u32, Vec<u32>) = (0, Vec::new());
        let mut fifty: Vec<u32> = Vec::new();
        for (i, &(name, _, _)) in driver::PHASES.iter().enumerate() {
            this.update(cx, |this, cx| {
                this.stats.frame_us.clear();
                this.stats.frame_cpu_us.clear();
                this.script = Some(Script { phase: i, frame: 0 });
                cx.notify();
            })
            .ok();
            loop {
                wait(100).await;
                if this
                    .update(cx, |this, _| this.script.is_none())
                    .unwrap_or(true)
                {
                    break;
                }
            }
            let (s, c, quads, texts) = this
                .update(cx, |this, _| {
                    let s = driver::summary(&this.stats.frame_us);
                    if s.1 >= worst.0 {
                        worst = (s.1, this.stats.frame_us.clone());
                    }
                    (
                        s,
                        driver::summary(&this.stats.frame_cpu_us),
                        this.stats.quads,
                        this.stats.texts,
                    )
                })
                .unwrap_or_default();
            log::info!(
                "perf: graph: frame {name}: p50 {} µs, p95 {} µs, max {} µs; CPU p50 {} µs, p95 {} µs, max {} µs ({quads} quads, {texts} texts in the last)",
                s.0,
                s.1,
                s.2,
                c.0,
                c.1,
                c.2
            );
            out.push_str(&format!(
                "    {{\"name\": \"{name}\", \"wall_us\": [{}, {}, {}], \"cpu_us\": [{}, {}, {}], \"quads\": {quads}, \"texts\": {texts}}}{}\n",
                s.0,
                s.1,
                s.2,
                c.0,
                c.1,
                c.2,
                if i + 1 < driver::PHASES.len() { "," } else { "" }
            ));
        }
        // The links overlay of the node with the most children (WorkerSup's 10,000;
        // ADR 0936), each linked to one process outside the tree, then the sweep again
        // with its edges drawn. Informational: not part of `runtime.graph.frame`, which
        // stays the four camera phases.
        this.update(cx, |_, cx| {
            cx.emit(GraphEvent::DriverEval(driver::LINKER_START.into()));
        })
        .ok();
        wait(2000).await;
        let started = Instant::now();
        let asked = this
            .update(cx, |this, cx| {
                let v = (0..this.model.len() as u32).max_by_key(|&v| this.model.children(v).len());
                this.sel = v;
                this.selected = v.map(|v| this.model.nodes[v as usize].key);
                this.overlay.on = true;
                this.load_overlay(cx);
                cx.notify();
                this.overlay.asked
            })
            .unwrap_or(0);
        for _ in 0..600 {
            wait(100).await;
            if !this
                .update(cx, |this, _| this.overlay.loading)
                .unwrap_or(false)
            {
                break;
            }
        }
        let load_ms = started.elapsed().as_millis();
        this.update(cx, |this, cx| {
            this.stats.frame_us.clear();
            this.stats.frame_cpu_us.clear();
            this.script = Some(Script {
                phase: driver::PHASES.len() - 1,
                frame: 0,
            });
            cx.notify();
        })
        .ok();
        loop {
            wait(100).await;
            if this
                .update(cx, |this, _| this.script.is_none())
                .unwrap_or(true)
            {
                break;
            }
        }
        let links = this
            .update(cx, |this, cx| {
                let s = driver::summary(&this.stats.frame_us);
                let c = driver::summary(&this.stats.frame_cpu_us);
                let (edges, error) = (this.overlay.edges.len(), this.overlay.error.clone());
                this.overlay = Overlay::default();
                cx.emit(GraphEvent::DriverEval(driver::LINKER_STOP.into()));
                cx.notify();
                log::info!(
                    "perf: graph: links: {asked} processes asked, {edges} edges in {load_ms} ms{}; sweep with the edges: p50 {} µs, p95 {} µs, max {} µs (CPU p95 {} µs)",
                    error.map(|e| format!(" ({e})")).unwrap_or_default(),
                    s.0,
                    s.1,
                    s.2,
                    c.1
                );
                format!(
                    "  \"links\": {{\"asked\": {asked}, \"edges\": {edges}, \"load_ms\": {load_ms}, \"wall_us\": [{}, {}, {}], \"cpu_us\": [{}, {}, {}]}},\n",
                    s.0, s.1, s.2, c.0, c.1, c.2
                )
            })
            .unwrap_or_default();
        out.push_str("  ],\n");
        out.push_str(&links);
        // Refreshes: the model is rebuilt from each new tree (relaid only if the structure
        // changed). Two kinds, summarised apart:
        // - "fifty": rounds that start 50 workers under WorkerSup, then stop 50 (50 nodes
        //   arrive or leave), each followed by a refresh;
        // - "subtree": four workers killed at once, which exceeds WorkerSup's restart
        //   intensity (3 in 5 s): WorkerSup itself restarts with 10,000 new workers.
        for kind in ["fifty", "subtree"] {
            this.update(cx, |this, _| {
                this.stats.build_us.clear();
                this.stats.layout_us.clear();
                this.stats.tidy_us.clear();
                this.stats.refresh_us.clear();
                this.stats.refresh_cpu_us.clear();
            })
            .ok();
            let rounds = if kind == "fifty" { driver::ROUNDS } else { 2 };
            for round in 0..rounds {
                this.update(cx, |this, cx| {
                    if kind == "fifty" {
                        cx.emit(GraphEvent::DriverEval(driver::fifty_source(round).into()));
                    } else {
                        let victims: Vec<(PidKey, SharedString)> = this
                            .model
                            .nodes
                            .iter()
                            .filter(|n| n.kind == Kind::Worker && !n.pinnable)
                            .filter_map(|n| Some((n.pid?, n.label.clone())))
                            .take(4)
                            .collect();
                        for (pid, label) in victims {
                            cx.emit(GraphEvent::Kill { pid, label });
                        }
                    }
                })
                .ok();
                wait(if kind == "fifty" { 700 } else { 1500 }).await;
                this.update(cx, |this, cx| {
                    this.service.update(cx, |s, cx| s.refresh_all(cx));
                })
                .ok();
                // A restarted OtpLab.Supervisor child counts against its intensity too:
                // the subtree rounds are 8 s apart.
                wait(if kind == "fifty" { 900 } else { 8000 }).await;
            }
            let (cpu, bu, rb, tidy, all, n) = this
                .update(cx, |this, _| {
                    if kind == "fifty" {
                        fifty.clone_from(&this.stats.refresh_us);
                    }
                    (
                        driver::summary(&this.stats.refresh_cpu_us),
                        driver::summary(&this.stats.build_us),
                        driver::summary(&this.stats.layout_us),
                        driver::summary(&this.stats.tidy_us),
                        driver::summary(&this.stats.refresh_us),
                        this.stats.refresh_us.len(),
                    )
                })
                .unwrap_or_default();
            log::info!(
                "perf: graph: {kind}: {n} refreshes: UI thread p50 {} µs, p95 {} µs, max {} µs \
                 (CPU p50 {} µs, p95 {} µs, max {} µs; adopt p95 {} µs, relayout p95 {} µs); \
                 build on a worker p50 {} µs, p95 {} µs",
                all.0,
                all.1,
                all.2,
                cpu.0,
                cpu.1,
                cpu.2,
                rb.1,
                tidy.1,
                bu.0,
                bu.1
            );
            out.push_str(&format!(
                "  \"{kind}\": {{\"refreshes\": {n}, \"ui_us\": [{}, {}, {}], \"ui_cpu_us\": [{}, {}, {}], \"build_us\": [{}, {}, {}], \"adopt_us\": [{}, {}, {}], \"relayout_us\": [{}, {}, {}]}}{}\n",
                all.0,
                all.1,
                all.2,
                cpu.0,
                cpu.1,
                cpu.2,
                bu.0,
                bu.1,
                bu.2,
                rb.0,
                rb.1,
                rb.2,
                tidy.0,
                tidy.1,
                tidy.2,
                if kind == "fifty" { "," } else { "" }
            ));
        }
        out.push_str(&format!(
            "  ,\"metrics\": {{\"runtime.graph.frame\": [{}], \"runtime.graph.layout\": [{}]}}\n}}\n",
            driver::ms_list(&worst.1),
            driver::ms_list(&fifty)
        ));
        if let Some(p) = driver::out()
            && let Err(e) = std::fs::write(&p, out)
        {
            log::warn!("perf: graph: writing {}: {e}", p.display());
        }
        log::info!("perf: graph: shot measure");
        // A perf-e2e run (a trace file) stops the lab, then ends here, so a scenario
        // leaves nothing behind; a screenshot run keeps the window and the lab.
        if crate::perf::e2e_run() {
            this.update(cx, |this, cx| this.service.update(cx, |s, cx| s.stop(cx)))
                .ok();
            for _ in 0..150 {
                wait(100).await;
                let alive = this
                    .update(cx, |this, cx| {
                        this.service
                            .read(cx)
                            .slot
                            .as_ref()
                            .is_some_and(|s| s.alive())
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
            cx.update(|_, cx| crate::perf::driver_done(cx)).ok();
        }
    }

    /// One frame of the `measure` driver's camera. Returns whether it runs on.
    pub fn script_step(&mut self) -> bool {
        let Some(s) = &mut self.script else {
            return false;
        };
        let (_, zoom, pan) = driver::PHASES[s.phase];
        let f = s.frame;
        s.frame += 1;
        if f >= driver::FRAMES {
            self.script = None;
            return false;
        }
        let c = Pt {
            x: self.size.x / 2.,
            y: self.size.y / 2.,
        };
        if zoom > 0. {
            if f == 0 {
                // Start at the top of the graph, at the phase's zoom.
                self.cam_auto = false;
                let b = self.shown.bounds;
                self.cam.zoom = zoom;
                self.cam.pan = Pt {
                    x: c.x - (b.x + b.w / 2.) * zoom,
                    y: FIT_MARGIN - b.y * zoom,
                };
            }
            // Down the graph and a little sideways.
            self.cam.pan.y -= pan;
            self.cam.pan.x += if (f / 60) % 2 == 0 { 1. } else { -1. };
        } else {
            // A sweep from the whole graph to reading distance and back.
            let t = f as f32 / driver::FRAMES as f32;
            let k = 1. - (2. * t - 1.).abs();
            let fit = Camera::fit(self.shown.bounds, self.size, FIT_MARGIN, 1.);
            let target = fit.zoom * (1.5 / fit.zoom.max(1e-3)).powf(k);
            let now = self.cam.zoom.max(1e-6);
            self.cam.zoom_at(target / now, c);
        }
        true
    }

    pub fn select_tree(&mut self, id: Option<TreeNodeId>, cx: &mut Context<Self>) {
        self.sync(cx);
        let v = id.and_then(|id| self.model.of_tree(id));
        self.set_sel(v, false, cx);
        if let Some(v) = v {
            self.reveal(v);
        }
    }

    // ---- model ---------------------------------------------------------------------

    /// Follows the service's models (cheap when nothing changed: two pointer compares).
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (tree, table) = {
            let s = self.service.read(cx);
            (
                s.tree.tree.clone(),
                s.procs.loaded.then(|| s.procs.table.clone()),
            )
        };
        let tp = Arc::as_ptr(&tree) as usize;
        let mut relight = false;
        if let Some(t) = &table {
            let p = Arc::as_ptr(t) as usize;
            if p != self.table_ptr {
                self.table_ptr = p;
                let prev = self.tables[1].take();
                self.tables = [prev, Some((t.clone(), Instant::now()))];
                relight = true;
            }
        }
        let t0 = Instant::now();
        let c0 = driver::cpu_now();
        let fresh_tree = tp != self.tree_ptr;
        if self.active && fresh_tree {
            self.maybe_expand_all(cx);
        }
        if self.view_dirty || (fresh_tree && self.model.len() < ASYNC_MIN) {
            // The user changed the view (or the graph is small): built here, now.
            self.tree_ptr = tp;
            self.view_dirty = false;
            // Anything built elsewhere is older than this.
            self.generation += 1;
            self.auto_collapse(&tree);
            let t1 = Instant::now();
            let mut m = std::mem::take(&mut self.spare);
            model::build_with(&tree, &self.view, &mut m, &mut self.intern);
            GraphStats::push(&mut self.stats.build_us, t1.elapsed());
            self.adopt(m, &tree, cx);
            relight = true;
        } else if fresh_tree && self.building.is_none() {
            // A refresh of a large graph: the model is built on a worker and adopted when
            // it is ready (`adopt_built`); this frame keeps the current one.
            self.build_elsewhere(tree, tp, cx);
        }
        self.settle(tp, relight, cx);
        if fresh_tree && tp == self.tree_ptr && !self.model.is_empty() {
            GraphStats::push(&mut self.stats.refresh_us, t0.elapsed());
            GraphStats::push(&mut self.stats.refresh_cpu_us, driver::cpu_since(c0));
        }
    }

    /// After a model change: relayout if the structure changed, the first view's refit,
    /// colours and search.
    fn settle(&mut self, tp: usize, relight: bool, cx: &mut Context<Self>) {
        let laid = (self.model.structure, self.orientation, self.pins_rev);
        if self.laid != Some(laid) && !self.model.is_empty() {
            self.relayout(laid);
        }
        if self.refit.is_some_and(|at| at != tp) && !self.service.read(cx).tree.busy {
            self.refit = None;
            self.fitted = false;
            self.first_view();
        }
        if relight {
            self.remetric();
            self.relight(cx);
        }
    }

    /// OTP's and Elixir's own applications start collapsed (once: the user's choice
    /// sticks), so the project's application is what the graph opens on.
    fn auto_collapse(&mut self, tree: &SupervisionTree) {
        for &r in tree.roots() {
            if let Some(n) = tree.get(r) {
                let name = tree.sym(n.label);
                if SYSTEM_APPS.contains(&name) {
                    let key = model::key_of(0, &[b"app", name.as_bytes()]);
                    if self.auto_collapsed.insert(key) {
                        self.view.collapsed.insert(key);
                    }
                }
            }
        }
    }

    /// Builds the model of `tree` on a worker, with the view as it is now; the result is
    /// adopted unless the view changed (or a newer tree was built here) in between.
    fn build_elsewhere(&mut self, tree: Arc<SupervisionTree>, tp: usize, cx: &mut Context<Self>) {
        self.auto_collapse(&tree);
        self.building = Some(tp);
        let generation = self.generation;
        let view = self.view.clone();
        let mut m = std::mem::take(&mut self.spare);
        let mut intern = std::mem::take(&mut self.intern);
        let task = cx.background_spawn(async move {
            let t0 = Instant::now();
            model::build_with(&tree, &view, &mut m, &mut intern);
            (tree, m, intern, t0.elapsed())
        });
        cx.spawn(async move |this, cx| {
            let (tree, m, intern, took) = task.await;
            this.update(cx, |this, cx| {
                this.adopt_built(tp, generation, &tree, m, intern, took, cx)
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn adopt_built(
        &mut self,
        tp: usize,
        generation: u64,
        tree: &SupervisionTree,
        m: GraphModel,
        intern: model::Intern,
        took: Duration,
        cx: &mut Context<Self>,
    ) {
        self.building = None;
        self.intern = intern;
        if generation != self.generation {
            // The view changed meanwhile: built again on the next sync.
            self.spare = m;
            cx.notify();
            return;
        }
        let t0 = Instant::now();
        let c0 = driver::cpu_now();
        GraphStats::push(&mut self.stats.build_us, took);
        self.tree_ptr = tp;
        self.adopt(m, tree, cx);
        self.settle(tp, true, cx);
        GraphStats::push(&mut self.stats.refresh_us, t0.elapsed());
        GraphStats::push(&mut self.stats.refresh_cpu_us, driver::cpu_since(c0));
        // A newer tree may be waiting (the next sync builds it).
        cx.notify();
    }

    /// Makes `m` (built from `tree`) the model: restart flashes, fading cards of nodes that
    /// left, the move animation, the selection by key, exit reasons.
    fn adopt(&mut self, m: GraphModel, tree: &SupervisionTree, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let old = std::mem::replace(&mut self.model, m);
        // Each node's index in the old model, in one ordered pass (ADR 1065).
        self.model.match_old(&old, &mut self.matched);
        // Restarts seen by this refresh (same key, more restarts): flash them.
        let now = Instant::now();
        if !old.is_empty() {
            for (n, &o) in self.model.nodes.iter().zip(&self.matched) {
                if o != NONE && n.restarts > old.nodes[o as usize].restarts {
                    self.flashes.push(Flash {
                        key: n.key,
                        start: now,
                        previous: n.previous_pid,
                        count: n.restarts,
                    });
                    self.restarted_at.insert(n.key, now);
                }
            }
        }
        // Cards of nodes that left fade out where they were.
        if !old.is_empty() && old.structure != self.model.structure {
            // An old node no new one matched has left.
            self.kept.clear();
            self.kept.resize(old.len(), false);
            for &o in &self.matched {
                if o != NONE {
                    self.kept[o as usize] = true;
                }
            }
            for i in 1..old.len().min(self.shown.x.len()) {
                if !self.kept[i] {
                    self.ghosts.push((self.shown.card(i as u32), now));
                }
            }
            self.ghosts.truncate(256);
            // Where the surviving nodes are drawn now: they move from there.
            self.anim.from_x.clear();
            self.anim.from_y.clear();
            self.anim.fresh.clear();
            for &o in &self.matched {
                match Some(o).filter(|&i| i != NONE && (i as usize) < self.shown.x.len()) {
                    Some(i) => {
                        self.anim.from_x.push(self.shown.x[i as usize]);
                        self.anim.from_y.push(self.shown.y[i as usize]);
                        self.anim.fresh.push(false);
                    }
                    None => {
                        self.anim.from_x.push(f32::NAN);
                        self.anim.from_y.push(f32::NAN);
                        self.anim.fresh.push(true);
                    }
                }
            }
            self.anim.start = Some(now);
        }
        self.sel = self.selected.and_then(|k| self.model.of_key(k));
        self.hover = None;
        self.menu_target = None;
        self.scan_reasons(cx);
        let refresh_overlay = self.overlay.on && self.overlay.for_key.is_some();
        let took = t0.elapsed();
        GraphStats::push(&mut self.stats.layout_us, took);
        if driver::mode() == Some(driver::Mode::Measure) {
            log::info!(
                "perf: graph: adopted the model of refresh {} in {} µs ({} nodes, was {})",
                tree.refreshes(),
                took.as_micros(),
                self.model.len(),
                old.len(),
            );
        }
        self.spare = old;
        if refresh_overlay {
            self.load_overlay(cx);
        }
    }

    fn relayout(&mut self, laid: (u64, Orientation, u64)) {
        let t0 = Instant::now();
        let structure_changed = self.laid.is_none_or(|l| l.0 != laid.0);
        self.laid = Some(laid);
        self.tidy.layout(&self.model.forest);
        scene::place(
            &self.model,
            &self.tidy,
            self.orientation,
            &self.pin_offsets,
            &mut self.target,
        );
        let n = self.model.len();
        let animate = structure_changed
            && self.anim.start.is_some()
            && self.anim.from_x.len() == n
            && self.shown.x.len() == self.shown.y.len();
        if animate {
            // `shown` interpolates from `anim.from` to `target` (paint::step_anim).
            self.shown.x.clear();
            self.shown.x.extend_from_slice(&self.target.x);
            self.shown.y.clear();
            self.shown.y.extend_from_slice(&self.target.y);
            self.shown.own_pin.clone_from(&self.target.own_pin);
            self.shown.orientation = self.target.orientation;
            self.shown.bounds = self.target.bounds;
        } else {
            self.anim.start = None;
            self.shown.clone_from(&self.target);
        }
        if !self.fitted {
            self.first_view();
        }
        self.paint.layout_changed();
        GraphStats::push(&mut self.stats.tidy_us, t0.elapsed());
    }

    /// Advances the move animation (prepaint): `shown` between the old and new places.
    /// Returns whether it is still running.
    pub fn step_anim(&mut self, now: Instant) -> bool {
        let Some(start) = self.anim.start else {
            return false;
        };
        let n = self.target.x.len();
        if self.anim.from_x.len() != n || self.shown.x.len() != n {
            self.anim.start = None;
            return false;
        }
        let t = (now.saturating_duration_since(start).as_secs_f32() / MOVE.as_secs_f32()).min(1.);
        let e = 1. - (1. - t).powi(3);
        for i in 0..n {
            let (fx, fy) = (self.anim.from_x[i], self.anim.from_y[i]);
            if fx.is_nan() {
                self.shown.x[i] = self.target.x[i];
                self.shown.y[i] = self.target.y[i];
            } else {
                self.shown.x[i] = fx + (self.target.x[i] - fx) * e;
                self.shown.y[i] = fy + (self.target.y[i] - fy) * e;
            }
        }
        if t >= 1. {
            self.anim.start = None;
            self.shown.clone_from(&self.target);
            return false;
        }
        true
    }

    /// A new node's fade-in (1 when settled).
    pub fn fade_in(&self, v: u32, now: Instant) -> f32 {
        match self.anim.start {
            Some(s) if self.anim.fresh.get(v as usize).copied().unwrap_or(false) => {
                (now.saturating_duration_since(s).as_secs_f32() / MOVE.as_secs_f32()).min(1.)
            }
            _ => 1.,
        }
    }

    fn remetric(&mut self) {
        let cur = self.tables[1].as_ref();
        let Some((table, at)) = cur else {
            self.metrics = Metrics::default();
            return;
        };
        let prev = self.tables[0]
            .as_ref()
            .map(|(t, t0)| (&**t, at.saturating_duration_since(*t0).as_secs_f64()));
        model::metrics(&self.model, self.metric, table, prev, &mut self.metrics);
    }

    fn relight(&mut self, _cx: &mut Context<Self>) {
        let now = Instant::now();
        let restarted = &self.restarted_at;
        let table = self.tables[1].as_ref().map(|(t, _)| &**t);
        self.lit_count = model::light(
            &self.model,
            &self.query,
            &self.filter,
            table,
            |k| {
                restarted
                    .get(&k)
                    .is_some_and(|t| now.saturating_duration_since(*t) < RECENT)
            },
            &mut self.lit,
        );
        self.any_dim = !self.query.is_empty() || !self.filter.is_empty();
        self.relight_path();
    }

    fn relight_path(&mut self) {
        self.path_lit.clear();
        self.path_lit.resize(self.model.len(), false);
        let mut v = self.sel.unwrap_or(NONE);
        while v != NONE && v != 0 {
            self.path_lit[v as usize] = true;
            v = self.model.parent(v);
        }
    }

    fn scan_reasons(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.read(cx);
        let Some(super::ConsoleData::Log(buf)) = svc.slot.as_ref().map(|s| &s.console) else {
            return;
        };
        let buf = super::lock(buf);
        let first = buf.dropped_lines();
        let len = buf.len() as u64;
        self.reasons.scan(first, len, |i| buf.line(i));
    }

    /// Why `v` exited or restarted, if anyone said.
    pub fn reason_of(&self, v: u32) -> Option<String> {
        let n = self.model.nodes.get(v as usize)?;
        if let Some(t) = n.previous_pid.and_then(|p| self.killed.get(&p))
            && t.elapsed() < RECENT
        {
            return Some("killed from Iridis (:kill)".into());
        }
        if let Some(p) = n.pid
            && self.killed.contains_key(&p)
            && n.state == ChildState::Exited
        {
            return Some("killed from Iridis (:kill)".into());
        }
        let by_name = self.reasons.get(n.label.as_ref());
        let by_pid = n
            .previous_pid
            .or(n.pid)
            .and_then(|p| self.reasons.get(&rows::pid_text(p)));
        by_name.or(by_pid).map(|(r, _)| r.clone())
    }

    // ---- selection and camera ---------------------------------------------------------

    fn set_sel(&mut self, v: Option<u32>, emit: bool, cx: &mut Context<Self>) {
        let v = v.filter(|&v| v != 0 && (v as usize) < self.model.len());
        self.sel = v;
        self.selected = v.map(|v| self.model.nodes[v as usize].key);
        self.relight_path();
        if emit {
            cx.emit(GraphEvent::Select(
                v.and_then(|v| self.model.nodes[v as usize].tree),
            ));
        }
        if self.overlay.on {
            self.load_overlay(cx);
        }
        cx.notify();
    }

    fn fit(&mut self) {
        if self.size.x <= 1. || self.model.is_empty() || self.shown.x.len() != self.model.len() {
            return;
        }
        self.cam = Camera::fit(self.shown.bounds, self.size, FIT_MARGIN, 1.);
        self.fitted = true;
    }

    /// The camera the graph opens with: the whole graph if it fits at a readable zoom,
    /// else reading distance from its start (the minimap shows the rest), and the
    /// selection in view.
    fn first_view(&mut self) {
        if self.size.x <= 1. || self.model.is_empty() || self.shown.x.len() != self.model.len() {
            return;
        }
        let b = self.shown.bounds;
        let fit = Camera::fit(b, self.size, FIT_MARGIN, 1.);
        if fit.zoom >= FIRST_ZOOM_MIN {
            self.cam = fit;
        } else {
            let z = first_zoom(b.w, self.size.x);
            let m = FIT_MARGIN;
            let along = |size: f32, start: f32, len: f32| {
                if len * z + 2. * m <= size {
                    size / 2. - (start + len / 2.) * z
                } else {
                    m - start * z
                }
            };
            self.cam = Camera {
                zoom: z,
                pan: Pt {
                    x: along(self.size.x, b.x, b.w),
                    y: along(self.size.y, b.y, b.h),
                },
            };
        }
        self.fitted = true;
        self.cam_auto = true;
        if let Some(v) = self.sel {
            self.reveal(v);
        }
    }

    /// The canvas was laid out at `size` (prepaint): a first fit once there is a graph.
    pub fn resized(&mut self, size: Pt) {
        let changed = self.size != size;
        self.size = size;
        // A canvas that changed size under an automatic view (the first prepaint can come
        // before the docks and the inspector have their widths) is fitted again; once the
        // user has moved the camera, theirs stays. Only on a change of size: nothing on a
        // refresh's path (ADR 1065).
        if (!self.fitted || changed && (self.cam.zoom <= 0. || self.cam_auto))
            && !self.model.is_empty()
        {
            self.first_view();
        }
    }

    fn reveal(&mut self, v: u32) {
        if (v as usize) < self.shown.x.len() && self.size.x > 0. {
            let r = self.shown.card(v);
            let zoom = self.cam.zoom;
            if zoom < scene::TEXT_ZOOM {
                // Too far out to read it: come in to reading distance around it.
                let c = self.shown.center(v);
                self.cam.zoom = 0.9;
                self.cam.pan = Pt {
                    x: self.size.x / 2. - c.x * self.cam.zoom,
                    y: self.size.y / 2. - c.y * self.cam.zoom,
                };
            } else {
                self.cam.reveal(r, self.size, FIT_MARGIN * zoom.max(0.5));
            }
        }
    }

    fn zoom_by(&mut self, f: f32, cx: &mut Context<Self>) {
        self.refit = None;
        self.cam_auto = false;
        let at = Pt {
            x: self.size.x / 2.,
            y: self.size.y / 2.,
        };
        self.cam.zoom_at(f, at);
        cx.notify();
    }

    // ---- structure actions ------------------------------------------------------------

    /// Expands or collapses `v` (a group opens its first page; an unfetched supervisor asks
    /// the tree for its children, as the tree view does).
    fn toggle(&mut self, v: u32, cx: &mut Context<Self>) {
        let Some(n) = self.model.nodes.get(v as usize).cloned() else {
            return;
        };
        match n.kind {
            Kind::More => {
                let p = n.parent;
                if let Some(pk) = self.model.nodes.get(p as usize).map(|x| x.key) {
                    if n.total > 0 {
                        *self.view.pages.entry(pk).or_insert(0) += 1;
                        self.view_dirty = true;
                    } else {
                        self.service.update(cx, |_, cx| {
                            cx.emit(super::RuntimeEvent::Notice(
                                "The tree lists the first 500 children of a supervisor (spec §8.8.2)"
                                    .into(),
                            ))
                        });
                    }
                }
            }
            Kind::Notice => {
                let parent = self.model.nodes.get(n.parent as usize).and_then(|p| p.tree);
                if let Some(id) = parent
                    && n.state == ChildState::Restarting
                {
                    self.service.update(cx, |s, cx| {
                        s.tree_job(vec![TreeOp::Confirm(id)], true, None, cx)
                    });
                }
            }
            Kind::Supervisor if n.unfetched => {
                if let Some(id) = n.tree {
                    self.service.update(cx, |s, cx| {
                        s.tree_job(vec![TreeOp::Expand(id)], false, None, cx)
                    });
                }
            }
            Kind::Supervisor | Kind::App => {
                if n.group {
                    let pages = self.view.pages.get(&n.key).copied().unwrap_or(0);
                    if pages == 0 {
                        self.view.pages.insert(n.key, 1);
                        self.view.collapsed.remove(&n.key);
                    } else {
                        self.view.pages.remove(&n.key);
                    }
                } else if !self.view.collapsed.remove(&n.key) {
                    self.view.collapsed.insert(n.key);
                }
                self.view_dirty = true;
            }
            Kind::Worker | Kind::Root => {}
        }
        cx.notify();
    }

    fn focus_subtree(&mut self, v: Option<u32>, cx: &mut Context<Self>) {
        self.view.focus = v.map(|v| self.model.nodes[v as usize].key);
        self.view_dirty = true;
        self.fitted = false;
        cx.notify();
    }

    fn reset_layout(&mut self, cx: &mut Context<Self>) {
        self.pins.pins.clear();
        self.pin_offsets.clear();
        self.pins_rev += 1;
        self.fitted = false;
        self.save_pins(cx);
        cx.notify();
    }

    fn set_orientation(&mut self, o: Orientation, cx: &mut Context<Self>) {
        if o == self.orientation {
            return;
        }
        self.orientation = o;
        self.pins.orientation = o;
        // Offsets were dragged in the other orientation: they would land anywhere.
        self.pins.pins.clear();
        self.pin_offsets.clear();
        self.pins_rev += 1;
        self.fitted = false;
        self.save_pins(cx);
        cx.notify();
    }

    fn save_pins(&self, cx: &mut Context<Self>) {
        let Some(path) = self.pins_path.clone() else {
            return;
        };
        let layout = self.pins.clone();
        cx.background_spawn(async move {
            if let Err(e) = pins::save(&path, &layout) {
                ::log::warn!("graph: saving the layout: {e}");
            }
        })
        .detach();
    }

    fn select_first_match(&mut self, cx: &mut Context<Self>) {
        if self.query.is_empty() {
            return;
        }
        let v = (1..self.model.len()).find(|&i| self.lit.get(i).copied().unwrap_or(false));
        if let Some(v) = v {
            self.set_sel(Some(v as u32), true, cx);
            self.reveal(v as u32);
            window_focus_later(&self.focus, cx);
        }
    }

    // ---- refresh --------------------------------------------------------------------

    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        let Some(every) = self.auto else {
            self.ticker = None;
            return;
        };
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(every).await;
                let go = this
                    .update(cx, |this, cx| {
                        if !this.active || this.auto != Some(every) {
                            this.ticker = None;
                            return false;
                        }
                        let svc = this.service.clone();
                        svc.update(cx, |s, cx| {
                            if s.client().is_some() && !s.tree.busy {
                                s.refresh_all(cx);
                            }
                        });
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        }));
    }

    fn set_auto(&mut self, every: Option<Duration>, cx: &mut Context<Self>) {
        // At most once a second (ticket E-06; the refresh is incremental, ADR 0292).
        self.auto = every.map(|d| d.max(Duration::from_secs(1)));
        self.ticker = None;
        if self.active {
            self.ensure_ticker(cx);
        }
        cx.notify();
    }

    // ---- overlay -------------------------------------------------------------------

    fn toggle_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlay.on = !self.overlay.on;
        if self.overlay.on {
            self.load_overlay(cx);
        } else {
            self.overlay = Overlay::default();
        }
        cx.notify();
    }

    /// One PROCESSES request for the selected node's process and (for a supervisor) its
    /// shown children's: their links and monitors (an explicit action, spec §8.8.2).
    fn load_overlay(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.sel else {
            self.overlay.edges.clear();
            self.overlay.satellites.clear();
            self.overlay.for_key = None;
            return;
        };
        let n = &self.model.nodes[v as usize];
        // The selected process and its shown subtree's, breadth first (nearest first).
        let mut pids: Vec<(u32, PidKey)> = Vec::new();
        let mut subtree = 0usize;
        let mut queue = std::collections::VecDeque::from([v]);
        while let Some(u) = queue.pop_front() {
            if let Some(p) = self.model.nodes[u as usize].pid {
                subtree += 1;
                if pids.len() < OVERLAY_MAX {
                    pids.push((u, p));
                }
            }
            queue.extend(self.model.children(u).iter().copied());
        }
        self.overlay.asked = pids.len();
        self.overlay.subtree = subtree;
        self.overlay.for_key = Some(n.key);
        self.overlay.serial += 1;
        let serial = self.overlay.serial;
        if pids.is_empty() {
            self.overlay.edges.clear();
            self.overlay.satellites.clear();
            return;
        }
        self.overlay.loading = true;
        let svc = self.service.clone();
        let node = svc
            .read(cx)
            .node_name()
            .unwrap_or_else(|| "nonode@nohost".into());
        let Some(client) = svc.read(cx).client() else {
            self.overlay.loading = false;
            self.overlay.error = Some("Links need the runtime helper attached".into());
            return;
        };
        let task = cx.background_spawn(async move { links(&client, &node, &pids) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                if this.overlay.serial != serial {
                    return;
                }
                this.overlay.loading = false;
                match r {
                    Ok(found) => {
                        this.overlay.error = None;
                        this.apply_overlay(found);
                    }
                    Err(e) => this.overlay.error = Some(e.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_overlay(&mut self, found: Vec<Found>) {
        let o = &mut self.overlay;
        o.edges.clear();
        o.satellites.clear();
        o.other = 0;
        let mut sat_of: HashMap<PidKey, u32> = HashMap::new();
        for f in &found {
            let Some(from) = self.model.of_pid(f.pid) else {
                continue;
            };
            for (targets, monitor) in [(&f.links, false), (&f.monitors, true)] {
                for t in targets.iter() {
                    match t {
                        Some(p) => {
                            let to = match self.model.of_pid(*p) {
                                Some(n) => Target::Node(n),
                                None => {
                                    let next = o.satellites.len() as u32;
                                    if next as usize >= force::MAX_SATELLITES
                                        && !sat_of.contains_key(p)
                                    {
                                        o.other += 1;
                                        continue;
                                    }
                                    let i = *sat_of.entry(*p).or_insert_with(|| {
                                        o.satellites.push(Satellite {
                                            label: rows::pid_text(*p).into(),
                                            at: Pt::default(),
                                        });
                                        next
                                    });
                                    Target::Satellite(i)
                                }
                            };
                            // A supervisor's links to its own children are the tree's
                            // edges: drawn once, as the tree draws them.
                            if let Target::Node(n) = to
                                && !monitor
                                && (self.model.parent(n) == from || self.model.parent(from) == n)
                            {
                                continue;
                            }
                            o.edges.push(OverlayEdge { from, to, monitor });
                        }
                        None => o.other += 1,
                    }
                }
            }
        }
        // Satellites around the selected node, clear of the cards near it.
        if let Some(v) = self.sel
            && (v as usize) < self.shown.x.len()
        {
            let c = self.shown.center(v);
            let near: Vec<Pt> = (1..self.model.len() as u32)
                .map(|i| self.shown.center(i))
                .filter(|p| (p.x - c.x).abs() < 600. && (p.y - c.y).abs() < 600.)
                .take(200)
                .collect();
            let mut at = Vec::new();
            force::place(c, o.satellites.len(), &near, &mut at);
            for (s, p) in o.satellites.iter_mut().zip(at) {
                s.at = p;
            }
        }
    }

    // ---- kill ------------------------------------------------------------------------

    /// Whether Kill may be offered for `v`.
    pub fn kill_gate(&self, v: u32, cx: &App) -> KillGate {
        let Some(n) = self.model.nodes.get(v as usize) else {
            return KillGate::Refused("Nothing selected");
        };
        if !matches!(n.kind, Kind::Worker | Kind::Supervisor) || n.pid.is_none() {
            return KillGate::Refused("Not a running process");
        }
        if n.state == ChildState::Exited {
            return KillGate::Refused("The process has exited");
        }
        if !self.trusted {
            return KillGate::Refused("Trust the folder to change its app");
        }
        let svc = self.service.read(cx);
        let Some(slot) = svc.slot.as_ref() else {
            return KillGate::Refused("Nothing running");
        };
        if svc.client().is_none() {
            return KillGate::Refused("The runtime helper is not attached");
        }
        if slot.kind == super::RunKind::Plain {
            return KillGate::Refused("Started plain: no runtime helper");
        }
        if slot.not_dev.is_some() {
            return KillGate::Refused("Only in a dev run (MIX_ENV=dev, the project's command)");
        }
        let app = self
            .model
            .apps
            .get(n.app as usize)
            .map(|a| a.as_ref())
            .unwrap_or("");
        if SYSTEM_APPS.contains(&app) {
            return KillGate::Refused("Part of OTP or Elixir: killing it can stop the VM");
        }
        KillGate::Allowed
    }

    fn confirm_kill(&mut self, v: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.kill_gate(v, cx) != KillGate::Allowed {
            return;
        }
        let n = &self.model.nodes[v as usize];
        let Some(pid) = n.pid else { return };
        let label = n.label.clone();
        let pid_text = rows::pid_text(pid);
        let parent = self
            .model
            .nodes
            .get(n.parent as usize)
            .filter(|p| matches!(p.kind, Kind::Supervisor))
            .map(|p| p.label.clone());
        let weak = cx.entity().downgrade();
        let body: SharedString = match &parent {
            Some(p) => format!(
                "{label} {pid_text} gets an exit signal it cannot trap (:kill). Its supervisor, \
                 {p}, restarts it if its restart setting says so; the graph then flashes the \
                 restart with the old PID."
            )
            .into(),
            None => format!(
                "{label} {pid_text} gets an exit signal it cannot trap (:kill). It is not under \
                 a supervisor the graph shows, so nothing may restart it."
            )
            .into(),
        };
        let title: SharedString = format!("Kill {label}?").into();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let p = *design::colors(cx);
            let ok = weak.clone();
            let label = label.clone();
            dialog
                .title(title.clone())
                .w(design::size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::S2)
                        .text_ui()
                        .child(body.clone())
                        .child(
                            div().text_small().text_color(p.text_muted).child(
                                "Only in this app's own VM, in a dev run. Its state is lost.",
                            ),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("graph-kill-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("graph-kill-ok")
                                .label("Kill Process")
                                .danger()
                                .on_click(move |_, window, cx| {
                                    let label = label.clone();
                                    ok.update(cx, |this, cx| {
                                        this.killed.insert(pid, Instant::now());
                                        this.reasons.note(
                                            rows::pid_text(pid),
                                            "killed from Iridis (:kill)".into(),
                                        );
                                        cx.emit(GraphEvent::Kill { pid, label });
                                    })
                                    .ok();
                                    window.close_dialog(cx);
                                }),
                        ),
                )
        });
    }

    // ---- pointer --------------------------------------------------------------------

    /// Canvas-relative position of a window point.
    fn local(&self, p: Point<Pixels>) -> Pt {
        let o = self.paint.bounds.origin;
        Pt {
            x: f32::from(p.x - o.x),
            y: f32::from(p.y - o.y),
        }
    }

    pub fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(ev.position);
        window.focus(&self.focus, cx);
        if self.paint.minimap_hit(at) {
            if ev.button == MouseButton::Left {
                self.drag = Some(Drag {
                    start: at,
                    kind: DragKind::Minimap,
                    moved: true,
                });
                self.minimap_pan(at);
                cx.notify();
            }
            return;
        }
        let w = self.cam.to_world(at);
        let hit = scene::hit(&self.model, &self.shown, w);
        if ev.button == MouseButton::Right {
            self.menu_target = hit;
            if let Some(v) = hit
                && Some(v) != self.sel
                && v < self.model.len() as u32
            {
                self.set_sel(Some(v), true, cx);
            }
            return;
        }
        if ev.button != MouseButton::Left {
            return;
        }
        match hit.filter(|v| (*v as usize) < self.model.len()) {
            Some(v) => {
                if ev.click_count >= 2 {
                    self.activate(v, cx);
                    return;
                }
                self.set_sel(Some(v), true, cx);
                let key = self.model.nodes[v as usize].key;
                let pin0 = self.pin_offsets.get(&key).copied().unwrap_or_default();
                self.drag = Some(Drag {
                    start: at,
                    kind: DragKind::Node { node: v, pin0 },
                    moved: false,
                });
            }
            None => {
                if ev.click_count >= 2 {
                    self.fit();
                    cx.notify();
                    return;
                }
                self.drag = Some(Drag {
                    start: at,
                    kind: DragKind::Pan { pan0: self.cam.pan },
                    moved: false,
                });
            }
        }
    }

    /// Double-click / Enter: supervisors expand and collapse, workers open the inspector.
    fn activate(&mut self, v: u32, cx: &mut Context<Self>) {
        let n = &self.model.nodes[v as usize];
        match n.kind {
            Kind::Worker => {
                if let Some(id) = n.tree {
                    self.set_sel(Some(v), true, cx);
                    cx.emit(GraphEvent::Inspect(id));
                }
            }
            _ => self.toggle(v, cx),
        }
    }

    pub fn mouse_move(&mut self, ev: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        let at = self.local(ev.position);
        if let Some(mut d) = self.drag {
            if !ev.dragging() {
                self.end_drag(cx);
                return;
            }
            let (dx, dy) = (at.x - d.start.x, at.y - d.start.y);
            if !d.moved && dx.abs().max(dy.abs()) < DRAG_SLOP {
                return;
            }
            d.moved = true;
            match d.kind {
                DragKind::Pan { pan0 } => {
                    self.refit = None;
                    self.cam_auto = false;
                    self.cam.pan = Pt {
                        x: pan0.x + dx,
                        y: pan0.y + dy,
                    };
                }
                DragKind::Node { node, pin0 } => {
                    let Some(n) = self.model.nodes.get(node as usize) else {
                        return;
                    };
                    let key = n.key;
                    let z = self.cam.zoom;
                    let pin = Pt {
                        x: pin0.x + dx / z,
                        y: pin0.y + dy / z,
                    };
                    self.pin_offsets.insert(key, pin);
                    // Move the subtree now, without a relayout (the tidy places hold).
                    self.drag_subtree(node, pin);
                }
                DragKind::Minimap => self.minimap_pan(at),
            }
            self.drag = Some(d);
            self.hover = None;
            cx.notify();
            return;
        }
        let hover = if over {
            let w = self.cam.to_world(at);
            scene::hit(&self.model, &self.shown, w)
        } else {
            None
        };
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
        if hover.is_some() {
            self.hover_at = at;
            cx.notify();
        }
    }

    /// Places the nodes again with the dragged pin (linear; the tidy layout holds).
    fn drag_subtree(&mut self, _v: u32, _pin: Pt) {
        scene::place(
            &self.model,
            &self.tidy,
            self.orientation,
            &self.pin_offsets,
            &mut self.target,
        );
        if self.anim.start.is_none() {
            self.shown.clone_from(&self.target);
        }
        self.paint.layout_changed();
    }

    pub fn mouse_up(&mut self, _ev: &MouseUpEvent, cx: &mut Context<Self>) {
        self.end_drag(cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        if let DragKind::Node { node, .. } = d.kind
            && d.moved
            && let Some(n) = self.model.nodes.get(node as usize)
        {
            let key = n.key;
            if let Some(pin) = self.pin_offsets.get(&key).copied() {
                if n.pinnable {
                    let path = self.model.path_text(node);
                    self.pins.pins.insert(key, (pin, path));
                    self.save_pins(cx);
                }
                // Laid out again with the pin (same positions; keeps `laid` honest).
                self.pins_rev += 1;
            }
        }
        cx.notify();
    }

    pub fn scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        self.refit = None;
        self.cam_auto = false;
        let at = self.local(ev.position);
        let zoom = ev.modifiers.secondary(cx) || ev.modifiers.control || !ev.delta.precise();
        if zoom {
            let dy = match ev.delta {
                ScrollDelta::Lines(l) => l.y,
                ScrollDelta::Pixels(p) => f32::from(p.y) / 40.,
            };
            if dy != 0. {
                self.cam.zoom_at(WHEEL_ZOOM.powf(dy), at);
            }
        } else {
            let d = ev.delta.pixel_delta(px(WHEEL_LINE));
            let (mut dx, mut dy) = (f32::from(d.x), f32::from(d.y));
            if ev.modifiers.shift && dx == 0. {
                (dx, dy) = (dy, 0.);
            }
            self.cam.pan.x += dx;
            self.cam.pan.y += dy;
        }
        cx.notify();
    }

    pub fn pinch(&mut self, ev: &PinchEvent, cx: &mut Context<Self>) {
        self.refit = None;
        self.cam_auto = false;
        let at = self.local(ev.position);
        self.cam.zoom_at(1. + ev.delta, at);
        cx.notify();
    }

    fn minimap_pan(&mut self, at: Pt) {
        self.refit = None;
        self.cam_auto = false;
        if let Some(w) = self.paint.minimap_world(at) {
            self.cam.pan = Pt {
                x: self.size.x / 2. - w.x * self.cam.zoom,
                y: self.size.y / 2. - w.y * self.cam.zoom,
            };
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some_and(|d| d.moved)
    }

    /// While a drag moves: whether it holds the canvas or a node (`true`), or the minimap.
    pub fn drag_kind(&self) -> Option<bool> {
        let d = self.drag.filter(|d| d.moved)?;
        Some(!matches!(d.kind, DragKind::Minimap))
    }

    // ---- keyboard ----------------------------------------------------------------------

    fn arrow(&mut self, dir: Dir, cx: &mut Context<Self>) {
        let v = match self.sel {
            None => self.model.children(0).first().copied(),
            Some(v) => {
                let next = scene::step(&self.model, self.orientation, v, dir);
                // Into a collapsed supervisor: open it.
                let into = matches!(
                    (self.orientation, dir),
                    (Orientation::LeftToRight, Dir::Right) | (Orientation::TopDown, Dir::Down)
                );
                if next.is_none() && into && self.model.nodes[v as usize].collapsed {
                    self.toggle(v, cx);
                    return;
                }
                next
            }
        };
        if let Some(v) = v {
            self.set_sel(Some(v), true, cx);
            self.reveal(v);
        }
    }

    fn on_open(&mut self, _: &InspectState, _: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.sel else { return };
        match self.model.nodes[v as usize].kind {
            Kind::More | Kind::Notice => self.toggle(v, cx),
            _ => {
                if let Some(id) = self.model.nodes[v as usize].tree {
                    cx.emit(GraphEvent::Inspect(id));
                }
            }
        }
    }

    /// Escape in the search field: the search is cleared and the graph has the keys again.
    fn on_search_done(&mut self, _: &DoneSearching, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            self.query.clear();
            self.relight(cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn on_escape(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            self.query.clear();
            self.relight(cx);
        } else if self.view.focus.is_some() {
            self.focus_subtree(None, cx);
        } else if self.sel.is_some() {
            self.set_sel(None, true, cx);
        } else {
            cx.propagate();
        }
        cx.notify();
    }

    fn copy_pid(&self, v: u32, cx: &mut App) {
        if let Some(p) = self.model.nodes.get(v as usize).and_then(|n| n.pid) {
            cx.write_to_clipboard(ClipboardItem::new_string(rows::pid_text(p)));
        }
    }

    // ---- render pieces -----------------------------------------------------------------

    fn toolbar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let weak = cx.entity().downgrade();
        let metric = self.metric;
        let filter_n = self.filter.count();
        let apps: Vec<SharedString> = self.model.apps.clone();
        let filter = self.filter.clone();
        let auto = self.auto;
        let overlay = self.overlay.on;
        let o = self.orientation;
        let w1 = weak.clone();
        let filter_btn = Button::new("graph-filter")
            .label(if filter_n > 0 {
                SharedString::from(format!("Filter · {filter_n}"))
            } else {
                "Filter".into()
            })
            .icon(Icon::new(Lucide::Funnel))
            .ghost()
            .small()
            .dropdown_menu(move |mut menu, _, _| {
                let set = |f: fn(&mut Filter)| {
                    let w = w1.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        w.update(cx, |this, cx| {
                            f(&mut this.filter);
                            this.relight(cx);
                            cx.notify();
                        })
                        .ok();
                    }
                };
                menu = menu
                    .label("Kind")
                    .item(
                        PopupMenuItem::new("Supervisors and workers")
                            .checked(filter.kind == KindFilter::All)
                            .on_click(set(|f| f.kind = KindFilter::All)),
                    )
                    .item(
                        PopupMenuItem::new("Supervisors only")
                            .checked(filter.kind == KindFilter::Supervisors)
                            .on_click(set(|f| f.kind = KindFilter::Supervisors)),
                    )
                    .item(
                        PopupMenuItem::new("Workers only")
                            .checked(filter.kind == KindFilter::Workers)
                            .on_click(set(|f| f.kind = KindFilter::Workers)),
                    )
                    .separator()
                    .label("Message queue (needs Processes)");
                for (label, n) in [
                    ("Any", None),
                    ("Above 0", Some(0)),
                    ("Above 10", Some(10)),
                    ("Above 100", Some(100)),
                    ("Above 1,000", Some(1000)),
                ] {
                    let w = w1.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(filter.mailbox_above == n)
                            .on_click(move |_, _, cx| {
                                w.update(cx, |this, cx| {
                                    this.filter.mailbox_above = n;
                                    if n.is_some() {
                                        this.load_processes(cx);
                                    }
                                    this.relight(cx);
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu = menu
                    .separator()
                    .item(
                        PopupMenuItem::new("Restarted in the last 5 minutes")
                            .checked(filter.restarted_recently)
                            .on_click(set(|f| f.restarted_recently = !f.restarted_recently)),
                    )
                    .separator()
                    .label("Applications");
                for a in apps.iter() {
                    let (w, a2) = (w1.clone(), a.clone());
                    menu = menu.item(
                        PopupMenuItem::new(a.clone())
                            .checked(!filter.hidden_apps.contains(a))
                            .on_click(move |_, _, cx| {
                                let a = a2.clone();
                                w.update(cx, |this, cx| {
                                    let h = &mut this.filter.hidden_apps;
                                    match h.iter().position(|x| *x == a) {
                                        Some(i) => {
                                            h.remove(i);
                                        }
                                        None => h.push(a),
                                    }
                                    this.relight(cx);
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                if filter_n > 0 {
                    menu = menu.separator().item(
                        PopupMenuItem::new("Clear filters")
                            .on_click(set(|f| *f = Filter::default())),
                    );
                }
                menu
            });
        let w2 = weak.clone();
        let colour_btn = Button::new("graph-colour")
            .label(if metric == Metric::None {
                SharedString::from("Colour")
            } else {
                SharedString::from(metric.label())
            })
            .icon(Icon::new(Lucide::Palette))
            .ghost()
            .small()
            .dropdown_menu(move |mut menu, _, _| {
                for m in [
                    Metric::None,
                    Metric::Memory,
                    Metric::Reductions,
                    Metric::Mailbox,
                ] {
                    let w = w2.clone();
                    menu = menu.item(PopupMenuItem::new(m.label()).checked(metric == m).on_click(
                        move |_, _, cx| {
                            w.update(cx, |this, cx| this.set_metric(m, cx)).ok();
                        },
                    ));
                }
                menu
            });
        let w3 = weak.clone();
        let auto_btn = Button::new("graph-auto")
            .label(match auto {
                None => SharedString::from("Off"),
                Some(d) => SharedString::from(format!("{} s", d.as_secs())),
            })
            .icon(Icon::new(gpui_kit::component::IconName::RefreshCw))
            .ghost()
            .small()
            .tooltip("Auto-refresh (incremental, while the graph is shown)")
            .dropdown_menu(move |mut menu, _, _| {
                for (label, d) in [
                    ("Off", None),
                    ("Every second", Some(Duration::from_secs(1))),
                    ("Every 2 seconds", Some(Duration::from_secs(2))),
                    ("Every 5 seconds", Some(Duration::from_secs(5))),
                ] {
                    let w = w3.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(auto == d).on_click(
                        move |_, _, cx| {
                            w.update(cx, |this, cx| this.set_auto(d, cx)).ok();
                        },
                    ));
                }
                menu
            });
        let focus_chip = self.view.focus.and_then(|k| {
            let v = self.model.of_key(k).filter(|_| self.model.focused)?;
            Some(self.model.nodes[v as usize].label.clone())
        });
        div()
            .h(design::size::TAB_STRIP)
            .flex_none()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .bg(p.panel)
            .child(
                div()
                    .key_context("RuntimeGraphSearch")
                    .on_action(cx.listener(Self::on_search_done))
                    .w(px(TOOLBAR_SEARCH_W))
                    .flex_none()
                    .child(
                        Input::new(&self.search).small().cleanable(true).prefix(
                            Icon::new(Lucide::Search)
                                .size(icon::SM)
                                .text_color(p.text_subtle),
                        ),
                    ),
            )
            .when(!self.query.is_empty() || !self.filter.is_empty(), |d| {
                d.child(
                    div()
                        .px(space::S1)
                        .text_small()
                        .text_color(if self.lit_count == 0 {
                            p.warning
                        } else {
                            p.text_muted
                        })
                        .child(match self.lit_count {
                            0 => "No match".to_owned(),
                            1 => "1 match".to_owned(),
                            n => format!("{} matches", rows::grouped(n as u64)),
                        }),
                )
            })
            .child(filter_btn)
            .child(colour_btn)
            .child(
                Button::new("graph-links")
                    .label("Links")
                    .icon(Icon::new(Lucide::Waypoints))
                    .ghost()
                    .small()
                    .selected(overlay)
                    .tooltip("Links and monitors of the selected process (asks the VM once)")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_overlay(cx))),
            )
            .when_some(focus_chip, |d, label| {
                d.child(
                    div()
                        .id("graph-focus-chip")
                        .role(Role::Button)
                        .aria_label("Show the whole tree")
                        .flex()
                        .items_center()
                        .gap(space::S1)
                        .px(space::S2)
                        .h(design::size::ICON_BUTTON_SM)
                        .rounded(radius::FULL)
                        .bg(p.info_tint)
                        .text_small()
                        .text_color(p.text)
                        .cursor_pointer()
                        .child(format!("Focused on {label}"))
                        .child(Icon::new(gpui_kit::component::IconName::Close).size(icon::XS))
                        .on_click(cx.listener(|this, _, _, cx| this.focus_subtree(None, cx)))
                        .test_support(),
                )
            })
            .child(design::ui::spacer())
            .child(auto_btn)
            .child(
                design::ui::icon_button(
                    "graph-orientation",
                    Icon::new(match o {
                        Orientation::LeftToRight => Lucide::ArrowRight,
                        Orientation::TopDown => Lucide::ArrowDown,
                    }),
                    match o {
                        Orientation::LeftToRight => "Layout: left to right (switch to top down)",
                        Orientation::TopDown => "Layout: top down (switch to left to right)",
                    },
                    cx,
                )
                .role(Role::Button)
                .aria_label("Switch the layout direction")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = match this.orientation {
                        Orientation::LeftToRight => Orientation::TopDown,
                        Orientation::TopDown => Orientation::LeftToRight,
                    };
                    this.set_orientation(next, cx)
                })),
            )
            .child(
                design::ui::icon_button(
                    "graph-fit",
                    Icon::new(Lucide::Maximize),
                    "Fit to view (0)",
                    cx,
                )
                .role(Role::Button)
                .aria_label("Fit to view")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.fit();
                    cx.notify();
                })),
            )
            .child(
                design::ui::icon_button(
                    "graph-reset",
                    Icon::new(Lucide::Undo2),
                    "Reset layout (forget dragged positions)",
                    cx,
                )
                .role(Role::Button)
                .aria_label("Reset layout")
                .on_click(cx.listener(|this, _, _, cx| this.reset_layout(cx))),
            )
            .into_any_element()
    }

    fn set_metric(&mut self, m: Metric, cx: &mut Context<Self>) {
        self.metric = m;
        if m != Metric::None {
            self.load_processes(cx);
        }
        self.remetric();
        cx.notify();
    }

    /// Colouring and the mailbox filter need the process table: the same request as the
    /// PROCESSES tab (an explicit action; spec §8.8.2).
    fn load_processes(&mut self, cx: &mut Context<Self>) {
        self.service.update(cx, |s, cx| {
            if !s.procs.loaded && !s.procs.busy {
                s.refresh_procs(cx);
            } else if self.metric == Metric::Reductions && self.tables[0].is_none() {
                // A rate needs two samples.
                s.refresh_procs(cx);
            }
        });
    }

    fn legend(&self, cx: &App) -> Option<AnyElement> {
        if self.metric == Metric::None {
            return None;
        }
        let p = *design::colors(cx);
        let ramp = design::palette::heat(p.dark);
        let m = &self.metrics;
        let fmt = |v: f64| -> String {
            match self.metric {
                Metric::Memory => rows::bytes_text(v as u64),
                Metric::Reductions => format!("{}/s", rows::grouped(v.round() as u64)),
                _ => rows::grouped(v.round() as u64),
            }
        };
        let loaded = self.tables[1].is_some();
        let body: AnyElement = if !loaded {
            div()
                .text_small()
                .text_color(p.text_muted)
                .child("Loading the process table…")
                .into_any_element()
        } else if m.sampled == 0 {
            div()
                .text_small()
                .text_color(p.text_muted)
                .child(if self.metric == Metric::Reductions {
                    "A rate needs two samples: Refresh again."
                } else {
                    "No process in view has a sample."
                })
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(space::S1)
                .child(div().flex().gap(space::S0_5).children(ramp.iter().map(|c| {
                    div()
                        .w(px(LEGEND_SWATCH_W))
                        .h(px(LEGEND_SWATCH_H))
                        .rounded(radius::XS)
                        .bg(*c)
                })))
                .child(
                    div()
                        .flex()
                        .text_caption()
                        .text_color(p.text_muted)
                        .child(fmt(m.lo))
                        .child(design::ui::spacer())
                        .child(fmt(m.hi)),
                )
                .when(m.missing > 0, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S1)
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(
                                div()
                                    .w(px(LEGEND_SWATCH_H))
                                    .h(px(LEGEND_SWATCH_H))
                                    .rounded(radius::XS)
                                    .border_1()
                                    .border_color(p.border_strong),
                            )
                            .child(format!(
                                "{} without a sample (the table lists 2,000)",
                                rows::grouped(u64::from(m.missing))
                            )),
                    )
                })
                .into_any_element()
        };
        Some(
            div()
                .absolute()
                .top(space::S2)
                .left(space::S2)
                .w(px(LEGEND_W))
                .p(space::S2)
                .flex()
                .flex_col()
                .gap(space::S1)
                .rounded(radius::MD)
                .border_1()
                .border_color(p.border)
                .bg(p.raised)
                .shadow_lg()
                .child(
                    div()
                        .text_small()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(self.metric.label()),
                )
                .child(body)
                .into_any_element(),
        )
    }

    fn hover_card(&self, cx: &App) -> Option<AnyElement> {
        if self.dragging() {
            return None;
        }
        let v = self.hover?;
        let n = self.model.nodes.get(v as usize)?;
        if matches!(n.kind, Kind::Root) {
            return None;
        }
        let p = *design::colors(cx);
        let mut lines: Vec<(&'static str, String, Hsla)> = Vec::new();
        let kind = match n.kind {
            Kind::App => "application",
            Kind::Supervisor if n.group => "supervisor (group)",
            Kind::Supervisor => "supervisor",
            Kind::Worker => "worker",
            Kind::More => "more children",
            Kind::Notice => "",
            Kind::Root => "",
        };
        if !kind.is_empty() {
            lines.push(("Kind", kind.into(), p.text));
        }
        if let Some(pid) = n.pid {
            lines.push(("PID", rows::pid_text(pid), p.text));
        }
        if matches!(n.kind, Kind::Worker | Kind::Supervisor) {
            let (state, c) = match n.state {
                ChildState::Running => ("running", p.success),
                ChildState::Restarting => ("restarting", p.warning),
                ChildState::NotRunning => ("not running", p.text_muted),
                ChildState::Exited => ("exited", p.danger),
            };
            lines.push(("State", state.into(), c));
        }
        if n.restarts > 0 {
            let mut s = format!("{}× this session", n.restarts);
            if let Some(pp) = n.previous_pid {
                s.push_str(" · was ");
                s.push_str(&rows::pid_text(pp));
            }
            lines.push(("Restarts", s, p.warning));
        }
        if (n.restarts > 0 || n.state == ChildState::Exited)
            && let Some(r) = self.reason_of(v)
        {
            lines.push(("Exit reason", r, p.danger));
        } else if n.state == ChildState::Exited {
            lines.push((
                "Exit reason",
                "not reported (:kill and normal exits print nothing)".into(),
                p.text_muted,
            ));
        }
        if n.kind == Kind::Supervisor {
            let mut s = rows::grouped(n.total.max(u64::from(n.listed)));
            if n.group {
                s.push_str(" · ");
                s.push_str(&rows::grouped(u64::from(n.listed)));
                s.push_str(" listed");
            }
            lines.push(("Children", s, p.text));
        }
        if let Some(r) = n.pid.and_then(|pid| self.tables[1].as_ref()?.0.get(pid)) {
            lines.push(("Memory", rows::bytes_text(r.memory), p.text));
            lines.push(("Message queue", rows::grouped(r.message_queue_len), p.text));
            if self.metric == Metric::Reductions
                && let Some(v) = self.metrics.value.get(v as usize).filter(|v| **v >= 0.)
            {
                lines.push((
                    "Reductions",
                    format!("{}/s", rows::grouped(v.round() as u64)),
                    p.text,
                ));
            } else {
                lines.push(("Reductions", rows::grouped(r.reductions), p.text));
            }
        }
        if let Some(m) = &n.module {
            let mut s = String::new();
            rows::module_text(m, &mut s);
            lines.push(("Module", s, p.text));
        }
        let path = self.model.path_text(v);
        let (mut x, mut y) = (
            self.hover_at.x + HOVER_OFFSET,
            self.hover_at.y + HOVER_OFFSET,
        );
        if x + HOVER_W > self.size.x {
            x = (self.hover_at.x - HOVER_W - HOVER_OFFSET).max(0.);
        }
        let est_h = HOVER_LINE_H * (lines.len() as f32 + 2.5);
        if y + est_h > self.size.y {
            y = (self.hover_at.y - est_h - HOVER_OFFSET).max(0.);
        }
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(HOVER_W))
                .p(space::S2)
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .rounded(radius::MD)
                .border_1()
                .border_color(p.border_strong)
                .bg(p.raised)
                .shadow_lg()
                .text_small()
                .child(
                    div()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .truncate()
                        .child(n.label.clone()),
                )
                .child(
                    div()
                        .text_caption()
                        .text_color(p.text_muted)
                        .truncate()
                        .child(path),
                )
                .children(lines.into_iter().map(move |(k, v, c)| {
                    div()
                        .flex()
                        .gap(space::S2)
                        .child(
                            div()
                                .w(px(HOVER_KEY_W))
                                .flex_none()
                                .text_color(p.text_muted)
                                .child(k),
                        )
                        .child(div().flex_1().min_w_0().text_color(c).child(v))
                }))
                .into_any_element(),
        )
    }

    fn footer(&self, cx: &App) -> AnyElement {
        let p = *design::colors(cx);
        let svc = self.service.read(cx);
        let busy = svc.tree.busy;
        let nodes = self.model.len().saturating_sub(1);
        let mut s = format!("{} nodes", rows::grouped(nodes as u64));
        if let Some(e) = &svc.tree.error {
            s = format!("Refresh failed: {e}");
        }
        if let Some(e) = &self.overlay.error {
            s.push_str(" · ");
            s.push_str(e);
        } else if self.overlay.on {
            if self.overlay.loading {
                s.push_str(" · links loading…");
            } else if self.sel.is_none() {
                s.push_str(" · select a process to see its links and monitors");
            } else {
                let links = self.overlay.edges.iter().filter(|e| !e.monitor).count();
                let mons = self.overlay.edges.len() - links;
                s.push_str(&format!(" · {links} links, {mons} monitors"));
                if self.overlay.edges.len() > paint::OVERLAY_DRAWN {
                    s.push_str(&format!(
                        " (the first {} on screen drawn)",
                        rows::grouped(paint::OVERLAY_DRAWN as u64)
                    ));
                }
                if self.overlay.other > 0 {
                    s.push_str(&format!(
                        ", {} more (ports or beyond the limit)",
                        self.overlay.other
                    ));
                }
                if self.overlay.subtree > self.overlay.asked {
                    s.push_str(&format!(
                        " (the nearest {} of {} processes)",
                        rows::grouped(self.overlay.asked as u64),
                        rows::grouped(self.overlay.subtree as u64)
                    ));
                }
            }
        }
        if busy {
            s.push_str(" · refreshing…");
        }
        s.push_str(&format!(" · {}%", (self.cam.zoom * 100.).round()));
        div()
            .absolute()
            .bottom(space::S2)
            .left(space::S2)
            .px(space::S2)
            .py(space::S0_5)
            .rounded(radius::SM)
            .bg(p.panel)
            .border_1()
            .border_color(p.border)
            .text_caption()
            .text_color(p.text_muted)
            .child(s)
            .into_any_element()
    }

    fn empty(&self, cx: &App) -> Option<AnyElement> {
        if !self.model.is_empty() {
            return None;
        }
        let p = *design::colors(cx);
        let svc = self.service.read(cx);
        let text: SharedString = if svc.tree.busy {
            "Loading applications…".into()
        } else if svc.client().is_some() {
            "No applications yet: Refresh.".into()
        } else {
            "The supervision graph needs the runtime helper (Run or Run in IEx).".into()
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_ui()
                .text_color(p.text_muted)
                .child(text)
                .into_any_element(),
        )
    }

    fn menu(&self, menu: PopupMenu, cx: &App) -> PopupMenu {
        let weak = self.weak.clone();
        let Some(v) = self
            .menu_target
            .or(self.sel)
            .filter(|v| (*v as usize) < self.model.len())
        else {
            let (w1, w2) = (weak.clone(), weak.clone());
            return menu
                .item(PopupMenuItem::new("Fit to View").on_click(move |_, _, cx| {
                    w1.update(cx, |this, cx| {
                        this.fit();
                        cx.notify();
                    })
                    .ok();
                }))
                .item(
                    PopupMenuItem::new("Reset Layout").on_click(move |_, _, cx| {
                        w2.update(cx, |this, cx| this.reset_layout(cx)).ok();
                    }),
                );
        };
        let n = &self.model.nodes[v as usize];
        let item =
            |label: &'static str,
             f: fn(&mut GraphView, u32, &mut Window, &mut Context<GraphView>)| {
                let w = weak.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    w.update(cx, |this, cx| f(this, v, window, cx)).ok();
                })
            };
        let mut menu = menu;
        if n.pid.is_some() {
            menu = menu.item(item("Copy PID", |this, v, _, cx| this.copy_pid(v, cx)));
        }
        if let Some(id) = n
            .tree
            .filter(|_| matches!(n.kind, Kind::Worker | Kind::Supervisor))
        {
            let (w1, w2) = (weak.clone(), weak.clone());
            menu = menu
                .item(
                    PopupMenuItem::new("Inspect State").on_click(move |_, _, cx| {
                        w1.update(cx, |_, cx| cx.emit(GraphEvent::Inspect(id))).ok();
                    }),
                )
                .item(
                    PopupMenuItem::new("Go to Source")
                        .disabled(n.module.is_none() && n.pid.is_none())
                        .on_click(move |_, _, cx| {
                            w2.update(cx, |_, cx| cx.emit(GraphEvent::Source(id))).ok();
                        }),
                );
        }
        menu = menu.separator();
        if matches!(n.kind, Kind::Supervisor | Kind::App) {
            let label = if n.unfetched {
                "Expand"
            } else if n.collapsed {
                if n.group { "Show Children" } else { "Expand" }
            } else {
                "Collapse"
            };
            menu = menu.item(item(label, |this, v, _, cx| this.toggle(v, cx)));
        }
        if !self.model.children(v).is_empty() || n.kind == Kind::Supervisor {
            menu = menu.item(item("Focus This Subtree", |this, v, _, cx| {
                this.focus_subtree(Some(v), cx)
            }));
        }
        if self.view.focus.is_some() {
            menu = menu.item(item("Show Whole Tree", |this, _, _, cx| {
                this.focus_subtree(None, cx)
            }));
        }
        if self.pin_offsets.contains_key(&n.key) {
            menu = menu.item(item("Unpin", |this, v, _, cx| {
                let k = this.model.nodes[v as usize].key;
                this.pin_offsets.remove(&k);
                this.pins.pins.remove(&k);
                this.pins_rev += 1;
                this.save_pins(cx);
                cx.notify();
            }));
        }
        if matches!(n.kind, Kind::Worker | Kind::Supervisor) {
            let gate = self.kill_gate(v, cx);
            let allowed = gate == KillGate::Allowed;
            let mut it = item("Kill Process…", |this, v, window, cx| {
                this.confirm_kill(v, window, cx)
            })
            .disabled(!allowed);
            if let KillGate::Refused(why) = gate {
                it = it.accessibility_label(SharedString::from(format!(
                    "Kill Process (unavailable: {why})"
                )));
            }
            menu = menu.separator().item(it.danger());
            if let KillGate::Refused(why) = gate {
                menu = menu.label(why);
            }
        }
        menu
    }
}

fn window_focus_later(focus: &FocusHandle, cx: &mut Context<GraphView>) {
    let f = focus.clone();
    cx.defer(move |cx| {
        if let Some(w) = cx.active_window() {
            w.update(cx, |_, window, cx| window.focus(&f, cx)).ok();
        }
    });
}

/// Links and monitors of one process.
struct Found {
    pid: PidKey,
    /// `None`: a port or a name on another node.
    links: Vec<Option<PidKey>>,
    monitors: Vec<Option<PidKey>>,
}

fn links(
    client: &ide_runtime::helper::RuntimeClient,
    node: &str,
    pids: &[(u32, PidKey)],
) -> Result<Vec<Found>, String> {
    use ide_runtime::helper::{OwnedPid, ProcRef, ProcessOptions, ProcessSelection};
    let conv = |r: &ProcRef| match r {
        ProcRef::Pid(p) => Some(PidKey::of(*p)),
        ProcRef::Term(_) => None,
    };
    let mut out = Vec::with_capacity(pids.len());
    // One request per chunk, one after another: a subtree of 10,000 is ten small answers
    // rather than one that holds the helper (and its byte budget) for all of them.
    for chunk in pids.chunks(OVERLAY_CHUNK) {
        let sel = ProcessSelection::Pids(
            chunk
                .iter()
                .map(|(_, p)| OwnedPid {
                    node: node.into(),
                    id: p.id,
                    serial: p.serial,
                    creation: p.creation,
                })
                .collect(),
        );
        let opts = ProcessOptions {
            limit: chunk.len() as u32,
            refs_limit: 64,
            budget: OVERLAY_BUDGET,
        };
        let list = client
            .processes(&sel, &opts)
            .and_then(|p| p.wait())
            .map_err(|e| e.to_string())?;
        out.extend(list.rows.iter().map(|row| Found {
            pid: PidKey::of(row.pid),
            links: list.links(row).iter().map(conv).collect(),
            monitors: list.monitors(row).iter().map(conv).collect(),
        }));
    }
    Ok(out)
}

const LEGEND_W: f32 = 236.;
const LEGEND_SWATCH_W: f32 = 40.;
const LEGEND_SWATCH_H: f32 = 10.;
const HOVER_LINE_H: f32 = 18.;
const HOVER_KEY_W: f32 = 96.;

impl Render for GraphView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t0 = Instant::now();
        let c0 = driver::cpu_now();
        self.sync(cx);
        let p = *design::colors(cx);
        let toolbar = self.toolbar(cx);
        let legend = self.legend(cx);
        let hover = self.hover_card(cx);
        let footer = self.footer(cx);
        let empty = self.empty(cx);
        let weak = cx.entity().downgrade();
        let canvas = paint::GraphCanvas::new(cx.entity(), paint::Colors::of(&p));
        self.render_took = t0.elapsed();
        self.render_cpu = driver::cpu_since(c0);
        div()
            .id("runtime-graph")
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                div()
                    .id("runtime-graph-canvas-area")
                    .key_context("RuntimeGraph")
                    .track_focus(&self.focus)
                    .on_action(cx.listener(|this, _: &GraphUp, _, cx| this.arrow(Dir::Up, cx)))
                    .on_action(cx.listener(|this, _: &GraphDown, _, cx| this.arrow(Dir::Down, cx)))
                    .on_action(cx.listener(|this, _: &GraphLeft, _, cx| this.arrow(Dir::Left, cx)))
                    .on_action(
                        cx.listener(|this, _: &GraphRight, _, cx| this.arrow(Dir::Right, cx)),
                    )
                    .on_action(cx.listener(Self::on_open))
                    .on_action(cx.listener(Self::on_escape))
                    .on_action(cx.listener(|this, _: &SearchGraph, window, cx| {
                        this.search.update(cx, |s, cx| s.focus(window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_by(KEY_ZOOM, cx)))
                    .on_action(
                        cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_by(1. / KEY_ZOOM, cx)),
                    )
                    .on_action(cx.listener(|this, _: &FitToView, _, cx| {
                        this.fit();
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &FocusThisSubtree, _, cx| {
                        let v = this.sel;
                        this.focus_subtree(v, cx);
                    }))
                    .on_action(cx.listener(|this, _: &ExpandOrCollapse, _, cx| {
                        if let Some(v) = this.sel {
                            this.toggle(v, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &CopyPid, _, cx| {
                        if let Some(v) = this.sel {
                            this.copy_pid(v, cx);
                        }
                    }))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(p.editor)
                    .child(canvas)
                    .children(legend)
                    .children(empty)
                    .child(footer)
                    .children(hover)
                    .context_menu(move |menu, _, cx| match weak.upgrade() {
                        Some(e) => e.read(cx).menu(menu, cx),
                        None => menu,
                    }),
            )
    }
}

/// The first view's zoom for a graph `w` wide that does not fit whole: as wide as a canvas
/// `canvas` wide if that is at least [`FIRST_ZOOM_MIN`], at most [`FIRST_ZOOM`].
fn first_zoom(w: f32, canvas: f32) -> f32 {
    let across = (canvas - 2. * FIT_MARGIN).max(1.) / w.max(1.);
    if across >= FIRST_ZOOM_MIN {
        across.min(FIRST_ZOOM)
    } else {
        FIRST_ZOOM
    }
}

#[cfg(test)]
mod first_view_tests {
    use super::{FIRST_ZOOM, FIT_MARGIN, first_zoom};
    use core::prelude::v1::test;

    #[test]
    fn a_tall_graph_opens_as_wide_as_the_canvas() {
        // 1,016 wide in a 739 px canvas: 0.66, so every column is in view.
        let z = first_zoom(1016., 739.);
        assert!((z * 1016. + 2. * FIT_MARGIN - 739.).abs() < 0.5, "{z}");
        // Narrow enough for reading distance: no closer than it.
        assert_eq!(first_zoom(400., 739.), FIRST_ZOOM);
        // Too wide to read across: reading distance from the top left.
        assert_eq!(first_zoom(5000., 739.), FIRST_ZOOM);
    }
}
