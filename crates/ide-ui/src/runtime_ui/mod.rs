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
//! - **Output** is read on its own threads (pipes → [`log::LogBuf`], PTY → an [`ide_term::Session`]);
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
pub mod graph;
pub mod inspector;
pub mod log;
pub mod rows;
pub mod view;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_mix::jobs::{JobKind, JobRequest, Reservation};
use ide_mix::toolchain::Toolchain;
use ide_mix::{ToolKind, TrustedProject};
use ide_proc::{PtySize, StopOptions};
use ide_runtime::helper::debug_launch::{self, DebugFlag, NoDebug};
use ide_runtime::helper::live::{EvalOutcome, EvalRequest};
use ide_runtime::helper::model::{
    ApplyStats, ExpandPolicy, PidKey, ProcessTable, SupervisionTree, TreeNodeId, TreeRefresh,
    refresh_processes, refresh_tree,
};
use ide_runtime::helper::source::{self, BufferState, SourceLink};
use ide_runtime::helper::{
    CAP_DEBUG, ChildrenOptions, HelperDist, LaunchMode, OwnNode, Peer, ProcessOptions,
    ProcessSelection, ReplyTimes, RunOptions, RunState, RunStatus, RuntimeClient, RuntimeRun,
    Stdio, Uninstrumented, default_cache_dir, take_reply_times,
};

use crate::perf::{self, Phase};
use crate::services::{job_queue, supervisor};
use ide_term::Session;
use ide_term::emu::{Emu, Size as TermSize};
use inspector::InspectorPane;
use log::LogBuf;
use rows::TreeRow;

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

/// The project's OTP application (`app: :name` in `mix.exs`); `None` for umbrellas and
/// files that do not say.
pub fn project_app(mix_exs: &str) -> Option<String> {
    for l in mix_exs.lines() {
        let l = l.split('#').next().unwrap_or("");
        let Some(i) = l.find("app:") else { continue };
        // Not `apps_path:` or `extra_app:`: `app:` starts a keyword.
        if i > 0 && (l.as_bytes()[i - 1].is_ascii_alphanumeric() || l.as_bytes()[i - 1] == b'_') {
            continue;
        }
        let rest = l[i + 4..].trim_start().strip_prefix(':')?;
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        return (!name.is_empty()).then_some(name);
    }
    None
}

/// How long a Run waits for the build root (another compile of the same project and
/// `MIX_ENV` in the queue) before it gives up.
const BOOT_QUEUE_WAIT: Duration = Duration::from_secs(600);

/// The Mix task a run's command line runs, and its arguments, for the job queue's record
/// (`iex -S mix` runs `run`).
fn boot_task(args: &'static [&'static str]) -> (&'static str, &'static [&'static str]) {
    let mix_args = match args {
        ["-S", "mix", rest @ ..] => rest,
        _ => args,
    };
    match mix_args {
        [] => ("run", &[]),
        [task, rest @ ..] => (task, rest),
    }
}

/// Why a run of `spec` may not be the user's dev VM (C-20, ADR 0647): a run
/// configuration's own command (it may reach anything), or a `MIX_ENV` other than `dev`
/// (the command's own, else the one Iridis was started with).
fn not_dev_reason(
    spec: &ide_proc::CommandSpec,
    custom: bool,
    command: &str,
) -> Option<SharedString> {
    let env = match spec.get_env("MIX_ENV") {
        Some(Some(v)) => Some(v.to_string_lossy().into_owned()),
        Some(None) => None,
        None => std::env::var("MIX_ENV").ok(),
    };
    if let Some(e) = env.filter(|e| !e.is_empty() && e != "dev") {
        return Some(format!("It runs with MIX_ENV={e}.").into());
    }
    if custom {
        let mut m = String::from("It was started by a run configuration (`");
        m.push_str(command);
        m.push_str("`), so it may not be your dev VM.");
        return Some(m.into());
    }
    None
}

/// The longest a redraw is held back for a refresh in flight ([`RuntimeService::notify_quiet`]).
const QUIET_MAX: Duration = Duration::from_millis(100);

/// How long the first look waits for the project's application after attach.
pub const APP_WAIT: Duration = Duration::from_secs(20);

/// What the service asks the workspace or its views for.
pub enum RuntimeEvent {
    /// A transient message for the status bar.
    Notice(SharedString),
    /// A run started (the console takes its output).
    Started,
    /// Open a source location (E-04).
    Open(OpenRequest),
    /// A measured refresh's models are applied (its end phase is marked): the workspace
    /// marks `drawn` after the frame that shows them.
    Measured(Span),
    /// The helper attached and the project's application has started (or did not within
    /// [`APP_WAIT`]): the first look at the tree is complete.
    Ready,
    /// A Stop finished (the run's tree is gone, or `remaining` says what is left).
    Stopped,
    /// The helper attached to run `serial` (before the project's application starts): a
    /// debug run's DEBUG lane is ready to take ([`RuntimeService::take_debug_link`]).
    Attached(u64),
}

/// The attached run as Evaluate Selection's target (C-20).
pub struct LiveTarget {
    pub serial: u64,
    pub kind: RunKind,
    pub client: RuntimeClient,
    /// The VM's node name.
    pub node: Option<String>,
    /// Why it may not be the user's dev VM.
    pub not_dev: Option<SharedString>,
}

/// How [`RuntimeService::start_with`] starts the VM (DBG-10; ADR 0551).
#[derive(Clone, Debug, Default)]
pub struct Launch {
    /// Start the emulator with `+D` (OTP 29+), so the debugger can attach.
    pub debug: bool,
    /// A run configuration's own command (C-06) and its text, instead of the project's.
    pub custom: Option<(ide_proc::CommandSpec, String, Vec<String>)>,
}

/// Whether Debug can attach to the running app (DBG-09; ADR 0912).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugAttach {
    /// No app runs.
    NoRun,
    /// A start is in progress (the run does not exist yet).
    Starting,
    /// The debugger is bound to it already.
    Bound,
    /// Attach now: the VM has `+D` and the helper offers the debugger.
    Now(u64),
    /// The VM starts with `+D`; bind when the helper attaches.
    AtHelper(u64),
    /// It cannot be debugged as it runs: Restart with Debugging (why).
    Restart(NotDebuggable),
}

/// Why a running VM cannot take the debugger (DBG-09; ADR 0913).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotDebuggable {
    /// Started without `+D` because the setting is off.
    Setting,
    /// Run Plain: no runtime helper.
    Plain,
    /// The project's OTP is older than 29 (the version found, if known).
    Otp(Option<String>),
    /// The runtime helper is not connected (why, as the run's banner says it).
    NoHelper,
    /// The VM has no debugger although `+D` was asked for (the user's flags or an emulator
    /// that refused it).
    NoEngine,
}

/// When Debug attaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachWhen {
    Now,
    AtHelper,
}

/// Whether `+D` is wanted for a launch of `kind` (before the OTP check): Debug always,
/// Run Plain never, otherwise the setting.
pub fn wanted_flag(kind: RunKind, debug: bool, on_launch: bool) -> Result<(), NoDebug> {
    match kind {
        RunKind::Plain if !debug => Err(NoDebug::Plain),
        _ if debug || on_launch => Ok(()),
        _ => Err(NoDebug::Setting),
    }
}

/// Whether a live run can take the debugger: its kind, what the launch did about `+D`,
/// the helper's state, and (asked only when attached) whether the helper offers the
/// debugger.
pub fn attach_state(
    kind: RunKind,
    flag: &DebugFlag,
    state: &RunState,
    offers_debugger: impl FnOnce() -> bool,
) -> Result<AttachWhen, NotDebuggable> {
    if kind == RunKind::Plain {
        return Err(NotDebuggable::Plain);
    }
    match flag {
        DebugFlag::Off(NoDebug::Setting) => return Err(NotDebuggable::Setting),
        DebugFlag::Off(NoDebug::Plain) => return Err(NotDebuggable::Plain),
        DebugFlag::Off(NoDebug::Otp(v)) => return Err(NotDebuggable::Otp(v.clone())),
        DebugFlag::Added | DebugFlag::Present => {}
    }
    match state {
        RunState::Starting => Ok(AttachWhen::AtHelper),
        RunState::Attached if offers_debugger() => Ok(AttachWhen::Now),
        RunState::Attached => Err(NotDebuggable::NoEngine),
        _ => Err(NotDebuggable::NoHelper),
    }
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
    /// A terminal (IEx; C-06, ADR 0410): the session (screen, reader and writer threads) and
    /// the wake-up its view listens on.
    Term {
        session: Arc<Session>,
        wake: async_channel::Receiver<()>,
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
    /// `mix phx.server`, `iex -S mix`.
    pub command: SharedString,
    /// Where it runs (the project; readable output classifies frames against it).
    pub cwd: PathBuf,
    /// The project's application, waited for after attach.
    pub app: Option<String>,
    /// Waiting for `app` to start (attached, before [`RuntimeEvent::Ready`]).
    pub waiting_for_app: bool,
    /// The job queue's hold on the build root while the VM boots (it compiles first);
    /// released once the run leaves `Starting` (ADR 0340).
    boot: Option<Reservation>,
    run: Option<RuntimeRun>,
    pub busy: Option<Busy>,
    /// Stop or Detach asked for while a node refresh had the run: done when it returns.
    queued: Option<Busy>,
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
    /// The debugger is (or is to be) bound to this run: Debug started it, or attached to it
    /// (DBG-10, DBG-09).
    pub debug: bool,
    /// What the launch did about `+D` (DBG-09; ADR 0910).
    pub debug_flag: DebugFlag,
    /// What was started (the evaluation target's kind, C-20).
    pub kind: RunKind,
    /// Why this VM may not be the user's dev VM, so Evaluate Selection asks before its
    /// first evaluation there (C-20, ADR 0647): `None` for the project's own command in
    /// `MIX_ENV=dev`.
    pub not_dev: Option<SharedString>,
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
    queued_group: u64,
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
    queued_group: u64,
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

/// The parts of one Refresh (tree, process table) in flight. Each part's model is swapped in
/// when it arrives, but the view is notified once, when the last part is in: one redraw,
/// and a frame drawing the first part never delays applying the second.
struct Group {
    id: u64,
    left: u8,
    span: Option<Span>,
    /// When the last of its workers finished so far.
    workers_done: Option<Instant>,
}

/// When a refresh part was handed to a worker, ran there and came back (the P-07 breakdown).
#[derive(Clone, Copy, Debug)]
struct PartClock {
    /// Handed to the background executor (UI thread).
    queued: Instant,
    /// The worker started on it.
    ran: Instant,
    /// The worker finished (request, decode, model update).
    done: Instant,
    /// The worker's wait for the VM's answers and their decoding.
    replies: ReplyTimes,
    /// The UI thread's continuation started.
    got: Option<Instant>,
    /// The model is swapped in.
    applied: Option<Instant>,
}

impl PartClock {
    /// On the worker, once its work is done (`ran`: when it started; the thread's reply
    /// times were reset then).
    fn worker(queued: Instant, ran: Instant) -> PartClock {
        PartClock {
            queued,
            ran,
            done: Instant::now(),
            replies: take_reply_times(),
            got: None,
            applied: None,
        }
    }
}

/// A redraw held back while a refresh is in flight ([`RuntimeService::notify_quiet`]).
#[derive(Debug, Default)]
struct Quiet {
    since: Option<Instant>,
}

impl Quiet {
    /// Something changed at `now`: whether to redraw now. With a refresh `in_flight` the
    /// redraw waits for the refresh's own, unless one has waited [`QUIET_MAX`] already.
    fn request(&mut self, in_flight: bool, now: Instant) -> bool {
        if !in_flight {
            self.since = None;
            return true;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) >= QUIET_MAX {
            self.since = None;
            return true;
        }
        false
    }

    /// Nothing changed: whether a held-back redraw is due (nothing in flight any more).
    fn settle(&mut self, in_flight: bool) -> bool {
        if self.since.is_some() && !in_flight {
            self.since = None;
            return true;
        }
        false
    }

    /// The view was notified anyway.
    fn drawn(&mut self) {
        self.since = None;
    }
}

/// A refresh measured for perf-e2e (ADR 0346): its start and end phases.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    /// Marked with the time the last worker finished (P-07: worker side vs hand-off).
    pub workers: Phase,
    pub end: Phase,
    pub drawn: Phase,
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
    /// Parts of one Refresh still running; their models are drawn together.
    group: Option<Group>,
    group_serial: u64,
    /// A redraw held back while a refresh is in flight (see
    /// [`notify_quiet`](Self::notify_quiet)).
    quiet: Quiet,
    ticker: Option<Task<()>>,
    term_size: PtySize,
    last_uptime_s: u64,
    /// Where the readers send reload-relevant output (C-10; set by the workspace).
    pub reload_tx: Option<crate::iterate::Sink>,
    /// The setting `debug.enable_on_launch` (DBG-09; set by the workspace): app VMs start
    /// with `+D` on OTP 29+, so Debug attaches without a restart.
    pub debug_on_launch: bool,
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
        queued_group: 0,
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
        queued_group: 0,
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
            group: None,
            group_serial: 0,
            quiet: Quiet::default(),
            ticker: None,
            term_size: PtySize {
                rows: 24,
                cols: 100,
            },
            last_uptime_s: 0,
            reload_tx: None,
            debug_on_launch: crate::settings::Debug::default().enable_on_launch,
            _quit: Some(quit),
        }
    }

    /// A run exists and its VM is alive (or it is being started).
    pub fn active(&self) -> bool {
        self.starting.is_some() || self.slot.as_ref().is_some_and(Slot::alive)
    }

    /// Whether Debug can attach to the app that runs now, without a restart (DBG-09; ADR
    /// 0912).
    pub fn debug_attach(&self) -> DebugAttach {
        let Some(s) = self.slot.as_ref().filter(|s| s.alive()) else {
            return if self.starting.is_some() {
                DebugAttach::Starting
            } else {
                DebugAttach::NoRun
            };
        };
        if s.debug {
            return DebugAttach::Bound;
        }
        attach_state(s.kind, &s.debug_flag, &s.status.state, || {
            s.run
                .as_ref()
                .and_then(RuntimeRun::client)
                .is_some_and(|c| c.capabilities() & CAP_DEBUG != 0)
        })
        .map_or_else(DebugAttach::Restart, |when| match when {
            AttachWhen::Now => DebugAttach::Now(s.serial),
            AttachWhen::AtHelper => DebugAttach::AtHelper(s.serial),
        })
    }

    /// Attaches the debugger to run `serial` (Debug on a running app, DBG-09): marks the
    /// run as debugged and hands over its connection and DEBUG lane. `None` before the
    /// helper attached (the lane is then taken at [`RuntimeEvent::Attached`]).
    pub fn attach_debugger(
        &mut self,
        serial: u64,
    ) -> Option<(RuntimeClient, ide_runtime::helper::DebugLane)> {
        let s = self.slot.as_mut().filter(|s| s.serial == serial)?;
        s.debug = true;
        self.take_debug_link(serial)
    }

    /// The attached debug run's connection and DEBUG lane, for the debugger (DBG-10). The
    /// lane can be taken once per run; `None` for a run without `+D` or before attach.
    pub fn take_debug_link(
        &mut self,
        serial: u64,
    ) -> Option<(RuntimeClient, ide_runtime::helper::DebugLane)> {
        let s = self
            .slot
            .as_mut()
            .filter(|s| s.serial == serial && s.debug)?;
        let session = s.run.as_mut()?.session_mut()?;
        let client = session.client().clone();
        let lane = session.take_debug_lane()?;
        Some((client, lane))
    }

    /// The client of the attached session.
    pub fn client(&self) -> Option<RuntimeClient> {
        let s = self.slot.as_ref()?;
        if !s.attached() {
            return None;
        }
        s.run.as_ref()?.client()
    }

    /// Whether the run's process tree includes OS process `pid` (the VM that sent a Mix
    /// compile notification; C-10): the root on Unix (`mix`/`iex` exec into the VM),
    /// else the tree's live members.
    pub fn owns_pid(&self, serial: u64, pid: u32) -> bool {
        let Some(slot) = self.slot.as_ref().filter(|s| s.serial == serial) else {
            return false;
        };
        if slot.status.identity.root_pid == pid {
            return true;
        }
        slot.run
            .as_ref()
            .and_then(|r| r.process().live_processes().ok())
            .is_some_and(|ps| ps.iter().any(|p| p.pid == pid))
    }

    /// The attached run as an evaluation target (C-20): its serial, kind, client, node
    /// name and why it may not be the user's dev VM.
    pub fn live_target(&self) -> Option<LiveTarget> {
        let s = self.slot.as_ref()?;
        if s.kind == RunKind::Plain {
            return None;
        }
        let client = self.client()?;
        Some(LiveTarget {
            serial: s.serial,
            kind: s.kind,
            client,
            node: s.status.node.clone(),
            not_dev: s.not_dev.clone(),
        })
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
        self.start_with(kind, root, token, toolchain, Launch::default(), cx);
    }

    /// [`start`](Self::start) with `launch`: for the debugger (`+D`) or a run
    /// configuration's command (DBG-10).
    pub fn start_with(
        &mut self,
        kind: RunKind,
        root: PathBuf,
        token: TrustedProject,
        toolchain: Arc<Toolchain>,
        launch: Launch,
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
        let on_launch = self.debug_on_launch;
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
            let (spec, command, owned_args) = match launch.custom {
                Some((spec, text, args)) => (spec, text, Some(args)),
                None => {
                    let spec = toolchain
                        .command(tool)
                        .ok_or_else(|| format!("`{}` was not found in the toolchain", tool.name()))?
                        .args(args.iter().copied());
                    let mut command = String::from(tool.name());
                    for a in args {
                        command.push(' ');
                        command.push_str(a);
                    }
                    (spec, command, None)
                }
            };
            let not_dev = not_dev_reason(&spec, owned_args.is_some(), &command);
            // `+D` on every app VM (DBG-09; ADRs 0910, 0911): Debug attaches without a
            // restart. Debug itself always asks for it; Run Plain never (no helper).
            let otp = toolchain.versions.otp.as_ref();
            let plan = debug_launch::plan(
                wanted_flag(kind, launch.debug, on_launch),
                otp.map(|o| o.major),
                otp.map(|o| o.full.as_str()),
            );
            let (spec, flag) = debug_launch::apply(spec, plan);
            // The VM compiles the project before it boots: take the build root through the
            // job queue like any user compile (queued behind one, recorded, Expert yields;
            // not a `compile.redundant`), until the run leaves Starting.
            let req = match &owned_args {
                Some(a) => {
                    let (task, rest) = crate::debug_ui::launch::boot_task_of(a);
                    JobRequest::new(JobKind::Task(task), &root)
                        .args(rest.iter().map(String::as_str))
                }
                None => {
                    let task = boot_task(args);
                    JobRequest::new(JobKind::Task(task.0.into()), &root)
                        .args(task.1.iter().copied())
                }
            };
            let boot = job_queue()
                .reserve(&token, &toolchain, req)
                .map_err(|e| format!("could not start `{command}`: {e}"))?;
            if !boot.wait_granted(BOOT_QUEUE_WAIT) {
                boot.cancel();
                return Err(format!(
                    "could not start `{command}`: the build directory stayed busy (see the Run dock)"
                ));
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
            let run = match RuntimeRun::start(&supervisor(), &token, &root, spec, &dist, opts) {
                Ok(r) => r,
                Err(e) => {
                    boot.cancel();
                    return Err(format!("could not start `{command}`: {e}"));
                }
            };
            boot.attach_run(run.status().identity.run_id);
            Ok::<_, String>((
                run,
                dist,
                command,
                root,
                project_app(&mix_exs),
                boot,
                (not_dev, flag),
            ))
        });
        let debug = launch.debug;
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.starting = None;
                match r {
                    Ok((run, dist, command, root, app, boot, (not_dev, flag))) => {
                        ::log::info!("runtime: +D for the debugger: {flag:?}");
                        this.dist = Some(dist);
                        this.install(kind, run, command, root, app, boot, cx);
                        if let Some(s) = this.slot.as_mut() {
                            s.debug = debug;
                            s.not_dev = not_dev;
                            s.debug_flag = flag;
                        }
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

    #[allow(clippy::too_many_arguments)]
    fn install(
        &mut self,
        kind: RunKind,
        mut run: RuntimeRun,
        command: String,
        cwd: PathBuf,
        app: Option<String>,
        boot: Reservation,
        cx: &mut Context<Self>,
    ) {
        let boot = Some(boot);
        self.serial += 1;
        let reload_key = crate::iterate::SessionKey::Runtime(self.serial);
        let reload_tap = |tx: &Option<crate::iterate::Sink>| {
            tx.clone()
                .map(|tx| crate::iterate::OutputTap::new(reload_key, tx))
        };
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        let diag = Arc::new(Mutex::new(DiagFeed::default()));
        let wanted = Arc::new(AtomicBool::new(kind != RunKind::Plain));
        let console = match run.pty_mut() {
            Some(pty) => {
                let size = TermSize::new(self.term_size.rows, self.term_size.cols);
                let emu = Emu::new(size, ide_term::emu::DEFAULT_SCROLLBACK);
                let writer = pty
                    .writer()
                    .ok()
                    .map(|w| Box::new(w) as Box<dyn std::io::Write + Send>);
                let (view_wake, view_rx) = crate::terminal::wake_pair();
                let wk = wake_tx;
                let wake: ide_term::session::Wake = Arc::new(move || {
                    let _ = wk.try_send(());
                    view_wake();
                });
                let (d, wd) = (diag.clone(), wanted.clone());
                let mut out_tap = reload_tap(&self.reload_tx);
                let tap: ide_term::session::Tap = Box::new(move |chunk| {
                    feed_diag(&d, &wd, chunk);
                    if let Some(t) = out_tap.as_mut() {
                        t.feed(chunk);
                    }
                });
                let session = match pty.take_reader() {
                    Some(reader) => Session::start(reader, writer, emu, wake, Some(tap)),
                    // No reader: an empty screen that never fills.
                    None => Session::start(std::io::empty(), writer, emu, wake, None),
                };
                ConsoleData::Term {
                    session: Arc::new(session),
                    wake: view_rx,
                }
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
                    let (b, d, wd, wk) =
                        (buf.clone(), diag.clone(), wanted.clone(), wake_tx.clone());
                    let mut out_tap = reload_tap(&self.reload_tx);
                    let name = if i == 0 {
                        "iridis-run-stdout"
                    } else {
                        "iridis-run-stderr"
                    };
                    let (b_end, wk_end) = (b.clone(), wk.clone());
                    spawn_reader(
                        name,
                        r,
                        move |chunk| {
                            lock(&b).push(chunk);
                            feed_diag(&d, &wd, chunk);
                            if let Some(t) = out_tap.as_mut() {
                                t.feed(chunk);
                            }
                            let _ = wk.try_send(());
                        },
                        // The output ended: lines held for a redraw go to the readable
                        // view (ADR 1161).
                        move || {
                            lock(&b_end).settle();
                            let _ = wk_end.try_send(());
                        },
                    );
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
            command: command.into(),
            cwd: cwd.clone(),
            app,
            waiting_for_app: false,
            boot,
            run: Some(run),
            busy: None,
            queued: None,
            status,
            console,
            wake: wake_rx,
            diag,
            diag_wanted: wanted,
            remaining: Vec::new(),
            stop_error: None,
            nodes_fp: 0,
            debug: false,
            debug_flag: DebugFlag::Off(NoDebug::Plain),
            kind,
            not_dev: None,
        });
        self.reset_models();
        perf::mark(Phase::RunVmStarted);
        cx.emit(RuntimeEvent::Started);
        self.ensure_ticker(cx);
    }

    fn reset_models(&mut self) {
        self.models_session = self.serial;
        self.tree = empty_tree();
        self.procs = empty_procs();
        self.nodes = NodeModel::default();
        self.inspector = InspectorPane::default();
        self.group = None;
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
                if let Some(r) = slot.boot.take() {
                    r.finish(None);
                }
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
            self.notify_quiet(cx);
        } else if self.quiet.settle(self.refresh_in_flight()) {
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

    /// The helper attached. It is loaded before the project's applications start, so the
    /// first look waits (on a worker: APPLICATIONS with backoff, 50 ms → 1 s, at most
    /// [`APP_WAIT`]) until the project's application runs; then the tree and the node list
    /// (both cheap: the application list, the top supervisors' children, `nodes()`). The
    /// process table waits for the user (spec §8.8.2).
    fn attached(&mut self, cx: &mut Context<Self>) {
        perf::mark(Phase::RuntimeAttached);
        let (Some(client), Some(slot)) = (self.client(), self.slot.as_mut()) else {
            return;
        };
        cx.emit(RuntimeEvent::Attached(slot.serial));
        slot.waiting_for_app = slot.app.is_some();
        let app = slot.app.clone();
        let serial = slot.serial;
        let task = cx.background_spawn(async move {
            let Some(app) = app else { return true };
            let t0 = Instant::now();
            let mut every = Duration::from_millis(50);
            loop {
                let up = client
                    .applications()
                    .and_then(|p| p.wait())
                    .map(|a| a.apps.iter().any(|x| x.name == app));
                match up {
                    Ok(true) => return true,
                    // The session is gone: the run's state says why.
                    Err(_) => return false,
                    Ok(false) if t0.elapsed() >= APP_WAIT => return true,
                    Ok(false) => {}
                }
                std::thread::sleep(every);
                every = (every * 2).min(Duration::from_secs(1));
            }
        });
        cx.spawn(async move |this, cx| {
            let ok = task.await;
            this.update(cx, |this, cx| {
                let Some(slot) = this.slot.as_mut().filter(|s| s.serial == serial) else {
                    return;
                };
                slot.waiting_for_app = false;
                if !ok {
                    cx.notify();
                    return;
                }
                cx.emit(RuntimeEvent::Ready);
                if !crate::perf::runtime_driver() {
                    this.tree_job(vec![TreeOp::ExpandAll], true, Some(1), cx);
                    this.refresh_nodes(cx);
                }
                // "Waiting for :app" goes away with the first look's redraw. Deferred until
                // the Ready handlers ran: they may start that refresh (the perf driver does).
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    weak.update(cx, |this, cx| this.notify_quiet(cx)).ok();
                });
            })
            .ok();
        })
        .detach();
    }

    /// Refresh: the tree (as expanded), the process table if it was loaded, the node list.
    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        let procs = self.procs.loaded;
        self.refresh_group(None, None, procs, cx);
        self.refresh_nodes(cx);
    }

    /// A refresh for the perf-e2e scenario (ADR 0346): every supervisor expanded to depth 8
    /// and the process table; `end` is marked once both models are applied, `drawn` after
    /// the frame that shows them.
    pub fn refresh_measured(
        &mut self,
        workers: Phase,
        end: Phase,
        drawn: Phase,
        cx: &mut Context<Self>,
    ) {
        let span = Span {
            workers,
            end,
            drawn,
            started: Instant::now(),
        };
        self.refresh_group(Some(span), Some(8), true, cx);
    }

    fn refresh_group(
        &mut self,
        span: Option<Span>,
        expand_depth: Option<u32>,
        procs: bool,
        cx: &mut Context<Self>,
    ) {
        self.group_serial += 1;
        let id = self.group_serial;
        let mut left = u8::from(self.tree_job_in(id, Vec::new(), true, expand_depth, cx));
        if procs {
            left += u8::from(self.refresh_procs_in(id, cx));
        }
        self.group = (left > 0).then_some(Group {
            id,
            left,
            span,
            workers_done: None,
        });
    }

    /// A part of group `id` is applied. Returns whether to notify the view: no group, a
    /// replaced group, or its last part.
    fn part_done(
        &mut self,
        id: u64,
        part: &str,
        clock: &PartClock,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(g) = self.group.as_mut().filter(|g| id != 0 && g.id == id) else {
            return true;
        };
        if let Some(span) = &g.span {
            let at = |t: Instant| t.saturating_duration_since(span.started).as_secs_f64() * 1e3;
            let ms = |d: Duration| d.as_secs_f64() * 1e3;
            let line = format!(
                "{}: {part}: queued {:.2}, ran {:.2}, done {:.2} (VM {:.2} in {} answers, decode \
                 {:.2}), UI got it {:.2}, applied {:.2} ms",
                span.end.name(),
                at(clock.queued),
                at(clock.ran),
                at(clock.done),
                ms(clock.replies.waited),
                clock.replies.replies,
                ms(clock.replies.decoded),
                clock.got.map_or(f64::NAN, at),
                clock.applied.map_or(f64::NAN, at),
            );
            ::log::info!("perf: {line}");
            perf::diag_line(format_args!("{line}"));
        }
        g.workers_done = Some(g.workers_done.map_or(clock.done, |d| d.max(clock.done)));
        g.left -= 1;
        if g.left > 0 {
            return false;
        }
        let g = self.group.take();
        if let Some((span, done)) = g.and_then(|g| g.span.zip(g.workers_done)) {
            ide_perf::mark_at(span.workers, done);
            ide_perf::mark(span.end);
            cx.emit(RuntimeEvent::Measured(span));
        }
        true
    }

    /// A tree or process-table job is in flight: its completion redraws the view.
    fn refresh_in_flight(&self) -> bool {
        self.group.is_some() || self.tree.busy || self.procs.busy
    }

    /// Redraws the view, unless a refresh is in flight: then the redraw waits for it (at
    /// most until the next tick after [`QUIET_MAX`]). On the software renderer a frame
    /// takes 4-30 ms of the UI thread, and a model that arrives meanwhile waits for it to
    /// end (P-07, ADR 0390); the refresh redraws anyway.
    fn notify_quiet(&mut self, cx: &mut Context<Self>) {
        if self.quiet.request(self.refresh_in_flight(), Instant::now()) {
            cx.notify();
        }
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
        self.tree_job_in(0, ops, refresh, expand_depth, cx);
    }

    /// [`tree_job`](Self::tree_job) as part of group `group` (0: none). Returns whether a
    /// completion will be reported for it (started or queued).
    fn tree_job_in(
        &mut self,
        group: u64,
        ops: Vec<TreeOp>,
        refresh: bool,
        expand_depth: Option<u32>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(client) = self.client() else {
            return false;
        };
        if self.tree.busy {
            self.tree.queue.extend(ops);
            self.tree.queued_refresh |= refresh;
            if group != 0 {
                self.tree.queued_group = group;
            }
            return true;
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
        if let Some(n) = graph::driver::children_limit() {
            opts.limit = n;
            opts.confirm = true;
        }
        let queued = Instant::now();
        let task = cx.background_spawn(async move {
            let t0 = Instant::now();
            take_reply_times();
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
            // Allocated here: the UI thread only moves the pointers in.
            let (t, rows) = (Arc::new(t), Arc::new(rows));
            let clock = PartClock::worker(queued, t0);
            (t, rows, r, clock)
        });
        cx.spawn(async move |this, cx| {
            let (t, rows, r, mut clock) = task.await;
            this.update(cx, |this, cx| {
                clock.got = Some(Instant::now());
                if this.models_session != session {
                    return;
                }
                this.tree.busy = false;
                this.tree.tree = t;
                this.tree.rows = rows;
                match r {
                    Some(Ok(r)) => {
                        this.tree.last = Some(r);
                        this.tree.error = None;
                    }
                    Some(Err(e)) => this.tree.error = Some(e.to_string().into()),
                    None => {}
                }
                if this.group.as_ref().is_some_and(|g| g.span.is_some())
                    && let Some(r) = &this.tree.last
                {
                    ::log::info!(
                        "perf: tree: refresh_tree {:.2} ms, {} answers, {} unchanged, {} rows",
                        r.elapsed.as_secs_f64() * 1e3,
                        r.stats.answers,
                        r.stats.unchanged,
                        r.stats.rows
                    );
                }
                clock.applied = Some(Instant::now());
                let notify = this.part_done(group, "tree", &clock, cx);
                if !this.tree.queue.is_empty() || this.tree.queued_refresh {
                    let ops = std::mem::take(&mut this.tree.queue);
                    let refresh = std::mem::take(&mut this.tree.queued_refresh);
                    let g = std::mem::take(&mut this.tree.queued_group);
                    this.tree_job_in(g, ops, refresh, None, cx);
                }
                if notify {
                    this.quiet.drawn();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Kills `pid` with `:kill` in this run's own VM (the graph's Kill, E-06; ADR 0728):
    /// trusted folders only (the evaluate path needs `grant`, G9), dev runs only (the
    /// project's own command in `MIX_ENV=dev`), never a remote node (`:c.pid(0, …)` is
    /// local). The tree refreshes shortly after, so the restart shows.
    pub fn kill(
        &mut self,
        grant: TrustedProject,
        pid: PidKey,
        label: SharedString,
        cx: &mut Context<Self>,
    ) {
        let refused = match &self.slot {
            None => Some("Nothing is running"),
            Some(s) if s.kind == RunKind::Plain => Some("A plain run has no runtime helper"),
            Some(s) if s.not_dev.is_some() => Some("Kill is for dev runs only"),
            Some(_) => None,
        };
        let client = self.client();
        let (Some(client), None) = (client, refused) else {
            let why = refused.unwrap_or("The runtime helper is not attached");
            cx.emit(RuntimeEvent::Notice(
                format!("{label} was not killed: {why}").into(),
            ));
            return;
        };
        let src = kill_source(pid);
        let task = cx.background_spawn(async move {
            let mut req = EvalRequest::new(&src);
            req.timeout = Duration::from_secs(2);
            match client.evaluate(&grant, &req).and_then(|p| p.wait()) {
                Ok(EvalOutcome::Value(v)) => {
                    let _ = client
                        .eval_release(Some(&[v.handle]))
                        .and_then(|p| p.wait());
                    Ok(v.preview == "true")
                }
                Ok(EvalOutcome::Error(e)) => Err(e.message),
                Err(e) => Err(e.to_string()),
            }
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let ok = this
                .update(cx, |_, cx| {
                    let text = match &r {
                        Ok(true) => format!("Killed {label}"),
                        Ok(false) => format!("{label} had already exited"),
                        Err(e) => format!("Killing {label} failed: {e}"),
                    };
                    cx.emit(RuntimeEvent::Notice(text.into()));
                    r.is_ok()
                })
                .unwrap_or(false);
            if !ok {
                return;
            }
            // Give the supervisor a moment to restart it, then show the restart.
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            this.update(cx, |this, cx| this.refresh_all(cx)).ok();
        })
        .detach();
    }

    /// The graph driver's change to the lab (`IRIDIS_PERF_GRAPH` only): `src` runs in the
    /// dev run's VM, with the same refusals as [`kill`](Self::kill), and nothing is shown.
    pub fn driver_eval(&mut self, grant: TrustedProject, src: String, cx: &mut Context<Self>) {
        let ok = matches!(&self.slot, Some(s) if s.kind != RunKind::Plain && s.not_dev.is_none());
        let Some(client) = self
            .client()
            .filter(|_| ok && graph::driver::mode().is_some())
        else {
            return;
        };
        cx.background_spawn(async move {
            let mut req = EvalRequest::new(&src);
            req.timeout = Duration::from_secs(10);
            match client.evaluate(&grant, &req).and_then(|p| p.wait()) {
                Ok(EvalOutcome::Value(v)) => {
                    let _ = client
                        .eval_release(Some(&[v.handle]))
                        .and_then(|p| p.wait());
                }
                Ok(EvalOutcome::Error(e)) => {
                    ::log::warn!("perf: graph: driver eval: {}", e.message)
                }
                Err(e) => ::log::warn!("perf: graph: driver eval: {e}"),
            }
        })
        .detach();
    }

    /// Refreshes the process table (2,000 rows, incremental after the first; ADR 0292).
    pub fn refresh_procs(&mut self, cx: &mut Context<Self>) {
        self.refresh_procs_in(0, cx);
    }

    /// [`refresh_procs`](Self::refresh_procs) as part of group `group` (0: none).
    fn refresh_procs_in(&mut self, group: u64, cx: &mut Context<Self>) -> bool {
        let Some(client) = self.client() else {
            return false;
        };
        if self.procs.busy {
            self.procs.queued = true;
            if group != 0 {
                self.procs.queued_group = group;
            }
            return true;
        }
        self.procs.busy = true;
        self.procs.loaded = true;
        let base = self.procs.table.clone();
        let session = self.models_session;
        let queued = Instant::now();
        let task = cx.background_spawn(async move {
            let t0 = Instant::now();
            take_reply_times();
            let mut t = (*base).clone();
            let r = refresh_processes(
                &client,
                &mut t,
                &ProcessSelection::All,
                &ProcessOptions::default(),
            );
            (Arc::new(t), r, PartClock::worker(queued, t0))
        });
        cx.spawn(async move |this, cx| {
            let (t, r, mut clock) = task.await;
            this.update(cx, |this, cx| {
                clock.got = Some(Instant::now());
                let took = clock.done - clock.ran;
                if this.models_session != session {
                    return;
                }
                this.procs.busy = false;
                match r {
                    Ok(stats) => {
                        this.procs.table = t;
                        this.procs.last = Some((stats, took));
                        this.procs.error = None;
                    }
                    Err(e) => this.procs.error = Some(e.to_string().into()),
                }
                clock.applied = Some(Instant::now());
                let notify = this.part_done(group, "processes", &clock, cx);
                if std::mem::take(&mut this.procs.queued) {
                    let g = std::mem::take(&mut this.procs.queued_group);
                    this.refresh_procs_in(g, cx);
                }
                if notify {
                    this.quiet.drawn();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        true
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
                let queued = slot.queued.take();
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
                if let Some(what) = queued {
                    this.blocking(what, cx);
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
        let Some(slot) = self.slot.as_mut().filter(|s| s.alive()) else {
            cx.emit(RuntimeEvent::Notice("The app is not running".into()));
            return;
        };
        if slot.busy.is_some() {
            return;
        }
        // A node refresh has the run (tens of milliseconds): do it when the run returns.
        // It used to say "Busy; try again in a moment" and drop the Stop (F-03a).
        let Some(mut run) = slot.run.take() else {
            slot.queued = Some(what);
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
                if what == Busy::Stopping {
                    cx.emit(RuntimeEvent::Stopped);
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
        if let ConsoleData::Term { session, .. } = &slot.console {
            session
                .emu()
                .lock()
                .resize(TermSize::new(size.rows, size.cols));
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
    on_end: impl FnOnce() + Send + 'static,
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
            on_end();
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
/// The expression Kill evaluates: the local process `<0.ID.SERIAL>`, killed if it is alive
/// (`true`), else `false`.
pub fn kill_source(pid: PidKey) -> String {
    format!(
        "pid = :c.pid(0, {}, {})\nif Process.alive?(pid), do: Process.exit(pid, :kill), else: false",
        pid.id, pid.serial
    )
}

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn plus_d_is_wanted_for_debug_always_for_run_and_iex_by_setting_never_for_plain() {
        assert_eq!(wanted_flag(RunKind::Run, true, false), Ok(()));
        assert_eq!(wanted_flag(RunKind::Run, false, true), Ok(()));
        assert_eq!(wanted_flag(RunKind::Iex, false, true), Ok(()));
        assert_eq!(
            wanted_flag(RunKind::Run, false, false),
            Err(NoDebug::Setting)
        );
        assert_eq!(
            wanted_flag(RunKind::Iex, false, false),
            Err(NoDebug::Setting)
        );
        assert_eq!(
            wanted_flag(RunKind::Plain, false, true),
            Err(NoDebug::Plain)
        );
    }

    #[test]
    fn attach_needs_plus_d_a_helper_and_the_engine() {
        let yes = || true;
        let no = || false;
        let on = DebugFlag::Added;
        assert_eq!(
            attach_state(RunKind::Run, &on, &RunState::Attached, yes),
            Ok(AttachWhen::Now)
        );
        assert_eq!(
            attach_state(RunKind::Iex, &DebugFlag::Present, &RunState::Attached, yes),
            Ok(AttachWhen::Now)
        );
        assert_eq!(
            attach_state(RunKind::Run, &on, &RunState::Starting, no),
            Ok(AttachWhen::AtHelper)
        );
        assert_eq!(
            attach_state(RunKind::Run, &on, &RunState::Attached, no),
            Err(NotDebuggable::NoEngine)
        );
        assert_eq!(
            attach_state(RunKind::Run, &on, &RunState::Detached, yes),
            Err(NotDebuggable::NoHelper)
        );
        assert_eq!(
            attach_state(
                RunKind::Run,
                &DebugFlag::Off(NoDebug::Setting),
                &RunState::Attached,
                yes
            ),
            Err(NotDebuggable::Setting)
        );
        assert_eq!(
            attach_state(
                RunKind::Run,
                &DebugFlag::Off(NoDebug::Otp(Some("28.5".into()))),
                &RunState::Attached,
                yes
            ),
            Err(NotDebuggable::Otp(Some("28.5".into())))
        );
        assert_eq!(
            attach_state(RunKind::Plain, &on, &RunState::Attached, yes),
            Err(NotDebuggable::Plain)
        );
    }

    #[test]
    fn project_app_reads_the_app_keyword() {
        assert_eq!(
            project_app("  def project do\n    [\n      app: :otp_lab,\n").as_deref(),
            Some("otp_lab")
        );
        assert_eq!(
            project_app("[apps_path: \"apps\", version: \"0.1.0\"]"),
            None
        );
        assert_eq!(project_app("# app: :commented\n"), None);
        assert_eq!(
            project_app("[app: :my_app2, version: \"1.0.0\"]").as_deref(),
            Some("my_app2")
        );
    }

    #[test]
    fn boot_task_names_the_mix_task() {
        assert_eq!(
            boot_task(&["run", "--no-halt"]),
            ("run", &["--no-halt"][..])
        );
        assert_eq!(boot_task(&["phx.server"]), ("phx.server", &[][..]));
        assert_eq!(boot_task(&["-S", "mix"]), ("run", &[][..]));
        assert_eq!(
            boot_task(&["-S", "mix", "phx.server"]),
            ("phx.server", &[][..])
        );
    }

    #[test]
    fn commands_follow_the_project() {
        assert_eq!(command_for(RunKind::Run, false).1, ["run", "--no-halt"]);
        assert_eq!(command_for(RunKind::Plain, true).1, ["phx.server"]);
        assert_eq!(command_for(RunKind::Iex, false).0, ToolKind::Iex);
        assert_eq!(
            command_for(RunKind::Iex, true).1,
            ["-S", "mix", "phx.server"]
        );
        assert!(is_phoenix("  defp deps do\n [{:phoenix, \"~> 1.8\"},"));
        assert!(!is_phoenix(
            "# {:phoenix, \"~> 1.8\"}\n{:phoenix_html, \"~> 4.0\"}"
        ));
    }

    #[test]
    fn quiet_holds_redraws_back_while_a_refresh_is_in_flight() {
        let t0 = Instant::now();
        let mut q = Quiet::default();
        // Nothing in flight: draw at once.
        assert!(q.request(false, t0));
        assert!(!q.settle(false));
        // In flight: held back, then drawn by the refresh's own redraw.
        assert!(!q.request(true, t0));
        assert!(!q.request(true, t0 + Duration::from_millis(10)));
        assert!(!q.settle(true));
        q.drawn();
        assert!(!q.settle(false));
        // Held back and the refresh ended without redrawing (a stale session): the next
        // tick draws it.
        assert!(!q.request(true, t0));
        assert!(q.settle(false));
        // A slow refresh delays a redraw by at most QUIET_MAX (plus a tick).
        assert!(!q.request(true, t0));
        assert!(q.request(true, t0 + QUIET_MAX));
        assert!(!q.request(true, t0 + QUIET_MAX));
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
