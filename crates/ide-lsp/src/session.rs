//! The public, non-blocking session API. See the crate docs and README for usage.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::Duration;

use ide_mix::Toolchain;
use ide_proc::{Priority, Supervisor};

use crate::actor::{self, Command, Msg, Reply, ReqKind, RequestCmd};
use crate::launch::{ExpertLauncher, Launch};
use crate::pos::TextPos;
use crate::provision::ProvisionOptions;
use crate::types::{
    CompletionList, CompletionTrigger, Event, Hover, Location, LspError, TextChange,
};
use crate::uri;

/// Called (from the session thread) after every event or request result is delivered, so a
/// UI can wake its event loop and drain [`Session`]'s channels. Must be cheap and must not
/// block; calls are not coalesced (progress can produce dozens per second).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Sets a [`Session`]'s server priority from any thread ([`Session::priority_handle`]).
/// Never blocks: it posts to the session thread. Does nothing once the session ended.
#[derive(Clone)]
pub struct PriorityHandle {
    inbox: Sender<Msg>,
}

impl PriorityHandle {
    /// Lowers the server's process tree to `priority`, or restores it with
    /// [`Priority::Normal`].
    pub fn set(&self, priority: Priority) {
        let _ = self.inbox.send(Msg::Cmd(Command::Priority(priority)));
    }
}

impl fmt::Debug for PriorityHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PriorityHandle").finish_non_exhaustive()
    }
}

/// The job queue drives Expert's priority through this (ADR 0171).
impl ide_mix::jobs::Background for PriorityHandle {
    fn set_priority(&self, priority: Priority) {
        self.set(priority);
    }
}

/// When to restart a crashed server.
///
/// Delay before restart `n` (0-based) is `min(initial_backoff × 2ⁿ, max_backoff)`. The count
/// resets when a server stayed up for `healthy_after`. After `max_restarts` consecutive
/// crashes the session reports [`crate::Status::Failed`] and waits for
/// [`Session::restart`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestartPolicy {
    /// Consecutive restarts before giving up.
    pub max_restarts: u32,
    /// First delay.
    pub initial_backoff: Duration,
    /// Largest delay.
    pub max_backoff: Duration,
    /// Uptime after which a crash counts as the first again.
    pub healthy_after: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            max_restarts: 5,
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(15),
            healthy_after: Duration::from_secs(60),
        }
    }
}

impl RestartPolicy {
    /// The delay before restart number `n` (0-based).
    pub fn delay(&self, n: u32) -> Duration {
        let f = 1u32.checked_shl(n.min(20)).unwrap_or(u32::MAX);
        self.initial_backoff
            .checked_mul(f)
            .unwrap_or(self.max_backoff)
            .min(self.max_backoff)
    }
}

/// How to start a session for one project.
pub struct SessionConfig {
    /// Project root (the Mix project; one server per workspace, spec §8.3).
    pub root: PathBuf,
    /// The project's resolved toolchain (`ide_mix::resolve` with [`ide_mix::Trust::Trusted`] for
    /// this root; [`Session::start`] refuses any other). Its
    /// environment (`PATH` first entries, version-manager variables) is Expert's, so Expert
    /// builds its engine with exactly this Elixir and OTP.
    pub toolchain: Toolchain,
    /// Where Expert comes from, and whether it may be downloaded.
    pub expert: ProvisionOptions,
    /// Expert settings sent with `workspace/didChangeConfiguration` after `initialized`
    /// (e.g. `{"compileOnType": true}`; see Expert's `pages/configuration.md`). `None`
    /// sends nothing. Do not set `elixirExecutablePath`/`erlangExecutablePath` here: the
    /// toolchain's `PATH` already selects them, and changing them makes Expert restart its
    /// engine.
    pub settings: Option<serde_json::Value>,
    /// Crash restart policy.
    pub restart: RestartPolicy,
    /// Bound on each request (then [`LspError::Timeout`] and `$/cancelRequest`).
    pub request_timeout: Duration,
    /// Bound on `initialize` (counts as a crash for the restart policy).
    pub initialize_timeout: Duration,
    /// See [`Waker`].
    pub waker: Option<Waker>,
    /// When a server that is still running counts as stuck ([`crate::Event::Stuck`]).
    pub watchdog: crate::WatchdogPolicy,
    /// Take Expert's engine lock around each start, so two sessions on one cache folder
    /// build and start their engines in turn (ADR 1232). On by default; the gated race
    /// test turns it off to show the race.
    pub engine_lock: bool,
}

impl SessionConfig {
    /// Defaults: no settings, [`RestartPolicy::default`], 30 s request timeout, 120 s
    /// initialize timeout (the first run extracts Expert's runtime), no waker.
    pub fn new(root: impl Into<PathBuf>, toolchain: Toolchain, expert: ProvisionOptions) -> Self {
        Self {
            root: root.into(),
            toolchain,
            expert,
            settings: None,
            restart: RestartPolicy::default(),
            request_timeout: Duration::from_secs(30),
            initialize_timeout: Duration::from_secs(120),
            waker: None,
            watchdog: crate::WatchdogPolicy::default(),
            engine_lock: true,
        }
    }
}

/// Why [`Session::start`] refused (nothing was started).
#[derive(Debug)]
pub enum StartError {
    /// The project is not trusted: Expert runs project code (spec §9.2).
    Untrusted,
    /// The toolchain is missing, broken or outside the supported window.
    Toolchain(String),
    /// The root is not a directory.
    NoRoot(PathBuf),
    /// The session thread could not be started.
    Thread(std::io::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str(
                "Expert runs project code (mix.exs, macros); trust the project to start it.",
            ),
            Self::Toolchain(r) => write!(f, "Language intelligence is unavailable: {r}"),
            Self::NoRoot(p) => write!(f, "{} is not a directory", p.display()),
            Self::Thread(e) => write!(f, "could not start the language server thread: {e}"),
        }
    }
}

impl std::error::Error for StartError {}

/// State shared between the handle and the session thread.
#[derive(Default)]
pub(crate) struct Shared {
    /// PID of the running server root, 0 if none.
    pub pid: AtomicU32,
    /// Stop requested (also cancels a download in progress).
    pub stop: AtomicBool,
    pub next_ticket: AtomicU64,
}

/// A language server session for one project: owns one Expert process (restarting it on
/// crashes), the text of open documents as the server has it, and in-flight requests.
///
/// **Every method returns immediately** (it sends a message to the session thread); none
/// blocks the caller except [`Session::stop_and_wait`]. Results come back as [`Pending`]
/// tickets, everything else as [`Event`]s on the receiver from [`Session::start`].
///
/// Document versions are the caller's (the editor's or `ide-doc`'s): each change must carry
/// a version greater than the last. A request carries the version it was made at; if the
/// document has changed by the time the answer arrives, the answer is discarded as
/// [`LspError::Stale`] (spec §8.3).
///
/// Dropping the session stops it (shutdown, exit, then the process tree is killed if needed)
/// in the background.
pub struct Session {
    inbox: Sender<Msg>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    root: PathBuf,
}

impl Session {
    /// Starts a session for a trusted project: provisions Expert if needed (download only
    /// with consent), spawns it and initializes it, all on the session's own thread.
    /// Progress arrives as [`Event::Status`] on the returned receiver.
    pub fn start(
        sup: &Supervisor,
        config: SessionConfig,
    ) -> Result<(Session, Receiver<Event>), StartError> {
        let tc = &config.toolchain;
        let Some(trust) = tc.trusted_for(&config.root).cloned() else {
            return Err(StartError::Untrusted);
        };
        if !tc.is_usable() || !tc.window.is_inside() {
            let reason = match &tc.window {
                ide_mix::WindowStatus::Outside { reason } => reason.clone(),
                _ => tc.summary(),
            };
            return Err(StartError::Toolchain(reason));
        }
        if !config.root.is_dir() {
            return Err(StartError::NoRoot(config.root));
        }
        let launcher = ExpertLauncher {
            sup: sup.clone(),
            trust,
            provision: config.expert.clone(),
            binary: None,
            root: config.root.clone(),
            env: tc.env.clone(),
        };
        Self::start_with(
            Box::new(launcher),
            config.root.clone(),
            actor::Options::from(&config),
        )
    }

    pub(crate) fn start_with(
        launcher: Box<dyn Launch>,
        root: PathBuf,
        opts: actor::Options,
    ) -> Result<(Session, Receiver<Event>), StartError> {
        let (inbox, rx) = mpsc::channel();
        let (events_tx, events) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let thread = actor::spawn(
            launcher,
            uri::normalize(&root),
            opts,
            inbox.clone(),
            rx,
            events_tx,
            shared.clone(),
        )
        .map_err(StartError::Thread)?;
        Ok((
            Session {
                inbox,
                shared,
                thread: Some(thread),
                root,
            },
            events,
        ))
    }

    /// The project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// PID of the running server process, if one is running (diagnostics, tests).
    pub fn server_pid(&self) -> Option<u32> {
        match self.shared.pid.load(Ordering::Relaxed) {
            0 => None,
            p => Some(p),
        }
    }

    fn send(&self, c: Command) {
        let _ = self.inbox.send(Msg::Cmd(c));
    }

    /// Opens a document at `version` with `text` (the editor's current text, saved or
    /// not). Opening an open document replaces it.
    pub fn open(&self, path: impl Into<PathBuf>, version: i32, text: impl Into<String>) {
        self.send(Command::Open {
            path: uri::normalize(&path.into()),
            version,
            text: text.into(),
        });
    }

    /// Applies `changes` (in order) to an open document, which is then at `version`
    /// (must be greater than its current version; otherwise the change is ignored and a
    /// [`Event::Log`] warning is sent). Requests made at older versions become stale.
    pub fn change(&self, path: impl Into<PathBuf>, version: i32, changes: Vec<TextChange>) {
        self.send(Command::Change {
            path: uri::normalize(&path.into()),
            version,
            changes,
        });
    }

    /// Replaces the whole text of an open document.
    pub fn replace(&self, path: impl Into<PathBuf>, version: i32, text: impl Into<String>) {
        self.change(path, version, vec![TextChange::full(text)]);
    }

    /// The document was saved to disk (Expert compiles the project on save).
    pub fn save(&self, path: impl Into<PathBuf>) {
        self.send(Command::Save {
            path: uri::normalize(&path.into()),
        });
    }

    /// Closes a document. Pending requests for it become stale.
    pub fn close(&self, path: impl Into<PathBuf>) {
        self.send(Command::Close {
            path: uri::normalize(&path.into()),
        });
    }

    fn request<T>(
        &self,
        kind: ReqKind,
        reply: impl FnOnce(Sender<Result<T, LspError>>) -> Reply,
    ) -> Pending<T> {
        let ticket = self.shared.next_ticket.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::channel();
        self.send(Command::Request(Box::new(RequestCmd {
            ticket,
            kind,
            reply: reply(tx),
        })));
        Pending {
            ticket,
            rx,
            inbox: self.inbox.clone(),
            done: false,
        }
    }

    /// Go to definition at `pos` in an open document at `version`. A newer definition
    /// request for the same document supersedes this one ([`LspError::Cancelled`]).
    pub fn definition(
        &self,
        path: impl Into<PathBuf>,
        version: i32,
        pos: TextPos,
    ) -> Pending<Vec<Location>> {
        let path = uri::normalize(&path.into());
        self.request(
            ReqKind::Definition { path, version, pos },
            Reply::Definition,
        )
    }

    /// Hover documentation at `pos`. Superseded by a newer hover for the same document.
    pub fn hover(
        &self,
        path: impl Into<PathBuf>,
        version: i32,
        pos: TextPos,
    ) -> Pending<Option<Hover>> {
        let path = uri::normalize(&path.into());
        self.request(ReqKind::Hover { path, version, pos }, Reply::Hover)
    }

    /// Completion at `pos`. Superseded by a newer completion for the same document.
    pub fn completion(
        &self,
        path: impl Into<PathBuf>,
        version: i32,
        pos: TextPos,
        trigger: CompletionTrigger,
    ) -> Pending<CompletionList> {
        let path = uri::normalize(&path.into());
        self.request(
            ReqKind::Completion {
                path,
                version,
                pos,
                trigger,
            },
            Reply::Completion,
        )
    }

    /// Find references to the symbol at `pos` (with its declaration if
    /// `include_declaration`). Superseded by a newer references request for the same
    /// document. Locations in files that are not open are translated from the file on disk.
    pub fn references(
        &self,
        path: impl Into<PathBuf>,
        version: i32,
        pos: TextPos,
        include_declaration: bool,
    ) -> Pending<Vec<Location>> {
        let path = uri::normalize(&path.into());
        self.request(
            ReqKind::References {
                path,
                version,
                pos,
                include_declaration,
            },
            Reply::References,
        )
    }

    /// Formats an open document at `version` (`textDocument/formatting`): the document's
    /// whole text after the server's edits, or `None` when the server answered `null`
    /// (Expert does when its engine is not up or the formatter raised, e.g. on a syntax
    /// error). An edit to the document before the answer fails it as [`LspError::Stale`];
    /// a newer format request for the document supersedes it. Apply the result through
    /// `ide_doc::Reformat` (one minimal edit), never as a whole-buffer replace.
    pub fn format(
        &self,
        path: impl Into<PathBuf>,
        version: i32,
        options: crate::types::FormatOptions,
    ) -> Pending<Option<String>> {
        let path = uri::normalize(&path.into());
        self.request(
            ReqKind::Formatting {
                path,
                version,
                options,
            },
            Reply::Formatting,
        )
    }

    /// Code actions for `range` in an open document at `version` (`textDocument/codeAction`;
    /// O-02, ADR 0860), with the server's own diagnostics that overlap the range as the
    /// context (Expert's quick fixes key on them). Superseded by a newer code-action
    /// request for the same document; an edit before the answer fails it as
    /// [`LspError::Stale`]. Actions that only carry a command are returned without edits
    /// (this client runs no server command).
    pub fn code_actions(
        &self,
        path: impl Into<PathBuf>,
        version: i32,
        range: crate::pos::TextRange,
    ) -> Pending<Vec<crate::types::CodeAction>> {
        let path = uri::normalize(&path.into());
        self.request(
            ReqKind::CodeActions {
                path,
                version,
                range,
            },
            Reply::CodeActions,
        )
    }

    /// Files changed on disk outside the open documents (created, changed, deleted), as
    /// `workspace/didChangeWatchedFiles`. Dropped while no server is ready (a new server
    /// reads the disk anyway).
    pub fn files_changed(&self, changes: &[(PathBuf, crate::types::FileChange)]) {
        if changes.is_empty() {
            return;
        }
        let changes: Vec<_> = changes
            .iter()
            .map(|(p, k)| {
                serde_json::json!({
                    "uri": uri::path_to_uri(&uri::normalize(p)),
                    "type": *k as u8,
                })
            })
            .collect();
        self.send(Command::Notify {
            method: "workspace/didChangeWatchedFiles".into(),
            params: serde_json::json!({ "changes": changes }),
        });
    }

    /// Any other request, with raw LSP params (positions in the negotiated encoding; see
    /// [`crate::Capabilities::position_encoding`]; URIs from [`uri::path_to_uri`]). Not
    /// tied to a document version, never superseded. An escape hatch until a typed method
    /// exists (references, symbols, formatting, ...).
    pub fn request_raw(
        &self,
        method: impl Into<String>,
        params: serde_json::Value,
    ) -> Pending<serde_json::Value> {
        self.request(
            ReqKind::Raw {
                method: method.into(),
                params,
            },
            Reply::Raw,
        )
    }

    /// Lowers (or restores, with [`Priority::Normal`]) the server's scheduling priority, e.g.
    /// while a user-triggered compile or test run is going (T5).
    pub fn set_priority(&self, priority: Priority) {
        self.send(Command::Priority(priority));
    }

    /// A cheap, cloneable handle that sets the server's priority from any thread. Register
    /// it with the job queue so Expert yields to the user's compiles and tests (C-05, T5):
    /// `queue.add_background(Arc::new(session.priority_handle()))`. The priority also
    /// applies to servers started later (restarts).
    pub fn priority_handle(&self) -> PriorityHandle {
        PriorityHandle {
            inbox: self.inbox.clone(),
        }
    }

    /// Stops the current server (if any) and starts a fresh one, resetting the restart
    /// count; also retries after [`crate::Status::Failed`]. Open documents are reopened.
    pub fn restart(&self) {
        self.send(Command::Restart { consent: false });
    }

    /// The user agreed to download Expert: provision with consent and start (after a
    /// [`crate::Failure::Provision`] with [`crate::ProvisionError::ConsentRequired`]).
    pub fn grant_download_consent(&self) {
        self.send(Command::Restart { consent: true });
    }

    /// Stops the session in the background: `shutdown` + `exit` (2 s each at most), then
    /// the process tree is killed if anything is left. [`crate::Status::Stopped`] follows.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.send(Command::Stop);
    }

    /// [`Session::stop`], then waits up to `timeout` for the session thread to finish.
    /// **Blocks**: for application exit and tests, never the UI thread. True if finished.
    pub fn stop_and_wait(&mut self, timeout: Duration) -> bool {
        self.stop();
        let Some(t) = self.thread.take() else {
            return true;
        };
        let deadline = std::time::Instant::now() + timeout;
        while !t.is_finished() {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = t.join();
        true
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The eventual result of a request.
///
/// Poll it with [`Pending::try_take`] when the session's [`Waker`] fires (never blocks), or
/// block on [`Pending::wait`] off the UI thread. Dropping an unfinished ticket cancels the
/// request (`$/cancelRequest`).
pub struct Pending<T> {
    ticket: u64,
    rx: Receiver<Result<T, LspError>>,
    inbox: Sender<Msg>,
    done: bool,
}

impl<T> Pending<T> {
    /// The result, if it has arrived. Non-blocking. Returns `Some` once.
    pub fn try_take(&mut self) -> Option<Result<T, LspError>> {
        if self.done {
            return None;
        }
        match self.rx.try_recv() {
            Ok(r) => {
                self.done = true;
                Some(r)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(Err(LspError::Stopped))
            }
        }
    }

    /// Blocks until the result arrives or `timeout` passes (then the request is cancelled
    /// and [`LspError::Timeout`] returned). **Blocks**: not for the UI thread.
    pub fn wait(mut self, timeout: Duration) -> Result<T, LspError> {
        match self.rx.recv_timeout(timeout) {
            Ok(r) => {
                self.done = true;
                r
            }
            Err(RecvTimeoutError::Timeout) => Err(LspError::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                self.done = true;
                Err(LspError::Stopped)
            }
        }
    }

    /// Cancels the request (same as dropping the ticket).
    pub fn cancel(self) {}
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.inbox.send(Msg::Cmd(Command::Cancel {
                ticket: self.ticket,
            }));
        }
    }
}

impl<T> fmt::Debug for Pending<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pending")
            .field("ticket", &self.ticket)
            .field("done", &self.done)
            .finish()
    }
}
