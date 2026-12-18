//! Terminal emulation for Iridis (ticket C-06; ADRs 0410–0415).
//!
//! - [`emu`]: the screen. alacritty_terminal's `Term` (Apache-2.0) parses program output;
//!   [`emu::Emu::snapshot`] copies only the damaged rows into a reusable [`emu::Frame`],
//!   each row with a content hash the UI keys its shaped-line cache on.
//! - [`session`]: a PTY's reader and writer threads around a shared [`emu::Emu`].
//! - [`keys`]: what keys, pastes, mouse and focus events send to the program.
//! - [`shell`]: the user's shell and the environment of terminal processes.
//! - [`links`]: `path:line` stack-frame and compiler links in output, resolved to
//!   workspace, dependency or toolchain files.
//!
//! UI-independent and synchronous; ide-proc owns the processes.

pub mod emu;
pub mod keys;
pub mod links;
pub mod session;
pub mod shell;

pub use emu::{Emu, Frame, Size};
pub use session::Session;
