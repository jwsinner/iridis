//! The entry record (O-01; ADR 0791): what a run of output lines is, independent of how
//! it is drawn.
//!
//! An [`Entry`] covers whole raw lines (`lines`, absolute indices into the output since the
//! run began); the entries of an [`Output`](crate::Output) partition its lines, so the raw
//! text is always the concatenation of the entries' lines. Everything else is read from
//! those lines (or from the helper's Logger handler in an instrumented run, [`Source`]),
//! and kept as offsets into them where it can be, so an entry costs a few words.
//!
//! O-02 (Go to Suspect, quick fixes) attaches to entries without reshaping them: an
//! [`EntryId`] is stable while the entry exists, [`Entry::error`] gives the exception or
//! diagnostic with its frames in order (the suspect search reads the first project frame,
//! the exception's module and message, the compiler's location), and side tables keyed by
//! `EntryId` hold what O-02 computes lazily (ADR 0807).

use std::ops::Range;

use crate::frames::{Frame, Side};

/// A stable entry identifier (increasing in output order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(pub u32);

/// Logger levels (Erlang's, with Elixir's `warn` read as `warning`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// `debug`.
    Debug,
    /// `info`.
    Info,
    /// `notice`.
    Notice,
    /// `warning`.
    Warning,
    /// `error`.
    Error,
    /// `critical`.
    Critical,
    /// `alert`.
    Alert,
    /// `emergency`.
    Emergency,
}

impl Level {
    /// The level named `s` (`info`, `warn`, `warning`, …).
    pub fn parse(s: &str) -> Option<Level> {
        Some(match s {
            "debug" => Level::Debug,
            "info" => Level::Info,
            "notice" => Level::Notice,
            "warning" | "warn" => Level::Warning,
            "error" => Level::Error,
            "critical" => Level::Critical,
            "alert" => Level::Alert,
            "emergency" => Level::Emergency,
            _ => return None,
        })
    }

    /// The level's name as Logger prints it.
    pub fn name(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Notice => "notice",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Critical => "critical",
            Level::Alert => "alert",
            Level::Emergency => "emergency",
        }
    }
}

/// What an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Plain program output (not Logger's).
    Text,
    /// Blank lines with nothing before them to belong to (never shown).
    Blank,
    /// A Logger message (any number of lines).
    Log,
    /// An exception or exit with its stack.
    Exception,
    /// A process terminating: "GenServer X terminating", "Task … terminating", a SASL
    /// crash report.
    Crash,
    /// A supervisor report: "Child X of Supervisor Y terminated / started".
    Supervisor,
    /// A Phoenix request line (`GET /products`).
    Request,
    /// "Processing with Controller.action/2" with `Parameters:` and `Pipelines:`.
    Processing,
    /// "Sent 200 in 3ms".
    Response,
    /// An Ecto query log (`QUERY OK source="products" db=0.4ms`, the SQL, the caller).
    Query,
    /// A compiler diagnostic, or a "Compilation error in file" block.
    Compile,
    /// "Compiling 3 files (.ex)": a compile run starts.
    CompileStart,
    /// An ExUnit failure block (`  1) test … (Mod)`), with its captured log.
    TestFailure,
}

/// Where an entry's structure came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The text recogniser.
    Text,
    /// The helper's Logger handler (an instrumented run): exact boundaries, level and
    /// metadata.
    Handler,
}

/// A frame of an entry, with the line it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameAt {
    /// Line offset within the entry.
    pub offset: u32,
    /// The parsed frame.
    pub frame: Frame,
    /// Its side (D-03's classification).
    pub side: Side,
    /// Which stack it belongs to (0: the entry's; 1: a crash card's client stack).
    pub stack: u8,
}

/// An exception, an exit or a compiler diagnostic: what O-02's suspect search starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorInfo {
    /// The exception module as printed (`FunctionClauseError`, `exit`, `CompileError`), or
    /// `error` / `warning` for a diagnostic.
    pub module: String,
    /// The message (all its lines, as printed, joined by `\n`).
    pub message: String,
    /// A diagnostic's location (file, line, column), when printed.
    pub location: Option<(String, u32, Option<u32>)>,
    /// A compiler diagnostic rather than a runtime exception.
    pub diagnostic: bool,
}

/// A crash card's facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrashInfo {
    /// `GenServer`, `Task`, `Process`, `gen_statem`.
    pub behaviour: String,
    /// The process: its registered name (`Shop.Cart`) or PID text.
    pub process: String,
    /// The `Last message:` line (offset) and where its term starts in that line.
    pub last_message: Option<(u32, u32)>,
    /// The `State:` line (offset) and where its term starts.
    pub state: Option<(u32, u32)>,
    /// The client line ("Client #PID<0.664.0> is alive"), offset.
    pub client: Option<u32>,
    /// Restarts of the same process seen before this crash in this output.
    pub restarts: u32,
}

/// A supervisor report's facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisorInfo {
    /// The child (`Shop.Cart`).
    pub child: String,
    /// The supervisor (`Shop.Supervisor`).
    pub supervisor: String,
    /// `terminated`, `started`, `shut down abnormally`, …
    pub event: String,
}

/// An Ecto query's facts.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryInfo {
    /// `QUERY OK` (not `QUERY ERROR`).
    pub ok: bool,
    /// `source="products"`.
    pub source: Option<String>,
    /// `db=` in milliseconds (plus `decode=`).
    pub db_ms: f32,
    /// `queue=` in milliseconds.
    pub queue_ms: f32,
    /// The SQL line (offset), once seen.
    pub sql: Option<u32>,
    /// A hash of the SQL without its parameters (equal for the same query).
    pub key: u64,
    /// The `↳ caller, at: file:line` line (offset), once seen.
    pub caller: Option<u32>,
}

/// A Phoenix request group's facts (on the request's first entry).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequestInfo {
    /// `GET`.
    pub verb: String,
    /// `/products/1`.
    pub path: String,
    /// The response status, once sent.
    pub status: Option<u16>,
    /// "3ms" as printed.
    pub duration: Option<String>,
    /// Entries of the request after the first, in order.
    pub children: Vec<EntryId>,
    /// Ecto queries in the request and their total DB time (ms).
    pub queries: u32,
    /// Total `db=` time.
    pub db_ms: f32,
    /// The most repeated query: (times, first query entry), when it ran more than once.
    pub repeated: Option<(u32, EntryId)>,
    /// The request raised: the error entry.
    pub error: Option<EntryId>,
    /// The `Processing with` entry (it has the parameters).
    pub processing: Option<EntryId>,
}

/// A compile diagnostic's facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileInfo {
    /// `error` or `warning`.
    pub error: bool,
    /// Later errors of the same compile run grouped under this one (the likely cause).
    pub cascade: Vec<EntryId>,
    /// The first error of its compile run, with others after it.
    pub likely_cause: bool,
}

/// Facts the helper's Logger handler sent (instrumented runs).
#[derive(Clone, Debug, Default)]
pub struct HandlerFacts {
    /// The application (`logger` metadata `application`).
    pub application: Option<String>,
    /// `mfa`'s module.
    pub module: Option<String>,
    /// `file` and `line` metadata.
    pub file: Option<(String, u32)>,
    /// The process (`pid` metadata, or the registered name of a crash report).
    pub pid: Option<String>,
    /// A crash report's state and last message as bounded, masked terms.
    pub state: Option<ide_runtime::helper::TermPart>,
    /// The last message.
    pub last_message: Option<ide_runtime::helper::TermPart>,
}

/// One entry.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its identifier.
    pub id: EntryId,
    /// Its raw lines (absolute indices, end exclusive).
    pub lines: Range<u64>,
    /// What it is.
    pub kind: Kind,
    /// The Logger level, for Logger output.
    pub level: Option<Level>,
    /// Time of day in milliseconds, when printed (`05:41:40.208`).
    pub time: Option<u32>,
    /// Logger's `request_id` metadata.
    pub request_id: Option<Box<str>>,
    /// Where the structure came from.
    pub source: Source,
    /// One line for the row: the message without time and metadata, masked.
    pub headline: String,
    /// Where the message starts in the first line (after time, metadata and level).
    pub msg_start: u32,
    /// The frames, in order.
    pub frames: Vec<FrameAt>,
    /// The exception or diagnostic.
    pub error: Option<Box<ErrorInfo>>,
    /// A crash card.
    pub crash: Option<Box<CrashInfo>>,
    /// A supervisor report.
    pub supervisor: Option<Box<SupervisorInfo>>,
    /// An Ecto query.
    pub query: Option<Box<QueryInfo>>,
    /// A request group (on its first entry).
    pub request: Option<Box<RequestInfo>>,
    /// A compiler diagnostic.
    pub compile: Option<Box<CompileInfo>>,
    /// The helper's facts (instrumented runs).
    pub handler: Option<Box<HandlerFacts>>,
    /// The group this entry is in (a request, a crash card, a compile cascade).
    pub parent: Option<EntryId>,
    /// Folded into another entry (a repeat, a superseded warning).
    pub hidden: bool,
    /// Identical entries collapsed into this one (1: none).
    pub repeat: u32,
    /// The time of the last repeat.
    pub last_time: Option<u32>,
    /// Supervisor reports and crash reports attached to this crash card.
    pub attached: Vec<EntryId>,
}

impl Entry {
    pub(crate) fn new(id: EntryId, line: u64, kind: Kind) -> Entry {
        Entry {
            id,
            lines: line..line + 1,
            kind,
            level: None,
            time: None,
            request_id: None,
            source: Source::Text,
            headline: String::new(),
            msg_start: 0,
            frames: Vec::new(),
            error: None,
            crash: None,
            supervisor: None,
            query: None,
            request: None,
            compile: None,
            handler: None,
            parent: None,
            hidden: false,
            repeat: 1,
            last_time: None,
            attached: Vec::new(),
        }
    }

    /// Number of raw lines.
    pub fn line_count(&self) -> usize {
        (self.lines.end - self.lines.start) as usize
    }

    /// The exception or diagnostic, if any (O-02's starting point).
    pub fn error(&self) -> Option<&ErrorInfo> {
        self.error.as_deref()
    }

    /// The first project frame (the entry's link).
    pub fn first_project_frame(&self) -> Option<&FrameAt> {
        self.frames
            .iter()
            .find(|f| f.stack == 0 && f.side == Side::Project && f.frame.file.is_some())
    }

    /// Whether the entry is an error for "Errors only": level error or worse, an
    /// exception, a crash, a compile error, a test failure, a request that raised or
    /// answered 5xx.
    pub fn is_error(&self) -> bool {
        self.level.is_some_and(|l| l >= Level::Error)
            || matches!(self.kind, Kind::Exception | Kind::Crash | Kind::TestFailure)
            || self.compile.as_ref().is_some_and(|c| c.error)
            || self
                .request
                .as_ref()
                .is_some_and(|r| r.error.is_some() || r.status.is_some_and(|s| s >= 500))
    }

    /// Time as `hh:mm:ss.mmm`.
    pub fn time_text(t: u32) -> String {
        let (h, m, s, ms) = (t / 3_600_000, t / 60_000 % 60, t / 1000 % 60, t % 1000);
        format!("{h:02}:{m:02}:{s:02}.{ms:03}")
    }
}
