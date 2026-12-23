//! Colour roles for the light and dark themes (ADR 0451), and their projection onto
//! gpui-kit's theme so its widgets (buttons, inputs, menus, dialogs, scroll bars) and our
//! views draw from the same roles.
//!
//! Neutral, slightly cool greys and one blue accent, in the manner of IntelliJ's New UI and
//! Xcode: panels a step lighter than the editor in dark (a step darker in light), hairline
//! dividers, the accent kept for the primary action, focus and the focused selection. Status
//! colours are tuned to be readable as text on every surface (WCAG AA, checked by
//! [`super::contrast`]'s tests), so a view may use them for text or icons alike.

use gpui_kit::component::ThemeColor;
use gpui_kit::{Hsla, rgb};

/// One theme's colour roles. Views read them through [`super::colors`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Dark theme.
    pub dark: bool,
    /// The editor and other document surfaces (diff, terminal).
    pub editor: Hsla,
    /// Tool panels: sidebar, bottom dock, tab strip.
    pub panel: Hsla,
    /// The unified title bar / toolbar and the status bar.
    pub chrome: Hsla,
    /// Floating surfaces: popovers, palette, menus, dialogs.
    pub raised: Hsla,
    /// Sunken fields: inputs, code chips.
    pub inset: Hsla,
    /// Dividers between panels and outlines of cards and tables.
    pub border: Hsla,
    /// Input and control outlines (a step stronger than [`Palette::border`]).
    pub border_strong: Hsla,
    /// Primary text.
    pub text: Hsla,
    /// Secondary text: details, inactive tabs, section labels. AA on every surface.
    pub text_muted: Hsla,
    /// Disabled and placeholder text (exempt from AA, kept above 2.5:1).
    pub text_subtle: Hsla,
    /// Text on the accent (primary buttons).
    pub text_on_accent: Hsla,
    /// Links and accent-coloured text.
    pub link: Hsla,
    /// The accent: primary buttons, the focused selection's edge, indicators.
    pub accent: Hsla,
    /// The accent, hovered.
    pub accent_hover: Hsla,
    /// The accent, pressed.
    pub accent_active: Hsla,
    /// The keyboard focus ring (3:1 against every surface, WCAG 1.4.11).
    pub focus: Hsla,
    /// Row and button hover (translucent: works on any surface).
    pub hover: Hsla,
    /// Pressed rows and buttons (translucent).
    pub pressed: Hsla,
    /// The selected row in a focused list.
    pub selected: Hsla,
    /// The selected row in a list without focus, and the active tab of an inactive group.
    pub selected_inactive: Hsla,
    /// Success: passed tests, a found toolchain.
    pub success: Hsla,
    /// Warning: restricted mode, stale results.
    pub warning: Hsla,
    /// Danger: failures, errors, destructive actions.
    pub danger: Hsla,
    /// Information: running, progress.
    pub info: Hsla,
    /// Background tint of a success banner (translucent).
    pub success_tint: Hsla,
    /// Background tint of a warning banner (translucent).
    pub warning_tint: Hsla,
    /// Background tint of a danger banner (translucent).
    pub danger_tint: Hsla,
    /// Background tint of an information banner (translucent).
    pub info_tint: Hsla,
    /// Neutral chip / code background (translucent).
    pub chip: Hsla,
}

/// The tint alpha of banners over a panel (tested for contrast).
pub const TINT_ALPHA: f32 = 0.10;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn ca(hex: u32, alpha: f32) -> Hsla {
    let mut h: Hsla = rgb(hex).into();
    h.a = alpha;
    h
}

/// The supervision graph's metric ramp (E-06, ADR 0727): five steps from low to high, a
/// sequential cool-to-warm ramp that reads on both themes' cards and stays distinct from the
/// status colours where it matters (the top step is redder than `warning`, the bottom one
/// bluer than `info`). Lightness rises with the value in dark, falls with it in light.
pub fn heat(dark: bool) -> [Hsla; 5] {
    if dark {
        [
            c(0x3F5F96),
            c(0x2F8C9A),
            c(0x7FAE4A),
            c(0xDDA03C),
            c(0xEE5F55),
        ]
    } else {
        [
            c(0xA9C5EE),
            c(0x63B5BF),
            c(0x93BF4E),
            c(0xE59A2E),
            c(0xD3443B),
        ]
    }
}

impl Palette {
    /// The dark theme.
    pub fn dark() -> Palette {
        let (success, warning, danger, info) = (0x6CC072, 0xE3A843, 0xFA8C86, 0x68AFF7);
        Palette {
            dark: true,
            editor: c(0x1E1F22),
            panel: c(0x2A2C30),
            chrome: c(0x2A2C30),
            raised: c(0x313338),
            inset: c(0x1E1F22),
            border: c(0x3A3C41),
            border_strong: c(0x51545A),
            text: c(0xDFE1E5),
            text_muted: c(0xA7AAB1),
            text_subtle: c(0x767A82),
            text_on_accent: c(0xFFFFFF),
            link: c(0x82B0FA),
            accent: c(0x2F6BE3),
            accent_hover: c(0x2964D8),
            accent_active: c(0x245AC4),
            focus: c(0x4C88F2),
            hover: ca(0xFFFFFF, 0.06),
            pressed: ca(0xFFFFFF, 0.10),
            selected: c(0x253B64),
            selected_inactive: c(0x3A3D42),
            success: c(success),
            warning: c(warning),
            danger: c(danger),
            info: c(info),
            success_tint: ca(success, TINT_ALPHA),
            warning_tint: ca(warning, TINT_ALPHA),
            danger_tint: ca(danger, TINT_ALPHA),
            info_tint: ca(info, TINT_ALPHA),
            chip: ca(0xFFFFFF, 0.08),
        }
    }

    /// The light theme.
    pub fn light() -> Palette {
        let (success, warning, danger, info) = (0x18702F, 0x845200, 0xB72A26, 0x1B5BB5);
        Palette {
            dark: false,
            editor: c(0xFFFFFF),
            panel: c(0xF7F8FA),
            chrome: c(0xF0F1F3),
            raised: c(0xFFFFFF),
            inset: c(0xFFFFFF),
            border: c(0xDFE1E5),
            border_strong: c(0xC4C7CE),
            text: c(0x1F2023),
            text_muted: c(0x585C64),
            text_subtle: c(0x8E929A),
            text_on_accent: c(0xFFFFFF),
            link: c(0x2257C4),
            accent: c(0x2F6AE0),
            accent_hover: c(0x2961D4),
            accent_active: c(0x2257C4),
            focus: c(0x3D7BF0),
            hover: ca(0x000000, 0.05),
            pressed: ca(0x000000, 0.09),
            selected: c(0xD8E5FF),
            selected_inactive: c(0xE4E6EA),
            success: c(success),
            warning: c(warning),
            danger: c(danger),
            info: c(info),
            success_tint: ca(success, TINT_ALPHA),
            warning_tint: ca(warning, TINT_ALPHA),
            danger_tint: ca(danger, TINT_ALPHA),
            info_tint: ca(info, TINT_ALPHA),
            chip: ca(0x000000, 0.06),
        }
    }

    /// `over` drawn on `under` (alpha compositing, for translucent roles).
    pub fn over(over: Hsla, under: Hsla) -> Hsla {
        under.blend(over)
    }

    /// Projects the roles onto gpui-kit's theme colours. Every field is set, so nothing of
    /// the stock shadcn theme shows through.
    pub fn apply(&self, t: &mut ThemeColor) {
        let p = self;
        let hover_panel = Self::over(p.hover, p.panel);
        let secondary = Self::over(p.chip, p.panel);
        // Text on a status-coloured fill: the status colours are light in dark and dark in
        // light, so the opposite neutral.
        let on = |_: Hsla| if p.dark { c(0x1E1F22) } else { c(0xFFFFFF) };
        // Surfaces.
        t.background = p.editor;
        t.foreground = p.text;
        t.border = p.border;
        t.input = p.border_strong;
        t.ring = p.focus;
        t.caret = p.text;
        t.selection = if p.dark {
            ca(0x3D7BF0, 0.35)
        } else {
            ca(0x3D7BF0, 0.25)
        };
        t.overlay = ca(0x000000, if p.dark { 0.45 } else { 0.25 });
        t.window_border = p.border;
        t.muted = secondary;
        t.muted_foreground = p.text_muted;
        t.accent = hover_panel;
        t.accent_foreground = p.text;
        t.popover = p.raised;
        t.popover_foreground = p.text;
        t.accordion = p.panel;
        t.group_box = p.panel;
        t.group_box_foreground = p.text;
        t.description_list_label = p.panel;
        t.description_list_label_foreground = p.text_muted;
        t.skeleton = secondary;
        // Accent and buttons.
        t.primary = p.accent;
        t.primary_hover = p.accent_hover;
        t.primary_active = p.accent_active;
        t.primary_foreground = p.text_on_accent;
        t.secondary = secondary;
        t.secondary_hover = Self::over(p.hover, secondary);
        t.secondary_active = Self::over(p.pressed, secondary);
        t.secondary_foreground = p.text;
        t.button = p.raised;
        t.button_hover = Self::over(p.hover, p.raised);
        t.button_active = Self::over(p.pressed, p.raised);
        t.button_foreground = p.text;
        t.button_primary = p.accent;
        t.button_primary_hover = p.accent_hover;
        t.button_primary_active = p.accent_active;
        t.button_primary_foreground = p.text_on_accent;
        t.button_secondary = secondary;
        t.button_secondary_hover = t.secondary_hover;
        t.button_secondary_active = t.secondary_active;
        t.button_secondary_foreground = p.text;
        for (bg, hover, active, fg, role) in [
            (
                &mut t.button_danger,
                &mut t.button_danger_hover,
                &mut t.button_danger_active,
                &mut t.button_danger_foreground,
                p.danger,
            ),
            (
                &mut t.button_success,
                &mut t.button_success_hover,
                &mut t.button_success_active,
                &mut t.button_success_foreground,
                p.success,
            ),
            (
                &mut t.button_warning,
                &mut t.button_warning_hover,
                &mut t.button_warning_active,
                &mut t.button_warning_foreground,
                p.warning,
            ),
            (
                &mut t.button_info,
                &mut t.button_info_hover,
                &mut t.button_info_active,
                &mut t.button_info_foreground,
                p.info,
            ),
        ] {
            *bg = role;
            *hover = Self::over(p.hover, role);
            *active = Self::over(p.pressed, role);
            *fg = on(role);
        }
        // Status roles, readable as text.
        for (base, hover, active, fg, role) in [
            (
                &mut t.danger,
                &mut t.danger_hover,
                &mut t.danger_active,
                &mut t.danger_foreground,
                p.danger,
            ),
            (
                &mut t.success,
                &mut t.success_hover,
                &mut t.success_active,
                &mut t.success_foreground,
                p.success,
            ),
            (
                &mut t.warning,
                &mut t.warning_hover,
                &mut t.warning_active,
                &mut t.warning_foreground,
                p.warning,
            ),
            (
                &mut t.info,
                &mut t.info_hover,
                &mut t.info_active,
                &mut t.info_foreground,
                p.info,
            ),
        ] {
            *base = role;
            *hover = Self::over(p.hover, role);
            *active = Self::over(p.pressed, role);
            *fg = on(role);
        }
        t.link = p.link;
        t.link_hover = p.link;
        t.link_active = p.accent_active;
        t.drag_border = p.accent;
        t.drop_target = p.accent.alpha(0.2);
        t.progress_bar = p.accent;
        t.slider_bar = p.accent;
        t.slider_thumb = c(0xFFFFFF);
        t.switch = p.border_strong;
        t.switch_thumb = c(0xFFFFFF);
        // Lists and tables.
        t.list = p.panel;
        t.list_even = p.panel;
        t.list_head = p.panel;
        t.list_hover = hover_panel;
        t.list_active = p.selected;
        t.list_active_border = p.selected;
        t.list_highlight_foreground = p.link;
        t.table = p.editor;
        t.table_even = p.editor;
        t.table_head = p.panel;
        t.table_head_foreground = p.text_muted;
        t.table_foot = p.panel;
        t.table_foot_foreground = p.text_muted;
        t.table_hover = Self::over(p.hover, p.editor);
        t.table_active = p.selected;
        t.table_active_border = p.selected;
        t.table_row_border = p.border;
        // Shell.
        t.sidebar = p.panel;
        t.sidebar_foreground = p.text;
        t.sidebar_border = p.border;
        t.sidebar_accent = hover_panel;
        t.sidebar_accent_foreground = p.text;
        t.sidebar_primary = p.accent;
        t.sidebar_primary_foreground = p.text_on_accent;
        t.tab_bar = p.panel;
        t.tab_bar_segmented = secondary;
        t.tab = p.panel;
        t.tab_foreground = p.text_muted;
        t.tab_active = p.editor;
        t.tab_active_foreground = p.text;
        t.title_bar = p.chrome;
        t.title_bar_border = p.border;
        t.status_bar = p.chrome;
        t.status_bar_border = p.border;
        t.scrollbar = ca(0x000000, 0.0);
        t.scrollbar_thumb = if p.dark {
            ca(0xFFFFFF, 0.22)
        } else {
            ca(0x000000, 0.22)
        };
        t.scrollbar_thumb_hover = if p.dark {
            ca(0xFFFFFF, 0.36)
        } else {
            ca(0x000000, 0.36)
        };
        // Named hues (charts, badges, syntax-ish uses), text-safe.
        t.red = p.danger;
        t.red_light = p.danger_tint;
        t.green = p.success;
        t.green_light = p.success_tint;
        t.yellow = p.warning;
        t.yellow_light = p.warning_tint;
        t.blue = p.link;
        t.blue_light = p.info_tint;
        t.magenta = if p.dark { c(0xC994F0) } else { c(0x8A3DB8) };
        t.magenta_light = t.magenta.alpha(TINT_ALPHA);
        t.cyan = if p.dark { c(0x4FC1C9) } else { c(0x0B7480) };
        t.cyan_light = t.cyan.alpha(TINT_ALPHA);
        t.chart_1 = p.link;
        t.chart_2 = p.success;
        t.chart_3 = p.warning;
        t.chart_4 = t.magenta;
        t.chart_5 = t.cyan;
        t.chart_bullish = p.success;
        t.chart_bearish = p.danger;
        t.chart_grid = p.border;
    }
}
