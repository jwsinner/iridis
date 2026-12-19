//! Theme: the design system's palettes and fonts (ADR 0451, 0452), from the settings file's
//! appearance keys; light/dark/system from the palette.

use gpui_kit::*;

/// Apply the startup theme and fonts (one small settings read; ADR 0452 measures it).
pub fn init(cx: &mut App) {
    let appearance = crate::settings::Settings::load().appearance;
    crate::design::init(appearance, cx);
}

/// Switch between light and dark (remembered).
pub fn toggle(_window: &mut Window, cx: &mut App) {
    crate::design::toggle(cx);
}
