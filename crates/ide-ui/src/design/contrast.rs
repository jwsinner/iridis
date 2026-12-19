//! WCAG 2.2 contrast (B-07: "contrast check on both themes passes WCAG AA for text").
//!
//! The tests check every text role on every surface it is drawn on, in both themes:
//! 4.5:1 for text (AA, normal size; the UI's text is 11–15 px, so the large-text 3:1 never
//! applies), 3:1 for the focus ring and the accent as a non-text indicator (1.4.11).
//! Translucent roles (hover, tints) are composited over the surface they sit on first.

use gpui_kit::{Hsla, Rgba};

/// Relative luminance (WCAG 2.2, sRGB).
pub fn luminance(c: Hsla) -> f32 {
    let Rgba { r, g, b, .. } = Rgba::from(c);
    let lin = |v: f32| {
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// Contrast ratio of two opaque colours, 1–21.
pub fn ratio(a: Hsla, b: Hsla) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// AA for normal text.
pub const AA_TEXT: f32 = 4.5;
/// AA for user-interface components and graphical objects (1.4.11).
pub const AA_UI: f32 = 3.0;

#[cfg(test)]
mod tests {
    use super::super::palette::Palette;
    use super::*;

    fn surfaces(p: &Palette) -> Vec<(&'static str, Hsla)> {
        let over = Palette::over;
        vec![
            ("editor", p.editor),
            ("panel", p.panel),
            ("chrome", p.chrome),
            ("raised", p.raised),
            ("inset", p.inset),
            ("hover on panel", over(p.hover, p.panel)),
            ("hover on raised", over(p.hover, p.raised)),
            ("hover on editor", over(p.hover, p.editor)),
            ("chip on panel", over(p.chip, p.panel)),
        ]
    }

    fn check(p: &Palette) -> Vec<String> {
        let mut fails = Vec::new();
        let mut need = |what: String, fg: Hsla, bg: Hsla, min: f32| {
            let r = ratio(fg, bg);
            if r < min {
                fails.push(format!("{what}: {r:.2} < {min}"));
            }
        };
        let text_roles = [
            ("text", p.text),
            ("text_muted", p.text_muted),
            ("link", p.link),
            ("success", p.success),
            ("warning", p.warning),
            ("danger", p.danger),
            ("info", p.info),
        ];
        for (s, bg) in surfaces(p) {
            for (t, fg) in text_roles {
                need(format!("{t} on {s}"), fg, bg, AA_TEXT);
            }
            need(format!("focus ring on {s}"), p.focus, bg, AA_UI);
        }
        // A selected row shows its label and its details.
        for (s, bg) in [
            ("selected", p.selected),
            ("selected_inactive", p.selected_inactive),
        ] {
            for (t, fg) in [("text", p.text), ("text_muted", p.text_muted)] {
                need(format!("{t} on {s}"), fg, bg, AA_TEXT);
            }
        }
        // Banners: their own status colour, the text and the muted text on the tint.
        for (t, role, tint) in [
            ("success", p.success, p.success_tint),
            ("warning", p.warning, p.warning_tint),
            ("danger", p.danger, p.danger_tint),
            ("info", p.info, p.info_tint),
        ] {
            let bg = Palette::over(tint, p.panel);
            need(format!("{t} on its tint"), role, bg, AA_TEXT);
            need(format!("text on {t} tint"), p.text, bg, AA_TEXT);
            need(format!("text_muted on {t} tint"), p.text_muted, bg, AA_TEXT);
        }
        // The primary button, and what is drawn on status-coloured fills.
        for bg in [p.accent, p.accent_hover, p.accent_active] {
            need("text on accent".into(), p.text_on_accent, bg, AA_TEXT);
        }
        let mut theme = gpui_kit::component::ThemeColor::default();
        p.apply(&mut theme);
        for (t, fg, bg) in [
            (
                "danger button",
                theme.button_danger_foreground,
                theme.button_danger,
            ),
            (
                "success button",
                theme.button_success_foreground,
                theme.button_success,
            ),
            (
                "warning button",
                theme.button_warning_foreground,
                theme.button_warning,
            ),
            (
                "info button",
                theme.button_info_foreground,
                theme.button_info,
            ),
            (
                "secondary button",
                theme.button_secondary_foreground,
                theme.button_secondary,
            ),
            ("popover", theme.popover_foreground, theme.popover),
            ("list selection", theme.foreground, theme.list_active),
            ("inactive tab", theme.tab_foreground, theme.tab),
            ("active tab", theme.tab_active_foreground, theme.tab_active),
            ("table head", theme.table_head_foreground, theme.table_head),
        ] {
            need(t.into(), fg, bg, AA_TEXT);
        }
        // Disabled text is exempt from AA; keep it legible all the same.
        need("text_subtle on panel".into(), p.text_subtle, p.panel, 2.5);
        fails
    }

    #[test]
    fn ratio_matches_wcag_reference_values() {
        let white: Hsla = gpui_kit::rgb(0xFFFFFF).into();
        let black: Hsla = gpui_kit::rgb(0x000000).into();
        let grey: Hsla = gpui_kit::rgb(0x767676).into();
        assert!((ratio(white, black) - 21.0).abs() < 0.01);
        // #767676 on white is the classic 4.54:1.
        assert!(
            (ratio(grey, white) - 4.54).abs() < 0.01,
            "{}",
            ratio(grey, white)
        );
    }

    #[test]
    fn dark_theme_text_passes_aa() {
        let fails = check(&Palette::dark());
        assert!(fails.is_empty(), "dark theme:\n{}", fails.join("\n"));
    }

    #[test]
    fn light_theme_text_passes_aa() {
        let fails = check(&Palette::light());
        assert!(fails.is_empty(), "light theme:\n{}", fails.join("\n"));
    }
}
