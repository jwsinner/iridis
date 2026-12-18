//! Quick-open (files, modules, functions, tests) and the command palette (ticket B-04).
//!
//! Build a [`Candidates`] set once per source (the file list, the symbol table), keep one
//! [`QuickOpen`] per picker, and call [`QuickOpen::update`] on every keystroke. Design and
//! measurements: ADR 0160, docs/perf/b-04-quickopen.md.

mod candidates;
mod open;
mod palette;
mod score;

pub use candidates::{CandidateKind, Candidates, MAX_CANDIDATES};
pub use open::QuickOpen;
pub use palette::{CommandPalette, PaletteMatch};
