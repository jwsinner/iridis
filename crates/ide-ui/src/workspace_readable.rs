//! Readable output in the window (O-01; ADRs 0804, 0805): the Output commands, Paste as
//! Readable Output and Open Last Error in Readable View.
//!
//! The commands act on the readable view in the editor area if one is shown there, else on
//! the console's. Open Last Error reads the active terminal's text when the TERMINAL panel
//! is shown (the terminal itself keeps only its `file:line` links), else the console's
//! output. Pasted and terminal text is recognised on a worker, then shown as a finished view.

use gpui_kit::*;

use super::lsp_ui::Bottom;
use super::{Aux, Workspace};
use crate::design::{self, TypeScale as _, ui};
use crate::readable::model::{Readable, classifier_for};
use crate::readable::{ReadableEvent, ReadableView};

/// Which readable view a command goes to.
fn target(ws: &Workspace, cx: &App) -> Entity<ReadableView> {
    match &ws.aux {
        Some(Aux::Readable { view, .. }) => view.clone(),
        _ => ws.runtime.console.read(cx).readable().clone(),
    }
}

impl Workspace {
    /// An Output command: shows the console when that is its target.
    pub(super) fn output_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ReadableView, &mut Window, &mut Context<ReadableView>),
    ) {
        if !matches!(self.aux, Some(Aux::Readable { .. })) {
            self.lsp_ui.bottom = Some(Bottom::Console);
        }
        let v = target(self, cx);
        v.update(cx, |v, cx| f(v, window, cx));
        cx.notify();
    }

    /// Paste as Readable Output: the clipboard's text as entries.
    pub(super) fn paste_readable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            self.status
                .update(cx, |s, cx| s.notice("The clipboard has no text".into(), cx));
            return;
        };
        self.open_readable(text, "Pasted Output".into(), false, window, cx);
    }

    /// Open Last Error in Readable View: the terminal's text (TERMINAL shown) or the
    /// console's output.
    pub(super) fn open_last_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lsp_ui.bottom == Some(Bottom::Terminal) {
            let text = self
                .terminal
                .panel
                .read(cx)
                .active_view()
                .map(|v| v.read(cx).session().emu().lock().all_text());
            match text {
                Some(t) if !t.trim().is_empty() => {
                    self.open_readable(t, "Terminal Output".into(), true, window, cx)
                }
                _ => self.status.update(cx, |s, cx| {
                    s.notice("The terminal has no output".into(), cx)
                }),
            }
            return;
        }
        self.lsp_ui.bottom = Some(Bottom::Console);
        let v = self.runtime.console.read(cx).readable().clone();
        let found = v.update(cx, |v, cx| v.reveal_last_error(cx));
        if !found {
            self.status
                .update(cx, |s, cx| s.notice("No error in the output".into(), cx));
        }
        cx.notify();
    }

    /// Shows `text` as readable output in the editor area (recognised on a worker).
    pub(super) fn open_readable(
        &mut self,
        text: String,
        title: SharedString,
        reveal_error: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let classifier = classifier_for(self.root.as_deref(), None);
        let task = cx.background_spawn(async move { Readable::from_text(&text, classifier) });
        cx.spawn_in(window, async move |this, cx| {
            let model = task.await;
            this.update_in(cx, |this, window, cx| {
                let shared = std::sync::Arc::new(std::sync::Mutex::new(model));
                let (_, idle) = async_channel::bounded::<()>(1);
                let view = cx.new(|cx| ReadableView::new(shared, idle, cx));
                let sub =
                    cx.subscribe_in(&view, window, |this, _, ev: &ReadableEvent, window, cx| {
                        match ev {
                            ReadableEvent::Link(text, l) => {
                                this.open_link(text.clone(), l.clone(), window, cx)
                            }
                            ReadableEvent::Notice(n) => {
                                this.status.update(cx, |s, cx| s.notice(n.clone(), cx))
                            }
                            ReadableEvent::ShowProcess(_) => {}
                        }
                    });
                if reveal_error {
                    let found = view.update(cx, |v, cx| v.reveal_last_error(cx));
                    if !found {
                        this.status.update(cx, |s, cx| {
                            s.notice("No error found; showing all of it".into(), cx)
                        });
                    }
                }
                let f = view.read(cx).focus_handle(cx);
                this.aux = Some(Aux::Readable {
                    view,
                    title,
                    _sub: sub,
                });
                window.focus(&f, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The editor area's readable view: a header with its title and Close, then the view.
    pub(super) fn render_readable_aux(
        &self,
        view: &Entity<ReadableView>,
        title: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *design::colors(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.editor)
            .child(
                ui::panel_header(cx)
                    .child(title.clone())
                    .child(
                        div()
                            .text_caption()
                            .text_color(p.text_subtle)
                            .child("readable output · secrets masked in entries and copies"),
                    )
                    .child(ui::spacer())
                    .child(
                        ui::icon_button(
                            "readable-close",
                            gpui_kit::component::IconName::Close,
                            "Close",
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.close_aux(window, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(view.clone()))
            .into_any_element()
    }
}
