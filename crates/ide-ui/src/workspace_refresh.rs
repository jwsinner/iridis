//! Leaving a folder while work runs (ADRs 0192, 1084, 1230, 1250). Refresh Project, opening
//! another folder (Open Folder, a project found under the folder, New Project), quitting
//! and closing the window end the folder's terminals and stop its run, test run, debug
//! session and dependency fetch. While any of them is doing work they ask first, naming
//! what ends; with nothing running they go ahead at once, as before. Quitting and closing
//! fold the question into the one about unsaved files (`workspace_leave.rs`).

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::{App, Context, ParentElement as _, SharedString, Styled as _, Window, div};

use crate::design::TypeScale as _;
use crate::terminal::panel::PtySlot;

use super::Workspace;

/// The terminals as listed for counting: whether each is a shell, and its process.
pub(super) type Sessions = Vec<(bool, Option<PtySlot>)>;

/// The way the folder is being left: it names the question's subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Leaving {
    Refresh,
    /// Open Folder, a project found under the folder, or New Project's new folder.
    OpenFolder,
    Quit,
    /// The window's close button (the last window: Iridis quits).
    Close,
}

impl Leaving {
    fn subject(self) -> &'static str {
        match self {
            Leaving::Refresh => "Refresh Project",
            Leaving::OpenFolder => "Opening another folder",
            Leaving::Quit => "Quitting",
            Leaving::Close => "Closing Iridis",
        }
    }
}

/// What leaving the folder would end, as counted just before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct LiveWork {
    /// Terminal tabs whose process runs (they all end).
    pub terminals: usize,
    /// Of those, the ones doing work: a shell running a command, a run configuration, a
    /// git command, or a run still waiting to start.
    pub busy_terminals: usize,
    /// The run of the folder, if one is alive or starting: "the running app", "the IEx
    /// session".
    pub run: Option<&'static str>,
    pub tests: bool,
    /// A debugger session not already covered by the run or the test run.
    pub debugger: bool,
    pub fetch: bool,
}

impl LiveWork {
    /// Whether anything is doing work (an idle shell is not).
    pub(super) fn busy(&self) -> bool {
        self.busy_terminals > 0 || self.run.is_some() || self.tests || self.debugger || self.fetch
    }

    /// The question's text, or `None` when nothing is doing work (go ahead at once).
    pub(super) fn question(&self, leaving: Leaving) -> Option<String> {
        if !self.busy() {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        if self.terminals > 0 {
            let n = self.terminals;
            parts.push(if n == 1 {
                "ends 1 terminal".to_owned()
            } else {
                format!("ends {n} terminals")
            });
        }
        if let Some(run) = self.run {
            parts.push(format!("stops {run}"));
        }
        if self.tests {
            parts.push("stops the test run".to_owned());
        }
        if self.debugger {
            parts.push("ends the debug session".to_owned());
        }
        if self.fetch {
            parts.push("cancels the dependency fetch".to_owned());
        }
        let list = match parts.as_slice() {
            [] => return None,
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        };
        Some(format!("{} {list}.", leaving.subject()))
    }

    /// The detail line: which terminals are working.
    pub(super) fn detail(&self) -> Option<String> {
        match self.busy_terminals {
            0 => None,
            1 if self.terminals == 1 => Some("It is running a command.".to_owned()),
            1 => Some("1 of them is running a command.".to_owned()),
            n if n == self.terminals => Some("Each is running a command.".to_owned()),
            n => Some(format!("{n} of them are running a command.")),
        }
    }
}

/// The question's dialog for one way of leaving (Refresh Project's, opening another
/// folder's). Quitting and closing have their own, which also asks about unsaved files.
pub(super) struct Ask {
    pub title: &'static str,
    pub confirm: &'static str,
    pub cancel_id: &'static str,
    pub confirm_id: &'static str,
    /// The journey probe's keys for the question and the answer.
    pub question_key: &'static str,
    pub answer_key: &'static str,
    /// A muted line on what the action does.
    pub note: &'static str,
}

const REFRESH_ASK: Ask = Ask {
    title: "Refresh Project?",
    confirm: "Refresh",
    cancel_id: "refresh-cancel",
    confirm_id: "refresh-confirm",
    question_key: "refresh_question",
    answer_key: "refresh_answer",
    note: "Refreshing reopens the folder: the services restart with the toolchain as it is now.",
};

pub(super) const OPEN_FOLDER_ASK: Ask = Ask {
    title: "Open Another Folder?",
    confirm: "Open",
    cancel_id: "leave-cancel",
    confirm_id: "leave-confirm",
    question_key: "leave_question",
    answer_key: "leave_answer",
    note: "Terminals and runs belong to the folder they started in.",
};

/// What to do once the question is answered yes.
pub(super) type Then = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

impl Workspace {
    /// What leaving now would end, but the terminals' state: their sessions are returned
    /// to be looked at off the UI thread ([`Self::count_terminals_then`]).
    pub(super) fn live_work(&self, cx: &App) -> (LiveWork, Sessions) {
        let sessions = self.terminal.panel.read(cx).live_sessions();
        let rt = self.runtime.service.read(cx);
        let run = rt.active().then(|| {
            let iex = rt.starting == Some(crate::runtime_ui::RunKind::Iex)
                || rt
                    .slot
                    .as_ref()
                    .is_some_and(|s| s.kind == crate::runtime_ui::RunKind::Iex);
            if iex {
                "the IEx session"
            } else {
                "the running app"
            }
        });
        let tests = self.tests_ui.service.read(cx).active_run().is_some();
        let debugger = self.debug.service.read(cx).attached() && run.is_none() && !tests;
        let work = LiveWork {
            terminals: sessions.len(),
            busy_terminals: 0,
            run,
            tests,
            debugger,
            fetch: self.fetch_running(),
        };
        (work, sessions)
    }

    /// Counts the busy terminals off the UI thread (one `tcgetpgrp` each on Unix, a job
    /// query on Windows), then runs `then` with the whole count.
    pub(super) fn count_terminals_then(
        &mut self,
        mut work: LiveWork,
        sessions: Sessions,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, LiveWork, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            work.busy_terminals = cx
                .background_executor()
                .spawn(async move { busy_terminals(&sessions) })
                .await;
            this.update_in(cx, |this, window, cx| then(this, work, window, cx))
                .ok();
        })
        .detach();
    }

    /// Counts what leaving would end, then runs `then`: at once when no terminal is open.
    fn with_live_work(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, LiveWork, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (work, sessions) = self.live_work(cx);
        if sessions.is_empty() {
            then(self, work, window, cx);
        } else {
            self.count_terminals_then(work, sessions, window, cx, then);
        }
    }

    /// Refresh Project: asks first while something would be cut short (see the module
    /// docs).
    pub(super) fn refresh_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some(token) = self.leave_begin("refresh project", window, cx) else {
            return;
        };
        self.with_live_work(window, cx, move |this, work, window, cx| {
            let Some(question) = work.question(Leaving::Refresh) else {
                this.leave.end(token);
                this.refresh_now(root, window, cx);
                return;
            };
            log::info!("refresh project: asking first ({question})");
            let then: Then =
                Rc::new(move |this, window, cx| this.refresh_now(root.clone(), window, cx));
            this.ask_before_leaving(
                token,
                &REFRESH_ASK,
                question,
                work.detail(),
                then,
                None,
                window,
                cx,
            );
        });
    }

    /// Opens `root` in place of the open folder (Open Folder, a project found under the
    /// folder, New Project's new folder), asking first while work would end (ADR 1250).
    /// `then` runs after the folder opened; `cancelled` is a notice for a Cancel.
    pub(super) fn open_folder_asking(
        &mut self,
        root: std::path::PathBuf,
        then: Option<Then>,
        cancelled: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open: Then = Rc::new(move |this, window, cx| {
            this.open_folder(root.clone(), window, cx);
            if let Some(then) = &then {
                then(this, window, cx);
            }
        });
        if self.root.is_none() {
            open(self, window, cx);
            return;
        }
        let Some(token) = self.leave_begin("open folder", window, cx) else {
            return;
        };
        self.with_live_work(window, cx, move |this, work, window, cx| {
            let Some(question) = work.question(Leaving::OpenFolder) else {
                this.leave.end(token);
                open(this, window, cx);
                return;
            };
            log::info!("open folder: asking first ({question})");
            this.ask_before_leaving(
                token,
                &OPEN_FOLDER_ASK,
                question,
                work.detail(),
                open,
                cancelled,
                window,
                cx,
            );
        });
    }

    /// The question (gpui-component's `Dialog`: GPUI's own prompt on Linux is a fallback
    /// window the journey driver cannot answer). Cancel, Esc or closing it changes nothing.
    #[allow(clippy::too_many_arguments)]
    fn ask_before_leaving(
        &mut self,
        token: u64,
        ask: &'static Ask,
        question: String,
        detail: Option<String>,
        then: Then,
        cancelled: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::journey::shown(ask.question_key, &question);
        crate::journey::shown(ask.answer_key, "");
        self.leave
            .stage(token, super::leave_flow::LeaveStage::Asking);
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let p = *crate::design::colors(cx);
            let (this, then, cancelled) = (this.clone(), then.clone(), cancelled.clone());
            let this_cancel = this.clone();
            let this_closed = this.clone();
            dialog
                // Esc, Enter or a click outside: as Cancel (ADR 1283).
                .on_close(move |_, _, cx| {
                    this_closed
                        .update(cx, |this, _| this.leave_stay(token))
                        .ok();
                })
                .title(ask.title)
                .w(crate::design::size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(crate::design::space::S2)
                        .text_ui()
                        .child(question.clone())
                        .children(detail.clone())
                        .child(div().text_color(p.text_muted).child(ask.note)),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new(ask.cancel_id)
                                .label("Cancel")
                                .outline()
                                .on_click(move |_, window, cx| {
                                    log::info!("{}: cancelled", ask.title);
                                    crate::journey::shown(ask.answer_key, "Cancel");
                                    this_cancel
                                        .update(cx, |this, _| this.leave_stay(token))
                                        .ok();
                                    window.close_dialog(cx);
                                    if let Some(n) = cancelled.clone() {
                                        this_cancel
                                            .update(cx, |this, cx| {
                                                this.status.update(cx, |s, cx| s.notice(n, cx))
                                            })
                                            .ok();
                                    }
                                }),
                        )
                        .child(
                            Button::new(ask.confirm_id)
                                .label(ask.confirm)
                                .danger()
                                .on_click(move |_, window, cx| {
                                    crate::journey::shown(ask.answer_key, ask.confirm);
                                    this.update(cx, |this, _| this.leave.end(token)).ok();
                                    window.close_dialog(cx);
                                    let then = then.clone();
                                    this.update(cx, |_, cx| {
                                        // After the dialog has closed and handed focus back.
                                        cx.defer_in(window, move |this, window, cx| {
                                            then(this, window, cx)
                                        });
                                    })
                                    .ok();
                                }),
                        ),
                )
        });
    }

    /// Reopens `root`, if it is still the open folder.
    fn refresh_now(
        &mut self,
        root: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.root.as_ref() == Some(&root) {
            self.open_folder(root, window, cx);
        }
    }
}

/// How many of the live terminal tabs are doing work (see [`LiveWork::busy_terminals`]).
/// A shell whose state cannot be read counts as busy: asking once too often is cheaper than
/// ending a command without asking.
fn busy_terminals(sessions: &[(bool, Option<PtySlot>)]) -> usize {
    sessions
        .iter()
        .filter(|(shell, pty)| {
            let Some(pty) = pty else {
                return true;
            };
            let guard = pty
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                None => false,
                Some(_) if !shell => true,
                Some(p) => p.runs_a_command().unwrap_or(true),
            }
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::{Leaving, LiveWork};

    #[test]
    fn nothing_running_refreshes_without_asking() {
        let idle = LiveWork {
            terminals: 2,
            ..LiveWork::default()
        };
        assert_eq!(idle.question(Leaving::Refresh), None);
        assert_eq!(LiveWork::default().question(Leaving::Quit), None);
    }

    #[test]
    fn the_question_names_what_ends() {
        let w = LiveWork {
            terminals: 2,
            busy_terminals: 1,
            run: Some("the running app"),
            ..LiveWork::default()
        };
        assert_eq!(
            w.question(Leaving::Refresh).as_deref(),
            Some("Refresh Project ends 2 terminals and stops the running app.")
        );
        assert_eq!(
            w.detail().as_deref(),
            Some("1 of them is running a command.")
        );
        let w = LiveWork {
            terminals: 1,
            busy_terminals: 1,
            ..LiveWork::default()
        };
        assert_eq!(
            w.question(Leaving::Refresh).as_deref(),
            Some("Refresh Project ends 1 terminal.")
        );
        assert_eq!(w.detail().as_deref(), Some("It is running a command."));
        let w = LiveWork {
            run: Some("the IEx session"),
            tests: true,
            fetch: true,
            ..LiveWork::default()
        };
        assert_eq!(
            w.question(Leaving::Refresh).as_deref(),
            Some(
                "Refresh Project stops the IEx session, stops the test run and cancels the \
                 dependency fetch."
            )
        );
        assert_eq!(w.detail(), None);
        let w = LiveWork {
            terminals: 3,
            busy_terminals: 3,
            debugger: true,
            ..LiveWork::default()
        };
        assert_eq!(
            w.question(Leaving::Refresh).as_deref(),
            Some("Refresh Project ends 3 terminals and ends the debug session.")
        );
        assert_eq!(w.detail().as_deref(), Some("Each is running a command."));
    }

    #[test]
    fn every_way_of_leaving_names_itself() {
        let w = LiveWork {
            terminals: 1,
            busy_terminals: 1,
            run: Some("the running app"),
            ..LiveWork::default()
        };
        assert_eq!(
            w.question(Leaving::OpenFolder).as_deref(),
            Some("Opening another folder ends 1 terminal and stops the running app.")
        );
        assert_eq!(
            w.question(Leaving::Quit).as_deref(),
            Some("Quitting ends 1 terminal and stops the running app.")
        );
        assert_eq!(
            w.question(Leaving::Close).as_deref(),
            Some("Closing Iridis ends 1 terminal and stops the running app.")
        );
        // Idle shells end too, but alone they are not asked about, whichever way.
        let idle = LiveWork {
            terminals: 3,
            ..LiveWork::default()
        };
        for l in [
            Leaving::Refresh,
            Leaving::OpenFolder,
            Leaving::Quit,
            Leaving::Close,
        ] {
            assert_eq!(idle.question(l), None, "{l:?}");
        }
    }
}
