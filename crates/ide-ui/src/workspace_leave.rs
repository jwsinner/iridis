//! Quitting and closing the window while work runs (ADR 1250): one question names the
//! unsaved files and what ends (terminals running a command, the app or IEx, a test run,
//! the debugger, a dependency fetch), never two in a row. With nothing running the
//! unsaved-files question is the platform's prompt, as before; with nothing unsaved and
//! nothing running nothing is asked.
//!
//! One way of leaving at a time (ADR 1283): while one is being counted or asked about, a
//! second Quit, the window's ×, Open Folder or Refresh Project is dropped (the open question
//! stays in front), so two questions never stack and the session is not written twice.
//! A quit from outside Iridis on macOS (the Dock, logout, restart) is answered when the
//! question is (ADR 1280).

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::{App, Context, ParentElement as _, SharedString, Styled as _, Window, div};
use std::time::{Duration, Instant};

use crate::design::TypeScale as _;

use super::Workspace;

/// The unsaved-files question's message and detail (`dirty` tabs, `parked` tabs closed by
/// a Move to Trash with unsaved text, whether their text can be kept for the next start).
pub(super) fn unsaved_text(
    dirty: usize,
    parked: &[SharedString],
    can_keep: bool,
) -> (String, String) {
    let total = dirty + parked.len();
    let msg = if total == 1 {
        "You have 1 unsaved file.".to_owned()
    } else {
        format!("You have {total} unsaved files.")
    };
    let trash = ide_fs::delete::Trash::display_name();
    let detail = match parked {
        [] => "Save them before closing?".to_owned(),
        [one] if !can_keep => format!(
            "Save them before closing? {one} was moved to the {trash}: its unsaved text is \
             lost when Iridis closes, because recovery snapshots are off."
        ),
        more if !can_keep => format!(
            "Save them before closing? {} files were moved to the {trash}: their unsaved \
             text is lost when Iridis closes, because recovery snapshots are off.",
            more.len()
        ),
        [one] => format!(
            "Save them before closing? {one} was moved to the {trash}: its unsaved text is \
             kept and offered when Iridis next starts."
        ),
        more => format!(
            "Save them before closing? {} files were moved to the {trash}: their unsaved \
             text is kept and offered when Iridis next starts.",
            more.len()
        ),
    };
    (msg, detail)
}

/// Where a way of leaving is (ADR 1283).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LeaveStage {
    /// What would end is being counted (the terminals, off the UI thread), since then.
    Counting(Instant),
    /// Iridis's question is open.
    Asking,
    /// The platform's unsaved-files prompt is open.
    Prompting,
}

/// A count that has not come back in this long is treated as gone (it cannot hold every
/// later Quit back if its task was lost).
const COUNT_STALE: Duration = Duration::from_secs(10);

/// A system end's second round of snapshots, after the saves in flight finished, gets at
/// least this long (ADR 1361): one fsynced snapshot per file a save just recorded.
const RESNAPSHOT: Duration = Duration::from_millis(250);

/// The way of leaving under way, if any (ADR 1283). Each has a number, so a late answer of
/// an earlier question cannot end a later one.
#[derive(Debug, Default)]
pub(super) struct LeaveGuard {
    now: Option<(u64, LeaveStage)>,
    last: u64,
}

impl LeaveGuard {
    /// Whether a way of leaving is under way. `dialog_open`: a dialog is open in the window
    /// (a question closed some way its buttons did not see is no longer under way).
    pub(super) fn busy(&self, now: Instant, dialog_open: bool) -> bool {
        match self.now {
            None => false,
            Some((_, LeaveStage::Counting(at))) => now.duration_since(at) < COUNT_STALE,
            Some((_, LeaveStage::Asking)) => dialog_open,
            Some((_, LeaveStage::Prompting)) => true,
        }
    }

    /// Ends a way of leaving that is no longer under way although nothing ended it: a
    /// question closed some way its buttons and `on_close` did not see (gpui-component
    /// calls `on_close` for Esc, the backdrop and its own buttons, not for a
    /// `close_dialog` or `close_all_dialogs` in code), or a count that never came back.
    /// Returns its number: a quit from outside Iridis that waited on it must be answered.
    pub(super) fn settle(&mut self, now: Instant, dialog_open: bool) -> Option<u64> {
        let (token, _) = self.now?;
        if self.busy(now, dialog_open) {
            return None;
        }
        self.now = None;
        Some(token)
    }

    /// The question `token` is open as far as the guard knows (Iridis's dialog).
    pub(super) fn asking(&self, token: u64) -> bool {
        self.now == Some((token, LeaveStage::Asking))
    }

    /// Starts a way of leaving, unless one is under way (`None`: drop this one).
    pub(super) fn begin(&mut self, now: Instant, dialog_open: bool) -> Option<u64> {
        if self.busy(now, dialog_open) {
            return None;
        }
        self.last += 1;
        self.now = Some((self.last, LeaveStage::Counting(now)));
        Some(self.last)
    }

    /// `token` reached `stage`.
    pub(super) fn stage(&mut self, token: u64, stage: LeaveStage) {
        if let Some((t, s)) = &mut self.now
            && *t == token
        {
            *s = stage;
        }
    }

    /// Ends `token`'s way of leaving; whether it was the one under way.
    pub(super) fn end(&mut self, token: u64) -> bool {
        if self.now.is_some_and(|(t, _)| t == token) {
            self.now = None;
            true
        } else {
            false
        }
    }
}

/// Answers a quit that came from outside Iridis (macOS: the Dock, logout, restart; ADR
/// 1280): `quit` lets it go ahead. Whether one was waiting.
pub(crate) fn answer_os_quit(quit: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::macos::answer_terminate(quit)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = quit;
        false
    }
}

/// Quits Iridis: lets a quit from outside that waits for the answer go ahead, or quits.
pub(crate) fn quit_app(cx: &mut App) {
    // Iridis's own quit, whichever way AppKit is told (ADR 1300).
    crate::system_end::quit_requested();
    if !answer_os_quit(true) {
        crate::system_end::quit(cx);
    }
}

/// The buttons of the quit question, by what there is to ask about.
pub(super) fn close_buttons(then_quit: bool, unsaved: bool) -> &'static [&'static str] {
    match (unsaved, then_quit) {
        (true, _) => &["Cancel", "Don't Save", "Save All"],
        (false, true) => &["Cancel", "Quit"],
        (false, false) => &["Cancel", "Close"],
    }
}

impl Workspace {
    /// Whether a way of leaving is being counted or asked about (ADR 1283), for a quit
    /// from outside Iridis (macOS, ADR 1280).
    #[cfg(target_os = "macos")]
    pub(crate) fn leave_under_way(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let open = window.has_active_dialog(cx);
        self.leave_settle(open, false);
        self.leave.busy(Instant::now(), open)
    }

    /// Ends a way of leaving no longer under way that nothing ended (ADR 1301). `answer`:
    /// a quit from outside Iridis waiting now waited on it, and is told no, so AppKit does
    /// not wait for ever (not when a new way of leaving starts: a quit waiting then is the
    /// new one's).
    fn leave_settle(&mut self, dialog_open: bool, answer: bool) {
        if let Some(token) = self.leave.settle(Instant::now(), dialog_open) {
            log::info!("leaving: question {token} closed unseen or lost: staying");
            if answer {
                answer_os_quit(false);
            }
        }
    }

    /// The system ends Iridis (ADR 1300): the fast part of quitting, nothing asked. The
    /// session and the window's place are written, and every dirty file's text goes to its
    /// recovery snapshot and is kept for the next start, by `deadline` (shared by every
    /// window, ADR 1333). A save in flight is settled afterwards
    /// ([`finish_system_end`](Self::finish_system_end)), so a hung one cannot keep the text
    /// from being kept.
    pub(crate) fn keep_for_system_end(
        &mut self,
        deadline: std::time::Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> crate::editor::KeepUnderWay {
        self.write_session(true, cx);
        crate::window_fit::save(window.window_bounds());
        self.editors
            .update(cx, |e, _| e.keep_for_system_end(deadline))
    }

    /// The system ends Iridis, last step: a save in flight finishes (its file is not left
    /// half-written), and the snapshots it made stale are written again with the saved
    /// file's stamp (ADR 1361), by `deadline`, or [`RESNAPSHOT`] after the saves finished
    /// when that is later (a save that took long must not leave its file looking changed on
    /// disk at the next start). Then the store closes.
    pub(crate) fn finish_system_end(
        &mut self,
        under_way: crate::editor::KeepUnderWay,
        deadline: std::time::Instant,
        cx: &mut Context<Self>,
    ) -> crate::editor::KeptForSystemEnd {
        crate::journey::stall_end("settle");
        self.editors.update(cx, |e, cx| {
            let settled = e.settle_saves_blocking(cx);
            let deadline = if settled > 0 {
                deadline.max(Instant::now() + RESNAPSHOT)
            } else {
                deadline
            };
            e.finish_system_end(under_way, deadline)
        })
    }

    /// Starts a way of leaving (`what` names it in the log); `None` when another is under
    /// way: this one is dropped, the open question stays in front.
    pub(super) fn leave_begin(
        &mut self,
        what: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<u64> {
        let open = window.has_active_dialog(cx);
        self.leave_settle(open, false);
        let token = self.leave.begin(Instant::now(), open);
        if token.is_none() {
            log::info!("{what}: a question about leaving is already open: dropped");
        }
        token
    }

    /// `token`'s way of leaving ends with Iridis staying (Cancel, a failed Save All, the
    /// question closed): a quit from outside that waits is told no.
    pub(super) fn leave_stay(&mut self, token: u64) {
        if self.leave.end(token) {
            answer_os_quit(false);
        }
    }

    /// The quit (or close) question while work runs: `running` names what ends, `unsaved`
    /// is the unsaved-files message and detail, if any. A gpui-component `Dialog`, as
    /// Refresh Project's (ADR 1230): GPUI's prompt on Linux is a fallback window the
    /// journey driver cannot answer.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ask_close(
        &mut self,
        token: u64,
        then_quit: bool,
        running: String,
        detail: Option<String>,
        unsaved: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!(
            "{}: asking first ({running}{})",
            if then_quit { "quit" } else { "close" },
            if unsaved.is_some() {
                "; files unsaved"
            } else {
                ""
            }
        );
        crate::journey::shown("quit_question", &running);
        crate::journey::shown(
            "quit_unsaved",
            unsaved.as_ref().map_or("", |(m, _)| m.as_str()),
        );
        crate::journey::shown("quit_answer", "");
        self.leave.stage(token, LeaveStage::Asking);
        let this = cx.entity().downgrade();
        let buttons = close_buttons(then_quit, unsaved.is_some());
        window.open_dialog(cx, move |dialog: Dialog, _, _| {
            let (unsaved_msg, unsaved_detail) = match &unsaved {
                Some((m, d)) => (Some(m.clone()), Some(d.clone())),
                None => (None, None),
            };
            let mut footer = DialogFooter::new();
            for (i, &label) in buttons.iter().enumerate() {
                let id = match label {
                    "Cancel" => "quit-cancel",
                    "Don't Save" => "quit-discard",
                    "Save All" => "quit-save",
                    _ => "quit-confirm",
                };
                let mut b = Button::new(id).label(label);
                b = match label {
                    "Cancel" | "Don't Save" => b.outline(),
                    "Save All" => b.primary(),
                    _ => b.danger(),
                };
                let this = this.clone();
                footer = footer.child(b.on_click(move |_, window, cx| {
                    log::info!("{}: {label}", if then_quit { "quit" } else { "close" });
                    crate::journey::shown("quit_answer", label);
                    // Ended before the dialog closes, so its close handler finds nothing
                    // left to cancel.
                    this.update(cx, |this, _| {
                        if i == 0 {
                            this.leave_stay(token);
                        } else {
                            this.leave.end(token);
                        }
                    })
                    .ok();
                    window.close_dialog(cx);
                    if i == 0 {
                        return;
                    }
                    this.update(cx, |_, cx| {
                        // After the dialog has closed and handed focus back.
                        cx.defer_in(window, move |this, window, cx| {
                            if label == "Save All" {
                                this.save_all_and_close(then_quit, window, cx);
                            } else {
                                this.shut_down(cx);
                                this.close_now(then_quit, window, cx);
                            }
                        });
                    })
                    .ok();
                }));
            }
            let closed = this.clone();
            dialog
                // Esc, Enter or a click outside: as Cancel.
                .on_close(move |_, _, cx| {
                    closed.update(cx, |this, _| this.leave_stay(token)).ok();
                })
                .title(if then_quit {
                    "Quit Iridis?"
                } else {
                    "Close Iridis?"
                })
                .w(crate::design::size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(crate::design::space::S2)
                        .text_ui()
                        .children(unsaved_msg)
                        .child(running.clone())
                        .children(detail.clone())
                        .children(unsaved_detail),
                )
                .footer(footer)
        });
        // A question closed in code skips `on_close` (ADR 1301): while it is open, look
        // twice a second whether it is still there.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(UNSEEN_CLOSE_POLL).await;
                let over = this.update_in(cx, |this, window, cx| {
                    if !this.leave.asking(token) {
                        return true;
                    }
                    if window.has_active_dialog(cx) {
                        return false;
                    }
                    this.leave_settle(false, true);
                    true
                });
                if over.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// How often an open quit question checks that its dialog is still there (ADR 1301).
const UNSEEN_CLOSE_POLL: Duration = Duration::from_millis(500);

#[cfg(test)]
mod tests {
    use super::{COUNT_STALE, LeaveGuard, LeaveStage, close_buttons, unsaved_text};
    use gpui_kit::SharedString;
    use std::time::Instant;

    /// ADR 1283: one way of leaving at a time; a repeat is dropped while it is counted or
    /// asked about, and a question closed unseen, a lost count or an earlier question's late
    /// answer does not hold later ones back.
    #[test]
    fn one_way_of_leaving_at_a_time() {
        let t0 = Instant::now();
        let mut g = LeaveGuard::default();
        let quit = g.begin(t0, false).unwrap();
        assert_eq!(g.begin(t0, false), None, "a second Quit while counting");
        g.stage(quit, LeaveStage::Asking);
        assert_eq!(g.begin(t0, true), None, "the × while the question is open");
        assert!(g.end(quit));
        let open = g.begin(t0, false).unwrap();
        assert_ne!(open, quit);
        // A late answer of the first question ends nothing.
        assert!(!g.end(quit));
        assert!(g.busy(t0, false));
        g.stage(open, LeaveStage::Prompting);
        assert_eq!(g.begin(t0, false), None, "the platform's prompt is open");
        assert!(g.end(open));
        // A question closed some way its buttons did not see.
        let q = g.begin(t0, false).unwrap();
        g.stage(q, LeaveStage::Asking);
        assert!(g.begin(t0, false).is_some());
        // A count that never came back.
        assert!(g.begin(t0 + COUNT_STALE, false).is_some());
    }

    /// ADR 1301: a question closed in code (no `on_close`) is settled, and its number given
    /// back so a quit from outside that waited on it is answered; an open one is not.
    #[test]
    fn a_question_closed_unseen_is_settled_once() {
        let t0 = Instant::now();
        let mut g = LeaveGuard::default();
        assert_eq!(g.settle(t0, false), None, "nothing under way");
        let q = g.begin(t0, false).unwrap();
        g.stage(q, LeaveStage::Asking);
        assert!(g.asking(q));
        assert_eq!(g.settle(t0, true), None, "its dialog is open");
        assert_eq!(g.settle(t0, false), Some(q), "its dialog went unseen");
        assert!(!g.asking(q));
        assert_eq!(g.settle(t0, false), None, "settled once");
        // The platform's prompt answers through its own channel: never settled here.
        let p = g.begin(t0, false).unwrap();
        g.stage(p, LeaveStage::Prompting);
        assert_eq!(g.settle(t0, false), None);
        assert!(g.end(p));
        // A count that never came back.
        let c = g.begin(t0, false).unwrap();
        assert_eq!(g.settle(t0, false), None);
        assert_eq!(g.settle(t0 + COUNT_STALE, false), Some(c));
    }

    #[test]
    fn the_quit_question_offers_saving_only_with_unsaved_files() {
        assert_eq!(close_buttons(true, false), ["Cancel", "Quit"]);
        assert_eq!(close_buttons(false, false), ["Cancel", "Close"]);
        assert_eq!(
            close_buttons(true, true),
            ["Cancel", "Don't Save", "Save All"]
        );
        assert_eq!(
            close_buttons(false, true),
            ["Cancel", "Don't Save", "Save All"]
        );
    }

    #[test]
    fn unsaved_files_are_counted_with_the_kept_tabs() {
        let (msg, detail) = unsaved_text(1, &[], true);
        assert_eq!(msg, "You have 1 unsaved file.");
        assert_eq!(detail, "Save them before closing?");
        let (msg, detail) = unsaved_text(1, &[SharedString::from("a.ex")], false);
        assert_eq!(msg, "You have 2 unsaved files.");
        assert!(detail.contains("a.ex was moved to the"), "{detail}");
        assert!(detail.contains("recovery snapshots are off"), "{detail}");
    }
}
