//! Theme: gpui-component's default dark theme at startup, light/dark toggle from the palette.

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;

/// Apply the startup theme (dark).
pub fn init(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
}

/// Switch between light and dark.
pub fn toggle(window: &mut Window, cx: &mut App) {
    let mode = if cx.theme().is_dark() {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    Theme::change(mode, Some(window), cx);
    cx.refresh_windows();
}
