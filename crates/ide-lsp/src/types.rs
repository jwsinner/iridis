//! Plain-data results and events of a [`crate::Session`]. Positions are [`TextPos`]
//! (UTF-8 byte columns) whatever encoding the server negotiated.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::caps::Capabilities;
use crate::pos::TextRange;
use crate::provision::ProvisionError;

pub use lsp_types::CompletionItemKind;

/// A location in a file (definition target).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The file (normalized: see [`crate::uri::normalize`]).
    pub path: PathBuf,
    /// The target range (the symbol's name, for Expert definitions).
    pub range: TextRange,
}

/// Hover documentation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// The contents as Markdown (plain-text and marked-string contents are converted:
    /// language strings become fenced code blocks).
    pub markdown: String,
    /// The range the hover applies to, if the server sent one.
    pub range: Option<TextRange>,
}

/// What triggered a completion request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionTrigger {
    /// Explicit invocation (Ctrl+Space) or typing an identifier.
    Invoked,
    /// A trigger character (see [`Capabilities::completion_triggers`]) was typed.
    Character(char),
    /// Re-request because the previous list was incomplete.
    Incomplete,
}

/// A completion list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionList {
    /// The server wants to be asked again as the user keeps typing.
    pub is_incomplete: bool,
    /// The items, in server order.
    pub items: Vec<CompletionItem>,
}

/// One completion candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct CompletionItem {
    /// Label shown in the list.
    pub label: String,
    /// Extra label detail (e.g. arity or module) shown after the label.
    pub label_detail: Option<String>,
    /// Kind (function, module, ...).
    pub kind: Option<CompletionItemKind>,
    /// Detail line (e.g. a spec).
    pub detail: Option<String>,
    /// Documentation as Markdown.
    pub documentation: Option<String>,
    /// Text to insert.
    pub insert_text: String,
    /// Whether `insert_text` is an LSP snippet (`$1`, `${1:name}` placeholders).
    pub is_snippet: bool,
    /// Range to replace with `insert_text`, if the server gave one (else the word at the
    /// cursor).
    pub replace: Option<TextRange>,
    /// Text to filter by, if not the label.
    pub filter_text: Option<String>,
    /// Text to sort by, if not the label.
    pub sort_text: Option<String>,
}

/// Diagnostic severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// Error.
    Error,
    /// Warning.
    Warning,
    /// Information.
    Information,
    /// Hint.
    Hint,
}

/// One diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Range in the file.
    pub range: TextRange,
    /// Severity (servers that send none get [`Severity::Error`], per LSP's advice to treat
    /// the absence as error-level in the client).
    pub severity: Severity,
    /// Message.
    pub message: String,
    /// Source (e.g. `Elixir`, `Credo`).
    pub source: Option<String>,
    /// Code, as text.
    pub code: Option<String>,
    /// `range` as UTF-8 byte offsets into the open document's text at the set's
    /// [`FileDiagnostics::doc_version`] (`None` when the file is not open). A client that
    /// edited the document since can map these through its own edits (C-04, ADR 0242).
    pub offsets: Option<std::ops::Range<usize>>,
}

/// The full set of diagnostics the server currently reports for one file; replaces any
/// previous set for that file (an empty list clears it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiagnostics {
    /// The file.
    pub path: PathBuf,
    /// The document version the server says the diagnostics are for, if it says. Sets
    /// tagged with a version older than the open document's are discarded before they
    /// reach the caller (spec LS-03).
    pub server_version: Option<i32>,
    /// The open document's version when the set arrived (`None` if not open). Expert sends
    /// no version, so this is the freshness the UI can show.
    pub doc_version: Option<i32>,
    /// The diagnostics.
    pub diagnostics: Vec<Diagnostic>,
    /// When the server's notification reached the session thread (for the `s2f.diag`
    /// split between Expert's time and the IDE's).
    pub received: std::time::Instant,
}

/// Work-done progress from the server (`$/progress`): "Building sample_bank", "Indexing
/// source code", ... One token lives from its first event to the one with `done`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Server-chosen token, as text.
    pub token: String,
    /// Title from the `begin` report (kept for every later event of the token).
    pub title: String,
    /// Latest message, if any.
    pub message: Option<String>,
    /// Latest percentage (0–100), if the server reports one.
    pub percentage: Option<u32>,
    /// This is the end of the token.
    pub done: bool,
}

/// Level of a server message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MessageLevel {
    /// Error.
    Error,
    /// Warning.
    Warning,
    /// Information.
    Info,
    /// Log.
    Log,
}

/// Lifecycle of the session's server.
#[derive(Clone, Debug)]
pub enum Status {
    /// Downloading Expert (consent was given); see [`Event::Download`] for bytes.
    Provisioning,
    /// The server process was started (`attempt` 1 at first, then 2, 3, ... on restarts)
    /// and `initialize` is in flight. Requests fail with [`LspError::NotReady`].
    Starting {
        /// 1-based start attempt.
        attempt: u32,
    },
    /// Initialized; documents are open at the server; requests are accepted.
    Ready(Arc<Capabilities>),
    /// The server exited unexpectedly. In-flight requests failed with
    /// [`LspError::ServerCrashed`].
    Crashed {
        /// Exit status, as text.
        reason: String,
        /// The last few KiB of the server's stderr.
        stderr_tail: String,
        /// When a restart is scheduled, how long until it; `None` if the restart policy
        /// gave up (a [`Status::Failed`] follows).
        restart_in: Option<Duration>,
    },
    /// The session cannot (or no longer) run a server.
    Failed(Arc<Failure>),
    /// Stopped on request; the session's thread has ended.
    Stopped,
}

/// Why a session cannot run a server.
#[derive(Debug)]
pub enum Failure {
    /// No Expert binary (no consent to download, offline, checksum mismatch, ...).
    Provision(ProvisionError),
    /// The process could not be started.
    Spawn(String),
    /// `initialize` failed or timed out.
    Initialize(String),
    /// The server kept crashing; the restart policy gave up.
    GaveUp {
        /// Restarts attempted.
        restarts: u32,
    },
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provision(e) => e.fmt(f),
            Self::Spawn(e) => write!(f, "Expert could not be started: {e}"),
            Self::Initialize(e) => write!(f, "Expert did not initialize: {e}"),
            Self::GaveUp { restarts } => write!(
                f,
                "Expert crashed {restarts} times in a row and was not restarted again. \
                 Restart it from the status bar; its log is in the project's .expert folder."
            ),
        }
    }
}

/// Something the UI should know about, delivered in order on the session's event channel.
#[derive(Clone, Debug)]
pub enum Event {
    /// Lifecycle change.
    Status(Status),
    /// Expert download progress (only while [`Status::Provisioning`]).
    Download {
        /// Bytes received.
        received: u64,
        /// Total, if known.
        total: Option<u64>,
    },
    /// Diagnostics for one file (replace the previous set).
    Diagnostics(FileDiagnostics),
    /// Work-done progress ("Expert indexing…").
    Progress(Progress),
    /// `window/showMessage` (or a `showMessageRequest`, answered with no action): show it.
    Message {
        /// Level.
        level: MessageLevel,
        /// Text.
        text: String,
    },
    /// `window/logMessage`: for an Expert log pane, not for notifications.
    Log {
        /// Level.
        level: MessageLevel,
        /// Text.
        text: String,
    },
    /// The server is running but looks stuck or looping (EXP-03): its work in progress
    /// stopped moving, its answers stopped, it restarts the same work with no edit, or it
    /// keeps a core busy with nothing in progress. It is not restarted: offer the user a
    /// restart ([`crate::Session::restart`]). [`Event::Unstuck`] follows if it recovers.
    Stuck {
        /// Why, as a clause: "“Building app” has shown no progress for 12 min".
        reason: String,
    },
    /// The condition behind the last [`Event::Stuck`] cleared.
    Unstuck,
    /// Another session on the same Expert cache folder is building or starting its engine:
    /// this one starts once it is done (ADR 1232). [`Status::Starting`] follows.
    EngineWaiting,
    /// Expert runs, but its engine did not build or start (its log said so): definitions,
    /// completion and diagnostics will not come until it is restarted (ADR 1232).
    EngineFailed {
        /// Expert's line, for the status item's dialog.
        reason: String,
    },
    /// After [`Event::EngineFailed`], the same Expert started its engine again (it restarts
    /// its engine node by itself when the node goes down) and no failure followed: its
    /// engine runs, and requests may go again (ADR 1261).
    EngineRecovered,
    /// The first definition request with a non-empty answer since this server process
    /// started: semantic navigation works (TTW stage 3). Sent once per server process.
    SemanticReady {
        /// From the process spawn to that answer: `ttw.s3` toolchain time.
        since_spawn: Duration,
    },
}

/// Options sent with a formatting request (`FormattingOptions`). Elixir's formatter ignores
/// them (it reads `.formatter.exs`); they are sent because the protocol requires them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    /// Size of a tab in spaces.
    pub tab_size: u32,
    /// Prefer spaces over tabs.
    pub insert_spaces: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            tab_size: 2,
            insert_spaces: true,
        }
    }
}

/// Why a request produced no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LspError {
    /// The server is starting, restarting or failed; try again after [`Status::Ready`].
    NotReady,
    /// The request names a document that is not open (call [`crate::Session::open`]).
    NotOpen(PathBuf),
    /// The document changed (or closed) after the request was made; the answer would be for
    /// old text and was discarded (spec §8.3).
    Stale,
    /// Superseded by a newer request of the same kind for the same document, or cancelled
    /// by the caller.
    Cancelled,
    /// No answer within the session's request timeout (the request was cancelled at the
    /// server).
    Timeout,
    /// The server exited while the request was in flight.
    ServerCrashed,
    /// The session was stopped.
    Stopped,
    /// The server answered with an error.
    Server {
        /// JSON-RPC error code.
        code: i64,
        /// Message.
        message: String,
    },
    /// The server's answer could not be parsed.
    Decode(String),
    /// A formatting answer would garble the document: the server's copy of it looks out of
    /// sync with the client's (ADR 1083). Nothing was applied; the document was sent to the
    /// server again. The reason is a clause ("its result changes words, adds `x`").
    OutOfSync(String),
}

impl fmt::Display for LspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReady => f.write_str("Expert is not ready yet"),
            Self::NotOpen(p) => write!(f, "{} is not open in the language server", p.display()),
            Self::Stale => f.write_str("the document changed; the answer was discarded"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Timeout => f.write_str("Expert did not answer in time"),
            Self::ServerCrashed => f.write_str("Expert exited while answering"),
            Self::Stopped => f.write_str("the language server session was stopped"),
            Self::Server { code, message } => write!(f, "Expert error {code}: {message}"),
            Self::Decode(e) => write!(f, "unexpected answer from Expert: {e}"),
            Self::OutOfSync(why) => write!(
                f,
                "Expert's copy of the file looks out of sync ({why}); its edits were not applied"
            ),
        }
    }
}

impl std::error::Error for LspError {}

/// One edit to an open document: replace the UTF-8 byte range `range` of the text *as it
/// is after the previous edits of the same call* with `text`. `range: None` replaces the
/// whole document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChange {
    /// Byte range to replace, or `None` for the whole text.
    pub range: Option<std::ops::Range<usize>>,
    /// Replacement.
    pub text: String,
}

impl TextChange {
    /// Replace `range` (bytes) with `text`.
    pub fn replace(range: std::ops::Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range: Some(range),
            text: text.into(),
        }
    }

    /// Insert `text` at byte `offset`.
    pub fn insert(offset: usize, text: impl Into<String>) -> Self {
        Self::replace(offset..offset, text)
    }

    /// Replace the whole document.
    pub fn full(text: impl Into<String>) -> Self {
        Self {
            range: None,
            text: text.into(),
        }
    }
}

/// How a file changed on disk (`FileChangeType`; [`crate::Session::files_changed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FileChange {
    /// Created.
    Created = 1,
    /// Changed.
    Changed = 2,
    /// Deleted.
    Deleted = 3,
}

/// One edit in a file: replace `range` with `new_text` (positions as UTF-8 byte columns).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    /// What to replace (empty for an insert).
    pub range: crate::pos::TextRange,
    /// The new text.
    pub new_text: String,
}

/// A code action's edits in one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdits {
    /// The file.
    pub path: std::path::PathBuf,
    /// The document version the server meant, when it said (`documentChanges`).
    pub version: Option<i32>,
    /// The edits, in the order given; positions refer to the text before any of them.
    pub edits: Vec<TextEdit>,
}

/// A code action the server offers (`textDocument/codeAction`; O-02, ADR 0860).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeAction {
    /// The title (`Replace with _x`).
    pub title: String,
    /// The kind (`quickfix`, `refactor.rewrite`, `source.organizeImports`), if given.
    pub kind: Option<String>,
    /// The server marks it as the preferred fix.
    pub preferred: bool,
    /// Why it cannot be applied now, if the server says so.
    pub disabled: Option<String>,
    /// The edits (empty when the action is only a command, which this client does not run).
    pub edits: Vec<FileEdits>,
    /// It also carries a command (run by the server; not run by this client).
    pub has_command: bool,
    /// Messages of the diagnostics it fixes.
    pub fixes: Vec<String>,
}

impl CodeAction {
    /// A quick fix (`quickfix` or `quickfix.*`).
    pub fn is_quickfix(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|k| k == "quickfix" || k.starts_with("quickfix."))
    }
}
