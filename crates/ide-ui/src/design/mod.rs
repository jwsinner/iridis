//! Iridis's design system (U-01, B-07; ADRs 0450–0453): tokens every view draws from, the
//! light and dark palettes projected onto gpui-kit's theme, fonts per OS, and the shared
//! pieces of chrome (panel headers, icon buttons, footers, banners).
//!
//! How to use it is in `docs/design/README.md`. In short: colours come from
//! [`colors`] (or the gpui-kit theme roles it fills in), sizes from [`tokens`], text sizes
//! from [`TypeScale`]; a test fails on literal colours and sizes in views
//! ([`lint`]).

#[cfg(test)]
mod contrast;
pub mod fonts;
#[cfg(test)]
mod lint;
pub mod palette;
pub mod tokens;
pub mod typography;
pub mod ui;

pub use palette::Palette;
pub use tokens::{icon, opacity, radius, size, space};
pub use typography::TypeScale;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, SharedString, Window, px};

use crate::settings::{Appearance, ThemePref};

/// The active palette and appearance settings.
struct Design {
    palette: Palette,
    appearance: Appearance,
    /// gpui-kit's resolved code family before any setting, restored when the setting goes.
    default_code: SharedString,
    /// A UI family other than gpui-kit's default is on the theme.
    ui_overridden: bool,
}

impl Global for Design {}

/// The active theme's colour roles.
pub fn colors(cx: &App) -> &Palette {
    &cx.global::<Design>().palette
}

/// The theme preference in effect: the setting, or the OS default (follow the system on
/// macOS and Windows; dark on Linux, where the appearance is often not reported).
pub fn theme_pref(cx: &App) -> ThemePref {
    cx.try_global::<Design>()
        .and_then(|d| d.appearance.theme)
        .unwrap_or(if cfg!(target_os = "linux") {
            ThemePref::Dark
        } else {
            ThemePref::System
        })
}

/// The mode for `pref`; the OS is asked only when the preference is System.
fn mode_for(pref: ThemePref, cx: &App) -> ThemeMode {
    match pref {
        ThemePref::Light => ThemeMode::Light,
        ThemePref::Dark => ThemeMode::Dark,
        ThemePref::System => cx.window_appearance().into(),
    }
}

/// Applies the startup appearance (before the first window opens).
pub fn init(appearance: Appearance, cx: &mut App) {
    cx.set_global(Design {
        palette: Palette::dark(),
        appearance,
        default_code: SharedString::default(),
        ui_overridden: false,
    });
    let mode = mode_for(theme_pref(cx), cx);
    set_mode(mode, cx);
    cx.global_mut::<Design>().default_code = cx.global::<Theme>().mono_font_family.clone();
    apply_fonts(cx);
}

/// Switches to `mode` and projects its palette onto the theme.
/// The cursor line's shade over the editor background (black; dark and light themes).
const ACTIVE_LINE_DARK: f32 = 0.24;
const ACTIVE_LINE_LIGHT: f32 = 0.04;

pub fn set_mode(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    let palette = if mode.is_dark() {
        Palette::dark()
    } else {
        Palette::light()
    };
    cx.global_mut::<Design>().palette = palette;
    Theme::update(cx, |t| {
        palette.apply(&mut t.colors);
        t.radius = radius::MD;
        t.radius_lg = radius::LG;
        // Panels are flat; only floating surfaces carry a shadow (Elevation).
        t.shadow = true;
        let mut hl = (*t.highlight_theme).clone();
        hl.style.editor_background = Some(palette.editor);
        hl.style.editor_gutter_background = Some(palette.editor);
        // The cursor's line is a translucent shade (the stock theme's is opaque) so a row
        // band under it still shows: the debugger's execution line (DBG-10, ADR 0552). The
        // alphas give the stock look over the editor background.
        hl.style.editor_active_line = Some(gpui_kit::black().opacity(if palette.dark {
            ACTIVE_LINE_DARK
        } else {
            ACTIVE_LINE_LIGHT
        }));
        t.highlight_theme = std::sync::Arc::new(hl);
    });
}

/// Light ⇄ dark, remembered as the setting.
pub fn toggle(cx: &mut App) {
    let next = if cx.global::<gpui_kit::component::Theme>().is_dark() {
        ThemePref::Light
    } else {
        ThemePref::Dark
    };
    set_pref(next, cx);
}

/// Sets and saves the theme preference, and applies it.
pub fn set_pref(pref: ThemePref, cx: &mut App) {
    cx.global_mut::<Design>().appearance.theme = Some(pref);
    let mode = mode_for(pref, cx);
    set_mode(mode, cx);
    cx.background_executor()
        .spawn(
            async move { crate::settings::Settings::update(|s| s.appearance.theme = Some(pref)) },
        )
        .detach();
}

/// The OS appearance changed: follow it if the preference is System.
pub fn system_appearance_changed(window: &mut Window, cx: &mut App) {
    if theme_pref(cx) == ThemePref::System {
        let mode: ThemeMode = window.appearance().into();
        if mode.is_dark() != cx.global::<Theme>().is_dark() {
            set_mode(mode, cx);
        }
    }
}

/// Applies a changed settings file's appearance (live: the settings file was saved).
pub fn reload(appearance: Appearance, cx: &mut App) {
    let theme_changed = cx.global::<Design>().appearance.theme != appearance.theme;
    cx.global_mut::<Design>().appearance = appearance;
    if theme_changed {
        let mode = mode_for(theme_pref(cx), cx);
        set_mode(mode, cx);
    }
    apply_fonts(cx);
}

/// UI and code sizes in effect.
pub fn font_sizes(cx: &App) -> (f32, f32) {
    let a = &cx.global::<Design>().appearance;
    (
        fonts::clamp(
            a.ui_font_size.unwrap_or(fonts::DEFAULT_UI_SIZE),
            fonts::UI_SIZE_RANGE,
        ),
        fonts::clamp(
            a.code_font_size.unwrap_or(fonts::DEFAULT_CODE_SIZE),
            fonts::CODE_SIZE_RANGE,
        ),
    )
}

/// Zoom: `step` px on both sizes (0 resets them), saved as the settings.
pub fn zoom(step: f32, cx: &mut App) {
    let (ui, code) = font_sizes(cx);
    let (ui, code) = if step == 0. {
        (None, None)
    } else {
        (
            Some(fonts::clamp(ui + step, fonts::UI_SIZE_RANGE)),
            Some(fonts::clamp(code + step, fonts::CODE_SIZE_RANGE)),
        )
    };
    let a = &mut cx.global_mut::<Design>().appearance;
    a.ui_font_size = ui;
    a.code_font_size = code;
    apply_fonts(cx);
    cx.background_executor()
        .spawn(async move {
            crate::settings::Settings::update(|s| {
                s.appearance.ui_font_size = ui;
                s.appearance.code_font_size = code;
            })
        })
        .detach();
}

/// Applies the font families and sizes: the OS defaults, or the user's (ADR 0452).
pub fn apply_fonts(cx: &mut App) {
    let a = cx.global::<Design>().appearance.clone();
    let ui = fonts::pick(cx, a.ui_font_family.as_deref(), fonts::ui_candidates());
    let code = fonts::pick(cx, a.code_font_family.as_deref(), fonts::code_candidates());
    let (ui_size, code_size) = font_sizes(cx);
    let d = cx.global_mut::<Design>();
    let default_code = d.default_code.clone();
    // Leave gpui-kit's resolved default alone unless a family was set before.
    let reset_ui = std::mem::replace(&mut d.ui_overridden, ui.is_some());
    // At startup with no font settings nothing changes: skip the theme update (and its
    // window refresh) altogether.
    {
        let t = cx.global::<Theme>();
        let code_family = code.as_ref().unwrap_or(&default_code);
        if ui.is_none()
            && !reset_ui
            && &t.mono_font_family == code_family
            && t.font_size == px(fonts::rem_for_ui_size(ui_size))
            && t.mono_font_size == px(code_size)
        {
            return;
        }
    }
    Theme::update(cx, |t| {
        match ui {
            Some(ui) => t.font_family = ui,
            // `.SystemUIFont` is gpui-kit's default; it resolves it to an installed family.
            None if reset_ui => t.font_family = SharedString::new_static(".SystemUIFont"),
            None => {}
        }
        t.mono_font_family = code.unwrap_or(default_code);
        t.font_size = px(fonts::rem_for_ui_size(ui_size));
        t.mono_font_size = px(code_size);
    });
}
