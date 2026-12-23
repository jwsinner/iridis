//! Vim mode (V-01; ADRs 0670-0689): a pure engine ([`engine::Vim`]) that turns keys and the
//! editor's text into [`engine::Effect`]s, and the GPUI adapter that feeds it keystrokes and
//! applies what comes out to the editor (`editor::vim_keys`).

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
pub mod search;
pub mod syntax;
pub mod text;
pub mod textobj;

#[cfg(test)]
mod tests;

pub use engine::{Ctx, Effect, ExEffect, Highlight, Mode, Scroll, Status, View, Vim, diff};
pub use keys::Key;

/// Whether Vim mode runs this Ex command line (`w`, `noh`, `m .+1`); the Neovim import
/// (V-02) asks before it writes `:x<CR>` into a mapping.
pub fn ex_ok(line: &str) -> bool {
    ex::parse(line).is_ok()
}
