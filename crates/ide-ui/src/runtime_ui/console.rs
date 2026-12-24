//! The CONSOLE tab of the bottom panel (E-01 GUI; ADRs 0341, 0342): the running app's
//! output, or its IEx terminal.
//!
//! Pipe output is a [`LogBuf`](super::log::LogBuf) shown as readable output (O-01, ADR
//! 0804): a [`ReadableView`] whose entries a feed thread recognises from the buffer's
//! complete lines (the reader threads' append is unchanged), and, when the helper is
//! attached, from its Logger handler. Raw shows the buffer itself, as before: a
//! `uniform_list` of its lines whose `path:line` stack-frame links are underlined and open
//! on click (C-06, ADR 0413). An IEx
//! run is a [`TerminalView`] (C-06, ADR 0410) on the run's [`ide_term::Session`]: the same
//! terminal as the TERMINAL panel (selection, copy and paste, history, Ctrl/Cmd+click
//! links); its grid follows the panel's size (the PTY is resized with it). The reader
//! threads wake this view through a bounded(1) channel, so nothing runs while the app is
//! quiet.

use crate::design::TypeScale as _;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_term::links::{Link, Roots, Target};

use super::{ConsoleData, RuntimeEvent, RuntimeService};
use crate::readable::feed::{HandlerFeed, LogFeed};
use crate::readable::model::{Readable, classifier_for};
use crate::readable::{ReadableEvent, ReadableView};
use crate::terminal::{TerminalEvent, TerminalView};

/// The readable view's feeds for one run.
struct Feeds {
    serial: u64,
    log: LogFeed,
    handler: Option<HandlerFeed>,
}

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
    /// A crash card's Show Process (its registered name; O-01).
    ShowProcess(String),
    /// The Debug button of a run the debugger is not bound to: attach without a restart,
    /// or offer Restart with Debugging (DBG-09).
    Debug,
    /// Go to Suspect for an entry of the output (O-02).
    Suspect(ide_output::EntryId),
    /// The failed-recompile notice's Go to Suspect and Fix (O-02; C-10).
    RecompileSuspect,
    RecompileFix,
}

/// See the module docs.
pub struct ConsoleView {
    service: Entity<RuntimeService>,
    focus: FocusHandle,
    readable: Entity<ReadableView>,
    feeds: Option<Feeds>,
    /// The IEx run's terminal (by run serial).
    term: Option<(u64, Entity<TerminalView>, Subscription)>,
    roots: Option<Arc<Roots>>,
    /// Focus the terminal once it exists (Run in IEx focuses before the VM starts).
    focus_term: bool,
    wake: Option<Task<()>>,
    /// The run's reload state and whether it takes Recompile (C-10; set by the workspace).
    reload: Option<(ide_mix::reload::Status, bool)>,
    /// The failed-recompile notice (O-02; set by the workspace).
    failed: Option<FailedNotice>,
    _subs: Vec<Subscription>,
}

/// The failed-recompile notice: what failed and where, and whether a fix is offered.
#[derive(Clone, Debug, PartialEq)]
pub struct FailedNotice {
    /// "Recompile failed: lib/shop/cart.ex:42, missing `end` (likely after line 37)".
    pub text: SharedString,
    /// The first fix's title, for the Fix button.
    pub fix: Option<SharedString>,
}

impl EventEmitter<ConsoleEvent> for ConsoleView {}

impl ConsoleView {
    pub fn new(
        service: Entity<RuntimeService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (_, idle) = async_channel::bounded::<()>(1);
        let readable =
            cx.new(|cx| ReadableView::new(Readable::shared(classifier_for(None, None)), idle, cx));
        let subs = vec![
            cx.observe(&service, |this, svc, cx| {
                let live = svc.read(cx).slot.as_ref().is_some_and(|s| s.attached());
                this.readable.update(cx, |r, cx| r.set_live(live, cx));
                cx.notify()
            }),
            cx.subscribe_in(
                &service,
                window,
                |this, _, ev: &RuntimeEvent, window, cx| match ev {
                    RuntimeEvent::Started => {
                        this.listen(cx);
                        this.attach_terminal(window, cx);
                    }
                    RuntimeEvent::Attached(serial) => this.attach_handler(*serial, cx),
                    _ => {}
                },
            ),
            cx.subscribe(&readable, |_, _, ev: &ReadableEvent, cx| match ev {
                ReadableEvent::Link(text, l) => {
                    cx.emit(ConsoleEvent::Link(text.clone(), l.clone()))
                }
                ReadableEvent::ShowProcess(name) => {
                    cx.emit(ConsoleEvent::ShowProcess(name.clone()))
                }
                ReadableEvent::Notice(n) => cx.emit(ConsoleEvent::Notice(n.clone())),
                ReadableEvent::Suspect(id) => cx.emit(ConsoleEvent::Suspect(*id)),
            }),
        ];
        Self {
            service,
            focus: cx.focus_handle(),
            readable,
            feeds: None,
            term: None,
            roots: None,
            focus_term: false,
            wake: None,
            reload: None,
            failed: None,
            _subs: subs,
        }
    }

    /// Show Console (ADR 1044): the keyboard goes to what the console shows, the output's
    /// list, the IEx terminal, or the empty state.
    pub fn focus_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_slot = self.service.read(cx).slot.is_some();
        let f = match &self.term {
            Some((_, view, _)) if has_slot => view.read(cx).focus_handle().clone(),
            _ if has_slot => self.readable.focus_handle(cx),
            _ => self.focus.clone(),
        };
        window.focus(&f, cx);
    }

    /// Whether the IEx terminal has the keyboard (the journey probe; ADR 1170).
    pub fn term_focused(&self, window: &Window, cx: &App) -> bool {
        self.term
            .as_ref()
            .is_some_and(|(_, view, _)| view.read(cx).focus_handle().contains_focused(window, cx))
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

    /// The failed-recompile notice (`None` clears it).
    pub fn set_failed(&mut self, failed: Option<FailedNotice>, cx: &mut Context<Self>) {
        if self.failed != failed {
            self.failed = failed;
            cx.notify();
        }
    }

    /// The failed-recompile banner's text, if shown (the journey probe; ADR 0950).
    pub fn failed_text(&self) -> Option<&str> {
        self.failed.as_ref().map(|f| f.text.as_ref())
    }

    /// The IEx run's terminal session (its text is the compile error's source).
    pub fn term_session(&self, cx: &App) -> Option<Arc<ide_term::session::Session>> {
        self.term
            .as_ref()
            .map(|(_, v, _)| v.read(cx).session().clone())
    }

    fn failed_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::design::{space, ui};
        use gpui_kit::component::Sizable as _;
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let f = self.failed.as_ref()?;
        let p = *crate::design::colors(cx);
        Some(
            ui::banner(ui::Tone::Danger, gpui_kit::assets::IconName::CircleX, cx)
                .px(space::S2)
                .py(space::S1)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_small()
                                .child(crate::suspect::card::code_text(&f.text, &p)),
                        )
                        .child(
                            div().text_caption().text_color(p.text_muted).child(
                                "The app keeps running its old code until a compile succeeds.",
                            ),
                        ),
                )
                .child(
                    Button::new("console-suspect")
                        .label("Go to Suspect")
                        .icon(gpui_kit::component::Icon::new(
                            gpui_kit::assets::IconName::Crosshair,
                        ))
                        .outline()
                        .xsmall()
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ConsoleEvent::RecompileSuspect)),
                        ),
                )
                .when_some(f.fix.clone(), |d, fix| {
                    d.child(
                        Button::new("console-fix")
                            .label("Fix…")
                            .icon(gpui_kit::component::Icon::new(
                                gpui_kit::assets::IconName::Wrench,
                            ))
                            .primary()
                            .xsmall()
                            .tooltip(fix)
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ConsoleEvent::RecompileFix)),
                            ),
                    )
                })
                .into_any_element(),
        )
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

    /// The readable view (the workspace forwards the Output commands to it).
    pub fn readable(&self) -> &Entity<ReadableView> {
        &self.readable
    }

    /// A new run: a fresh readable model fed from its console, and the wake-up loop.
    fn listen(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.read(cx);
        let Some(slot) = svc.slot.as_ref() else {
            return;
        };
        let rx = slot.wake();
        let (serial, app, cwd) = (slot.serial, slot.app.clone(), slot.cwd.clone());
        self.feeds = None;
        if let ConsoleData::Log(buf) = &slot.console {
            let model = Readable::shared(classifier_for(Some(&cwd), app.as_deref()));
            let (done_tx, done_rx) = async_channel::bounded::<()>(1);
            let log = LogFeed::start(buf.clone(), model.clone(), done_tx);
            log.kick();
            let buf = buf.clone();
            self.readable.update(cx, |r, cx| {
                r.set_tail(Some(buf));
                r.set_model(model, done_rx, cx);
            });
            self.feeds = Some(Feeds {
                serial,
                log,
                handler: None,
            });
        }
        self.wake = Some(cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        // The feed reads what arrived; it wakes the readable view itself.
                        if let Some(f) = &this.feeds {
                            f.log.kick();
                        }
                        if this.readable.read(cx).is_raw() {
                            this.readable.update(cx, |r, cx| r.raw_arrived(cx));
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// The helper attached to run `serial`: its Logger handler gives the entries their
    /// structure (ADR 0797).
    fn attach_handler(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(client) = self.service.read(cx).client() else {
            return;
        };
        let Some(f) = self.feeds.as_mut().filter(|f| f.serial == serial) else {
            return;
        };
        if f.handler.is_some() {
            return;
        }
        let (done_tx, done_rx) = async_channel::bounded::<()>(1);
        let model = self.readable.read(cx).model().clone();
        f.handler = Some(HandlerFeed::start(client, model, done_tx));
        self.readable
            .update(cx, |r, cx| r.listen_extra(done_rx, cx));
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
            .when(alive && !slot.debug, |d| {
                d.child(super::view::button(
                    "console-debug",
                    "Debug",
                    true,
                    hover,
                    border,
                    cx.listener(|_, _, _, cx| cx.emit(ConsoleEvent::Debug)),
                ))
            })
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
        let svc = self.service.read(cx);
        let starting = svc.starting;
        let Some(console) = svc.slot.as_ref().map(|s| s.console.clone()) else {
            // Centred, with the next action (ADR 1043).
            let (icon, title, body, action) = match starting {
                Some(k) => (
                    gpui_kit::assets::IconName::LoaderCircle,
                    "Starting the App",
                    format!("{}: its output shows here once the VM is up.", k.label()),
                    None,
                ),
                None => (
                    gpui_kit::assets::IconName::SquareTerminal,
                    "Nothing Running",
                    format!(
                        "The app's output shows here. Run in IEx and Run Plain are in the \
                         Command Palette ({}).",
                        crate::actions::shortcut_label("Ctrl+Shift+P")
                    ),
                    Some({
                        use gpui_kit::component::Sizable as _;
                        gpui_kit::component::button::Button::new("console-run")
                            .label("Run the App")
                            .small()
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::actions::RunApp), cx)
                            })
                            .into_any_element()
                    }),
                ),
            };
            return div()
                .track_focus(&self.focus)
                .size_full()
                .child(crate::design::ui::dock_empty_state(
                    icon, title, body, action, cx,
                ))
                .into_any_element();
        };
        let header = self.header(cx);
        let failed = self.failed_notice(cx);
        let body = match console {
            ConsoleData::Log(_) => div()
                .flex_1()
                .min_h_0()
                .child(self.readable.clone())
                .into_any_element(),
            ConsoleData::Term { .. } => self.terminal(window, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(failed)
            .child(body)
            .into_any_element()
    }
}
