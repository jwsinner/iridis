//! Spacing, sizes, radii, icon sizes and elevation (ADR 0451).
//!
//! Lengths that should grow with the UI font size are [`Rems`]: the window's rem is set from
//! the UI font size (gpui-component sets it from `Theme::font_size`), so at the default 13 px
//! UI text 1 rem is 16 px and every value below is its pixel size at that default. Radii and
//! hairlines are [`Pixels`]: they stay crisp at any size.
//!
//! The spacing scale is the 4 px grid IntelliJ's New UI, Fluent 2 and macOS all use. GPUI's
//! tailwind-style helpers (`p_1`, `gap_2`, `px_3` …) are the same grid (`_1` = 4 px, `_2` =
//! 8 px, `_3` = 12 px, `_4` = 16 px), so views may use either; the token names say what a
//! value is for.

use gpui_kit::{Pixels, Rems, px, rems};

/// The 4 px spacing grid. `S2` (8 px) is the default gap between related items, `S3`
/// (12 px) the inset of a panel, `S4` (16 px) the inset of a dialog.
pub mod space {
    use super::*;
    /// 2 px: between an icon and a badge on it.
    pub const S0_5: Rems = rems(0.125);
    /// 4 px: between an icon and its label.
    pub const S1: Rems = rems(0.25);
    /// 6 px: inside a compact control.
    pub const S1_5: Rems = rems(0.375);
    /// 8 px: between related items; row insets.
    pub const S2: Rems = rems(0.5);
    /// 12 px: panel insets; between groups.
    pub const S3: Rems = rems(0.75);
    /// 16 px: dialog insets; between sections.
    pub const S4: Rems = rems(1.);
    /// 20 px.
    pub const S5: Rems = rems(1.25);
    /// 24 px: between major blocks of a page (toolchain doctor, welcome).
    pub const S6: Rems = rems(1.5);
    /// 32 px: page margins of an empty state.
    pub const S8: Rems = rems(2.);
}

/// Heights of the shell's bars and rows. Every bar's contents are centred in it.
pub mod size {
    use super::*;
    /// The unified title bar and toolbar (IntelliJ's main toolbar is 40 px; ADR 0453).
    pub const TOOLBAR: Rems = rems(2.5);
    /// Editor tab strip and every panel header (sidebar, dock), so their bottoms line up.
    pub const TAB_STRIP: Rems = rems(2.25);
    /// The status bar.
    pub const STATUS_BAR: Rems = rems(1.625);
    /// One row of a tree or list (files, tests, application, changes).
    pub const ROW: Rems = rems(1.375);
    /// A compact toolbar button or icon tab (square).
    pub const ICON_BUTTON: Rems = rems(1.625);
    /// A small icon button inside a row (close a tab, run a test).
    pub const ICON_BUTTON_SM: Rems = rems(1.125);
    /// A text control (button, input) at the default size.
    pub const CONTROL: Rems = rems(1.75);
    /// The command palette and quick open.
    pub const PALETTE_WIDTH: Rems = rems(40.);
    /// The default sidebar width (resizable).
    pub const SIDEBAR: Pixels = px(280.);
    /// The default bottom dock height (resizable).
    pub const DOCK: Pixels = px(240.);
    /// The active tab's and active icon tab's indicator.
    pub const INDICATOR: Pixels = px(2.);
    /// A status dot (unsaved tab, running process).
    pub const DOT: Rems = rems(0.5);
}

/// Icon sizes. Lucide icons are drawn on a 24 px grid with a 2 px stroke; at 16 px the
/// stroke is 1.33 px, the weight of IntelliJ's and SF Symbols' regular icons.
pub mod icon {
    use super::*;
    /// Status bar, inside rows next to small text, badges.
    pub const XS: Rems = rems(0.75);
    /// Tree rows, tabs, inline buttons.
    pub const SM: Rems = rems(0.875);
    /// Toolbar and sidebar icon tabs.
    pub const MD: Rems = rems(1.);
    /// Empty states and dialogs.
    pub const LG: Rems = rems(1.5);
    /// The welcome screen.
    pub const XL: Rems = rems(2.5);
}

/// Corner radii (pixels; they do not scale with the font).
pub mod radius {
    use super::*;
    /// Badges, keyboard shortcut chips.
    pub const XS: Pixels = px(3.);
    /// Rows, tabs' close buttons, icon buttons: the selection shape.
    pub const SM: Pixels = px(4.);
    /// Buttons, inputs, cards.
    pub const MD: Pixels = px(6.);
    /// Popovers, the palette, dialogs.
    pub const LG: Pixels = px(8.);
    /// Pill: fully round.
    pub const FULL: Pixels = px(999.);
}

/// Border widths.
pub mod border {
    use super::*;
    /// Every divider and outline.
    pub const HAIRLINE: Pixels = px(1.);
    /// The focus ring.
    pub const FOCUS: Pixels = px(2.);
}

/// Elevation: panels are flat and separated by hairlines; only things that float over the
/// window (popovers, the palette, dialogs) are raised, by a raised surface colour, a border
/// and one small shadow. No blur filters; the shadow is GPUI's analytic quad shadow, measured
/// on llvmpipe in docs/perf/u-01-design.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    /// Panels, bars, the editor.
    Flat,
    /// Menus, tooltips, the palette.
    Popover,
    /// Dialogs.
    Dialog,
}

impl Elevation {
    /// Blur radius and vertical offset of this elevation's shadow (`None` when flat).
    pub const fn shadow(self) -> Option<(Pixels, Pixels)> {
        match self {
            Elevation::Flat => None,
            Elevation::Popover => Some((px(12.), px(4.))),
            Elevation::Dialog => Some((px(24.), px(8.))),
        }
    }
}
