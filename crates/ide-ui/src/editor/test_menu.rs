//! The gutter's test marker menu (DBG-08; ADR 0613): a right click on a test marker opens
//! Run and Debug for what is declared on that line (the left click still runs it at once,
//! D-02; Alt+click debugs it). The labels come from the line's own text (`test "…"`,
//! `describe "…"`, `defmodule …`), so nothing waits for the catalog.

use std::path::PathBuf;

use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Editors, EditorsEvent};
use crate::design::{self, TypeScale as _, radius, size, space};

/// Width of the menu.
const MENU_W: Pixels = px(300.);

/// The open menu.
pub struct TestMenu {
    path: PathBuf,
    /// Zero-based row of the marker.
    row: usize,
    at: Point<Pixels>,
    /// `'GET /products lists products'`, `module ShopWeb.ProductControllerTest`.
    what: SharedString,
}

/// The kind word and name of what a test file declares on `line`, for the menu's labels.
pub fn declared(line: &str) -> SharedString {
    let t = line.trim_start();
    let quoted = || {
        let a = t.find('"')?;
        let b = t[a + 1..].find('"')?;
        Some(&t[a + 1..a + 1 + b])
    };
    if let Some(rest) = t.strip_prefix("defmodule ") {
        let name = rest.split([' ', ',']).next().unwrap_or("").trim();
        return format!("Module {name}").into();
    }
    let kind = if t.starts_with("describe") {
        "Describe"
    } else if t.starts_with("doctest") {
        "Doctests"
    } else {
        "Test"
    };
    match quoted() {
        Some(n) if !n.is_empty() => {
            let mut s = String::with_capacity(n.len() + kind.len() + 3);
            s.push_str(kind);
            s.push_str(" '");
            s.push_str(n);
            s.push('\'');
            s.into()
        }
        _ => kind.into(),
    }
}

impl Editors {
    /// A right press on the gutter's icon column: the row's test marker menu, if the row
    /// has a marker and no debugger mark (a breakpoint's editor wins its row).
    pub(super) fn test_menu_press(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        use gpui_kit::component::input::{GutterColumn, InputHitArea};
        let Some(tab) = self.active() else {
            return false;
        };
        let Some(hit) = tab.state.read(cx).hit_test(ev.position) else {
            return false;
        };
        let (
            InputHitArea::Gutter {
                column: Some(GutterColumn::Icons),
                ..
            },
            Some(row),
        ) = (hit.area, hit.row)
        else {
            return false;
        };
        let Some((_, g)) = tab.gutter.as_ref() else {
            return false;
        };
        let marked = g.tests.borrow().binary_search_by_key(&row, |m| m.0).is_ok();
        let debug = g.debug.borrow().binary_search_by_key(&row, |m| m.0).is_ok();
        if !marked || debug {
            return false;
        }
        let text = tab.state.read(cx).value().to_string();
        let line = text.lines().nth(row).unwrap_or("");
        self.test_menu = Some(TestMenu {
            path: tab.path.clone(),
            row,
            at: ev.position,
            what: declared(line),
        });
        cx.notify();
        true
    }

    /// The open menu, drawn over the editor.
    pub(super) fn test_menu_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.test_menu.as_ref()?;
        let p = *design::colors(cx);
        let item = |id: &'static str,
                    icon: &'static str,
                    color: Hsla,
                    label: SharedString,
                    hint: &'static str,
                    debug: bool,
                    cx: &mut Context<Self>| {
            let (path, row) = (menu.path.clone(), menu.row);
            div()
                .id(id)
                .h(size::ROW)
                .flex()
                .items_center()
                .gap(space::S2)
                .px(space::S2)
                .rounded(radius::SM)
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .child(
                    Icon::empty()
                        .path(icon)
                        .size(design::icon::SM)
                        .text_color(color),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(!hint.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(p.text_subtle)
                            .child(hint),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.test_menu = None;
                    cx.emit(if debug {
                        EditorsEvent::GutterDebug(path.clone(), row)
                    } else {
                        EditorsEvent::GutterRun(path.clone(), row)
                    });
                    cx.notify();
                }))
        };
        let what = menu.what.clone();
        let mut run = String::with_capacity(what.len() + 4);
        run.push_str("Run ");
        run.push_str(&what);
        let mut dbg = String::with_capacity(what.len() + 6);
        dbg.push_str("Debug ");
        dbg.push_str(&what);
        let alt = if cfg!(target_os = "macos") {
            "⌥ Click"
        } else {
            "Alt+Click"
        };
        let card = div()
            .id("test-marker-menu")
            .w(MENU_W)
            .flex()
            .flex_col()
            .p(space::S1)
            .rounded(radius::MD)
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .shadow_lg()
            .text_ui()
            .text_color(p.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.test_menu = None;
                cx.notify();
            }))
            .child(item(
                "test-menu-run",
                "icons/circle-play.svg",
                p.success,
                run.into(),
                "Click",
                false,
                cx,
            ))
            .child(item(
                "test-menu-debug",
                "icons/bug.svg",
                p.text_muted,
                dbg.into(),
                alt,
                true,
                cx,
            ));
        Some(
            deferred(
                anchored()
                    .position(menu.at)
                    .child(div().mt(space::S1).child(card)),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::declared;

    #[test]
    fn labels_from_the_line() {
        assert_eq!(
            declared("  test \"GET /products lists products\", %{conn: conn} do"),
            "Test 'GET /products lists products'"
        );
        assert_eq!(declared("  describe \"index\" do"), "Describe 'index'");
        assert_eq!(
            declared("defmodule ShopWeb.ProductControllerTest do"),
            "Module ShopWeb.ProductControllerTest"
        );
        assert_eq!(declared("  doctest Shop.Catalog"), "Doctests");
        assert_eq!(declared("  test something_dynamic do"), "Test");
    }
}
