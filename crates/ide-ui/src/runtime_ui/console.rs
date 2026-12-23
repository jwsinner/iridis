//! The CONSOLE tab of the bottom panel (E-01 GUI; ADRs 0341, 0342): the running app's
//! output, or its IEx terminal.
//!
//! Pipe output is a [`LogBuf`](super::log::LogBuf) drawn by a `uniform_list` (only the
//! visible lines are laid out; it follows the end unless the user scrolled up); its
//! `path:line` stack-frame links are underlined and open on click (C-06, ADR 0413). An IEx
//! run is a [`TerminalView`] (C-06, ADR 0410) on the run's [`ide_term::Session`]: the same
//! terminal as the TERMINAL panel (selection, copy and paste, history, Ctrl/Cmd+click
//! links); its grid follows the panel's size (the PTY is resized with it). The reader
//! threads wake this view through a bounded(1) channel, so nothing runs while the app is
//! quiet.

use crate::design::TypeScale as _;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_term::links::{Link, Roots, Target};

use super::{ConsoleData, RuntimeEvent, RuntimeService, lock};
use crate::terminal::{TerminalEvent, TerminalView};

const LINE_H: f32 = 17.;
const FONT: f32 = 12.;

/// What the console asks the workspace for.
pub enum ConsoleEvent {
    /// Show the runtime workspace.
    ShowRuntime,
    /// A resolved link of the IEx terminal (Ctrl/Cmd+click).
    Open(Target),
    /// A link clicked in pipe output, to resolve against the project (row text, link).
    Link(String, Link),
    /// A message for the status bar.
    Notice(SharedString),
    /// The Recompile button (an IEx run; C-10).
    Recompile,
}

/// See the module docs.
pub struct ConsoleView {
    service: Entity<RuntimeService>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    follow: bool,
    /// The IEx run's terminal (by run serial).
    term: Option<(u64, Entity<TerminalView>, Subscription)>,
    roots: Option<Arc<Roots>>,
    /// Focus the terminal once it exists (Run in IEx focuses before the VM starts).
    focus_term: bool,
    wake: Option<Task<()>>,
    /// The run's reload state and whether it takes Recompile (C-10; set by the workspace).
    reload: Option<(ide_mix::reload::Status, bool)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ConsoleEvent> for ConsoleView {}

impl ConsoleView {
    pub fn new(
        service: Entity<RuntimeService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&service, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &service,
                window,
                |this, _, ev: &RuntimeEvent, window, cx| {
                    if let RuntimeEvent::Started = ev {
                        this.follow = true;
                        this.listen(cx);
                        this.attach_terminal(window, cx);
                    }
                },
            ),
        ];
        Self {
            service,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            follow: true,
            term: None,
            roots: None,
            focus_term: false,
            wake: None,
            reload: None,
            _subs: subs,
        }
    }

    /// Focuses the IEx terminal, now or as soon as the run starts.
    pub fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.term {
            Some((_, view, _)) => {
                let f = view.read(cx).focus_handle().clone();
                window.focus(&f, cx);
            }
            None => {
                self.focus_term = true;
                window.focus(&self.focus.clone(), cx);
            }
        }
    }

    /// The run's reload state (`recompiles`: show Recompile).
    pub fn set_reload(
        &mut self,
        reload: Option<(ide_mix::reload::Status, bool)>,
        cx: &mut Context<Self>,
    ) {
        if self.reload != reload {
            self.reload = reload;
            cx.notify();
        }
    }

    /// Where the IEx terminal's links are looked up (the workspace's [`Roots`]).
    pub fn set_roots(&mut self, roots: Option<Arc<Roots>>, cx: &mut Context<Self>) {
        if let (Some((_, view, _)), Some(r)) = (&self.term, roots.clone()) {
            view.update(cx, |v, _| v.set_roots(r));
        }
        self.roots = roots;
    }

    /// A [`TerminalView`] for the new run's session (IEx), replacing the last run's.
    fn attach_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let svc = self.service.read(cx);
        let Some(slot) = svc.slot.as_ref() else {
            self.term = None;
            return;
        };
        let ConsoleData::Term { session, wake } = &slot.console else {
            self.term = None;
            return;
        };
        if self
            .term
            .as_ref()
            .is_some_and(|(s, _, _)| *s == slot.serial)
        {
            return;
        }
        let (serial, session, wake) = (slot.serial, session.clone(), wake.clone());
        let service = self.service.clone();
        let on_resize: crate::terminal::element::OnResize = Rc::new(move |size, cx: &mut App| {
            service.update(cx, |s, _| s.resize_term(size.rows, size.cols));
        });
        let roots = self.roots.clone();
        let view = cx.new(|cx| {
            let mut v = TerminalView::new(session, wake, on_resize, cx);
            if let Some(r) = roots {
                v.set_roots(r);
            }
            v
        });
        let sub = cx.subscribe(&view, |_, _, ev: &TerminalEvent, cx| match ev {
            TerminalEvent::Open(t) => cx.emit(ConsoleEvent::Open(t.clone())),
            TerminalEvent::Notice(n) => cx.emit(ConsoleEvent::Notice(n.clone())),
            TerminalEvent::Title(_) | TerminalEvent::Ended => cx.notify(),
        });
        // Only if focus is still where Run in IEx put it: the VM takes seconds to start,
        // and taking focus from an editor the user went back to dropped their keystrokes
        // (F-03a, ADR 0623).
        if std::mem::take(&mut self.focus_term) && self.focus.is_focused(window) {
            let f = view.read(cx).focus_handle().clone();
            window.focus(&f, cx);
        }
        self.term = Some((serial, view, sub));
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        let Some(rx) = self.service.read(cx).slot.as_ref().map(|s| s.wake()) else {
            return;
        };
        self.wake = Some(cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.follow {
                            this.scroll_to_end(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        if let Some(ConsoleData::Log(buf)) = self.console(cx) {
            let n = lock(&buf).len();
            if n > 0 {
                self.scroll.scroll_to_item(n, ScrollStrategy::Top);
            }
        }
    }

    fn console(&self, cx: &App) -> Option<ConsoleData> {
        self.service
            .read(cx)
            .slot
            .as_ref()
            .map(|s| s.console.clone())
    }

    fn render_log_lines(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(ConsoleData::Log(buf)) = self.console(cx) else {
            return Vec::new();
        };
        let theme = cx.theme();
        let (fg, warn, link) = (theme.foreground, theme.warning, theme.link);
        let mono = theme.mono_font_family.clone();
        let b = lock(&buf);
        let extra = usize::from(b.dropped_lines() > 0);
        let me = cx.entity().downgrade();
        range
            .map(|i| {
                let row = div()
                    .h(px(LINE_H))
                    .px_2()
                    .font_family(mono.clone())
                    .text_size(px(FONT))
                    .whitespace_nowrap();
                if extra == 1 && i == 0 {
                    let text: SharedString =
                        format!("[… {} earlier lines dropped …]", b.dropped_lines()).into();
                    return row.text_color(warn).child(text).into_any_element();
                }
                let text: SharedString = b.line(i - extra).to_owned().into();
                let me = me.clone();
                row.text_color(fg)
                    .child(crate::terminal::linked_text(
                        ("console-line", i),
                        text,
                        link,
                        move |text, l, _, cx| {
                            me.update(cx, |_, cx| cx.emit(ConsoleEvent::Link(text, l)))
                                .ok();
                        },
                    ))
                    .into_any_element()
            })
            .collect()
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let svc = self.service.read(cx);
        let theme = cx.theme();
        let (muted, fg, border, hover) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
        );
        let Some(slot) = svc.slot.as_ref() else {
            return div().into_any_element();
        };
        let state = super::view::state_label(slot);
        let alive = slot.alive() && slot.busy.is_none();
        let svc_entity = self.service.clone();
        let svc2 = self.service.clone();
        div()
            .h(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .border_b_1()
            .border_color(border)
            .text_small()
            .child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(fg)
                    .child(SharedString::from(format!("$ {}", slot.command))),
            )
            .child(div().text_color(muted).child(state))
            .when_some(self.reload.as_ref(), |d, (st, _)| {
                d.child(crate::iterate::badge("console-reload", st, cx))
            })
            .child(div().flex_1())
            .when(
                alive && self.reload.as_ref().is_some_and(|(_, r)| *r),
                |d| {
                    d.child(super::view::button(
                        "console-recompile",
                        "Recompile",
                        true,
                        hover,
                        border,
                        cx.listener(|_, _, _, cx| cx.emit(ConsoleEvent::Recompile)),
                    ))
                },
            )
            .child(super::view::button(
                "console-runtime",
                "Runtime",
                true,
                hover,
                border,
                cx.listener(|_, _, _, cx| cx.emit(ConsoleEvent::ShowRuntime)),
            ))
            .when(slot.attached(), |d| {
                d.child(super::view::button(
                    "console-detach",
                    "Detach",
                    true,
                    hover,
                    border,
                    move |_, _, cx| svc2.update(cx, |s, cx| s.detach(cx)),
                ))
            })
            .child(super::view::button(
                "console-stop",
                "Stop",
                alive,
                hover,
                border,
                move |_, _, cx| svc_entity.update(cx, |s, cx| s.stop(cx)),
            ))
            .into_any_element()
    }

    fn terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.term.is_none() {
            self.attach_terminal(window, cx);
        }
        match &self.term {
            Some((_, view, _)) => div()
                .flex_1()
                .min_h_0()
                .track_focus(&self.focus)
                .child(view.clone())
                .into_any_element(),
            None => div().into_any_element(),
        }
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let svc = self.service.read(cx);
        let starting = svc.starting;
        let Some(console) = svc.slot.as_ref().map(|s| s.console.clone()) else {
            let text = match starting {
                Some(k) => format!("Starting ({})…", k.label()),
                None => "Nothing is running. Start the app with Run, Run Plain or Run in IEx \
                         (command palette, or the RUNTIME view)."
                    .to_owned(),
            };
            return div()
                .size_full()
                .p_3()
                .text_small()
                .text_color(muted)
                .child(text)
                .into_any_element();
        };
        let header = self.header(cx);
        let body = match console {
            ConsoleData::Log(buf) => {
                let b = lock(&buf);
                let count = b.len() + usize::from(b.dropped_lines() > 0);
                drop(b);
                if count == 0 {
                    div()
                        .p_3()
                        .text_small()
                        .text_color(muted)
                        .child("No output yet.")
                        .into_any_element()
                } else {
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            uniform_list(
                                "console-lines",
                                count,
                                cx.processor(Self::render_log_lines),
                            )
                            .size_full()
                            .track_scroll(&self.scroll),
                        )
                        .vertical_scrollbar(&self.scroll)
                        .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                            this.follow = this.scroll.is_scrolled_to_end().unwrap_or(true);
                            cx.notify();
                        }))
                        .into_any_element()
                }
            }
            ConsoleData::Term { .. } => self.terminal(window, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }
}
