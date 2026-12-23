//! Breadcrumb bar above the editor (spec C0, ST-01): file › module › function/arity ›
//! clause N of M (or describe › test in test files), from the open document's parse.
//!
//! Its own entity so a cursor move re-renders only this strip, and only when the crumbs
//! changed ([`Breadcrumbs::set`] compares first).

use crate::design::{TypeScale as _, size};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::outline::adapter::{Crumbs, DefKind};

/// The breadcrumb bar.
pub struct Breadcrumbs {
    path: SharedString,
    crumbs: Option<Crumbs>,
    labels: Vec<(SharedString, &'static str, bool)>,
}

impl Breadcrumbs {
    /// Empty bar.
    pub fn new() -> Self {
        Self {
            path: SharedString::new_static(""),
            crumbs: None,
            labels: Vec::new(),
        }
    }

    /// Shows `path` and `crumbs` (`None`: not an Elixir file, or not parsed yet). Re-renders
    /// only if something changed.
    pub fn set(&mut self, path: SharedString, crumbs: Option<Crumbs>, cx: &mut Context<Self>) {
        if self.path == path && self.crumbs == crumbs {
            return;
        }
        self.labels.clear();
        if let Some(c) = &crumbs {
            if let Some(m) = &c.module {
                self.labels.push((m.clone().into(), "M", false));
            }
            for t in &c.tests {
                self.labels.push((t.clone().into(), "t", false));
            }
            if let Some((f, kind)) = &c.function {
                let badge = match kind {
                    DefKind::Defp => "p",
                    DefKind::Defmacro | DefKind::Defmacrop => "m",
                    DefKind::Defguard | DefKind::Defguardp => "g",
                    _ => "f",
                };
                self.labels.push((f.clone().into(), badge, false));
            }
            if let Some((n, of, head)) = &c.clause {
                self.labels
                    .push((format!("clause {n} of {of}").into(), "", false));
                self.labels.push((head.clone().into(), "", true));
            }
        }
        self.path = path;
        self.crumbs = crumbs;
        cx.notify();
    }

    /// The crumbs shown (tests, perf driver).
    #[allow(dead_code)]
    pub fn crumbs(&self) -> Option<&Crumbs> {
        self.crumbs.as_ref()
    }
}

/// The bar of a group without focus (B-08): the file's path, at the bar's height, so the
/// text below does not move when the group takes focus (its crumbs follow the cursor of
/// the focused group only).
pub fn static_bar(path: SharedString, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(size::ROW)
        .flex_none()
        .flex()
        .items_center()
        .px_3()
        .text_small()
        .text_color(theme.muted_foreground)
        .bg(theme.background)
        .border_b_1()
        .border_color(theme.border)
        .overflow_hidden()
        .child(div().flex_none().child(path))
}

impl Render for Breadcrumbs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border, muted, fg) = (
            theme.background,
            theme.border,
            theme.muted_foreground,
            theme.foreground,
        );
        let (c_mod, c_def, c_defp, c_macro, c_test) =
            (theme.cyan, theme.blue, muted, theme.magenta, theme.green);
        let mono = theme.mono_font_family.clone();
        let sep = || {
            Icon::new(IconName::ChevronRight)
                .xsmall()
                .text_color(muted)
                .into_any_element()
        };
        let mut row = div()
            .id("breadcrumbs")
            .h(size::ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .text_small()
            .text_color(muted)
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .overflow_hidden()
            .child(div().flex_none().child(self.path.clone()));
        let last = self.labels.len().saturating_sub(1);
        for (i, (label, badge, is_code)) in self.labels.iter().enumerate() {
            row = row.child(sep());
            let color = match *badge {
                "M" => c_mod,
                "p" => c_defp,
                "m" | "g" => c_macro,
                "t" => c_test,
                _ => c_def,
            };
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .when(!badge.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::BOLD)
                                .text_color(color)
                                .child(*badge),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .when(i == last || !*is_code, |d| d.text_color(fg))
                            .when(*is_code, |d| d.font_family(mono.clone()).text_color(muted))
                            .child(label.clone()),
                    ),
            );
        }
        row
    }
}
