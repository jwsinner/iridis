//! The diagnostics bundle behind Help → Export Diagnostics (ticket F-05a; ADRs 0631, 0632).
//!
//! The UI gathers what it holds in memory ([`Inputs`]: version, GPU, the toolchain doctor's
//! text, the perf trace) and calls [`collect`] off the UI thread. That reads the log and
//! settings files, passes every text through one [`Redactor`], and returns a [`Bundle`]: the
//! exact files, byte for byte, that [`Bundle::save`] later writes into the zip. The user
//! previews those files before saving. Nothing here uploads anything, and nothing starts a
//! process.

pub mod bundle;
pub mod redact;
pub mod system;

pub use bundle::{Bundle, Entry, Inputs, LOG_TAIL, collect, human_size, read_tail};
pub use redact::{Counts, Redacted, Redactor, Scope};
