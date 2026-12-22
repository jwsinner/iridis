//! Theme: the design system's palettes and fonts (ADR 0451, 0452), from the settings file's
//! appearance keys; light/dark/system from the palette.

use gpui_kit::*;

/// Apply the startup theme and fonts (one small settings read; ADR 0452 measures it).
pub fn init(cx: &mut App) {
    let settings = crate::settings::Settings::load();
    // The same read decides whether the first-run sheet is due (F-05a; ADR 0634).
    crate::whats_new::init(settings.whats_new_seen.as_deref());
    crate::design::init(settings.appearance, cx);
}

/// Switch between light and dark (remembered).
pub fn toggle(_window: &mut Window, cx: &mut App) {
    crate::design::toggle(cx);
}
