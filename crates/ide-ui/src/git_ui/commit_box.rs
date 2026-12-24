//! The commit box at the top of CHANGES (C-09b; ADR 0821): the message, Amend, the Commit
//! button with the staged count, what an untrusted folder skips, and the last command's
//! outcome or the one running (with Cancel).
//!
//! Ctrl/Cmd+Enter in the message commits. Committing is the workspace's job
//! ([`super::changes::ChangesEvent::Commit`]); the box only collects the message and shows
//! what happened.

use crate::design::{TypeScale as _, colors, radius, space};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::*;

use super::changes::{ChangesEvent, ChangesPanel, Outcome};

/// Lines the message grows through before it scrolls.
const MESSAGE_ROWS: (usize, usize) = (2, 10);
/// The tallest git output shown under the box before it scrolls.
const DETAIL_H: f32 = 120.;

impl ChangesPanel {
    /// A git command started (`Some(what)`) or ended.
    pub fn set_busy(&mut self, busy: Option<SharedString>, cx: &mut Context<Self>) {
        self.busy = busy;
        cx.notify();
    }

    /// The outcome line under the commit box (`None` clears it).
    pub fn set_outcome(&mut self, outcome: Option<Outcome>, cx: &mut Context<Self>) {
        self.outcome = outcome;
        cx.notify();
    }

    /// A commit with `message` was made: Amend clears, and so does the message unless it
    /// was changed while the commit ran (a new draft typed during a slow hook is kept;
    /// ZED-33, ADR 1125). Nothing is ever restored from `.git/COMMIT_EDITMSG`.
    pub fn committed(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = false;
        self.typed = None;
        if let Some(m) = &self.message
            && m.read(cx).value().as_ref() == message
        {
            m.update(cx, |m, cx| m.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Puts `text` in the message box (the demo driver).
    pub fn set_message_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_message(window, cx);
        if let Some(m) = &self.message {
            m.update(cx, |m, cx| m.set_value(text, window, cx));
        }
        cx.notify();
    }

    /// The message as typed.
    pub fn message_text(&self, cx: &App) -> String {
        self.message
            .as_ref()
            .map(|m| m.read(cx).value().to_string())
            .unwrap_or_default()
    }

    /// Amend on or off; on fills in `last` (the last commit's message) when the box holds
    /// nothing else, off puts back what was typed.
    pub fn set_amend(
        &mut self,
        on: bool,
        last: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.amend = on;
        let Some(m) = self.message.clone() else {
            cx.notify();
            return;
        };
        let current = m.read(cx).value().to_string();
        if on {
            if let Some(last) = last
                && (current.trim().is_empty() || self.typed.is_none())
            {
                self.typed = Some(current);
                m.update(cx, |m, cx| {
                    m.set_value(last.trim_end().to_owned(), window, cx)
                });
            }
        } else if let Some(t) = self.typed.take() {
            m.update(cx, |m, cx| m.set_value(t, window, cx));
        }
        cx.notify();
    }

    /// Focuses the message (Git: Commit with an empty message).
    pub fn focus_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_message(window, cx);
        if let Some(m) = &self.message {
            m.update(cx, |m, cx| m.focus(window, cx));
        }
    }

    fn ensure_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.message.is_some() {
            return;
        }
        let mut hint = String::from("Message (");
        hint.push_str(&crate::actions::shortcut_label("Ctrl+Enter"));
        hint.push_str(" to commit)");
        let m = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(MESSAGE_ROWS.0, MESSAGE_ROWS.1)
                .placeholder(hint)
        });
        self.message_sub = Some(
            cx.subscribe_in(&m, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.submit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        );
        self.message = Some(m);
    }

    /// Commit (the button, Ctrl/Cmd+Enter).
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let message = self.message_text(cx);
        if message.trim().is_empty() {
            self.outcome = Some(Outcome {
                ok: false,
                text: "Type a commit message first.".into(),
                detail: None,
            });
            cx.notify();
            return;
        }
        if !self.amend && self.staged() == 0 {
            self.outcome = Some(Outcome {
                ok: false,
                text: "Nothing is staged: stage changes with + first.".into(),
                detail: None,
            });
            cx.notify();
            return;
        }
        cx.emit(ChangesEvent::Commit {
            message,
            amend: self.amend,
        });
    }

    pub(super) fn commit_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_message(window, cx);
        let p = *colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let staged = self.staged();
        let busy = self.busy.clone();
        let can = busy.is_none() && (self.amend || staged > 0);
        let label: SharedString = match (self.amend, staged) {
            (true, _) => "Amend".into(),
            (false, 0) => "Commit".into(),
            (false, n) => format!("Commit ({n})").into(),
        };
        let mut col = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(space::S1_5)
            .px(space::S2)
            .py(space::S2)
            .border_b_1()
            .border_color(p.border);
        if let Some(m) = &self.message {
            col = col.child(Textarea::new(m).small().disabled(busy.is_some()));
        }
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .child(
                    Checkbox::new("commit-amend")
                        .label("Amend")
                        .checked(self.amend)
                        .disabled(busy.is_some())
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            cx.emit(ChangesEvent::AmendToggled(*on));
                            this.amend = *on;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(
                    Button::new("commit-go")
                        .label(label)
                        .primary()
                        .small()
                        .disabled(!can)
                        .tooltip(if self.amend {
                            "Replace the last commit with the staged changes and this message"
                        } else {
                            "Commit the staged changes"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                ),
        );
        if !self.trusted {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1)
                    .text_small()
                    .text_color(p.warning)
                    .child(Icon::new(gpui_kit::assets::IconName::ShieldAlert).xsmall())
                    .child("Untrusted folder: git hooks will not run."),
            );
        }
        if let Some(what) = busy {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1)
                    .text_small()
                    .text_color(p.text_muted)
                    .child(Spinner::new().xsmall().color(p.text_muted))
                    .child(div().flex_1().truncate().child(what))
                    .child(
                        Button::new("git-cancel")
                            .label("Cancel")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Cancel))),
                    ),
            );
        } else if let Some(o) = self.outcome.clone() {
            let (tone, icon) = if o.ok {
                (p.success, IconName::CircleCheck)
            } else {
                (p.danger, IconName::CircleX)
            };
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S0_5)
                    .text_small()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(space::S1)
                            .child(Icon::new(icon).xsmall().flex_none().text_color(tone))
                            .child(div().flex_1().min_w_0().text_color(p.text).child(o.text))
                            .child(
                                super::row_button(
                                    "git-outcome-close",
                                    IconName::Close,
                                    "Dismiss",
                                    cx,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.outcome = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .children(o.detail.map(|d| {
                        div()
                            .id("git-outcome-detail")
                            .max_h(px(DETAIL_H))
                            .overflow_y_scroll()
                            .px(space::S1)
                            .rounded(radius::SM)
                            .bg(p.inset)
                            .font_family(mono.clone())
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(d)
                    })),
            );
        }
        col.into_any_element()
    }
}
