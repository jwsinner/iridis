//! ExUnit formatter injection, test model and rerun logic (spec §8.7, TE-01–TE-04, W2;
//! ticket A-11).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. Processes
//! are started through [`ide_proc::Supervisor`]; events arrive over the framed channel of
//! [`ide_runtime::channel`].
//!
//! - [`ExUnitRunner`] starts `mix test` with the IDE's formatter (`formatter/` in the
//!   repository, compiled per toolchain into a cache by [`FormatterCache`]) next to the
//!   project's own formatters; [`Run`] streams [`RunEvent`]s, keeps the [`TestRun`] model
//!   and cancels.
//! - [`event`]: the wire schema (protocol 1, version 1, Erlang external term format).
//! - [`TestRun::rerun_test`], [`TestRun::rerun_selection`], [`TestRun::rerun_failed`]: the
//!   exact commands for the TE-04 actions.
//!
//! - Phase D (W2 cockpit core): [`Discoverer`] and [`Catalog`] (static discovery, stable
//!   identities, reconciliation with runs), [`Target`] → exact commands, [`TestJob`] (runs
//!   through the C-05 job queue), [`FailureView`] (cockpit data), [`StaleRunner`] (stale
//!   tests on save). ADRs 0250–0256.
//!
//! The API for the GUI is described in `crates/ide-exunit/README.md`. Decisions: ADRs
//! 0090 (payload encoding), 0091 (event schema, versioning and run outcomes), 0092
//! (formatter build and loading), 0093 (project formatters and `test_helper.exs`), 0094
//! (rerun commands).

pub mod catalog;
pub mod cockpit;
pub mod debug;
pub mod discovery;
pub mod etf;
pub mod event;
pub mod formatter;
mod job;
mod model;
pub mod project;
mod rerun;
mod runner;
mod stale;
mod target;

pub use catalog::{
    AppEntry, AppId, Catalog, FileEntry, FileId, LastResult, Live, Location, Node, NodeId,
    NodeKind, Origin, ResultStatus, Row, RunInfo, RunReason, RunSeq,
};
pub use cockpit::{FailureView, FrameClass, FrameContext, Limits};
pub use debug::DebugRun;
pub use discovery::{Discoverer, FileTests, StaticKind};
pub use event::{Event, TestState};
pub use formatter::{FormatterCache, PrepareError, Prepared, default_cache_dir};
pub use job::{JobCanceller, JobOptions, TestJob, TestJobEvent};
pub use model::{
    ConsoleSpan, Counts, Outcome, RunRequest, Status, Suite, TestKey, TestRecord, TestRun,
};
pub use project::{FormatterSource, ProjectFormatters};
pub use rerun::{MAX_EXPLICIT_LOCATIONS, RERUN_CAVEAT, RerunCommand, RerunKind};
pub use runner::{Canceller, ExUnitRunner, Run, RunEvent, RunOptions, StartError, Stream};
pub use stale::{
    DEFAULT_DEBOUNCE, MTIME_SETTLE, StaleContext, StaleDecision, StaleRunner, StaleScheduler,
    StaleSettings,
};
pub use target::{Target, TargetCommand, TargetError, UNSAVED_NOTE};
