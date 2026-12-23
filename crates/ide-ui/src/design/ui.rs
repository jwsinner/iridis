//! Shared pieces of chrome, built only from tokens (ADR 0451). Each returns a plain element
//! the caller extends (`.child`, `.on_click`); none allocates beyond what it is given.

use gpui_kit::component::Icon;
use gpui_kit::{
    App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
};

use super::{Palette, TypeScale as _, colors, icon, radius, size, space};

/// The tone of a banner, badge or status text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Done, passed, found.
    Success,
    /// Needs attention.
    Warning,
    /// Failed, destructive.
    Danger,
}

impl Tone {
    /// The tone's text and icon colour.
    pub fn fg(self, cx: &App) -> Hsla {
        let p = colors(cx);
        match self {
            Tone::Success => p.success,
            Tone::Warning => p.warning,
            Tone::Danger => p.danger,
        }
    }

    /// The tone's translucent background.
    pub fn tint(self, cx: &App) -> Hsla {
        let p = colors(cx);
        match self {
            Tone::Success => p.success_tint,
            Tone::Warning => p.warning_tint,
            Tone::Danger => p.danger_tint,
        }
    }
}

/// A panel's header bar: the tab strip's height, the title as a section label, then the
/// caller's actions (pushed to the end with [`spacer`]).
pub fn panel_header(cx: &App) -> Div {
    let p = colors(cx);
    div()
        .h(size::TAB_STRIP)
        .flex_none()
        .flex()
        .items_center()
        .gap(space::S1)
        .px(space::S3)
        .border_b_1()
        .border_color(p.border)
        .text_label()
        .text_color(p.text_muted)
}

/// Fills the free space in a row of a flex container.
pub fn spacer() -> Div {
    div().flex_1().min_w_0()
}

/// A square icon button for toolbars and headers: muted until hovered, the hover fill a
/// rounded square, a tooltip naming it (with its shortcut).
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let p = colors(cx);
    let (hover, pressed, fg, muted) = (p.hover, p.pressed, p.text, p.text_muted);
    let tooltip: SharedString = tooltip.into();
    div()
        .id(id)
        .size(size::ICON_BUTTON)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .cursor_pointer()
        .text_color(muted)
        .hover(move |s| s.bg(hover).text_color(fg))
        .active(move |s| s.bg(pressed))
        .child(Icon::new(icon).size(icon::MD))
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
        })
}

/// A footer that keeps a view's primary actions visible: it never scrolls with the content
/// above it (put the content in a `flex_1().min_h_0()` scroll area). Actions sit at the end,
/// the primary one last (macOS and Windows both put the default button at the trailing edge).
pub fn footer(cx: &App) -> Div {
    let p = colors(cx);
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_end()
        .gap(space::S2)
        .px(space::S3)
        .py(space::S2)
        .bg(p.panel)
        .border_t_1()
        .border_color(p.border)
        .text_ui()
}

/// A full-width banner (trust, toolchain, conflicts): the tone's tint, an icon, then the
/// caller's text and actions.
pub fn banner(tone: Tone, icon_name: impl Into<Icon>, cx: &App) -> Div {
    let p = colors(cx);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(space::S2)
        .px(space::S4)
        .py(space::S2)
        .bg(Palette::over(tone.tint(cx), p.panel))
        .border_b_1()
        .border_color(p.border)
        .text_ui()
        .text_color(p.text)
        .child(
            Icon::new(icon_name)
                .size(icon::MD)
                .flex_none()
                .text_color(tone.fg(cx)),
        )
}

/// A keyboard shortcut chip (`⌘P`, `Ctrl+P`).
pub fn kbd(label: impl Into<SharedString>, cx: &App) -> Div {
    let p = colors(cx);
    div()
        .flex_none()
        .px(space::S1)
        .rounded(radius::XS)
        .bg(p.chip)
        .text_caption()
        .text_color(p.text_muted)
        .child(label.into())
}

/// A small pill badge (counts, "syntactic", "deps").
pub fn badge(label: impl Into<SharedString>, tone: Option<Tone>, cx: &App) -> Div {
    let p = colors(cx);
    let (bg, fg) = match tone {
        Some(t) => (t.tint(cx), t.fg(cx)),
        None => (p.chip, p.text_muted),
    };
    div()
        .flex_none()
        .px(space::S1_5)
        .rounded(radius::FULL)
        .bg(bg)
        .text_caption()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.into())
}

/// An empty or idle state: a large muted icon, a title and a line of help, centred.
pub fn empty_state(
    icon_name: impl Into<Icon>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &App,
) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(empty_state_content(icon_name, title, body, cx))
}

/// [`empty_state`]'s icon, title and text at their own size (a caller that fits it to a short
/// box measures this; DBG-14, ADR 0763).
pub fn empty_state_content(
    icon_name: impl Into<Icon>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let p = colors(cx);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(space::S2)
        .p(space::S8)
        .text_center()
        .child(
            Icon::new(icon_name)
                .size(icon::LG)
                .text_color(p.text_subtle),
        )
        .child(div().text_title().text_color(p.text).child(title.into()))
        .child(
            div()
                .max_w(gpui_kit::rems(24.))
                .text_ui()
                .text_color(p.text_muted)
                .child(body.into()),
        )
}

/// A dock panel's empty state (ADR 1043): [`empty_state`]'s icon, title and one line of help
/// with the next action under it, centred, with padding that fits the 220 px dock. `action`
/// is a button (its label names the action) or a key hint.
pub fn dock_empty_state(
    icon_name: impl Into<Icon>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    action: Option<gpui_kit::AnyElement>,
    cx: &App,
) -> Div {
    let p = colors(cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::S2)
        .p(space::S4)
        .text_center()
        .child(
            Icon::new(icon_name)
                .size(icon::LG)
                .text_color(p.text_subtle),
        )
        .child(div().text_title().text_color(p.text).child(title.into()))
        .child(
            div()
                .max_w(gpui_kit::rems(32.))
                .text_ui()
                .text_color(p.text_muted)
                .child(body.into()),
        )
        .children(action.map(|a| div().pt(space::S1).child(a)))
}

/// An empty state on one row (the title, then a short hint cut to fit), for a box too
/// short for [`empty_state`].
pub fn empty_state_row(
    icon_name: impl Into<Icon>,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let p = colors(cx);
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(space::S3)
        .child(
            div()
                .h(size::ROW)
                .min_w_0()
                .flex()
                .items_center()
                .gap(space::S1_5)
                .text_ui()
                .child(
                    Icon::new(icon_name)
                        .size(icon::SM)
                        .flex_none()
                        .text_color(p.text_subtle),
                )
                .child(div().flex_none().text_color(p.text).child(title.into()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_muted)
                        .child(hint.into()),
                ),
        )
}

/// A section label inside a panel or page ("Found", "Installed").
pub fn section_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_label()
        .text_color(colors(cx).text_muted)
        .child(text.into())
}
