//! The debugger in the window (ticket DBG-10; ADRs 0550–0557): breakpoints in the gutter,
//! the Debug panel in the bottom dock (paused processes, call stack, variables and the
//! tabs later engines fill), the execution line and inline values in the editor, the debug
//! toolbar and keys, and the `IRIDIS_PERF_DEBUG` driver.
//!
//! **Threads (ADR 0532).** [`DebugService`] owns one [`DebugSession`] for the workspace's
//! life. The session's workers own the model and talk to the VM; every command here is a
//! `try_send` that returns at once. After each publish the worker wakes the UI through a
//! one-slot channel, and the service swaps in the new [`DebugSnapshot`] by pointer. What the
//! UI derives from it (new stops, gutter marks, the selected frame's variable tree) is a
//! pass over in-memory data. Nothing on the UI thread waits for the VM.
//!
//! **What the engine can do decides what is enabled (ADR 0550).** The panel, the toolbar,
//! the palette and the gutter's breakpoint editor read the attached engine's
//! [`Features`](ide_debug::features::Features). What is missing is drawn disabled, with a
//! tooltip that says so, or as an empty state where its data will go. Nothing is a
//! build-time flag: an engine that reports `step` enables stepping.
//!
//! **Non-stop.** Any number of processes can be paused. The first one is selected and
//! shown in the editor. Later ones are announced (status bar, the Debug tab's badge, a dot
//! on their row) without taking the selection. When the selected one resumes, the most
//! recently paused remaining process is selected.

pub mod beam;
pub mod console;
pub mod gutter;
pub mod inline;
pub mod launch;
pub mod panel;
pub(crate) mod perf;
pub mod present;
pub mod result_tree;
pub mod scope;
pub mod value;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_debug::decode::{Frame, FrameSet, Text};
use ide_debug::features::Feature;
use ide_debug::model::{CommandError, DebugSnapshot, LinkState, Paused, ProcessHandle};
use ide_debug::session::{DebugSession, SessionConfig};
use ide_debug::wire::{ProcId, Scope, StepKind};
use ide_runtime::helper::{DebugLane, RuntimeClient};
use value::{VarIn, VarTree};

pub use crate::runtime_ui::NotDebuggable;

/// The app that runs now, as the Debug view's empty state describes it (DBG-09).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningApp {
    /// `mix phx.server`.
    pub command: SharedString,
    /// Debug attaches to it now (or when its helper connects), or why it cannot.
    pub attach: Result<(), NotDebuggable>,
}

/// Why a Debug start did not (or did) start a VM, for the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// Nothing asked yet (or the last run ended).
    Idle,
    /// The VM is starting with `+D`.
    Starting,
    /// The project's OTP is older than 29 (the version found).
    NeedsOtp(Option<String>),
    /// The project's toolchain is not usable at all (why).
    NoToolchain(String),
    /// The folder is not trusted (G9).
    Untrusted,
    /// The app runs and cannot take the debugger as it runs: Restart with Debugging (why;
    /// DBG-09, ADR 0913).
    RunningPlain(NotDebuggable),
    /// The debug run's VM is up.
    Running(u64),
}

/// A notification about a process (ADR 0556). `Raised` and `Crashed` come from DBG-07's
/// events (ADR 0608).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// A process paused that is not the selected one.
    Paused,
    /// An exception left uninstrumented project code (with Break on Raise).
    Raised,
    /// A project process crashed.
    Crashed,
}

/// One notification.
#[derive(Clone, Debug)]
pub struct Notice {
    /// What happened.
    pub kind: NoticeKind,
    /// The process, while it is paused.
    pub handle: Option<ProcessHandle>,
    /// `Shop.Catalog paused at catalog.ex:33`.
    pub text: SharedString,
    /// When.
    pub at: Instant,
    /// Where a click goes when there is no paused process (the raise's function, the
    /// crash's line).
    pub open: Option<FrameSource>,
    /// A crash notice: its id in the snapshot's notices (a click shows its report).
    pub crash: Option<u64>,
}

/// The right-hand tabs of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// The selected frame's variables.
    Variables,
    /// Watches (DBG-05).
    Watches,
    /// Evaluations and log point messages (DBG-05).
    Console,
    /// The paused process's mailbox (DBG-07).
    Mailbox,
    /// Callers waiting on it (DBG-07).
    Callers,
    /// The call history before the stop (DBG-07).
    History,
    /// Every breakpoint and its state.
    Breakpoints,
}

impl Tab {
    /// All tabs, in strip order.
    pub const ALL: [Tab; 7] = [
        Tab::Variables,
        Tab::Watches,
        Tab::Console,
        Tab::Mailbox,
        Tab::Callers,
        Tab::History,
        Tab::Breakpoints,
    ];

    /// The tab's title.
    pub fn title(self) -> &'static str {
        match self {
            Tab::Variables => "Variables",
            Tab::Watches => "Watches",
            Tab::Console => "Console",
            Tab::Mailbox => "Mailbox",
            Tab::Callers => "Callers",
            Tab::History => "History",
            Tab::Breakpoints => "Breakpoints",
        }
    }

    /// The engine feature the tab needs.
    pub fn feature(self) -> Option<Feature> {
        match self {
            Tab::Variables | Tab::Breakpoints | Tab::Console => None,
            Tab::Watches => Some(Feature::Watches),
            Tab::Mailbox => Some(Feature::Mailbox),
            Tab::Callers => Some(Feature::Callers),
            Tab::History => Some(Feature::CallHistory),
        }
    }
}

/// What the service asks the workspace for.
#[derive(Clone, Debug)]
pub enum DebugEvent {
    /// A process stopped. `focus`: it is now selected, so show the panel and its line.
    Stopped {
        /// The process.
        handle: ProcessHandle,
        /// Selected (show it) or only announced.
        focus: bool,
        /// The VM's hit time (Unix ns), for `debug.break`.
        t_hit_ns: Option<i64>,
    },
    /// Breakpoints, paused processes or the selection changed: refresh the gutters.
    Marks,
    /// A message for the status bar.
    Notice(SharedString),
    /// Show a frame's source.
    Open(FrameSource),
    /// Open the toolchain page (C-14), to install OTP 29.
    Toolchain,
    /// The panel's Debug button.
    Start,
    /// Stop the plain run and start it again with the debugger.
    Restart,
    /// Debug the last debugged test again (the panel after a test run, DBG-08).
    DebugTestAgain,
    /// Open the trust dialog.
    Trust,
}

/// Where a frame's code is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameSource {
    /// The compiled source path, when the engine knows it.
    pub file: Option<PathBuf>,
    /// One-based line.
    pub line: Option<u32>,
    /// VM module name (`Elixir.Shop.Catalog`), for the E-04 source link when the file is
    /// not on this machine.
    pub module: String,
    /// Function and arity.
    pub function: Option<(String, u8)>,
}

/// Key of the variable tree on show: process, its stop, the frames answer and the frame.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TreeKey {
    handle: ProcessHandle,
    stop: usize,
    frames: usize,
    frame: usize,
}

/// See the module docs.
pub struct DebugService {
    session: Option<DebugSession>,
    /// The latest snapshot (swapped in whole).
    pub snap: Arc<DebugSnapshot>,
    root: Option<PathBuf>,
    /// The selected paused process.
    pub sel: Option<ProcessHandle>,
    /// The selected frame of its stack (0: top).
    pub frame: usize,
    /// Opened groups of collapsed library frames (their first index).
    pub open_groups: Vec<usize>,
    /// The selected frame's variables.
    pub tree: VarTree,
    tree_key: Option<TreeKey>,
    /// FRAMES asked for (process, stop, frame number).
    asked: Option<(ProcessHandle, usize, u32)>,
    /// Paused processes already announced: (pid, stop pointer).
    seen: Vec<(ProcId, usize)>,
    /// Paused processes the user has not looked at.
    pub unseen: Vec<ProcId>,
    /// Notifications, newest last (bounded).
    pub notices: Vec<Notice>,
    /// The process whose step into continued in the selected one (DBG-04), for the
    /// panel's "continued from" hint.
    pub continued_from: Option<ProcessHandle>,
    /// The last step sent: (process, when), for `debug.step` (ADR 0557).
    pub step_sent: Option<(ProcessHandle, Instant)>,
    /// The Debug start.
    pub start: Start,
    /// The runtime run the session is bound to.
    pub bound: Option<u64>,
    /// The app run that the session is not bound to, if one runs (DBG-09).
    pub running: Option<RunningApp>,
    /// The debugged test run's title (`Debug test GET /products …`) while the session is
    /// for a test run, and after it ended (DBG-08); `None` for the app.
    pub test_run: Option<SharedString>,
    /// The right-hand tab.
    pub tab: Tab,
    /// Mailboxes, callers, history, notices (DBG-07).
    pub beam: beam::BeamUi,
    last_error: Option<usize>,
    /// The folder's trust grant, for evaluation, conditions and log points (DBG-05).
    trust: Option<ide_mix::TrustedProject>,
    /// The console's transcript (DBG-05).
    pub console: console::Console,
    /// Console results and watch values opened as trees (DBG-13).
    pub values: result_tree::ValueTrees,
    _wake: Option<Task<()>>,
    tick: Option<Task<()>>,
}

/// Most notifications kept.
const NOTICES: usize = 50;

impl EventEmitter<DebugEvent> for DebugService {}

impl DebugService {
    /// No session yet (it starts with the first breakpoint or Debug).
    pub fn new(_cx: &mut Context<Self>) -> DebugService {
        DebugService {
            session: None,
            snap: Arc::new(empty_snapshot()),
            root: None,
            sel: None,
            frame: 0,
            open_groups: Vec::new(),
            tree: VarTree::default(),
            tree_key: None,
            asked: None,
            seen: Vec::new(),
            unseen: Vec::new(),
            notices: Vec::new(),
            continued_from: None,
            step_sent: None,
            start: Start::Idle,
            bound: None,
            running: None,
            test_run: None,
            tab: Tab::Variables,
            beam: beam::BeamUi::default(),
            last_error: None,
            trust: None,
            console: console::Console::default(),
            values: result_tree::ValueTrees::default(),
            _wake: None,
            tick: None,
        }
    }

    /// The open folder (for frame classes and the E-04 source check). A new folder ends the
    /// session and its breakpoints.
    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.root == root {
            return;
        }
        self.root = root;
        self.session = None;
        self._wake = None;
        self.snap = Arc::new(empty_snapshot());
        self.clear_selection();
        self.start = Start::Idle;
        self.bound = None;
        self.notices.clear();
        self.beam = beam::BeamUi::default();
        self.trust = None;
        self.console = console::Console::default();
        self.values.clear();
        cx.emit(DebugEvent::Marks);
        cx.notify();
    }

    /// The project root.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    fn clear_selection(&mut self) {
        self.sel = None;
        self.frame = 0;
        self.open_groups.clear();
        self.tree = VarTree::default();
        self.tree_key = None;
        self.asked = None;
        self.seen.clear();
        self.unseen.clear();
    }

    /// The session, started on first use.
    fn session(&mut self, cx: &mut Context<Self>) -> Option<&DebugSession> {
        if self.session.is_none() {
            let (tx, rx) = async_channel::bounded::<()>(1);
            let config = SessionConfig {
                project_root: self.root.clone(),
                trust: self.trust.clone(),
                ..SessionConfig::default()
            };
            match DebugSession::start(config, move || {
                // A full slot already holds a wake-up: the UI reads the latest snapshot.
                let _ = tx.try_send(());
            }) {
                Ok(s) => self.session = Some(s),
                Err(e) => {
                    ::log::warn!("debug: could not start the session: {e}");
                    cx.emit(DebugEvent::Notice(
                        format!("Could not start the debugger: {e}").into(),
                    ));
                    return None;
                }
            }
            self._wake = Some(cx.spawn(async move |this, cx| {
                while rx.recv().await.is_ok() {
                    let t0 = Instant::now();
                    if this.update(cx, |this, cx| this.changed(cx)).is_err() {
                        break;
                    }
                    perf::handled(t0.elapsed());
                }
            }));
        }
        self.session.as_ref()
    }

    /// Whether the attached engine has `f`.
    pub fn has(&self, f: Feature) -> bool {
        self.snap.features.has(f)
    }

    /// Attached to a debuggable VM.
    pub fn attached(&self) -> bool {
        matches!(self.snap.state, LinkState::Attached { .. })
    }

    // -----------------------------------------------------------------------------------
    // Commands (each returns at once)

    pub(crate) fn command(&mut self, r: Result<(), CommandError>, cx: &mut Context<Self>) {
        if let Err(e) = r {
            cx.emit(DebugEvent::Notice(format!("Debugger: {e}").into()));
        }
    }

    /// Sets the breakpoint at `file`:`line` (1-based) in `module`, or clears the one there.
    pub fn toggle_breakpoint(
        &mut self,
        file: PathBuf,
        line: u32,
        module: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.snap.breakpoint_at(&file, line).is_some() {
            let r = match self.session(cx) {
                Some(s) => s.clear_breakpoint(&file, line),
                None => return,
            };
            self.command(r, cx);
            return;
        }
        let Some(module) = module else {
            cx.emit(DebugEvent::Notice(
                "No breakpoint: the line is not inside a module".into(),
            ));
            return;
        };
        let r = match self.session(cx) {
            Some(s) => s.set_breakpoint(file, line, &module, Scope::Any),
            None => return,
        };
        self.command(r, cx);
    }

    /// Lines moved in the open `file` (ADR 0984): its breakpoints follow, if it has any.
    pub fn breakpoint_lines(&mut self, file: PathBuf, edits: Vec<ide_debug::lines::LineEdit>) {
        if let Some(s) = self.session.as_ref() {
            let _ = s.command(ide_debug::model::Command::ShiftLines { file, edits });
        }
    }

    /// `file` was saved: breakpoints its edits moved are armed again at their new lines.
    pub fn file_saved(&mut self, file: &Path) {
        if let Some(s) = self.session.as_ref()
            && !self.snap.breakpoints.is_empty()
        {
            // The model checks the lines: the snapshot may not show a move sent just now.
            let _ = s.command(ide_debug::model::Command::FileSaved(file.to_path_buf()));
        }
    }

    /// `file`'s unsaved edits were thrown away: its breakpoints go back to the saved lines.
    pub fn file_reverted(&mut self, file: &Path) {
        if let Some(s) = self.session.as_ref()
            && !self.snap.breakpoints.is_empty()
        {
            let _ = s.command(ide_debug::model::Command::FileReverted(file.to_path_buf()));
        }
    }

    /// Removes every breakpoint.
    pub fn clear_all_breakpoints(&mut self, cx: &mut Context<Self>) {
        let all: Vec<(PathBuf, u32)> = self
            .snap
            .breakpoints
            .iter()
            .map(|b| (self.snap.file(b.file).to_path_buf(), b.line))
            .collect();
        if let Some(s) = self.session(cx) {
            for (f, l) in all {
                let _ = s.clear_breakpoint(&f, l);
            }
        }
    }

    /// Binds the debug run `serial`'s connection: breakpoints are (re-)armed.
    pub fn bind(
        &mut self,
        serial: u64,
        client: RuntimeClient,
        lane: DebugLane,
        cx: &mut Context<Self>,
    ) {
        self.start = Start::Running(serial);
        self.bound = Some(serial);
        let r = match self.session(cx) {
            Some(s) => s.bind(client, lane),
            None => return,
        };
        self.command(r, cx);
        cx.notify();
    }

    /// Binds a debug test run's connection (DBG-08; ADR 0611): breakpoints go by name and
    /// the run's first test waits until they are armed.
    pub fn bind_test_run(
        &mut self,
        serial: u64,
        client: RuntimeClient,
        lane: DebugLane,
        cx: &mut Context<Self>,
    ) {
        self.start = Start::Running(serial);
        self.bound = Some(serial);
        let r = match self.session(cx) {
            Some(s) => s.bind_test_run(client, lane),
            None => return,
        };
        self.command(r, cx);
        cx.notify();
    }

    /// A debug test run (`title`) is starting: queued or compiling, then booting.
    pub fn starting_test(&mut self, title: SharedString, cx: &mut Context<Self>) {
        self.test_run = Some(title);
        self.start = Start::Starting;
        let _ = self.session(cx);
        cx.notify();
    }

    /// The debug run is starting.
    pub fn starting(&mut self, cx: &mut Context<Self>) {
        self.test_run = None;
        self.start = Start::Starting;
        // A breakpoint set before the first run is stored in the session from now on.
        let _ = self.session(cx);
        cx.notify();
    }

    /// A Debug start was refused (OTP, trust) or the app runs without the debugger.
    pub fn refused(&mut self, why: Start, cx: &mut Context<Self>) {
        self.start = why;
        cx.notify();
    }

    /// The app run the session could attach to (DBG-09), or `None` once none runs.
    pub fn set_running(&mut self, r: Option<RunningApp>, cx: &mut Context<Self>) {
        if self.running == r {
            return;
        }
        // A refusal for a run that has ended (or can now attach) no longer applies.
        if matches!(self.start, Start::RunningPlain(_))
            && r.as_ref().is_none_or(|r| r.attach.is_ok())
        {
            self.start = Start::Idle;
        }
        self.running = r;
        cx.notify();
    }

    /// Binds a run that was started with Run: the debugger attaches with no restart
    /// (DBG-09; ADR 0912).
    pub fn bind_running(
        &mut self,
        serial: u64,
        client: RuntimeClient,
        lane: DebugLane,
        cx: &mut Context<Self>,
    ) {
        self.test_run = None;
        self.running = None;
        self.bind(serial, client, lane, cx);
    }

    /// The run `serial` ended (or stopped): the engine resumed everyone.
    pub fn run_ended(&mut self, serial: u64, cx: &mut Context<Self>) {
        if self.bound == Some(serial) || self.start == Start::Starting {
            self.start = Start::Idle;
            self.bound = None;
            cx.notify();
        }
    }

    /// Resumes `h`.
    pub fn resume(&mut self, h: ProcessHandle, cx: &mut Context<Self>) {
        let r = match &self.session {
            Some(s) => s.resume(h),
            None => return,
        };
        self.command(r, cx);
    }

    /// Resumes the selected process.
    pub fn resume_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.sel {
            self.resume(h, cx);
        }
    }

    /// Resumes every paused process.
    pub fn resume_all(&mut self, cx: &mut Context<Self>) {
        let all: Vec<ProcessHandle> = self.snap.paused.iter().map(|p| p.handle).collect();
        for h in all {
            self.resume(h, cx);
        }
    }

    /// Detaches: everyone resumes and modules are restored; breakpoints are kept.
    pub fn detach(&mut self, cx: &mut Context<Self>) {
        let r = match &self.session {
            Some(s) => s.detach(),
            None => return,
        };
        self.command(r, cx);
    }

    /// Attaches again after a detach.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        let r = match &self.session {
            Some(s) => s.attach(),
            None => return,
        };
        self.command(r, cx);
    }

    /// The IDE compiled: re-check breakpoint modules now (C-10).
    pub fn modules_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &self.session
            && self.attached()
        {
            let r = s.modules_changed(None);
            self.command(r, cx);
        }
    }

    /// Steps the selected process (DBG-04): over, into or out.
    pub fn step(&mut self, kind: StepKind, cx: &mut Context<Self>) {
        let Some(h) = self.selected().map(|p| p.handle) else {
            return;
        };
        let r = match &self.session {
            Some(s) => match kind {
                StepKind::Over => s.step_over(h),
                StepKind::Into => s.step_into(h),
                StepKind::Out => s.step_out(h),
                StepKind::RunTo => return,
            },
            None => return,
        };
        if r.is_ok() {
            self.step_sent = Some((h, Instant::now()));
        }
        self.command(r, cx);
        cx.notify();
    }

    /// Runs the selected process to `file`:`line` (DBG-04), at any depth.
    pub fn run_to(&mut self, file: &Path, line: u32, module: Option<&str>, cx: &mut Context<Self>) {
        let Some(h) = self.selected().map(|p| p.handle) else {
            return;
        };
        let r = match (&self.session, module) {
            (Some(s), Some(m)) => s.run_to_module(h, file, line, m),
            (Some(s), None) => s.run_to(h, file, line),
            (None, _) => return,
        };
        if r.is_ok() {
            self.step_sent = Some((h, Instant::now()));
        }
        self.command(r, cx);
        cx.notify();
    }

    /// The selected process while it runs a step (not paused).
    pub fn stepping_selected(&self) -> Option<&ide_debug::model::Stepping> {
        self.snap.stepping(self.sel?)
    }

    /// Selects a paused process (its top frame).
    pub fn select(&mut self, h: ProcessHandle, cx: &mut Context<Self>) {
        if self.sel != Some(h) {
            self.sel = Some(h);
            self.frame = 0;
            self.open_groups.clear();
        }
        self.unseen.retain(|p| *p != h.pid);
        self.beam.crash = None;
        self.sync_tree(cx);
        self.beam_sync(cx);
        if let Some(src) = self.frame_source(0) {
            cx.emit(DebugEvent::Open(src));
        }
        cx.emit(DebugEvent::Marks);
        cx.notify();
    }

    /// Selects frame `i` of the selected process and shows its source.
    pub fn select_frame(&mut self, i: usize, cx: &mut Context<Self>) {
        self.frame = i;
        self.sync_tree(cx);
        if let Some(src) = self.frame_source(i) {
            cx.emit(DebugEvent::Open(src));
        }
        cx.emit(DebugEvent::Marks);
        cx.notify();
    }

    /// Opens or closes a group of collapsed library frames.
    pub fn toggle_group(&mut self, first: usize, cx: &mut Context<Self>) {
        match self.open_groups.iter().position(|g| *g == first) {
            Some(i) => {
                self.open_groups.remove(i);
            }
            None => self.open_groups.push(first),
        }
        cx.notify();
    }

    /// Expands or collapses a variable row.
    pub fn toggle_var(&mut self, node: u32, cx: &mut Context<Self>) {
        self.tree.toggle(node);
        cx.notify();
    }

    /// Shows tab `t`.
    pub fn set_tab(&mut self, t: Tab, cx: &mut Context<Self>) {
        self.tab = t;
        self.beam_sync(cx);
        cx.notify();
    }

    // -----------------------------------------------------------------------------------
    // Reading the snapshot

    /// The selected paused process.
    pub fn selected(&self) -> Option<&Paused> {
        self.snap.paused(self.sel?)
    }

    /// The source of frame `i` of the selected process.
    pub fn frame_source(&self, i: usize) -> Option<FrameSource> {
        let p = self.selected()?;
        let (set, text) = stack(p);
        let f = set.frames.get(i)?;
        Some(FrameSource {
            file: f.file.map(|r| PathBuf::from(text.get(r))),
            line: f.line,
            module: text.get(f.mfa.module).to_owned(),
            function: Some((text.get(f.mfa.function).to_owned(), f.mfa.arity)),
        })
    }

    /// The execution line of the selected frame, as (file, 1-based line).
    pub fn execution(&self) -> Option<(PathBuf, u32)> {
        let s = self.frame_source(self.frame)?;
        Some((s.file?, s.line?))
    }

    /// The top frame's variables of the selected process, for inline values: (name,
    /// preview) — only when the selected frame is the top one.
    pub fn top_vars(&self) -> Vec<(String, String)> {
        let Some(p) = self.selected() else {
            return Vec::new();
        };
        let set = &p.stop.frames;
        let Some(top) = set.frames.first() else {
            return Vec::new();
        };
        set.vars_of(top)
            .iter()
            .filter(|v| v.stage.is_none())
            .map(|v| {
                (
                    p.stop.text.get(v.name).to_owned(),
                    p.stop.text.get(v.value).to_owned(),
                )
            })
            .collect()
    }

    /// The top frame's pipeline stage values (DBG-06): (1-based line, preview), the
    /// pipeline's head included, in order.
    pub fn top_stages(&self) -> Vec<(u32, String)> {
        let Some(p) = self.selected() else {
            return Vec::new();
        };
        let set = &p.stop.frames;
        let Some(top) = set.frames.first() else {
            return Vec::new();
        };
        set.vars_of(top)
            .iter()
            .filter_map(|v| {
                let line = v.stage?.line?;
                Some((line, p.stop.text.get(v.value).to_owned()))
            })
            .collect()
    }

    // -----------------------------------------------------------------------------------
    // A new snapshot

    fn changed(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let snap = s.snapshot();
        if snap.version == self.snap.version {
            return;
        }
        let old = std::mem::replace(&mut self.snap, snap);
        let snap = self.snap.clone();
        let mut marks = !Arc::ptr_eq(&old.breakpoints, &snap.breakpoints)
            || !Arc::ptr_eq(&old.paused, &snap.paused)
            || old.link != snap.link
            // The breakpoint editor's Condition and Log Message fields follow it (DBG-05).
            || old.evaluation != snap.evaluation;

        // Stops not seen before (a process that stopped again has a new stop).
        let mut fresh: Vec<&Paused> = snap
            .paused
            .iter()
            .filter(|p| {
                let key = (p.handle.pid, Arc::as_ptr(&p.stop) as usize);
                !self.seen.contains(&key) && !p.resuming
            })
            .collect();
        fresh.sort_by_key(|p| p.timing.t_hit_ns.unwrap_or(0));
        self.seen = snap
            .paused
            .iter()
            .map(|p| (p.handle.pid, Arc::as_ptr(&p.stop) as usize))
            .collect();
        self.unseen
            .retain(|pid| snap.paused.iter().any(|p| p.handle.pid == *pid));

        // The selected process resumed: the most recently paused one takes its place. A
        // process running a step stays selected: its next stop is followed (DBG-04).
        let mut refocus = None;
        if let Some(h) = self.sel
            && snap.paused(h).is_none()
            && snap.stepping(h).is_none()
        {
            self.sel = None;
            self.frame = 0;
            self.open_groups.clear();
            if let Some(next) = snap
                .paused
                .iter()
                .filter(|p| !p.resuming)
                .max_by_key(|p| p.timing.t_hit_ns.unwrap_or(0))
                .filter(|p| !fresh.iter().any(|f| f.handle == p.handle))
            {
                self.sel = Some(next.handle);
                refocus = Some(next.handle);
            }
            marks = true;
        }
        // A step into that continued in another process (a GenServer call, an Agent or
        // Task fun): that process is where the user's step went, so it takes the selection.
        let continued = self
            .sel
            .and_then(|h| snap.stepping(h))
            .and_then(|st| st.continued_in);
        for p in fresh {
            let into_other = continued == Some(p.handle.pid);
            let focus = into_other
                || match self.sel {
                    None => true,
                    // The selected process stopped again (a step, a later breakpoint):
                    // follow it.
                    Some(h) => h == p.handle,
                };
            if into_other {
                let (label, _) = process_label(p);
                let label = present::short_label(&label).to_owned();
                cx.emit(DebugEvent::Notice(
                    format!("Step Into continued in {label}: it handles the call").into(),
                ));
                self.continued_from = self.sel;
            } else if focus {
                self.continued_from = None;
            }
            if focus {
                self.sel = Some(p.handle);
                self.frame = 0;
                self.open_groups.clear();
            } else {
                self.unseen.push(p.handle.pid);
                self.notify_paused(p);
            }
            // A condition that failed stops the process with its error (never swallowed;
            // ADR 0574).
            if let Some(e) = p.stop.paused.condition_error {
                let at = gutter::stop_file(&snap, p)
                    .map(|f| present::short_path(f, self.root.as_deref()))
                    .zip(p.stop.paused.line)
                    .map(|(f, l)| format!(" at {f}:{l}"))
                    .unwrap_or_default();
                cx.emit(DebugEvent::Notice(
                    format!(
                        "Breakpoint condition failed{at}, so it paused: {}",
                        p.stop.text.get(e)
                    )
                    .into(),
                ));
            }
            cx.emit(DebugEvent::Stopped {
                handle: p.handle,
                focus,
                t_hit_ns: p.timing.t_hit_ns,
            });
        }
        if let Some(h) = refocus {
            cx.emit(DebugEvent::Stopped {
                handle: h,
                focus: true,
                t_hit_ns: None,
            });
        }
        let err = snap.last_error.as_ref().map(|e| Arc::as_ptr(e) as usize);
        if err != self.last_error {
            self.last_error = err;
            if let Some(e) = &snap.last_error {
                cx.emit(DebugEvent::Notice(format!("Debugger: {e}").into()));
            }
        }
        if matches!(snap.state, LinkState::Lost(_) | LinkState::Detached)
            && !matches!(old.state, LinkState::Lost(_) | LinkState::Detached)
        {
            self.unseen.clear();
        }
        if !Arc::ptr_eq(&old.beam, &snap.beam) {
            self.beam_notices();
        }
        self.console.sync(&snap, self.root.as_deref());
        self.values.sync(&snap);
        self.sync_tree(cx);
        self.beam_sync(cx);
        self.ensure_tick(cx);
        if marks {
            cx.emit(DebugEvent::Marks);
        }
        cx.notify();
    }

    fn notify_paused(&mut self, p: &Paused) {
        let (label, _) = process_label(p);
        let at = gutter::stop_file(&self.snap, p)
            .map(|f| present::short_path(f, None))
            .zip(p.stop.paused.line)
            .map(|(f, l)| format!(" at {f}:{l}"))
            .unwrap_or_default();
        self.push_notice(Notice {
            kind: NoticeKind::Paused,
            handle: Some(p.handle),
            text: format!("{label} paused{at}").into(),
            at: Instant::now(),
            open: None,
            crash: None,
        });
    }

    fn push_notice(&mut self, n: Notice) {
        self.notices.push(n);
        if self.notices.len() > NOTICES {
            self.notices.remove(0);
        }
    }

    /// The latest notification for the status bar, if recent.
    pub fn latest_notice(&self) -> Option<&Notice> {
        self.notices
            .last()
            .filter(|n| n.at.elapsed() < Duration::from_secs(6))
    }

    /// Rebuilds the variable tree when the selected frame or its data changed, keeping the
    /// expanded paths; asks for a frame's variables the stop did not carry.
    fn sync_tree(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.selected().cloned() else {
            if self.tree_key.is_some() {
                self.tree = VarTree::default();
                self.tree_key = None;
            }
            return;
        };
        let (set, text) = stack(&p);
        if self.frame >= set.frames.len() {
            self.frame = 0;
        }
        let key = TreeKey {
            handle: p.handle,
            stop: Arc::as_ptr(&p.stop) as usize,
            frames: p.frames.as_ref().map_or(0, |f| Arc::as_ptr(f) as usize),
            frame: self.frame,
        };
        if self.tree_key == Some(key) {
            return;
        }
        let same_process = self.tree_key.is_some_and(|k| k.handle == p.handle);
        let open = if same_process {
            self.tree.open_paths()
        } else {
            Vec::new()
        };
        let Some(f) = set.frames.get(self.frame).copied() else {
            self.tree = VarTree::default();
            self.tree_key = Some(key);
            return;
        };
        let vars = frame_vars(&p, f.no);
        match vars {
            Some((vs, set, text)) => {
                let mut pipeline = None;
                self.tree = VarTree::new(vs.iter().map(|v| {
                    // DBG-06: a pipeline's values follow the variables, by pipeline.
                    let stage = v.stage.map(|st| {
                        let first = pipeline != Some(st.head);
                        pipeline = Some(st.head);
                        value::StageAbout {
                            index: st.index,
                            count: st.count,
                            line: st.line,
                            head: st.head,
                            label: text.get(st.label).into(),
                            first,
                        }
                    });
                    let from_macro = v
                        .macro_module
                        .map(|m| present::module_name(text.get(m)).into());
                    let history: Vec<Box<str>> = set
                        .history_of(v)
                        .iter()
                        .map(|h| text.get(*h).into())
                        .collect();
                    let about = (from_macro.is_some() || !history.is_empty() || stage.is_some())
                        .then(|| {
                            Box::new(value::VarAbout {
                                from_macro,
                                history,
                                stage,
                            })
                        });
                    VarIn {
                        name: text.get(v.name),
                        value: text.get(v.value),
                        rebound: v.rebound,
                        about,
                    }
                }));
                self.tree.reopen(&open);
            }
            None => {
                self.tree = VarTree::default();
                let ask = (p.handle, key.stop, f.no);
                if self.asked != Some(ask)
                    && let Some(s) = &self.session
                {
                    self.asked = Some(ask);
                    let r = s.frames(p.handle, Some(f.no));
                    self.command(r, cx);
                }
            }
        }
        let _ = text;
        self.tree_key = Some(key);
    }

    /// Whether the selected frame's variables are on their way.
    pub fn loading_vars(&self) -> bool {
        let Some(p) = self.selected() else {
            return false;
        };
        let (set, _) = stack(p);
        set.frames
            .get(self.frame)
            .is_some_and(|f| frame_vars(p, f.no).is_none())
    }

    /// A one-second redraw while processes are paused (the "paused for" times).
    fn ensure_tick(&mut self, cx: &mut Context<Self>) {
        if self.snap.paused.is_empty() {
            self.tick = None;
            return;
        }
        if self.tick.is_some() {
            return;
        }
        self.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        !this.snap.paused.is_empty()
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            this.update(cx, |this, _| this.tick = None).ok();
        }));
    }
}

/// The editor's debugger items (Elixir files): Toggle Breakpoint and Run to Cursor, after
/// Refactor's (ADR 0552). Run to Cursor explains itself when no process is paused.
pub(crate) fn context_menu(
    menu: gpui_kit::component::native_menu::NativeMenu,
) -> gpui_kit::component::native_menu::NativeMenu {
    menu.menu(
        "Toggle Breakpoint",
        Box::new(crate::actions::ToggleBreakpoint),
    )
    .menu("Run to Cursor", Box::new(crate::actions::DebugRunToCursor))
    .separator()
}

/// The stack of a paused process: the latest FRAMES answer, else the stop's frames.
pub fn stack(p: &Paused) -> (&FrameSet, &Text) {
    match &p.frames {
        Some(f) if !f.frames.frames.is_empty() => (&f.frames, &f.text),
        _ => (&p.stop.frames, &p.stop.text),
    }
}

/// The variables of frame number `no`, from the stop (the top frame) or a FRAMES answer.
fn frame_vars(p: &Paused, no: u32) -> Option<(&[ide_debug::decode::Var], &FrameSet, &Text)> {
    let has = |set: &FrameSet| -> Option<Frame> {
        set.frames
            .iter()
            .find(|f| f.no == no && f.vars.is_some())
            .copied()
    };
    if let Some(f) = &p.frames
        && let Some(fr) = has(&f.frames)
    {
        return Some((f.frames.vars_of(&fr), &f.frames, &f.text));
    }
    let fr = has(&p.stop.frames)?;
    Some((p.stop.frames.vars_of(&fr), &p.stop.frames, &p.stop.text))
}

/// A paused process's label and detail (its pid).
pub fn process_label(p: &Paused) -> (String, String) {
    let w = &p.stop.paused;
    let t = &p.stop.text;
    present::process_label(
        w.registered_name.map(|r| t.get(r)),
        w.initial_call
            .map(|m| (t.get(m.module), t.get(m.function), m.arity)),
        p.handle.pid.id,
        p.handle.pid.serial,
    )
}

fn empty_snapshot() -> DebugSnapshot {
    DebugSnapshot {
        version: 0,
        link: 0,
        state: LinkState::Unbound,
        breakpoints: Arc::new(Vec::new()),
        paused: Arc::new(Vec::new()),
        pending: Arc::new(Vec::new()),
        files: Arc::new(Vec::new()),
        stepping: Arc::new(Vec::new()),
        modules: Arc::new(Vec::new()),
        nodes: Arc::new(Vec::new()),
        stats: Default::default(),
        last_error: None,
        features: ide_debug::features::Features::NONE,
        beam: Arc::new(Default::default()),
        left_instrumented: Arc::new(Vec::new()),
        watches: Arc::new(Vec::new()),
        logs: Arc::new(std::collections::VecDeque::new()),
        evaluation: ide_debug::model::EvalGate::Untrusted,
    }
}
