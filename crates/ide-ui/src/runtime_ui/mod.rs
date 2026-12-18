//! The runtime workspace (Phase E GUI, tickets E-01..E-05; `crates/ide-runtime/README.md`
//! "GUI checklist"; ADRs 0340–0346): runs of the user's app, the RT-01 header, the
//! supervision tree, the process table, the state inspector, runtime → source and the node
//! list.
//!
//! [`RuntimeService`] owns the one run of the open folder and the models the views draw.
//! Nothing here blocks the UI thread:
//!
//! - **Start** (`Run`, `Run Plain`, `Run in IEx`) installs the helper's beams once
//!   ([`HelperDist::install`], a few `stat`s after the first time), builds the command and
//!   spawns it through the folder's trust token on the background executor. Untrusted
//!   folders get no token, so nothing starts (G9).
//! - **Output** is read on its own threads (pipes → [`log::LogBuf`], PTY → [`term::Term`]);
//!   they wake the console through a bounded(1) channel (no timer).
//! - **The run's state** is advanced by a ticker that runs only while a run is alive
//!   (50 ms while waiting for the helper, 250 ms after): [`RuntimeRun::poll`] is a few
//!   non-blocking calls. It never asks the VM for anything (spec §8.8.2: sampling is on
//!   demand).
//! - **Refreshes** (tree, processes, nodes), **stop**, **detach**, **state snapshots** and
//!   **source lookups** run on the background executor. A model is copied out of its `Arc`,
//!   updated there, and swapped back in (the views keep drawing the previous copy).
//! - **Snapshots** are never logged or persisted; masked values stay masked unless the
//!   user clicks Reveal (G12).

pub mod console;
pub mod inspector;
pub mod log;
pub mod rows;
pub mod term;
pub mod view;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_mix::toolchain::Toolchain;
use ide_mix::{ToolKind, TrustedProject};
use ide_proc::{PtySize, StopOptions};
use ide_runtime::helper::model::{
    ApplyStats, ExpandPolicy, ProcessTable, SupervisionTree, TreeNodeId, TreeRefresh,
    refresh_processes, refresh_tree,
};
use ide_runtime::helper::source::{self, BufferState, SourceLink};
use ide_runtime::helper::{
    ChildrenOptions, HelperDist, LaunchMode, OwnNode, Peer, ProcessOptions, ProcessSelection,
    RunOptions, RunState, RunStatus, RuntimeClient, RuntimeRun, Stdio, Uninstrumented,
    default_cache_dir,
};

use crate::perf::{self, Phase};
use crate::services::supervisor;
use inspector::InspectorPane;
use log::LogBuf;
use rows::TreeRow;
use term::Term;

/// What to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    /// The app with the runtime helper (`mix phx.server` or `mix run --no-halt`).
    Run,
    /// The same command without the helper.
    Plain,
    /// `iex -S mix` (with `phx.server` for Phoenix) in a terminal, with the helper.
    Iex,
}

impl RunKind {
    /// Palette / button name.
    pub fn label(self) -> &'static str {
        match self {
            RunKind::Run => "Run",
            RunKind::Plain => "Run Plain",
            RunKind::Iex => "Run in IEx",
        }
    }
}

/// The command for `kind` in a project (`phoenix`: the project depends on Phoenix): the
/// tool and its arguments.
pub fn command_for(kind: RunKind, phoenix: bool) -> (ToolKind, &'static [&'static str]) {
    match (kind, phoenix) {
        (RunKind::Iex, true) => (ToolKind::Iex, &["-S", "mix", "phx.server"]),
        (RunKind::Iex, false) => (ToolKind::Iex, &["-S", "mix"]),
        (_, true) => (ToolKind::Mix, &["phx.server"]),
        (_, false) => (ToolKind::Mix, &["run", "--no-halt"]),
    }
}

/// Whether `mix.exs` declares a Phoenix dependency (`{:phoenix, …}`).
pub fn is_phoenix(mix_exs: &str) -> bool {
    mix_exs
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .any(|l| l.contains("{:phoenix,"))
}

/// What the service asks the workspace or its views for.
pub enum RuntimeEvent {
    /// A transient message for the status bar.
    Notice(SharedString),
    /// A run started (the console takes its output).
    Started,
    /// Open a source location (E-04).
    Open(OpenRequest),
    /// A measured refresh's models are applied: end its span when they are drawn.
    Measured(Span),
}

/// A runtime → source navigation result (E-04).
#[derive(Clone, Debug)]
pub struct OpenRequest {
    pub path: PathBuf,
    pub line: Option<u32>,
    /// "compiled source: …" when the VM, the disk and the editor disagree.
    pub label: Option<SharedString>,
    /// A toolchain (Elixir/OTP) file: shown read-only.
    pub read_only: bool,
}

/// The console of a run.
#[derive(Clone)]
pub enum ConsoleData {
    /// Pipe output as lines.
    Log(Arc<Mutex<LogBuf>>),
    /// A terminal (IEx): screen and the PTY's input.
    Term {
        term: Arc<Mutex<Term>>,
        input: mpsc::Sender<Vec<u8>>,
    },
}

/// Bytes for [`RuntimeRun::note_output`] (the helper's `iridis_helper:` line), collected by
/// the reader threads while the run waits for the helper.
#[derive(Default)]
struct DiagFeed {
    bytes: Vec<u8>,
}

const DIAG_FEED_CAP: usize = 64 << 10;

/// A blocking operation on the run in flight (the run is on a worker meanwhile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    Stopping,
    Detaching,
}

/// The run of the open folder.
pub struct Slot {
    pub serial: u64,
    pub kind: RunKind,
    /// `mix phx.server`, `iex -S mix`.
    pub command: SharedString,
    pub cwd: PathBuf,
    run: Option<RuntimeRun>,
    pub busy: Option<Busy>,
    /// The RT-01 header as of the last tick.
    pub status: RunStatus,
    pub console: ConsoleData,
    wake: async_channel::Receiver<()>,
    diag: Arc<Mutex<DiagFeed>>,
    diag_wanted: Arc<AtomicBool>,
    /// Owned processes left after Stop (named; should be none).
    pub remaining: Vec<String>,
    pub stop_error: Option<SharedString>,
    nodes_fp: u64,
}

impl Slot {
    /// The VM still runs (whatever its instrumentation).
    pub fn alive(&self) -> bool {
        !matches!(
            self.status.state,
            RunState::Exited(_) | RunState::Stopped { .. }
        )
    }

    /// The helper is attached.
    pub fn attached(&self) -> bool {
        self.status.state == RunState::Attached && self.busy.is_none()
    }

    /// The banner text for an uninstrumented run (RT-01: the UI says why).
    pub fn uninstrumented_reason(&self) -> Option<String> {
        let RunState::Uninstrumented(u) = &self.status.state else {
            return None;
        };
        Some(match u {
            Uninstrumented::Plain => {
                "Started plain (Run Plain): no runtime helper, so no runtime view.".to_owned()
            }
            Uninstrumented::NotConnected { helper_said } => match helper_said {
                Some(line) => format!("The runtime helper did not connect: {line}"),
                None => "The runtime helper did not connect within 30 s (not connected); \
                         the app keeps running without the runtime view."
                    .to_owned(),
            },
            Uninstrumented::AttachFailed(why) => format!("The runtime helper failed: {why}"),
            Uninstrumented::HelperGone(why) => {
                format!("The runtime helper is gone ({why}); the app keeps running.")
            }
        })
    }

    /// A wake-up receiver for the console (output arrived).
    pub fn wake(&self) -> async_channel::Receiver<()> {
        self.wake.clone()
    }
}

/// Tree list state.
pub struct TreeModel {
    pub tree: Arc<SupervisionTree>,
    pub rows: Arc<Vec<TreeRow>>,
    pub busy: bool,
    pub error: Option<SharedString>,
    pub last: Option<TreeRefresh>,
    queue: Vec<TreeOp>,
    queued_refresh: bool,
    /// Expansions refused by the scale guard were confirmed (for the rest of the run).
    pub confirm_large: bool,
}

/// A change to the tree made on a worker.
#[derive(Clone, Copy, Debug)]
pub enum TreeOp {
    Expand(TreeNodeId),
    Collapse(TreeNodeId),
    ExpandAll,
    /// Confirm the scale guard and list `TreeNodeId`'s children.
    Confirm(TreeNodeId),
}

/// Process table state.
pub struct ProcModel {
    pub table: Arc<ProcessTable>,
    pub busy: bool,
    pub loaded: bool,
    pub error: Option<SharedString>,
    pub last: Option<(ApplyStats, Duration)>,
    queued: bool,
}

/// Node list state (E-05): a copy of the session's table.
#[derive(Default)]
pub struct NodeModel {
    pub own: OwnNode,
    pub peers: Vec<Peer>,
    pub omitted: u64,
    pub loaded: bool,
    pub busy: bool,
    pub error: Option<SharedString>,
}

/// A refresh measured for perf-e2e (ADR 0346): its start and end phases.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub end: Phase,
    pub started: Instant,
}

/// See the module docs.
pub struct RuntimeService {
    dist: Option<Arc<HelperDist>>,
    serial: u64,
    pub slot: Option<Slot>,
    pub tree: TreeModel,
    pub procs: ProcModel,
    pub nodes: NodeModel,
    pub inspector: InspectorPane,
    /// A start in progress.
    pub starting: Option<RunKind>,
    /// Session of the models (a new run resets them).
    models_session: u64,
    span: Option<(Span, u8)>,
    ticker: Option<Task<()>>,
    term_size: PtySize,
    last_uptime_s: u64,
    _quit: Option<Subscription>,
}

impl EventEmitter<RuntimeEvent> for RuntimeService {}

fn empty_tree() -> TreeModel {
    TreeModel {
        tree: Arc::new(SupervisionTree::new()),
        rows: Arc::new(Vec::new()),
        busy: false,
        error: None,
        last: None,
        queue: Vec::new(),
        queued_refresh: false,
        confirm_large: false,
    }
}

fn empty_procs() -> ProcModel {
    ProcModel {
        table: Arc::new(ProcessTable::new(0)),
        busy: false,
        loaded: false,
        error: None,
        last: None,
        queued: false,
    }
}

impl RuntimeService {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // An app quit must not leave the user's VM running.
        let quit = cx.on_app_quit(|this, _| {
            if let Some(mut s) = this.slot.take()
                && let Some(mut run) = s.run.take()
            {
                let _ = run.stop(StopOptions::with_grace(Duration::from_millis(300)));
            }
            async {}
        });
        RuntimeService {
            dist: None,
            serial: 0,
            slot: None,
            tree: empty_tree(),
            procs: empty_procs(),
            nodes: NodeModel::default(),
            inspector: InspectorPane::default(),
            starting: None,
            models_session: 0,
            span: None,
            ticker: None,
            term_size: PtySize { rows: 24, cols: 100 },
            last_uptime_s: 0,
            _quit: Some(quit),
        }
    }

    /// A run exists and its VM is alive (or it is being started).
    pub fn active(&self) -> bool {
        self.starting.is_some() || self.slot.as_ref().is_some_and(Slot::alive)
    }

    /// The client of the attached session.
    pub fn client(&self) -> Option<RuntimeClient> {
        let s = self.slot.as_ref()?;
        if !s.attached() {
            return None;
        }
        s.run.as_ref()?.client()
    }

    /// The VM's own node name (for PIDs of the tree and table).
    pub fn node_name(&self) -> Option<String> {
        self.slot.as_ref()?.status.node.clone()
    }

    /// Starts `kind` in `root` with `token` and `toolchain` (trusted folders only: callers
    /// get both from `ProjectServices::mix_context`, which refuses untrusted ones).
    pub fn start(
        &mut self,
        kind: RunKind,
        root: PathBuf,
        token: TrustedProject,
        toolchain: Arc<Toolchain>,
        cx: &mut Context<Self>,
    ) {
        if self.active() {
            cx.emit(RuntimeEvent::Notice(
                "The app is already running: stop it first".into(),
            ));
            return;
        }
        self.starting = Some(kind);
        cx.notify();
        let dist = self.dist.clone();
        let size = self.term_size;
        let task = cx.background_spawn(async move {
            let dist = match dist {
                Some(d) => d,
                None => {
                    let dir = default_cache_dir().ok_or("no user cache directory")?;
                    Arc::new(
                        HelperDist::install(&dir)
                            .map_err(|e| format!("installing the runtime helper: {e}"))?,
                    )
                }
            };
            let mix_exs = std::fs::read_to_string(root.join("mix.exs")).unwrap_or_default();
            let (tool, args) = command_for(kind, is_phoenix(&mix_exs));
            let spec = toolchain
                .command(tool)
                .ok_or_else(|| format!("`{}` was not found in the toolchain", tool.name()))?
                .args(args.iter().copied());
            let mut command = String::from(tool.name());
            for a in args {
                command.push(' ');
                command.push_str(a);
            }
            let opts = RunOptions {
                mode: if kind == RunKind::Plain {
                    LaunchMode::Plain
                } else {
                    LaunchMode::Instrumented
                },
                stdio: if kind == RunKind::Iex {
                    Stdio::Pty(size)
                } else {
                    Stdio::Pipes
                },
                ..RunOptions::default()
            };
            let run = RuntimeRun::start(&supervisor(), &token, &root, spec, &dist, opts)
                .map_err(|e| format!("could not start `{command}`: {e}"))?;
            Ok::<_, String>((run, dist, command, root))
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.starting = None;
                match r {
                    Ok((run, dist, command, root)) => {
                        this.dist = Some(dist);
                        this.install(kind, run, command, root, cx);
                    }
                    Err(e) => {
                        ::log::warn!("runtime: {e}");
                        cx.emit(RuntimeEvent::Notice(e.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn install(
        &mut self,
        kind: RunKind,
        mut run: RuntimeRun,
        command: String,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.serial += 1;
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        let diag = Arc::new(Mutex::new(DiagFeed::default()));
        let wanted = Arc::new(AtomicBool::new(kind != RunKind::Plain));
        let console = match run.pty_mut() {
            Some(pty) => {
                let (rows, cols) = (self.term_size.rows, self.term_size.cols);
                let term = Arc::new(Mutex::new(Term::new(rows, cols)));
                let (tx, rx) = mpsc::channel::<Vec<u8>>();
                if let Ok(mut w) = pty.writer() {
                    std::thread::Builder::new()
                        .name("iridis-pty-write".into())
                        .spawn(move || {
                            while let Ok(b) = rx.recv() {
                                if w.write_all(&b).and_then(|_| w.flush()).is_err() {
                                    break;
                                }
                            }
                        })
                        .ok();
                }
                if let Some(reader) = pty.take_reader() {
                    let (t, d, wd, wk, reply) =
                        (term.clone(), diag.clone(), wanted.clone(), wake_tx, tx.clone());
                    spawn_reader("iridis-pty-read", reader, move |chunk| {
                        let replies = lock(&t).feed(chunk);
                        if !replies.is_empty() {
                            let _ = reply.send(replies);
                        }
                        feed_diag(&d, &wd, chunk);
                        let _ = wk.try_send(());
                    });
                }
                ConsoleData::Term { term, input: tx }
            }
            None => {
                let buf = Arc::new(Mutex::new(LogBuf::new()));
                let p = run.process_mut();
                let outs: [Option<Box<dyn Read + Send>>; 2] = [
                    p.take_stdout().map(|r| Box::new(r) as Box<dyn Read + Send>),
                    p.take_stderr().map(|r| Box::new(r) as Box<dyn Read + Send>),
                ];
                for (i, r) in outs.into_iter().enumerate() {
                    let Some(r) = r else { continue };
                    let (b, d, wd, wk) = (buf.clone(), diag.clone(), wanted.clone(), wake_tx.clone());
                    let name = if i == 0 {
                        "iridis-run-stdout"
                    } else {
                        "iridis-run-stderr"
                    };
                    spawn_reader(name, r, move |chunk| {
                        lock(&b).push(chunk);
                        feed_diag(&d, &wd, chunk);
                        let _ = wk.try_send(());
                    });
                }
                ConsoleData::Log(buf)
            }
        };
        let status = run.status();
        ::log::info!(
            "runtime: started `{command}` in {} (run {:?}, root pid {}, {})",
            cwd.display(),
            status.identity.run_id,
            status.identity.root_pid,
            kind.label()
        );
        self.slot = Some(Slot {
            serial: self.serial,
            kind,
            command: command.into(),
            cwd,
            run: Some(run),
            busy: None,
            status,
            console,
            wake: wake_rx,
            diag,
            diag_wanted: wanted,
            remaining: Vec::new(),
            stop_error: None,
            nodes_fp: 0,
        });
        self.reset_models();
        cx.emit(RuntimeEvent::Started);
        self.ensure_ticker(cx);
    }

    fn reset_models(&mut self) {
        self.models_session = self.serial;
        self.tree = empty_tree();
        self.procs = empty_procs();
        self.nodes = NodeModel::default();
        self.inspector = InspectorPane::default();
        self.span = None;
    }

    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            let mut every = Duration::from_millis(50);
            loop {
                cx.background_executor().timer(every).await;
                let next = this.update(cx, |this, cx| this.tick(cx)).ok().flatten();
                match next {
                    Some(d) => every = d,
                    None => break,
                }
            }
            this.update(cx, |this, _| this.ticker = None).ok();
        }));
    }

    /// One tick: helper diagnostics, `poll()`, header, node events. Returns the next
    /// interval, or `None` to stop ticking (no live run).
    fn tick(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let slot = self.slot.as_mut()?;
        if slot.busy.is_some() {
            return Some(Duration::from_millis(50));
        }
        let run = slot.run.as_mut()?;
        let fed = std::mem::take(&mut lock(&slot.diag).bytes);
        if !fed.is_empty() {
            run.note_output(&fed);
        }
        let changed = run.poll();
        let status = run.status();
        let mut notify = changed;
        if changed {
            let was = std::mem::replace(&mut slot.status, status);
            ::log::info!(
                "runtime: {:?} -> {:?}",
                state_name(&was.state),
                state_name(&slot.status.state)
            );
            if slot.status.state != RunState::Starting {
                slot.diag_wanted.store(false, Ordering::Relaxed);
            }
            if slot.status.state == RunState::Attached {
                self.attached(cx);
            }
        } else {
            let up = status.uptime.map_or(0, |u| u.as_secs());
            if up != self.last_uptime_s {
                self.last_uptime_s = up;
                notify = true;
            }
            if status.node != slot.status.node
                || status.distribution_disabled != slot.status.distribution_disabled
            {
                notify = true;
            }
            slot.status = status;
        }
        // Node events arrive with poll(); copy the table when it changed.
        if let Some(slot) = self.slot.as_mut()
            && let Some(s) = slot.run.as_ref().and_then(RuntimeRun::session)
        {
            let t = s.node_table();
            let fp = node_fingerprint(t.own(), t.peers());
            if fp != slot.nodes_fp {
                slot.nodes_fp = fp;
                self.nodes.own = t.own().clone();
                self.nodes.peers = t.peers().to_vec();
                self.nodes.omitted = t.omitted();
                notify = true;
            }
        }
        if notify {
            cx.notify();
        }
        let slot = self.slot.as_ref()?;
        if !slot.alive() {
            return None;
        }
        Some(if slot.status.state == RunState::Starting {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(250)
        })
    }

    /// The helper attached: the first look at the tree and the node list (both cheap: the
    /// application list, the top supervisors' children, `nodes()`). The process table waits
    /// for the user (spec §8.8.2).
    fn attached(&mut self, cx: &mut Context<Self>) {
        perf::mark(Phase::RuntimeAttached);
        if crate::perf::runtime_driver() {
            return;
        }
        self.tree_job(vec![TreeOp::ExpandAll], true, Some(1), cx);
        self.refresh_nodes(cx);
    }

    /// Refresh: the tree (as expanded), the process table if it was loaded, the node list.
    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        self.tree_job(Vec::new(), true, None, cx);
        if self.procs.loaded {
            self.refresh_procs(cx);
        }
        self.refresh_nodes(cx);
    }

    /// A refresh for the perf-e2e scenario (ADR 0346): every supervisor expanded and the
    /// process table, ending `end` once both are applied and drawn.
    pub fn refresh_measured(&mut self, end: Phase, cx: &mut Context<Self>) {
        self.span = Some((
            Span {
                end,
                started: Instant::now(),
            },
            2,
        ));
        self.tree_job(Vec::new(), true, Some(8), cx);
        self.refresh_procs(cx);
    }

    /// One part of a measured refresh is applied; when both are, the workspace ends the
    /// span with the frame that draws them ([`RuntimeEvent::Measured`]).
    fn span_part_done(&mut self, cx: &mut Context<Self>) {
        let Some((_, left)) = self.span.as_mut() else {
            return;
        };
        *left -= 1;
        if *left > 0 {
            return;
        }
        let (span, _) = self.span.take().expect("span");
        cx.emit(RuntimeEvent::Measured(span));
    }

    /// Changes the tree (on a worker), then refreshes it when `refresh`.
    /// `expand_depth`: expand every supervisor to this depth during the refresh.
    pub fn tree_job(
        &mut self,
        ops: Vec<TreeOp>,
        refresh: bool,
        expand_depth: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client() else {
            return;
        };
        if self.tree.busy {
            self.tree.queue.extend(ops);
            self.tree.queued_refresh |= refresh;
            return;
        }
        self.tree.busy = true;
        let base = self.tree.tree.clone();
        let session = self.models_session;
        let mut opts = ChildrenOptions::default();
        for op in &ops {
            if matches!(op, TreeOp::Confirm(_)) {
                self.tree.confirm_large = true;
            }
        }
        opts.confirm = self.tree.confirm_large;
        let task = cx.background_spawn(async move {
            let mut t = (*base).clone();
            let mut needs_fetch = refresh;
            for op in ops {
                match op {
                    TreeOp::Expand(id) => {
                        t.expand(id);
                        needs_fetch = true;
                    }
                    TreeOp::Collapse(id) => t.collapse(id),
                    TreeOp::ExpandAll => {
                        t.expand_all(8);
                        needs_fetch = true;
                    }
                    TreeOp::Confirm(id) => {
                        // Re-plan the refused supervisor with `confirm`.
                        t.collapse(id);
                        t.expand(id);
                        needs_fetch = true;
                    }
                }
            }
            let r = if needs_fetch {
                let policy = match expand_depth {
                    Some(d) => ExpandPolicy::All { max_depth: d },
                    None => ExpandPolicy::AsMarked,
                };
                Some(refresh_tree(&client, &mut t, &opts, policy))
            } else {
                None
            };
            let mut rows = Vec::new();
            rows::flatten(&t, &mut rows);
            (t, rows, r)
        });
        cx.spawn(async move |this, cx| {
            let (t, rows, r) = task.await;
            this.update(cx, |this, cx| {
                if this.models_session != session {
                    return;
                }
                this.tree.busy = false;
                this.tree.tree = Arc::new(t);
                this.tree.rows = Arc::new(rows);
                match r {
                    Some(Ok(r)) => {
                        this.tree.last = Some(r);
                        this.tree.error = None;
                    }
                    Some(Err(e)) => this.tree.error = Some(e.to_string().into()),
                    None => {}
                }
                this.span_part_done(cx);
                if !this.tree.queue.is_empty() || this.tree.queued_refresh {
                    let ops = std::mem::take(&mut this.tree.queue);
                    let refresh = std::mem::take(&mut this.tree.queued_refresh);
                    this.tree_job(ops, refresh, None, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Refreshes the process table (2,000 rows, incremental after the first; ADR 0292).
    pub fn refresh_procs(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client() else {
            return;
        };
        if self.procs.busy {
            self.procs.queued = true;
            return;
        }
        self.procs.busy = true;
        self.procs.loaded = true;
        let base = self.procs.table.clone();
        let session = self.models_session;
        let task = cx.background_spawn(async move {
            let t0 = Instant::now();
            let mut t = (*base).clone();
            let r = refresh_processes(
                &client,
                &mut t,
                &ProcessSelection::All,
                &ProcessOptions::default(),
            );
            (t, r, t0.elapsed())
        });
        cx.spawn(async move |this, cx| {
            let (t, r, took) = task.await;
            this.update(cx, |this, cx| {
                if this.models_session != session {
                    return;
                }
                this.procs.busy = false;
                match r {
                    Ok(stats) => {
                        this.procs.table = Arc::new(t);
                        this.procs.last = Some((stats, took));
                        this.procs.error = None;
                    }
                    Err(e) => this.procs.error = Some(e.to_string().into()),
                }
                this.span_part_done(cx);
                if std::mem::take(&mut this.procs.queued) {
                    this.refresh_procs(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reconciles the node list with a NODES snapshot (the run goes to a worker for it:
    /// `RuntimeSession::nodes` waits for the answer).
    pub fn refresh_nodes(&mut self, cx: &mut Context<Self>) {
        let Some(slot) = self.slot.as_mut() else {
            return;
        };
        if !slot.attached() || self.nodes.busy {
            return;
        }
        let Some(mut run) = slot.run.take() else {
            return;
        };
        self.nodes.busy = true;
        let serial = slot.serial;
        let task = cx.background_spawn(async move {
            let r = match run.session_mut() {
                Some(s) => s
                    .nodes()
                    .map(|t| (t.own().clone(), t.peers().to_vec(), t.omitted()))
                    .map_err(|e| e.to_string()),
                None => Err("not attached".to_owned()),
            };
            (run, r)
        });
        cx.spawn(async move |this, cx| {
            let (run, r) = task.await;
            this.update(cx, |this, cx| {
                this.nodes.busy = false;
                let Some(slot) = this.slot.as_mut().filter(|s| s.serial == serial) else {
                    return;
                };
                slot.run = Some(run);
                match r {
                    Ok((own, peers, omitted)) => {
                        slot.nodes_fp = node_fingerprint(&own, &peers);
                        this.nodes.own = own;
                        this.nodes.peers = peers;
                        this.nodes.omitted = omitted;
                        this.nodes.loaded = true;
                        this.nodes.error = None;
                    }
                    Err(e) => this.nodes.error = Some(e.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stop: detaches (≤ 1 s), then stops the whole owned tree; reports what is left.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.blocking(Busy::Stopping, cx);
    }

    /// Detach: removes the helper; the app keeps running (still owned).
    pub fn detach(&mut self, cx: &mut Context<Self>) {
        self.blocking(Busy::Detaching, cx);
    }

    fn blocking(&mut self, what: Busy, cx: &mut Context<Self>) {
        let Some(slot) = self.slot.as_mut() else {
            return;
        };
        if slot.busy.is_some() || !slot.alive() {
            return;
        }
        // Wait for a node refresh to bring the run back.
        let Some(mut run) = slot.run.take() else {
            cx.emit(RuntimeEvent::Notice("Busy; try again in a moment".into()));
            return;
        };
        slot.busy = Some(what);
        let serial = slot.serial;
        self.inspector.cancel();
        cx.notify();
        let task = cx.background_spawn(async move {
            let r = match what {
                Busy::Stopping => run
                    .stop(StopOptions::default())
                    .map(|rep| {
                        rep.remaining
                            .iter()
                            .map(|p| format!("{} (pid {})", p.name, p.pid))
                            .collect::<Vec<_>>()
                    })
                    .map_err(|e| e.to_string()),
                Busy::Detaching => run
                    .detach(Duration::from_secs(2))
                    .map(|_| Vec::new())
                    .map_err(|e| e.to_string()),
            };
            let status = run.status();
            (run, status, r)
        });
        cx.spawn(async move |this, cx| {
            let (run, status, r) = task.await;
            this.update(cx, |this, cx| {
                let Some(slot) = this.slot.as_mut().filter(|s| s.serial == serial) else {
                    return;
                };
                slot.busy = None;
                slot.run = Some(run);
                slot.status = status;
                match r {
                    Ok(remaining) => {
                        if !remaining.is_empty() {
                            ::log::warn!("runtime: still running after stop: {remaining:?}");
                        }
                        let msg = match what {
                            Busy::Stopping if remaining.is_empty() => {
                                "Stopped: no owned process left".to_owned()
                            }
                            Busy::Stopping => {
                                format!("Stopped, but {} process(es) are left", remaining.len())
                            }
                            Busy::Detaching => {
                                "Detached: the app keeps running without the helper".to_owned()
                            }
                        };
                        ::log::info!("runtime: {msg}");
                        slot.remaining = remaining;
                        cx.emit(RuntimeEvent::Notice(msg.into()));
                    }
                    Err(e) => slot.stop_error = Some(e.into()),
                }
                this.ensure_ticker(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The folder closes or its trust is revoked: the run is stopped (off the UI thread;
    /// dropping the run would also kill its tree).
    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        self.inspector.cancel();
        let Some(mut slot) = self.slot.take() else {
            return;
        };
        self.reset_models();
        if let Some(mut run) = slot.run.take() {
            cx.background_spawn(async move {
                if let Err(e) = run.stop(StopOptions::default()) {
                    ::log::warn!("runtime: stopping the run failed: {e}");
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// The console's size in cells changed (IEx): resizes the screen and the PTY.
    pub fn resize_term(&mut self, rows: u16, cols: u16) {
        let size = PtySize {
            rows: rows.max(2),
            cols: cols.max(10),
        };
        if size == self.term_size {
            return;
        }
        self.term_size = size;
        let Some(slot) = self.slot.as_mut() else {
            return;
        };
        if let ConsoleData::Term { term, .. } = &slot.console {
            lock(term).resize(size.rows, size.cols);
        }
        if let Some(pty) = slot.run.as_mut().and_then(RuntimeRun::pty_mut) {
            let _ = pty.resize(size);
        }
    }

    /// Runtime → source (E-04): one SOURCE request for `module` (and `function`), the link
    /// against the editor's dirty buffers, then an [`OpenRequest`].
    pub fn open_source(
        &mut self,
        module: String,
        function: Option<(String, u8)>,
        root: PathBuf,
        dirty: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client() else {
            cx.emit(RuntimeEvent::Notice(
                "Source links need the runtime helper attached".into(),
            ));
            return;
        };
        let task = cx.background_spawn(async move {
            let funs: Vec<(&str, &str, u8)> = function
                .as_ref()
                .map(|(f, a)| vec![(module.as_str(), f.as_str(), *a)])
                .unwrap_or_default();
            let info = client
                .source(&[module.as_str()], &funs)
                .and_then(|p| p.wait())
                .map_err(|e| e.to_string())?;
            let m = info.modules.first().ok_or("no answer")?;
            let fline = info.functions.first().and_then(|f| f.line);
            let buffers = Dirty(dirty);
            let link = source::link(m, fline, &root, &buffers).ok_or_else(|| {
                let mut s = String::new();
                rows::module_text(&module, &mut s);
                s.push_str(" is not loaded from a source file (preloaded or built in memory)");
                s
            })?;
            Ok::<_, String>(refine(link, fline.is_some()))
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |_, cx| match r {
                Ok(req) => cx.emit(RuntimeEvent::Open(req)),
                Err(e) => cx.emit(RuntimeEvent::Notice(e.into())),
            })
            .ok();
        })
        .detach();
    }
}

/// The open request for `link`: a module line moved from `@moduledoc` to `defmodule`
/// (reads the file; on a worker), the compiled-source label, read-only for toolchain files.
fn refine(link: SourceLink, function_line: bool) -> OpenRequest {
    let mut line = link.line;
    if !function_line
        && let Some(l) = line
        && let Ok(text) = std::fs::read_to_string(&link.path)
    {
        line = Some(source::refine_module_line(&text, l));
    }
    let label = link.is_compiled_source().then(|| {
        let mut s = String::from("compiled source: ");
        link.describe(&mut s);
        SharedString::from(s)
    });
    OpenRequest {
        read_only: link.origin == source::Origin::Toolchain,
        path: link.path,
        line,
        label,
    }
}

/// The editor's dirty files, for [`source::link`].
struct Dirty(Vec<PathBuf>);

impl BufferState for Dirty {
    fn is_dirty(&self, path: &Path) -> bool {
        self.0.iter().any(|p| p == path)
    }
}

fn node_fingerprint(own: &OwnNode, peers: &[Peer]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    mix(own.name.len() as u64);
    mix(u64::from(own.alive));
    for b in own.name.bytes() {
        mix(b as u64);
    }
    for p in peers {
        mix(p.name.len() as u64);
        mix(u64::from(p.connected));
        mix(p.generation as u64);
    }
    mix(peers.len() as u64);
    h
}

fn state_name(s: &RunState) -> &'static str {
    match s {
        RunState::Starting => "starting",
        RunState::Attached => "attached",
        RunState::Uninstrumented(_) => "uninstrumented",
        RunState::Detached => "detached",
        RunState::Exited(_) => "exited",
        RunState::Stopped { .. } => "stopped",
    }
}

fn spawn_reader(
    name: &str,
    mut r: impl Read + Send + 'static,
    mut on_chunk: impl FnMut(&[u8]) + Send + 'static,
) {
    let _ = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let mut buf = vec![0u8; 16 << 10];
            loop {
                match r.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => on_chunk(&buf[..n]),
                }
            }
        });
}

fn feed_diag(d: &Mutex<DiagFeed>, wanted: &AtomicBool, chunk: &[u8]) {
    if !wanted.load(Ordering::Relaxed) {
        return;
    }
    let mut d = lock(d);
    d.bytes.extend_from_slice(chunk);
    if d.bytes.len() > DIAG_FEED_CAP {
        let cut = d.bytes.len() - DIAG_FEED_CAP / 2;
        d.bytes.drain(..cut);
    }
}

/// Locks, ignoring poisoning (the data is plain buffers).
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_follow_the_project() {
        assert_eq!(command_for(RunKind::Run, false).1, ["run", "--no-halt"]);
        assert_eq!(command_for(RunKind::Plain, true).1, ["phx.server"]);
        assert_eq!(command_for(RunKind::Iex, false).0, ToolKind::Iex);
        assert_eq!(command_for(RunKind::Iex, true).1, ["-S", "mix", "phx.server"]);
        assert!(is_phoenix("  defp deps do\n [{:phoenix, \"~> 1.8\"},"));
        assert!(!is_phoenix("# {:phoenix, \"~> 1.8\"}\n{:phoenix_html, \"~> 4.0\"}"));
    }

    #[test]
    fn node_fingerprint_changes_with_the_table() {
        let own = OwnNode::default();
        let a = node_fingerprint(&own, &[]);
        let own2 = OwnNode {
            name: "a@h".into(),
            alive: true,
        };
        assert_ne!(a, node_fingerprint(&own2, &[]));
    }
}
