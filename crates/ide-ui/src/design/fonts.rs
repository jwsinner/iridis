//! Fonts per OS, and the user's font settings (B-07; ADR 0452).
//!
//! - **macOS:** the system UI font (`.SystemUIFont`, which GPUI maps to
//!   `.AppleSystemUIFont`: SF Pro, never bundled) and, for code, the system monospaced font
//!   (`.AppleSystemUIFontMonospaced`: SF Mono), else SF Mono if the user installed it, else
//!   Menlo.
//! - **Windows:** Segoe UI Variable (Windows 11), else Segoe UI; Cascadia Mono, else
//!   Consolas.
//! - **Linux:** unchanged: gpui-kit's resolution of `.SystemUIFont` and its monospace
//!   default, so no extra font lookup is added to the Linux start path.
//!
//! A family is "installed" when resolving it gives a different font than resolving a family
//! that cannot exist (gpui-kit's own probe; one lookup each, no enumeration of the system's
//! fonts). A family the user names that is not installed is ignored with a warning: GPUI
//! panics laying out text in a family it cannot find.

use gpui_kit::{App, SharedString, font};

/// Default UI text size (px): macOS body text and IntelliJ's default.
pub const DEFAULT_UI_SIZE: f32 = 13.;
/// Default code size (px).
pub const DEFAULT_CODE_SIZE: f32 = 13.;
/// The UI size range the setting and the zoom commands accept.
pub const UI_SIZE_RANGE: (f32, f32) = (10., 22.);
/// The code size range.
pub const CODE_SIZE_RANGE: (f32, f32) = (8., 32.);

/// The window's rem for a UI text size: the type scale is in rems with 13 px text at a
/// 16 px rem (gpui-kit's widgets are designed for a 16 px rem).
pub fn rem_for_ui_size(ui_size: f32) -> f32 {
    16. * ui_size / DEFAULT_UI_SIZE
}

/// UI families tried in order on this OS (empty: keep gpui-kit's default).
pub fn ui_candidates() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &[".SystemUIFont"]
    } else if cfg!(target_os = "windows") {
        &["Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI"]
    } else {
        &[]
    }
}

/// Code families tried in order on this OS (empty: keep gpui-kit's default).
pub fn code_candidates() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &[".AppleSystemUIFontMonospaced", "SF Mono", "Menlo"]
    } else if cfg!(target_os = "windows") {
        &["Cascadia Mono", "Consolas"]
    } else {
        &[]
    }
}

/// A family nothing installs: what it resolves to is the text system's fallback.
const MISSING: &str = "iridis-font-that-is-not-installed";

/// Whether `family` resolves to a font of its own.
pub fn installed(cx: &App, family: &str) -> bool {
    if family == ".SystemUIFont" {
        return true;
    }
    let ts = cx.text_system();
    ts.resolve_font(&font(family)) != ts.resolve_font(&font(MISSING))
}

/// The first installed of `user` (if set) and `candidates`; `None` keeps the default.
pub fn pick(cx: &App, user: Option<&str>, candidates: &[&'static str]) -> Option<SharedString> {
    if let Some(u) = user.filter(|u| !u.trim().is_empty()) {
        if installed(cx, u) {
            return Some(SharedString::from(u.to_owned()));
        }
        log::warn!("font family {u:?} is not installed; using the default");
    }
    candidates
        .iter()
        .find(|f| installed(cx, f))
        .map(|f| SharedString::new_static(f))
}

/// Clamps a size setting into `range`.
pub fn clamp(size: f32, range: (f32, f32)) -> f32 {
    if size.is_finite() {
        size.clamp(range.0, range.1)
    } else {
        range.0.max(DEFAULT_UI_SIZE.min(range.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ui_size_keeps_gpui_kits_rem() {
        assert_eq!(rem_for_ui_size(DEFAULT_UI_SIZE), 16.);
        assert!(rem_for_ui_size(15.) > 18.);
    }

    #[test]
    fn sizes_are_clamped() {
        assert_eq!(clamp(4., UI_SIZE_RANGE), 10.);
        assert_eq!(clamp(99., CODE_SIZE_RANGE), 32.);
        assert_eq!(clamp(f32::NAN, UI_SIZE_RANGE), 13.);
    }

    #[test]
    fn linux_adds_no_font_lookups() {
        if cfg!(target_os = "linux") {
            assert!(ui_candidates().is_empty() && code_candidates().is_empty());
        }
    }
}
