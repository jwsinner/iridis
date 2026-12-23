//! Evaluate and trace in the running app (ticket C-20; ADRs 0640–0648).
//!
//! [`LiveService`] owns what the editor and the Calls panel draw: the inline result of the
//! last Evaluate Selection, and up to [`MAX_TRACES`] call traces. Nothing here blocks the
//! UI thread:
//!
//! - **Evaluate Selection** sends one EVAL request ([`RuntimeClient::evaluate`]) to the
//!   chosen target and polls the reply on the background executor (a back-off timer, as
//!   the state inspector does). The answer is turned into a lazy [`TermView`] there; the UI
//!   thread swaps it in, toggles rows and fetches cut parts by path (EVAL_VALUE) on
//!   demand. The VM keeps the value until the next evaluation or a dismiss releases it.
//! - **Trace Calls** sends TRACE_START, then a reader thread per trace long-polls
//!   TRACE_READ (each read waits in the helper until calls arrive, ADR 0644): no timer and
//!   no wake-up while the traced function is idle. Pages are folded into a [`CallLog`] on
//!   the UI thread (a binary search per entry). The trace stops by itself after its call
//!   or time limit; the reader ends with it.
//!
//! The folder's trust is checked before anything is sent (G9; ADR 0641): an untrusted
//! folder gets an inline "trust this folder" result and sends nothing.

pub mod calls;
pub(crate) mod perf;

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_mix::TrustedProject;
use ide_runtime::helper::inspect::{FetchRequest, TermView};
use ide_runtime::helper::live::{
    CallLog, CallResult, EvalError, EvalErrorKind, EvalOutcome, EvalRequest, TracePage, TraceSpec,
    TraceState, ValueBounds,
};
use ide_runtime::helper::{PendingReply, RuntimeClient, RuntimeError, TermPart};

/// Traces kept (running and finished); the helper runs at most 4 at once.
pub const MAX_TRACES: usize = 8;
/// A trace's default call limit (Trace Calls).
pub const DEFAULT_CALLS: u32 = 100;
/// A trace's default time limit.
pub const DEFAULT_TIME: Duration = Duration::from_secs(30);
/// How long one TRACE_READ waits in the helper for calls.
const READ_WAIT: Duration = Duration::from_secs(5);
/// Entries one TRACE_READ answers at most.
const READ_LIMIT: u32 = 200;
/// An evaluation's time limit.
pub const EVAL_TIMEOUT: Duration = Duration::from_secs(10);

/// Where Evaluate Selection runs (ADR 0647).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetKind {
    /// The app started with Run (`mix phx.server`, `mix run --no-halt`).
    App,
    /// The app started with Run in IEx.
    Iex,
    /// The macro viewer's scratch VM: the project's code, none of its processes.
    Scratch,
}

impl TargetKind {
    /// Every kind, in the picker's order.
    pub const ALL: [TargetKind; 3] = [TargetKind::App, TargetKind::Iex, TargetKind::Scratch];

    /// The picker's and the result card's name.
    pub fn label(self) -> &'static str {
        match self {
            TargetKind::App => "Running App",
            TargetKind::Iex => "IEx Session",
            TargetKind::Scratch => "Scratch VM",
        }
    }

    /// One line on what it is.
    pub fn about(self) -> &'static str {
        match self {
            TargetKind::App => "the app you started with Run",
            TargetKind::Iex => "the app you started with Run in IEx",
            TargetKind::Scratch => "a private VM with the project's code and no running app",
        }
    }
}

/// One target as the workspace sees it now.
#[derive(Clone, Debug)]
pub struct Target {
    pub kind: TargetKind,
    /// Its helper client; `None` when it is not up.
    pub client: Option<RuntimeClient>,
    /// Which VM (the run's serial, or the scratch VM's generation): a confirmation is
    /// asked once per VM.
    pub vm: u64,
    /// The node name, or what it is waiting for.
    pub detail: SharedString,
    /// Why it cannot be used now.
    pub unavailable: Option<SharedString>,
    /// Why it may not be the user's dev VM (asked before its first evaluation).
    pub confirm: Option<SharedString>,
    /// Booting (the scratch VM): an evaluation waits for it.
    pub starting: bool,
}

/// What Evaluate Selection sends: the expression and where it was taken from.
#[derive(Clone, Debug)]
pub struct EvalInput {
    /// The expression.
    pub source: String,
    /// The file (for `__ENV__.file` and the module's aliases).
    pub path: PathBuf,
    /// Byte range of the expression in the buffer (the result is drawn at its end).
    pub range: Range<usize>,
    /// The module the expression is in (VM name), for its aliases and imports.
    pub module: Option<String>,
    /// 1-based line of the expression.
    pub line: u32,
    /// The buffer's text (the aliases are read from it, unsaved edits included).
    pub text: Option<String>,
}

/// The result card's state.
pub enum EvalState {
    /// Waiting for the scratch VM to start.
    WaitingForVm,
    /// Sent.
    Running,
    /// The value, as a lazy view.
    Value(Box<ValueCard>),
    /// The expression failed in the VM (syntax, compile, raise, timeout).
    Error(EvalError),
    /// Nothing was evaluated (no target, untrusted folder, the VM went away).
    Failed(SharedString),
}

/// A value result.
pub struct ValueCard {
    pub view: TermView<TermPart>,
    /// The helper's handle for EVAL_VALUE.
    pub handle: u64,
    /// The whole value was masked as a secret.
    pub masked: bool,
    /// Time in the VM (the expression's own run).
    pub run: Duration,
    /// Request to view.
    pub total: Duration,
}

/// The last evaluation.
pub struct EvalResult {
    pub serial: u64,
    pub input: EvalInput,
    pub target: TargetKind,
    pub target_detail: SharedString,
    pub state: EvalState,
    /// The row whose part is being fetched, and why the last fetch failed.
    pub fetching: Option<usize>,
    pub part_error: Option<(usize, SharedString)>,
    client: Option<RuntimeClient>,
    grant: Option<TrustedProject>,
    cancel: Option<Arc<AtomicBool>>,
}

/// A trace's state as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TraceUiState {
    /// TRACE_START sent.
    Starting,
    /// Recording.
    Running,
    /// Stopped (the log's last page says why).
    Stopped,
    /// Could not start, or the VM went away (why).
    Failed(SharedString),
}

/// What is traced, as read from the editor.
#[derive(Clone, Debug)]
pub struct TraceRequest {
    /// VM module name (`Elixir.ShopWeb.ProductController`).
    pub module: String,
    pub function: String,
    /// `None`: every arity (a function with default arguments).
    pub arity: Option<u8>,
    /// The file and the 1-based line of the function's head (the gutter mark).
    pub path: PathBuf,
    pub line: u32,
    pub max_calls: u32,
    pub max_time: Duration,
}

impl TraceRequest {
    /// `index/2`: the function without its module (the gutter popover sits in its file).
    pub fn short_label(&self) -> String {
        let mut s = String::with_capacity(self.function.len() + 4);
        s.push_str(&self.function);
        s.push('/');
        match self.arity {
            Some(a) => s.push_str(&a.to_string()),
            None => s.push('*'),
        }
        s
    }

    /// `ShopWeb.ProductController.index/2`.
    pub fn label(&self) -> SharedString {
        let m = self.module.strip_prefix("Elixir.").unwrap_or(&self.module);
        let mut s = String::with_capacity(m.len() + self.function.len() + 4);
        s.push_str(m);
        s.push('.');
        s.push_str(&self.function);
        s.push('/');
        match self.arity {
            Some(a) => s.push_str(&a.to_string()),
            None => s.push('*'),
        }
        s.into()
    }
}

/// One trace.
pub struct TraceUi {
    /// The service's own number for it.
    pub key: u64,
    pub req: TraceRequest,
    pub label: SharedString,
    pub target: TargetKind,
    pub state: TraceUiState,
    pub log: CallLog,
    pub started: Instant,
    /// TRACE_START's own setup time in the VM.
    pub setup: Option<Duration>,
    /// When the first entry arrived (for the driver).
    pub first_entry: Option<Instant>,
    client: Option<RuntimeClient>,
    _reader: Option<Task<()>>,
}

impl TraceUi {
    /// Running or about to.
    pub fn live(&self) -> bool {
        matches!(self.state, TraceUiState::Starting | TraceUiState::Running)
    }

    /// "23 of 50 calls · 12 s left", "50 calls · reached its call limit".
    pub fn status(&self) -> SharedString {
        let n = self.log.entries.len();
        let max = self.req.max_calls;
        match &self.state {
            TraceUiState::Starting => "Starting…".into(),
            TraceUiState::Running => {
                let left = self
                    .req
                    .max_time
                    .saturating_sub(self.started.elapsed())
                    .as_secs();
                format!("{n} of {max} calls · stops in {left} s").into()
            }
            TraceUiState::Stopped => {
                let why = self
                    .log
                    .last
                    .as_ref()
                    .and_then(|p| p.reason)
                    .map_or("stopped", |r| r.text());
                let calls = if n == 1 { "1 call" } else { "calls" };
                if n == 1 {
                    format!("{calls} · {why}").into()
                } else {
                    format!("{n} {calls} · {why}").into()
                }
            }
            TraceUiState::Failed(why) => why.clone(),
        }
    }

    /// Median and slowest duration of the returned calls.
    pub fn timing(&self) -> Option<(Duration, Duration)> {
        let d = self.log.durations();
        let last = *d.last()?;
        Some((d[d.len() / 2], last))
    }

    /// Calls that raised.
    pub fn raised(&self) -> usize {
        self.log
            .entries
            .iter()
            .filter(|e| matches!(e.result, CallResult::Raised { .. }))
            .count()
    }
}

/// What the service tells the workspace.
pub enum LiveEvent {
    /// A transient message for the status bar.
    Notice(SharedString),
    /// The traces changed (gutter marks, the Calls tab).
    TracesChanged,
    /// The result card changed (the editor redraws it).
    ResultChanged,
}

/// See the module docs.
#[derive(Default)]
pub struct LiveService {
    /// The target the user chose; `None` picks the running app, else IEx, else the
    /// scratch VM.
    pub choice: Option<TargetKind>,
    /// VMs whose first evaluation was confirmed: (kind, vm).
    confirmed: Vec<(TargetKind, u64)>,
    pub result: Option<EvalResult>,
    /// An evaluation waiting for the scratch VM.
    waiting: Option<EvalInput>,
    pub traces: Vec<TraceUi>,
    /// The trace the Calls panel shows (its key).
    pub shown: Option<u64>,
    serial: u64,
}

impl EventEmitter<LiveEvent> for LiveService {}

/// Polls `p` until it answers or `cancel` is set (then drops it: cancelled in the helper).
async fn polled<T>(
    mut p: PendingReply<T>,
    cancel: Arc<AtomicBool>,
    ex: BackgroundExecutor,
) -> Option<Result<T, RuntimeError>> {
    let mut wait = Duration::from_micros(200);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(r) = p.poll() {
            return Some(r);
        }
        ex.timer(wait).await;
        wait = (wait * 2).min(Duration::from_millis(8));
    }
}

/// Lets a fire-and-forget request (a release, a stop) finish: dropping it would cancel it.
fn finish<T: Send + 'static>(p: PendingReply<T>, cx: &App) {
    let ex = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            let _ = polled(p, Arc::new(AtomicBool::new(false)), ex).await;
        })
        .detach();
}

/// The text of an error that kept an evaluation from running.
pub fn runtime_error_text(e: &RuntimeError) -> SharedString {
    match e {
        RuntimeError::Untrusted => {
            "This folder is not trusted: trust it to run code in the app".into()
        }
        RuntimeError::TargetDown(_) => "The VM is not connected any more".into(),
        RuntimeError::HostTimeout => "No answer in time: the VM is busy".into(),
        e => e.to_string().into(),
    }
}

/// `0.42 ms`, `12 ms`, `1.3 s`.
pub fn duration_text(d: Duration) -> String {
    let us = d.as_micros();
    if us < 1_000 {
        format!("{:.2} ms", us as f64 / 1000.)
    } else if us < 10_000 {
        format!("{:.1} ms", us as f64 / 1000.)
    } else if us < 1_000_000 {
        format!("{} ms", us / 1000)
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

impl LiveService {
    pub fn new(_: &mut Context<Self>) -> Self {
        LiveService::default()
    }

    /// The target an evaluation goes to: the user's choice, else the first that is up
    /// (the running app, then IEx), else the scratch VM (started on demand).
    pub fn pick<'a>(&self, targets: &'a [Target]) -> Option<&'a Target> {
        match self.choice {
            Some(k) => targets.iter().find(|t| t.kind == k),
            None => targets
                .iter()
                .find(|t| t.kind != TargetKind::Scratch && t.client.is_some())
                .or_else(|| targets.iter().find(|t| t.kind == TargetKind::Scratch)),
        }
    }

    /// Whether evaluating on `t` must be confirmed first.
    pub fn needs_confirm(&self, t: &Target) -> bool {
        t.confirm.is_some() && !self.confirmed.contains(&(t.kind, t.vm))
    }

    /// The user confirmed evaluating on `t`.
    pub fn confirm(&mut self, t: &Target) {
        if !self.confirmed.contains(&(t.kind, t.vm)) {
            self.confirmed.push((t.kind, t.vm));
        }
    }

    fn release_result(&mut self, cx: &App) {
        let Some(r) = self.result.take() else { return };
        if let Some(c) = &r.cancel {
            c.store(true, Ordering::Relaxed);
        }
        if let (EvalState::Value(v), Some(client)) = (&r.state, &r.client)
            && let Ok(p) = client.eval_release(Some(&[v.handle]))
        {
            finish(p, cx);
        }
    }

    /// Closes the result card (Escape, an edit, a click elsewhere); the VM drops the value.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.result.is_none() && self.waiting.is_none() {
            return;
        }
        self.waiting = None;
        self.release_result(cx);
        cx.emit(LiveEvent::ResultChanged);
        cx.notify();
    }

    /// A result card that says why nothing ran.
    pub fn fail(
        &mut self,
        input: EvalInput,
        kind: TargetKind,
        why: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.release_result(cx);
        self.waiting = None;
        self.serial += 1;
        self.result = Some(EvalResult {
            serial: self.serial,
            input,
            target: kind,
            target_detail: SharedString::default(),
            state: EvalState::Failed(why),
            fetching: None,
            part_error: None,
            client: None,
            grant: None,
            cancel: None,
        });
        cx.emit(LiveEvent::ResultChanged);
        cx.notify();
    }

    /// The scratch VM is starting: the card waits for it; [`Self::targets_changed`] sends.
    pub fn wait_for_scratch(&mut self, input: EvalInput, cx: &mut Context<Self>) {
        self.release_result(cx);
        self.serial += 1;
        self.result = Some(EvalResult {
            serial: self.serial,
            input: input.clone(),
            target: TargetKind::Scratch,
            target_detail: "starting…".into(),
            state: EvalState::WaitingForVm,
            fetching: None,
            part_error: None,
            client: None,
            grant: None,
            cancel: None,
        });
        self.waiting = Some(input);
        cx.emit(LiveEvent::ResultChanged);
        cx.notify();
    }

    /// The targets changed: an evaluation waiting for the scratch VM goes now (or fails).
    pub fn targets_changed(
        &mut self,
        targets: &[Target],
        grant: Option<TrustedProject>,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = targets.iter().find(|t| t.kind == TargetKind::Scratch) else {
            return;
        };
        if t.client.is_some() {
            if let Some(input) = self.waiting.take() {
                self.evaluate(input, t, grant, cx);
            }
        } else if let Some(why) = t.unavailable.clone().filter(|_| !t.starting)
            && let Some(input) = self.waiting.take()
        {
            self.fail(input, TargetKind::Scratch, why, cx);
        }
    }

    /// Sends `input` to `target` (trusted, confirmed and up: the workspace checked).
    pub fn evaluate(
        &mut self,
        input: EvalInput,
        target: &Target,
        grant: Option<TrustedProject>,
        cx: &mut Context<Self>,
    ) {
        self.release_result(cx);
        self.waiting = None;
        self.serial += 1;
        let serial = self.serial;
        let started = Instant::now();
        let mut result = EvalResult {
            serial,
            input,
            target: target.kind,
            target_detail: target.detail.clone(),
            state: EvalState::Running,
            fetching: None,
            part_error: None,
            client: target.client.clone(),
            grant: grant.clone(),
            cancel: None,
        };
        let sent = match (&target.client, &grant) {
            (None, _) => Err(target
                .unavailable
                .clone()
                .unwrap_or_else(|| "The target is not running".into())),
            // Nothing is sent from an untrusted folder (G9).
            (_, None) => Err(runtime_error_text(&RuntimeError::Untrusted)),
            (Some(client), Some(grant)) => {
                let i = &result.input;
                let mut req = EvalRequest::new(&i.source);
                req.file = Some(i.path.as_path());
                req.module = i.module.as_deref();
                req.line = i.line;
                req.text = i.text.as_deref();
                req.timeout = EVAL_TIMEOUT;
                req.bounds = ValueBounds::default();
                client
                    .evaluate(grant, &req)
                    .map_err(|e| runtime_error_text(&e))
            }
        };
        let p = match sent {
            Ok(p) => p,
            Err(why) => {
                result.state = EvalState::Failed(why);
                self.result = Some(result);
                cx.emit(LiveEvent::ResultChanged);
                cx.notify();
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        result.cancel = Some(cancel.clone());
        self.result = Some(result);
        cx.emit(LiveEvent::ResultChanged);
        cx.notify();
        let ex = cx.background_executor().clone();
        let task = cx.background_spawn(async move {
            polled(p, cancel, ex).await.map(|r| {
                r.map(|o| match o {
                    EvalOutcome::Value(v) => {
                        let v = *v;
                        Ok(ValueCard {
                            view: TermView::new(v.part),
                            handle: v.handle,
                            masked: v.masked,
                            run: v.run,
                            total: Duration::ZERO,
                        })
                    }
                    EvalOutcome::Error(e) => Err(e),
                })
            })
        });
        cx.spawn(async move |this, cx| {
            let Some(r) = task.await else { return };
            this.update(cx, |this, cx| {
                let Some(res) = this.result.as_mut().filter(|r| r.serial == serial) else {
                    // Superseded: the VM keeps nothing for us.
                    if let Ok(Ok(v)) = &r
                        && let Some(c) = this.result.as_ref().and_then(|x| x.client.clone())
                        && let Ok(p) = c.eval_release(Some(&[v.handle]))
                    {
                        finish(p, cx);
                    }
                    return;
                };
                res.cancel = None;
                res.state = match r {
                    Ok(Ok(mut v)) => {
                        v.total = started.elapsed();
                        EvalState::Value(Box::new(v))
                    }
                    Ok(Err(e)) => EvalState::Error(e),
                    Err(e) => EvalState::Failed(runtime_error_text(&e)),
                };
                cx.emit(LiveEvent::ResultChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Expands or collapses row `i` of the value.
    pub fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(EvalResult {
            state: EvalState::Value(v),
            part_error,
            ..
        }) = self.result.as_mut()
        {
            v.view.toggle(i);
            *part_error = None;
            cx.emit(LiveEvent::ResultChanged);
            cx.notify();
        }
    }

    /// Loads the cut subterm or the next page of row `i` (EVAL_VALUE).
    pub fn fetch(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(res) = self.result.as_mut() else {
            return;
        };
        if res.fetching.is_some() {
            return;
        }
        let (EvalState::Value(v), Some(client), Some(grant)) =
            (&res.state, &res.client, &res.grant)
        else {
            return;
        };
        let Some(req) = v.view.fetch_request(i) else {
            return;
        };
        let p = match client.eval_value(
            grant,
            v.handle,
            &req.path,
            req.offset,
            &ValueBounds::default(),
        ) {
            Ok(p) => p,
            Err(e) => {
                res.part_error = Some((i, runtime_error_text(&e)));
                cx.notify();
                return;
            }
        };
        res.fetching = Some(i);
        res.part_error = None;
        let serial = res.serial;
        let cancel = Arc::new(AtomicBool::new(false));
        let ex = cx.background_executor().clone();
        let task = cx.background_spawn(async move { polled(p, cancel, ex).await });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Some(r) = task.await else { return };
            this.update(cx, |this, cx| {
                let Some(res) = this.result.as_mut().filter(|r| r.serial == serial) else {
                    return;
                };
                res.fetching = None;
                match (r, &mut res.state) {
                    (Ok(part), EvalState::Value(v)) => attach(&mut v.view, &req, part),
                    (Err(RuntimeError::NotFound(_)), _) => {
                        res.part_error = Some((
                            i,
                            "The VM no longer keeps this value: evaluate again".into(),
                        ))
                    }
                    (Err(e), _) => res.part_error = Some((i, runtime_error_text(&e))),
                    _ => {}
                }
                cx.emit(LiveEvent::ResultChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------------------------------
    // Traces

    /// The trace the Calls panel shows.
    pub fn shown_trace(&self) -> Option<&TraceUi> {
        let key = self.shown?;
        self.traces.iter().find(|t| t.key == key)
    }

    /// Running traces.
    pub fn running(&self) -> usize {
        self.traces.iter().filter(|t| t.live()).count()
    }

    /// Starts tracing `req` on `target` (trusted and up: the workspace checked).
    pub fn trace(
        &mut self,
        req: TraceRequest,
        target: &Target,
        grant: Option<TrustedProject>,
        cx: &mut Context<Self>,
    ) {
        // The same function on the same target: its trace restarts.
        if let Some(i) = self.traces.iter().position(|t| {
            t.live()
                && t.req.module == req.module
                && t.req.function == req.function
                && t.req.arity == req.arity
        }) {
            self.stop_at(i, cx);
        }
        if self.running() >= 4 {
            cx.emit(LiveEvent::Notice(
                "Four traces are running: stop one first".into(),
            ));
            return;
        }
        // Make room: the oldest finished trace goes.
        while self.traces.len() >= MAX_TRACES {
            match self.traces.iter().position(|t| !t.live()) {
                Some(i) => {
                    self.traces.remove(i);
                }
                None => break,
            }
        }
        self.serial += 1;
        let key = self.serial;
        let label = req.label();
        let mut t = TraceUi {
            key,
            label,
            target: target.kind,
            state: TraceUiState::Starting,
            log: CallLog::new(0),
            started: Instant::now(),
            setup: None,
            first_entry: None,
            client: target.client.clone(),
            req,
            _reader: None,
        };
        let sent = match (&target.client, &grant) {
            (None, _) => Err(target
                .unavailable
                .clone()
                .unwrap_or_else(|| "The target is not running".into())),
            (_, None) => Err(runtime_error_text(&RuntimeError::Untrusted)),
            (Some(client), Some(grant)) => {
                let mut spec = TraceSpec::new(&t.req.module, Some(&t.req.function));
                spec.arity = t.req.arity;
                spec.max_calls = t.req.max_calls;
                spec.max_time = t.req.max_time;
                client
                    .trace_start(grant, &spec)
                    .map_err(|e| runtime_error_text(&e))
            }
        };
        self.shown = Some(key);
        let p = match sent {
            Ok(p) => p,
            Err(why) => {
                t.state = TraceUiState::Failed(why);
                self.traces.push(t);
                cx.emit(LiveEvent::TracesChanged);
                cx.notify();
                return;
            }
        };
        self.traces.push(t);
        cx.emit(LiveEvent::TracesChanged);
        cx.notify();
        let ex = cx.background_executor().clone();
        let task = cx
            .background_spawn(async move { polled(p, Arc::new(AtomicBool::new(false)), ex).await });
        cx.spawn(async move |this, cx| {
            let Some(r) = task.await else { return };
            this.update(cx, |this, cx| this.trace_started(key, r, cx))
                .ok();
        })
        .detach();
    }

    fn trace_started(
        &mut self,
        key: u64,
        r: Result<ide_runtime::helper::live::TraceStarted, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.traces.iter_mut().find(|t| t.key == key) else {
            // Dropped meanwhile: stop it in the VM.
            return;
        };
        match r {
            Ok(s) => {
                t.state = TraceUiState::Running;
                t.log = CallLog::new(s.id);
                t.setup = Some(s.setup);
                t.started = Instant::now();
                t.req.max_calls = s.max_calls;
                t.req.max_time = s.max_time;
                if s.functions.is_empty() {
                    t.state = TraceUiState::Failed("No such function in the VM's code".into());
                } else if let Some(client) = t.client.clone() {
                    t._reader = Some(spawn_reader(key, s.id, client, cx));
                }
            }
            Err(e) => {
                t.state = TraceUiState::Failed(match e {
                    RuntimeError::NotFound(m) => m.into(),
                    e => runtime_error_text(&e),
                })
            }
        }
        cx.emit(LiveEvent::TracesChanged);
        cx.notify();
    }

    /// A page from trace `key`'s reader (or the reader's error).
    fn trace_page(&mut self, key: u64, r: Result<TracePage, RuntimeError>, cx: &mut Context<Self>) {
        let Some(t) = self.traces.iter_mut().find(|t| t.key == key) else {
            return;
        };
        match r {
            Ok(page) => {
                let was = t.log.entries.len();
                let stopped = page.state == TraceState::Stopped;
                t.log.apply(page);
                if was == 0 && !t.log.entries.is_empty() {
                    t.first_entry = Some(Instant::now());
                }
                if stopped && t.log.finished() {
                    t.state = TraceUiState::Stopped;
                    t._reader = None;
                }
            }
            Err(e) => {
                if t.live() {
                    t.state = TraceUiState::Failed(match e {
                        RuntimeError::TargetDown(_) => "Ended: the VM stopped".into(),
                        e => runtime_error_text(&e),
                    });
                }
                t._reader = None;
            }
        }
        cx.emit(LiveEvent::TracesChanged);
        cx.notify();
    }

    fn stop_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let t = &mut self.traces[i];
        if !t.live() {
            return;
        }
        if let Some(client) = &t.client
            && t.log.id != 0
            && let Ok(p) = client.trace_stop(t.log.id)
        {
            // The reader reads the stopped trace's last page, then ends.
            finish(p, cx);
        } else {
            t.state = TraceUiState::Stopped;
            t._reader = None;
        }
    }

    /// Stops trace `key` (Stop in the Calls panel or the gutter popover).
    pub fn stop(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.traces.iter().position(|t| t.key == key) {
            self.stop_at(i, cx);
            cx.notify();
        }
    }

    /// Stops every running trace (Stop Tracing).
    pub fn stop_all(&mut self, cx: &mut Context<Self>) -> usize {
        let n = self.running();
        for i in 0..self.traces.len() {
            self.stop_at(i, cx);
        }
        cx.notify();
        n
    }

    /// Removes the finished traces (Clear in the Calls panel).
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.traces.retain(TraceUi::live);
        if self.shown_trace().is_none() {
            self.shown = self.traces.last().map(|t| t.key);
        }
        cx.emit(LiveEvent::TracesChanged);
        cx.notify();
    }

    /// The folder's trust was revoked or the target went away: the result card says so
    /// and running traces end (the helper stops them with their connection, ADR 0641).
    pub fn reset(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.waiting = None;
        if let Some(r) = self.result.as_mut()
            && matches!(r.state, EvalState::Running | EvalState::WaitingForVm)
        {
            r.state = EvalState::Failed(why.clone());
        }
        for i in 0..self.traces.len() {
            self.stop_at(i, cx);
        }
        cx.notify();
    }
}

fn attach(view: &mut TermView<TermPart>, req: &FetchRequest, part: TermPart) {
    view.attach(req, part);
}

/// The reader of trace `id`: a thread that long-polls TRACE_READ (blocking in the
/// helper's answer, not a timer) and hands each page to the UI thread, until the trace
/// stopped and its last change was read, the VM went away, or the trace was dropped.
fn spawn_reader(
    key: u64,
    id: u64,
    client: RuntimeClient,
    cx: &mut Context<LiveService>,
) -> Task<()> {
    let (tx, rx) = async_channel::bounded::<Result<TracePage, RuntimeError>>(4);
    let spawned = std::thread::Builder::new()
        .name("iridis-trace-read".into())
        .spawn(move || {
            let mut after = 0;
            loop {
                let r = client
                    .trace_read(id, after, READ_LIMIT, READ_WAIT)
                    .and_then(PendingReply::wait);
                let done = match &r {
                    Ok(p) => {
                        after = after.max(p.rev);
                        p.state == TraceState::Stopped && !p.more
                    }
                    Err(_) => true,
                };
                if tx.send_blocking(r).is_err() || done {
                    break;
                }
            }
        });
    if spawned.is_err() {
        log::warn!("live: could not start the trace reader");
    }
    cx.spawn(async move |this, cx| {
        while let Ok(r) = rx.recv().await {
            if this
                .update(cx, |this, cx| this.trace_page(key, r, cx))
                .is_err()
            {
                break;
            }
        }
    })
}

/// The kind's words in an error title.
pub fn error_title(e: &EvalError) -> &'static str {
    e.kind.title()
}

/// Whether an error is in the expression's text (drawn under it).
pub fn error_in_source(e: &EvalError) -> bool {
    matches!(e.kind, EvalErrorKind::Syntax | EvalErrorKind::Compile)
}

/// The editor context menu's evaluate-and-trace items (after the debugger's).
pub(crate) fn context_menu(
    menu: gpui_kit::component::native_menu::NativeMenu,
) -> gpui_kit::component::native_menu::NativeMenu {
    menu.menu(
        "Evaluate Selection",
        Box::new(crate::actions::EvaluateSelection),
    )
    .menu("Trace Calls", Box::new(crate::actions::TraceCalls))
    .separator()
}
