//! Quitting and closing the window while work runs (ADR 1250): one question names the
//! unsaved files and what ends (terminals running a command, the app or IEx, a test run,
//! the debugger, a dependency fetch), never two in a row. With nothing running the
//! unsaved-files question is the platform's prompt, as before; with nothing unsaved and
//! nothing running nothing is asked.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::{Context, ParentElement as _, SharedString, Styled as _, Window, div};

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

/// The buttons of the quit question, by what there is to ask about.
pub(super) fn close_buttons(then_quit: bool, unsaved: bool) -> &'static [&'static str] {
    match (unsaved, then_quit) {
        (true, _) => &["Cancel", "Don't Save", "Save All"],
        (false, true) => &["Cancel", "Quit"],
        (false, false) => &["Cancel", "Close"],
    }
}

impl Workspace {
    /// The quit (or close) question while work runs: `running` names what ends, `unsaved`
    /// is the unsaved-files message and detail, if any. A gpui-component `Dialog`, as
    /// Refresh Project's (ADR 1230): GPUI's prompt on Linux is a fallback window the
    /// journey driver cannot answer.
    pub(super) fn ask_close(
        &mut self,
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
            dialog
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
    }
}

#[cfg(test)]
mod tests {
    use super::{close_buttons, unsaved_text};
    use gpui_kit::SharedString;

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
