//! Refresh Project (ADRs 0192, 1084, 1230): reopening the folder ends its terminals and
//! stops its run, test run, debug session and dependency fetch. While any of them is doing
//! work it asks first, naming what ends; with nothing running it refreshes at once, as
//! before.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::{Context, ParentElement as _, Styled as _, Window, div};

use crate::design::TypeScale as _;

use super::Workspace;

/// What a refresh would end, as counted just before it.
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
    /// The question's text, or `None` when nothing is doing work (refresh at once).
    pub(super) fn question(&self) -> Option<String> {
        let busy = self.busy_terminals > 0
            || self.run.is_some()
            || self.tests
            || self.debugger
            || self.fetch;
        if !busy {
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
        Some(format!("Refresh Project {list}."))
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

impl Workspace {
    /// Refresh Project: asks first while something would be cut short (see the module
    /// docs). The terminals are looked at off the UI thread (one `tcgetpgrp` each on Unix,
    /// a job query on Windows).
    pub(super) fn refresh_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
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
        let mut work = LiveWork {
            terminals: sessions.len(),
            busy_terminals: 0,
            run,
            tests,
            debugger,
            fetch: self.fetch_running(),
        };
        cx.spawn_in(window, async move |this, cx| {
            let busy = cx
                .background_executor()
                .spawn(async move { busy_terminals(&sessions) })
                .await;
            work.busy_terminals = busy;
            let Some(question) = work.question() else {
                this.update_in(cx, |this, window, cx| this.refresh_now(root, window, cx))
                    .ok();
                return;
            };
            log::info!("refresh project: asking first ({question})");
            crate::journey::shown("refresh_question", &question);
            crate::journey::shown("refresh_answer", "");
            let detail = work.detail();
            this.update_in(cx, |_, window, cx| {
                let this = cx.entity().downgrade();
                window.open_dialog(cx, move |dialog: Dialog, _, cx| {
                    let p = *crate::design::colors(cx);
                    let (this, root) = (this.clone(), root.clone());
                    dialog
                        .title("Refresh Project?")
                        .w(crate::design::size::DIALOG_SM)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(crate::design::space::S2)
                                .text_ui()
                                .child(question.clone())
                                .children(detail.clone())
                                .child(div().text_color(p.text_muted).child(
                                    "Refreshing reopens the folder: the services restart \
                                     with the toolchain as it is now.",
                                )),
                        )
                        .footer(
                            DialogFooter::new()
                                .child(
                                    Button::new("refresh-cancel")
                                        .label("Cancel")
                                        .outline()
                                        .on_click(|_, window, cx| {
                                            log::info!("refresh project: cancelled");
                                            crate::journey::shown("refresh_answer", "Cancel");
                                            window.close_dialog(cx);
                                        }),
                                )
                                .child(
                                    Button::new("refresh-confirm")
                                        .label("Refresh")
                                        .danger()
                                        .on_click(move |_, window, cx| {
                                            crate::journey::shown("refresh_answer", "Refresh");
                                            window.close_dialog(cx);
                                            let root = root.clone();
                                            this.update(cx, |_, cx| {
                                                // After the dialog has closed and handed focus back.
                                                cx.defer_in(window, move |this, window, cx| {
                                                    this.refresh_now(root, window, cx)
                                                });
                                            })
                                            .ok();
                                        }),
                                ),
                        )
                })
            })
            .ok();
        })
        .detach();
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
fn busy_terminals(sessions: &[(bool, Option<crate::terminal::panel::PtySlot>)]) -> usize {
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
    use super::LiveWork;

    #[test]
    fn nothing_running_refreshes_without_asking() {
        let idle = LiveWork {
            terminals: 2,
            ..LiveWork::default()
        };
        assert_eq!(idle.question(), None);
        assert_eq!(LiveWork::default().question(), None);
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
            w.question().as_deref(),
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
            w.question().as_deref(),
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
            w.question().as_deref(),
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
            w.question().as_deref(),
            Some("Refresh Project ends 3 terminals and ends the debug session.")
        );
        assert_eq!(w.detail().as_deref(), Some("Each is running a command."));
    }
}
