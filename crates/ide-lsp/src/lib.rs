//! LSP client and Expert provisioning (ticket A-09; spec LS-01–LS-04, §8.3).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. A GUI uses
//! it without ever blocking its thread: every [`Session`] method sends a message to the
//! session's own thread and returns; results arrive as [`Pending`] tickets, everything else
//! as [`Event`]s. See `README.md` for the integration guide.
//!
//! - [`provision`]: the pinned Expert release (from `capabilities/matrix.toml` via
//!   [`ide_mix::EXPERT`]): explicit download consent, SHA-256 verification, per-version
//!   cache, user override, offline behavior.
//! - [`Session`]: spawns Expert through [`ide_proc::Supervisor`] with the project's
//!   toolchain environment (trusted projects only), initializes it, keeps open documents in
//!   sync from caller-supplied versions, answers definition/hover/completion, delivers
//!   diagnostics and work-done progress, cancels superseded requests, discards stale
//!   answers, and restarts a crashed server with backoff.
//! - [`pos`]: UTF-8 ⇄ LSP position translation (UTF-8 or UTF-16, as negotiated).
//! - [`Capabilities`]: what the server advertised, as data, for "unavailable" reasons.
//!
//! Decisions: ADR 0080 (protocol types, threading, JSON, document versions), ADR 0081
//! (download client, TLS, cache layout), ADR 0082 (spawning Expert, toolchain selection,
//! restart policy).

mod actor;
pub mod caps;
mod convert;
mod engine;
mod launch;
pub mod pos;
pub mod provision;
mod sanity;
mod session;
pub mod transport;
pub mod types;
pub mod uri;
mod watchdog;

#[cfg(test)]
mod tests;

pub use caps::{Capabilities, Feature, Support, SyncKind};
pub use convert::apply_formatting;
pub use pos::{LineIndex, PositionEncoding, TextPos, TextRange};
pub use provision::{
    BinarySource, CleanReport, DownloadConsent, ExpertBinary, ProvisionError, ProvisionOptions,
    clean_old_versions,
};
pub use session::{
    Pending, PriorityHandle, RestartPolicy, Session, SessionConfig, StartError, Waker,
};
pub use types::{
    CodeAction, CompletionItem, CompletionItemKind, CompletionList, CompletionTrigger, Diagnostic,
    Event, Failure, FileChange, FileDiagnostics, FileEdits, FormatOptions, Hover, Location,
    LspError, MessageLevel, Progress, Severity, Status, TextChange, TextEdit,
};
pub use watchdog::WatchdogPolicy;

/// The LSP protocol types this crate uses (for [`Session::request_raw`] callers and
/// [`Capabilities::raw`]).
pub use lsp_types;

/// Compiles the README's examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
