//! Shared pieces of chrome, built only from tokens (ADR 0451). Each returns a plain element
//! the caller extends (`.child`, `.on_click`); none allocates beyond what it is given.

use gpui_kit::component::Icon;
use gpui_kit::{
    App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _,
};

use super::{Palette, TypeScale as _, colors, icon, radius, size, space};

/// The tone of a banner, badge or status text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Neutral information.
    Info,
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
            Tone::Info => p.info,
            Tone::Success => p.success,
            Tone::Warning => p.warning,
            Tone::Danger => p.danger,
        }
    }

    /// The tone's translucent background.
    pub fn tint(self, cx: &App) -> Hsla {
        let p = colors(cx);
        match self {
            Tone::Info => p.info_tint,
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
    let p = colors(cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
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

/// Row styling for trees and lists: the row height, the insets, hover, and the selection
/// in the focused (accent-tinted) or unfocused (neutral) colour, rounded like IntelliJ's
/// and Xcode's selections.
pub fn row(id: impl Into<ElementId>, selected: bool, focused: bool, cx: &App) -> Stateful<Div> {
    let p = colors(cx);
    let hover = p.hover;
    let sel = if focused {
        p.selected
    } else {
        p.selected_inactive
    };
    div()
        .id(id)
        .h(size::ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(space::S1)
        .px(space::S2)
        .mx(space::S1)
        .rounded(radius::SM)
        .text_ui()
        .when(selected, move |d| d.bg(sel))
        .when(!selected, move |d| d.hover(move |s| s.bg(hover)))
}

/// A section label inside a panel or page ("Found", "Installed").
pub fn section_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_label()
        .text_color(colors(cx).text_muted)
        .child(text.into())
}

/// Makes `el` show the keyboard focus ring when `focused` (for custom focusable elements;
/// gpui-kit's controls draw their own).
pub fn focus_ring<E: gpui_kit::Styled>(el: E, focused: bool, cx: &App) -> E {
    if focused {
        el.border_2().border_color(colors(cx).focus)
    } else {
        el
    }
}
