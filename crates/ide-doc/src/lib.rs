//! Document store: the canonical text of every open document (spec ED-01, §8.2, UX-02).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. The rope
//! type is ropey 2, the same crate and version gpui-kit's editor uses, so the GUI's
//! editor and this store share one copy of the text (ADR 0120, 0121).
//!
//! - [`DocStore`]: open documents by [`DocId`], at most one per path; recovery snapshots on
//!   a background thread ([`DocStore::tick`]).
//! - [`Document`]: rope, [`Version`], undo groups, change log, encoding and line endings,
//!   disk stamp, save.
//! - Consumers (index, LSP) follow a document with a [`Cursor`] and pull [`Changes`].
//! - [`reformat`]: a formatter's output as one minimal edit, with cursor mapping (C-07).
//!
//! See `README.md` for usage from the GUI (B-02) and from consumers, and
//! `docs/perf/b-01-doc.md` for the speed-of-light analysis.

mod diff;
mod document;
mod history;
mod id;
mod io;
mod log;
pub mod recovery;
pub mod reformat;
mod store;
mod text;

pub use document::{
    Applied, Document, EditError, Finished, Snapshot, SyncError, Transaction, ViewEdit,
};
pub use history::HistoryLimits;
pub use id::{DocId, Version};
pub use io::{
    DiskStamp, DiskState, LoadedFile, MOVES_CHASED, NotText, SaveDone, SaveError, SaveJob,
    content_hash, disk_state, set_stray_bin, time_is_fine,
};
pub use log::{Changes, Cursor, Edit, EditIter, LogLimits};
pub use recovery::{Recovered, RecoveryError};
pub use reformat::Reformat;
pub use store::{DocStore, Held, Opened, RecoveryPolicy, Snapshots};
pub use text::{Encoding, LineEnding, LineEndings, Pos};

/// The rope crate, re-exported so the GUI names exactly the type the store adopts.
pub use ropey;
pub use ropey::{Rope, RopeSlice};
