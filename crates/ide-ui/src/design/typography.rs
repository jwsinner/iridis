//! The type scale (ADR 0451): five sizes, each with its line height, in rems so they follow
//! the UI font size setting. Pixel sizes below are at the default (13 px UI text).
//!
//! | Token | Size / line | Use |
//! |---|---|---|
//! | `text_caption` | 11 / 14 | counts, badges, timings, secondary metadata |
//! | `text_small` | 12 / 16 | status bar, hints, details beside a label, section labels |
//! | `text_ui` | 13 / 18 | the default: rows, tabs, buttons, menus, body text |
//! | `text_title` | 15 / 20 | panel and dialog titles |
//! | `text_heading` | 20 / 26 | page headings (toolchain doctor, welcome) |
//!
//! 13 px is macOS's body size and IntelliJ's default UI size; Windows' Segoe UI body is
//! 14 px at 96 dpi, but the same 13 keeps one layout on every OS (the setting scales it).
//! Weight carries hierarchy before size does: titles are semibold, section labels are
//! small and semibold in the muted colour, not upper case.

use gpui_kit::{FontWeight, Styled, rems};

/// Type scale methods for every styled element.
pub trait TypeScale: Styled + Sized {
    /// 11 / 14 px: counts, badges, timings.
    fn text_caption(self) -> Self {
        self.text_size(rems(0.6875)).line_height(rems(0.875))
    }
    /// 12 / 16 px: status bar, hints, secondary details.
    fn text_small(self) -> Self {
        self.text_size(rems(0.75)).line_height(rems(1.))
    }
    /// 13 / 18 px: the default UI text.
    fn text_ui(self) -> Self {
        self.text_size(rems(0.8125)).line_height(rems(1.125))
    }
    /// 15 / 20 px semibold: panel and dialog titles.
    fn text_title(self) -> Self {
        self.text_size(rems(0.9375))
            .line_height(rems(1.25))
            .font_weight(FontWeight::SEMIBOLD)
    }
    /// 20 / 26 px semibold: page headings.
    fn text_heading(self) -> Self {
        self.text_size(rems(1.25))
            .line_height(rems(1.625))
            .font_weight(FontWeight::SEMIBOLD)
    }
    /// A section label: small, semibold (pair with the muted colour).
    fn text_label(self) -> Self {
        self.text_small().font_weight(FontWeight::SEMIBOLD)
    }
}

impl<T: Styled> TypeScale for T {}
