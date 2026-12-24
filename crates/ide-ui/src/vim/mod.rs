//! Vim mode (V-01; ADRs 0670-0689): a pure engine ([`engine::Vim`]) that turns keys and the
//! editor's text into [`engine::Effect`]s, and the GPUI adapter that feeds it keystrokes and
//! applies what comes out to the editor (`editor::vim_keys`).

mod cmdline;
pub mod engine;
pub mod events;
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

pub use engine::{
    Ctx, Effect, ExEffect, Highlight, Mode, Scroll, Status, View, Vim, diff, narrow_edit,
};
pub use keys::Key;

/// Whether Vim mode runs this Ex command line (`w`, `noh`, `m .+1`); the Neovim import
/// (V-02) asks before it writes `:x<CR>` into a mapping.
pub fn ex_ok(line: &str) -> bool {
    ex::parse(line).is_ok()
}

/// The notice when a HEEx comment toggle left lines holding `--%>` alone: HEEx comments
/// don't nest, so such a line can't be wrapped (hardening R, ADR 1198).
pub fn heex_stuck_notice(lines: usize) -> String {
    if lines == 1 {
        "1 line holds --%> and stays as it is: HEEx comments don't nest".to_owned()
    } else {
        format!("{lines} lines hold --%> and stay as they are: HEEx comments don't nest")
    }
}

/// The error when a keystroke's replay reaches the step cap: a recursive macro that nothing
/// in it ends (`qaqqa…@aq@a` with no failing command; hardening R, ADR 1195).
pub const RUNAWAY_MACRO: &str =
    "Macro stopped after 200,000 steps: nothing in it failed, so it would not end";
