//! Neovim import (V-02): read a Neovim config's mappings, leader and options, and turn them
//! into lines for Iridis's keymap.txt (V-01's Vim notation, ADR 0678).
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! - [`run`]: runs the user's `nvim --headless` with his config (after his consent) and the
//!   [`SCRIPT`] that dumps `nvim_get_keymap`, the leader and the options as JSON; downloads
//!   blocked, a 10 s limit, the config folder kept as it was ([`guard`]).
//! - [`statics`]: without Neovim, reads an `init.lua`/`init.vim` for what is written out
//!   literally.
//! - [`translate`]: one row per mapping, option and the leader: keys as they are, an Iridis
//!   action through the plugin [`table`], or skipped with the reason.
//! - [`report`]: the report as text and the delimited keymap.txt block; re-importing
//!   replaces only that block.
//!
//! ADRs 0740–0749.

pub mod guard;
pub mod locate;
pub mod model;
pub mod notation;
pub mod report;
pub mod run;
pub mod statics;
pub mod table;
pub mod translate;

pub use model::Dump;
pub use translate::{Kind, Mode, Outcome, Report, Row, Target, translate};

/// The dump script Neovim runs (`dump.lua`).
pub const SCRIPT: &str = include_str!("dump.lua");
