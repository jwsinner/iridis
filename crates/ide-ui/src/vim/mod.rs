//! Vim mode (V-01; ADRs 0670-0689): a pure engine ([`engine::Vim`]) that turns keys and the
//! editor's text into [`engine::Effect`]s, and the GPUI adapter that feeds it keystrokes and
//! applies what comes out to the editor.

pub mod adapter;
mod cmdline;
pub mod engine;
mod ex;
mod indent;
mod insert;
pub mod keys;
pub mod mapping;
mod motion;
mod ops;
mod register;
mod search;
pub mod syntax;
mod text;
pub mod textobj;

#[cfg(test)]
mod tests;

pub use engine::{Ctx, Effect, ExEffect, Mode, Scroll, Status, View, Vim, VisualKind};
pub use keys::Key;
