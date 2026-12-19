//! The macro viewer's host side (ticket C-18; ADRs 0500–0504).
//!
//! A macro expansion runs in a **scratch VM**: a `mix run --no-start --no-compile` VM of
//! the trusted project, started through ide-proc supervision with the runtime helper in
//! scratch mode (`IRIDIS_RUNTIME_SCRATCH=1`), never the user's running app. The helper's
//! scratch methods compile the expander (`helper/elixir/iridis_scratch.ex`, embedded here as
//! [`EXPANDER_SOURCE`]) once per VM and run each expansion in a killable worker with a
//! deadline.
//!
//! - [`ExpandRequest`]: what to expand: the call at a cursor in a file (call-site mode), or
//!   an example call with the edited macro module compiled first (authoring mode).
//! - [`Expansion`]: the formatted code, the call that was expanded, the levels, errors, and
//!   the mapping between the code and the macro's `unquote`s ([`Mark`], [`UnquoteSite`]).
//! - [`service::MacroService`]: a worker thread that owns the scratch VM: keeps it warm,
//!   runs the newest request only, restarts the VM after a timeout or a crash.
//!
//! Nothing here blocks a caller's thread except the service's own worker.

pub mod map;
pub mod service;
mod wire;

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub use wire::decode_expansion;

/// The expander's Elixir source, compiled into each scratch VM by `MACRO_PREPARE`.
pub const EXPANDER_SOURCE: &str = include_str!("../../../../helper/elixir/iridis_scratch.ex");

/// FNV-1a of [`EXPANDER_SOURCE`]: a VM that already compiled this version skips the compile.
pub fn expander_hash() -> u64 {
    // The helper keeps it as an Erlang integer: keep it positive and small enough for i64.
    crate::helper::term::fnv1a(EXPANDER_SOURCE.as_bytes()) & 0x7fff_ffff_ffff_ffff
}

/// Longest text sent inline in a request; longer buffers go through a file in the
/// service's scratch directory (the helper accepts 64 KiB per request).
pub const INLINE_TEXT_MAX: usize = 48 * 1024;

/// Default limit for one expansion in the VM (the kill switch fires after it).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// A source file: its path, and its text when the buffer has unsaved changes (otherwise the
/// VM reads the file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Absolute path (errors and `__DIR__` refer to it).
    pub path: PathBuf,
    /// The unsaved text, or `None` to read the file.
    pub text: Option<Arc<str>>,
}

/// Which call to expand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// The call at a position of a file: one-based line, one-based character column.
    At {
        /// The file.
        source: Source,
        /// Line.
        line: u32,
        /// Column (characters).
        column: u32,
    },
    /// A call the user typed, expanded in a module that requires (and, for a local call,
    /// imports) `module`.
    Typed {
        /// The call, e.g. `defconst :answer, 42`.
        call: String,
        /// The macro's module, e.g. `SampleBank.Macros`.
        module: String,
    },
}

/// How far to expand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandMode {
    /// The macro's own layers: the call, then calls into the same module (for `use Foo`,
    /// `Foo`'s), level by level.
    Auto,
    /// The call once, then `n - 1` more levels of every macro (Kernel macros other than
    /// `use` stay unless [`ExpandRequest::kernel`]).
    Steps(u8),
    /// Every level until nothing changes (bounded).
    Full,
}

/// One expansion to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandRequest {
    /// The call.
    pub caller: Caller,
    /// Authoring mode: the module being edited, compiled first with its `unquote`s tracked.
    pub macro_module: Option<Source>,
    /// Authoring mode: the module whose layers [`ExpandMode::Auto`] expands.
    pub target: Option<String>,
    /// How far.
    pub mode: ExpandMode,
    /// Expand Kernel macros too (`def`, `if`, `|>`…) in steps and full mode.
    pub kernel: bool,
    /// The VM-side limit.
    pub timeout: Duration,
}

/// The call that was expanded (positions in the caller's text).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallInfo {
    /// First line (one-based).
    pub line: u32,
    /// First column (characters, one-based).
    pub column: u32,
    /// Last line.
    pub end_line: u32,
    /// Column after the end.
    pub end_column: u32,
    /// The macro's module (`Kernel` for `use`).
    pub module: String,
    /// The macro's name.
    pub name: String,
    /// The call as written (printed, at most 200 characters).
    pub source: String,
}

/// What a tracked fragment of the expansion is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// Produced by the `unquote` with this ID ([`UnquoteSite::id`]).
    Unquote(u32),
    /// A variable. `context` is `None` for the caller's own variables, else the module whose
    /// quote made it (a hygienic variable the caller cannot see); `counter` tells apart two
    /// variables of the same name and context.
    Var {
        /// Name.
        name: String,
        /// Context module, or `None` for a caller variable.
        context: Option<String>,
        /// Hygiene counter (0 when none).
        counter: i64,
    },
    /// `var!(name)`: the macro reaches into the caller's context.
    VarBang {
        /// Name.
        name: String,
    },
    /// An alias resolved to its full module name.
    Alias {
        /// As written.
        written: String,
        /// Resolved.
        resolved: String,
    },
}

/// A tracked fragment: a byte range of [`Expansion::text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Range in the expansion text.
    pub range: Range<u32>,
    /// What it is.
    pub kind: MarkKind,
}

/// An `unquote(...)` (or `unquote_splicing`) inside a `quote` of the macro module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnquoteSite {
    /// Its ID (in source order).
    pub id: u32,
    /// Byte range of the whole `unquote(...)` call in the macro module's text (empty when the
    /// text was not known to the host).
    pub range: Range<u32>,
    /// One-based line.
    pub line: u32,
}

/// Where an error happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorPhase {
    /// The caller's file does not parse.
    CallerParse,
    /// The macro module does not parse.
    MacroParse,
    /// The macro module does not compile.
    MacroCompile,
    /// The caller does not compile before the call is reached.
    CallerCompile,
    /// The macro raised while expanding.
    Expand,
    /// The macro returned something that is not valid quoted code.
    InvalidAst,
    /// The generated code does not compile.
    Generated,
    /// No macro call at the position.
    NoCall,
    /// Anything else.
    Other,
}

impl ErrorPhase {
    fn from_atom(a: &str) -> ErrorPhase {
        match a {
            "caller_parse" => ErrorPhase::CallerParse,
            "macro_parse" => ErrorPhase::MacroParse,
            "macro_compile" => ErrorPhase::MacroCompile,
            "caller_compile" => ErrorPhase::CallerCompile,
            "expand" => ErrorPhase::Expand,
            "invalid_ast" => ErrorPhase::InvalidAst,
            "generated" => ErrorPhase::Generated,
            "no_call" => ErrorPhase::NoCall,
            _ => ErrorPhase::Other,
        }
    }

    /// A short title for the panel.
    pub fn title(self) -> &'static str {
        match self {
            ErrorPhase::CallerParse => "The file does not parse",
            ErrorPhase::MacroParse => "The macro module does not parse",
            ErrorPhase::MacroCompile => "The macro module does not compile",
            ErrorPhase::CallerCompile => "The module does not compile up to this call",
            ErrorPhase::Expand => "The macro raised",
            ErrorPhase::InvalidAst => "The macro returned invalid code",
            ErrorPhase::Generated => "The generated code does not compile",
            ErrorPhase::NoCall => "No macro call here",
            ErrorPhase::Other => "Expansion failed",
        }
    }
}

/// One stack frame of a macro error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// `Module.function/arity`.
    pub function: String,
    /// File as the VM reported it (relative to the project, or absolute).
    pub file: String,
    /// Line (0 when unknown).
    pub line: u32,
}

/// An error with its location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroError {
    /// Where.
    pub phase: ErrorPhase,
    /// The message.
    pub message: String,
    /// File of the location (may be empty).
    pub file: String,
    /// Line of the location (0 when unknown).
    pub line: u32,
    /// Column (0 when unknown).
    pub column: u32,
    /// The call being expanded, when known.
    pub call_line: u32,
    /// Its column.
    pub call_column: u32,
    /// The stack (macro errors only).
    pub stack: Vec<Frame>,
}

/// Time spent in the VM (microseconds).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timings {
    /// Compiling the edited macro module.
    pub macro_us: u64,
    /// Compiling the caller up to the call (includes the expansion).
    pub caller_us: u64,
    /// The expansion itself (all levels).
    pub expand_us: u64,
    /// Printing and markers.
    pub format_us: u64,
    /// The whole request in the VM.
    pub total_us: u64,
}

/// A successful expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion {
    /// The formatted code.
    pub text: String,
    /// The call.
    pub call: CallInfo,
    /// Levels expanded (1 = the call once).
    pub levels: u32,
    /// Another level would change the code.
    pub more: bool,
    /// Errors that did not stop the expansion (invalid code, generated code that does not
    /// compile).
    pub errors: Vec<MacroError>,
    /// Tracked fragments, sorted by start.
    pub marks: Vec<Mark>,
    /// The macro module's unquotes (authoring mode), by ID.
    pub unquotes: Vec<UnquoteSite>,
    /// VM-side timings.
    pub timings: Timings,
}

impl Expansion {
    /// The innermost mark of an `unquote` containing `offset` of the text.
    pub fn unquote_at_output(&self, offset: u32) -> Option<&Mark> {
        let mut best: Option<&Mark> = None;
        for m in &self.marks {
            if let MarkKind::Unquote(_) = m.kind
                && m.range.start <= offset
                && offset < m.range.end
                && best.is_none_or(|b| b.range.len() > m.range.len())
            {
                best = Some(m);
            }
        }
        best
    }

    /// The innermost mark of any kind containing `offset`.
    pub fn mark_at_output(&self, offset: u32) -> Option<&Mark> {
        let mut best: Option<&Mark> = None;
        for m in &self.marks {
            if m.range.start <= offset
                && offset < m.range.end
                && best.is_none_or(|b| b.range.len() >= m.range.len())
            {
                best = Some(m);
            }
        }
        best
    }

    /// The innermost unquote site of the macro module containing byte `offset`.
    pub fn unquote_at_source(&self, offset: u32) -> Option<&UnquoteSite> {
        let mut best: Option<&UnquoteSite> = None;
        for u in &self.unquotes {
            if u.range.start <= offset
                && offset < u.range.end
                && best.is_none_or(|b| b.range.len() > u.range.len())
            {
                best = Some(u);
            }
        }
        best
    }

    /// The output ranges produced by unquote `id`.
    pub fn outputs_of(&self, id: u32) -> impl Iterator<Item = Range<u32>> + '_ {
        self.marks.iter().filter_map(move |m| match m.kind {
            MarkKind::Unquote(u) if u == id => Some(m.range.clone()),
            _ => None,
        })
    }

    /// The unquote site with this ID.
    pub fn site(&self, id: u32) -> Option<&UnquoteSite> {
        self.unquotes.iter().find(|u| u.id == id)
    }
}

/// The answer to one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Expanded (possibly with non-fatal errors).
    Expanded(Expansion),
    /// Nothing to show: the error says why and where.
    Failed(MacroError),
}
