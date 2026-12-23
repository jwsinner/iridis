//! The workspace's trust flow (ticket C-01; spec §9.2, G1, G9; ADRs 0135, 0190, 0455): the
//! trust dialog (modal since U-01, a founder decision), the status-bar trust item, trusting, revoking (with the
//! confirmation when processes run), the trusted-folders list, revocations made in another
//! window, the Expert download consent and a damaged trust store.
//!
//! Store writes (trust, revoke, reload, reset) run on the background executor; the UI thread
//! only does lookups. Trusting hands the new token to [`ProjectServices::open`], which starts
//! the executing pipeline; revoking kills every token for the root at once (nothing new can
//! start), stops the processes the services hold and reopens the services untrusted.

use crate::design::{TypeScale as _, radius, size, ui};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::{Revocation, TrustedProject};

use super::Workspace;
use crate::services::ServicesEvent;
use crate::status::{Toolchain, TrustBadge};
use crate::trust;

/// Trust state of the open folder, for the trust dialog and the status bar.
#[derive(Default)]
pub(super) struct TrustUi {
    /// The open folder is trusted (by its own record or an ancestor's).
    pub trusted: bool,
    /// The trusted ancestor, when the trust is inherited.
    pub via: Option<PathBuf>,
    /// Open the trust dialog once the next frame is drawn (set when an untrusted folder
    /// opens, and by anything that needs trust; ADR 0455).
    pub prompt: bool,
    /// The trust dialog is open.
    pub dialog_open: bool,
    /// "What is restricted mode?" is expanded.
    pub explain: bool,
    /// A store write is in flight.
    pub busy: bool,
    /// The last trust error, shown in the dialog.
    pub error: Option<SharedString>,
    /// The folder as the dialog shows it (canonical, so a symlink shows its target).
    pub shown: SharedString,
    /// The dialog's explanation and its code spans (built once per folder).
    pub body: SharedString,
    pub code: Rc<[std::ops::Range<usize>]>,
}

impl TrustUi {
    /// Fresh state for `root`: trusted when `token` is; untrusted asks with the dialog,
    /// except under a perf driver, where no one is there to answer (ADR 0455).
    pub fn for_folder(root: &Path, token: Option<&TrustedProject>) -> Self {
        let shown = ide_mix::trust::canonical_root(root)
            .unwrap_or_else(|_| root.to_owned())
            .display()
            .to_string();
        let (body, code) = trust::prompt_body();
        let via = token
            .map(|t| t.root().to_owned())
            .filter(|r| r.as_path() != root);
        Self {
            trusted: token.is_some(),
            via,
            prompt: token.is_none() && !crate::perf::any_driver(),
            shown: shown.into(),
            body: body.into(),
            code: code.into(),
            ..Self::default()
        }
    }
}

impl Workspace {
    /// Status-bar badge from the current state.
    pub(super) fn refresh_trust_badge(&mut self, cx: &mut Context<Self>) {
        let badge = if self.root.is_none() {
            TrustBadge::None
        } else if self.trust_ui.trusted {
            TrustBadge::Trusted {
                via: self.trust_ui.via.as_ref().map(|v| {
                    SharedString::from(
                        v.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| v.display().to_string()),
                    )
                }),
            }
        } else {
            TrustBadge::Restricted
        };
        self.status.update(cx, |s, cx| s.set_trust(badge, cx));
    }

    /// The status-bar trust item: the trust dialog (restricted) or the trust details with
    /// "Revoke trust" (trusted).
    pub(super) fn trust_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() {
            return;
        }
        if !self.trust_ui.trusted {
            self.open_trust_dialog(window, cx);
            return;
        }
        self.show_trust_details(window, cx);
    }

    /// Something that needs trust was asked for in a restricted folder: ask with the trust
    /// dialog (after this frame) instead of failing quietly. True when the folder is not
    /// trusted (the caller stops; G9: nothing runs before the user trusts it).
    pub(super) fn needs_trust(&mut self, cx: &mut Context<Self>) -> bool {
        if self.root.is_none() || self.trust_ui.trusted {
            return false;
        }
        self.trust_ui.prompt = true;
        cx.notify();
        true
    }

    /// Opens the trust dialog when one was asked for, once the frame being rendered is
    /// drawn, so the workspace (tree, file, index) paints first and the dialog never delays
    /// `launch.cold` or `ttw.s1` (ADR 0455). Called from the workspace's render.
    pub(super) fn schedule_trust_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.trust_ui.prompt {
            return;
        }
        self.trust_ui.prompt = false;
        if self.root.is_none() || self.trust_ui.trusted || self.trust_ui.dialog_open {
            return;
        }
        let weak = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            weak.update(cx, |this, cx| this.open_trust_dialog(window, cx))
                .ok();
        });
    }

    /// "Trust Folder" (dialog, palette): remember the trust, then start the trusted flow.
    pub(super) fn trust_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.trust_ui.trusted || self.trust_ui.busy {
            return;
        }
        self.trust_ui.busy = true;
        self.trust_ui.error = None;
        cx.notify();
        let store = self.trust.clone();
        let at = root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { trust::lock(&store).trust(&at) })
                .await;
            this.update(cx, |this, cx| {
                this.trust_ui.busy = false;
                match r {
                    Ok(token) => this.became_trusted(root, token, false, cx),
                    Err(e) => {
                        log::warn!("trusting {} failed: {e}", root.display());
                        this.trust_ui.error = Some(format!("Could not trust it: {e}").into());
                        // Ask again, with the error in the dialog.
                        this.trust_ui.prompt = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The open folder is trusted now (`token`): run the trusted flow.
    pub(super) fn became_trusted(
        &mut self,
        root: PathBuf,
        token: TrustedProject,
        elsewhere: bool,
        cx: &mut Context<Self>,
    ) {
        if self.root.as_ref() != Some(&root) || !token.covers(&root) {
            return;
        }
        log::info!(
            "trusted {} (via {}): starting the toolchain, the project probe and Expert",
            root.display(),
            token.root().display()
        );
        self.trust_ui = TrustUi::for_folder(&root, Some(&token));
        self.status
            .update(cx, |s, cx| s.set_toolchain(Toolchain::Checking, cx));
        let t = token.clone();
        self.services
            .update(cx, |s, cx| s.open(root.clone(), Some(t), None, cx));
        self.refresh_trust_badge(cx);
        // Git filter drivers follow trust (C-09 step 1).
        self.git_trust_changed(cx);
        self.debug_trust_changed(cx);
        self.hex_trust_changed(cx);
        self.warm_trust_changed(cx);
        self.lint_runnable_changed(cx);
        self.phoenix_runnable_changed(cx);
        let msg = if elsewhere {
            format!("{} was trusted in another window", self.project_name)
        } else {
            format!(
                "Trusted {}: its toolchain and Expert start now",
                self.project_name
            )
        };
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        cx.notify();
    }

    /// "Revoke trust" for `path` (the open folder or a row of the trusted-folders list).
    /// Asks first when owned processes of that project are running.
    pub(super) fn revoke_trust(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview = trust::lock(&self.trust).preview_revoke(&path);
        let Some(preview) = preview else {
            self.status.update(cx, |s, cx| {
                s.notice("This folder is not trusted".into(), cx)
            });
            return;
        };
        let running = self.services.read(cx).running_for(Some(&preview));
        if running == 0 {
            self.do_revoke(path, window, cx);
            return;
        }
        let msg = format!("Revoke trust for {}?", preview.root.display());
        // Short: GPUI's fallback prompt (Linux) does not wrap the detail line.
        let detail = format!(
            "This stops {running} running process{}.",
            if running == 1 { "" } else { "es" }
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &msg,
            Some(&detail),
            &["Revoke and stop", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.do_revoke(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn do_revoke(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.trust.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { trust::lock(&store).revoke(&path) })
                .await;
            this.update(cx, |this, cx| match r {
                Ok(Some(rev)) => this.revoked(rev, false, cx),
                Ok(None) => {}
                Err(e) => this.status.update(cx, |s, cx| {
                    s.notice(format!("Could not revoke trust: {e}").into(), cx)
                }),
            })
            .ok();
        })
        .detach();
    }

    /// `rev`'s tokens are dead. If it covers the open folder: stop what runs, back to
    /// restricted mode (banner, static toolchain, provisional model).
    pub(super) fn revoked(&mut self, rev: Revocation, elsewhere: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if !root.starts_with(&rev.root) {
            log::info!(
                "trust for {} revoked (not the open folder)",
                rev.root.display()
            );
            return;
        }
        let stopped = self.services.update(cx, |s, cx| {
            let n = s.revoke(&rev, cx);
            s.open(root.clone(), None, None, cx);
            n
        });
        self.trust_ui = TrustUi::for_folder(&root, None);
        // Revoked on purpose: restricted without asking again (the status item asks).
        self.trust_ui.prompt = false;
        // The app's run ends with the trust (G9).
        self.runtime_shutdown(cx);
        // So do the terminals started with it (ADR 0415).
        self.terminal_trust_revoked(cx);
        self.iterate_folder_closed(cx);
        self.status
            .update(cx, |s, cx| s.set_toolchain(Toolchain::Checking, cx));
        self.refresh_trust_badge(cx);
        self.git_trust_changed(cx);
        self.debug_trust_changed(cx);
        self.hex_trust_changed(cx);
        self.warm_trust_changed(cx);
        self.lint_runnable_changed(cx);
        self.phoenix_runnable_changed(cx);
        let what = if stopped == 0 {
            String::new()
        } else {
            format!(
                "; stopping {stopped} process{}",
                if stopped == 1 { "" } else { "es" }
            )
        };
        let msg = if elsewhere {
            format!(
                "Trust for {} was revoked in another window{what}",
                rev.root.display()
            )
        } else {
            format!("Trust revoked: nothing in this folder runs now{what}")
        };
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        cx.notify();
    }

    /// The window gained focus: re-read the store (another window may have trusted or
    /// revoked), off the UI thread.
    pub(super) fn reload_trust(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let store = self.trust.clone();
        let task = cx.spawn(async move |this, cx| {
            let at = root.clone();
            let (revs, token) = cx
                .background_executor()
                .spawn(async move {
                    let mut s = trust::lock(&store);
                    let revs = s.reload().unwrap_or_else(|e| {
                        log::warn!("trust store reload: {e}");
                        Vec::new()
                    });
                    (revs, s.get(&at))
                })
                .await;
            this.update(cx, |this, cx| {
                for rev in revs {
                    this.revoked(rev, true, cx);
                }
                if !this.trust_ui.trusted
                    && let Some(token) = token
                {
                    this.became_trusted(root, token, true, cx);
                }
            })
            .ok();
        });
        self.tasks.push(task);
    }

    /// The trusted state's details (status item click): root, since when, Revoke.
    /// "Show details" on the Application view's probe-failed row: the message and the raw
    /// output (monospace, copyable), with Retry.
    pub(super) fn show_probe_details(
        &mut self,
        message: SharedString,
        detail: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (muted, border, mono) = (
                theme.muted_foreground,
                theme.border,
                theme.mono_font_family.clone(),
            );
            let retry = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    weak.update(cx, |this, cx| {
                        this.services.update(cx, |s, cx| s.reprobe_now(cx))
                    })
                    .ok();
                }
            };
            let copy = {
                let text = SharedString::from(format!("{message}\n\n{detail}"));
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                }
            };
            let body = if detail.is_empty() {
                div()
                    .text_color(muted)
                    .child("The probe left no further output.")
                    .into_any_element()
            } else {
                div()
                    .id("probe-detail")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(radius::MD)
                    .border_1()
                    .border_color(border)
                    .font_family(mono)
                    .text_small()
                    .whitespace_normal()
                    .child(detail.clone())
                    .into_any_element()
            };
            dialog
                .title("The project probe failed")
                .w(size::DIALOG)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(message.clone())
                        .child(div().text_color(muted).child(
                            "The Application view shows the apps read from files until a \
                             probe succeeds. Editing, Expert and tests are not affected.",
                        ))
                        .child(body),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("probe-copy")
                                .label("Copy")
                                .outline()
                                .on_click(copy),
                        )
                        .child(
                            Button::new("probe-close")
                                .label("Close")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("probe-retry-dialog")
                                .label("Retry")
                                .primary()
                                .on_click(retry),
                        ),
                )
        });
    }

    fn show_trust_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let record = trust::lock(&self.trust).record_for(&root);
        let Some((granted, since)) = record else {
            return;
        };
        let line = if granted == root {
            format!("{} is trusted since {}.", granted.display(), date(since))
        } else {
            format!(
                "Trusted through {} (trusted since {}), which contains this folder.",
                granted.display(),
                date(since)
            )
        };
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let revoke = {
                let (weak, root) = (weak.clone(), root.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    let root = root.clone();
                    weak.update(cx, |this, cx| this.revoke_trust(root, window, cx))
                        .ok();
                }
            };
            dialog
                .title("This folder is trusted")
                .w(size::DIALOG_SM)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(line.clone())
                        .child(div().text_color(muted).child(
                            "Iridis may run its toolchain, the project probe, Expert and \
                             tests. Revoking stops them and returns to restricted mode.",
                        )),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("trust-details-close")
                                .label("Close")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("trust-details-revoke")
                                .label("Revoke Trust")
                                .danger()
                                .on_click(revoke),
                        ),
                )
        });
    }

    /// "Manage Trusted Folders…": every trusted root, since when, with Revoke.
    pub(super) fn manage_trusted_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Rc<Vec<(PathBuf, SharedString)>> = Rc::new(
            trust::lock(&self.trust)
                .records()
                .into_iter()
                .map(|(root, at)| {
                    let since = SharedString::from(format!("trusted since {}", date(at)));
                    (root, since)
                })
                .collect(),
        );
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
            let list = rows.iter().enumerate().map(|(i, (root, since))| {
                let (weak, root2) = (weak.clone(), root.clone());
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_ui()
                                    .font_family(mono.clone())
                                    .truncate()
                                    .child(root.display().to_string()),
                            )
                            .child(div().text_small().text_color(muted).child(since.clone())),
                    )
                    .child(
                        Button::new(("trusted-revoke", i))
                            .label("Revoke")
                            .small()
                            .outline()
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let root = root2.clone();
                                weak.update(cx, |this, cx| this.revoke_trust(root, window, cx))
                                    .ok();
                            }),
                    )
            });
            dialog.title("Trusted Folders").w(size::DIALOG).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div()
                                .text_ui()
                                .text_color(muted)
                                .child("No folder is trusted: nothing in any folder runs."),
                        )
                    })
                    .children(list),
            )
        });
    }

    /// Services events about trust: the Expert download consent.
    pub(super) fn trust_services_event(
        &mut self,
        ev: &ServicesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ServicesEvent::ExpertConsent { version, url } = ev else {
            return;
        };
        let msg = format!("Download Expert {version}?");
        let detail = format!(
            "Iridis uses Expert, the Elixir language server, for definitions and diagnostics. \
             It is not installed. Download the pinned release from {url}? The download is \
             checked against its published SHA-256."
        );
        let answer = window.prompt(
            PromptLevel::Info,
            &msg,
            Some(&detail),
            &["Download", "Not Now"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update(cx, |this, cx| {
                    this.services
                        .update(cx, |s, cx| s.grant_download_consent(cx));
                })
                .ok();
            }
        })
        .detach();
    }

    /// A damaged trust store (startup): say so, offer Reset (spec §9.2 / ADR 0130: the file
    /// is moved aside, never overwritten).
    pub(super) fn offer_trust_store_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (problem, can_reset) = {
            let s = trust::lock(&self.trust);
            (s.problem().map(str::to_owned), s.can_reset())
        };
        let Some(problem) = problem else { return };
        if !can_reset {
            self.status.update(cx, |s, cx| s.notice(problem.into(), cx));
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "The list of trusted folders could not be read",
            Some(&format!(
                "{problem}. Reset moves the damaged file aside (trust.json.corrupt) and starts \
                 an empty list."
            )),
            &["Reset", "Not Now"],
            cx,
        );
        let store = self.trust.clone();
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let r = cx
                .background_executor()
                .spawn(async move { trust::lock(&store).reset() })
                .await;
            this.update(cx, |this, cx| {
                let msg = match r {
                    Ok(()) => "Trusted folders list reset: every folder is untrusted".to_owned(),
                    Err(e) => format!("Reset failed: {e}"),
                };
                this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            })
            .ok();
        })
        .detach();
    }

    /// The trust dialog (ADR 0455; it replaced ADR 0135's banner, a founder decision):
    /// the folder, what trusting runs, and Trust Folder / Open in Restricted Mode in a
    /// footer that never scrolls. Focus starts on Open in Restricted Mode, so Enter never
    /// trusts by accident; Escape, the close button and a click outside all mean
    /// restricted mode. Opening it changes nothing: nothing runs until Trust Folder.
    pub(super) fn open_trust_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() || self.trust_ui.trusted || self.trust_ui.dialog_open {
            return;
        }
        self.trust_ui.dialog_open = true;
        let weak = cx.entity().downgrade();
        let restricted = cx.focus_handle();
        let first = restricted.clone();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            use crate::design::{self, space};
            let Some(this) = weak.upgrade() else {
                return dialog;
            };
            let t = &this.read(cx).trust_ui;
            let (shown, body, code, explain, busy, error) = (
                t.shown.clone(),
                t.body.clone(),
                t.code.clone(),
                t.explain,
                t.busy,
                t.error.clone(),
            );
            let p = *design::colors(cx);
            let code_style = HighlightStyle {
                background_color: Some(p.chip),
                color: Some(p.text),
                ..HighlightStyle::default()
            };
            let body =
                StyledText::new(body).with_highlights(code.iter().map(|r| (r.clone(), code_style)));
            let on_close = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    weak.update(cx, |this, cx| this.trust_dialog_closed(window, cx))
                        .ok();
                }
            };
            let restricted_click = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    weak.update(cx, |this, cx| this.trust_dialog_closed(window, cx))
                        .ok();
                }
            };
            let trust_click = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    weak.update(cx, |this, cx| {
                        this.trust_dialog_closed(window, cx);
                        this.trust_folder(window, cx);
                    })
                    .ok();
                }
            };
            let explain_click = {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    weak.update(cx, |this, cx| {
                        this.trust_ui.explain = !this.trust_ui.explain;
                        cx.notify();
                    })
                    .ok();
                    window.refresh();
                }
            };
            dialog
                .title(trust::PROMPT_TITLE)
                .w(size::DIALOG_SM)
                .on_close(on_close)
                .child(
                    div()
                        .id("trust-dialog-body")
                        .flex()
                        .flex_col()
                        .gap(space::S3)
                        .max_h(rems(28.))
                        .overflow_y_scroll()
                        .text_ui()
                        .child(
                            div()
                                .px(space::S2)
                                .py(space::S1_5)
                                .rounded(radius::SM)
                                .bg(p.chip)
                                .text_small()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(p.text)
                                .child(shown),
                        )
                        .child(div().text_color(p.text).child(body))
                        .child(
                            div()
                                .text_color(p.text_muted)
                                .child(trust::PROMPT_RESTRICTED),
                        )
                        .children(error.map(|e| div().text_color(p.danger).child(e)))
                        .children(explain.then(|| capability_table(&p))),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("trust-explain")
                                .label(if explain {
                                    "Hide Details"
                                } else {
                                    "What is restricted mode?"
                                })
                                .link()
                                .on_click(explain_click),
                        )
                        .child(ui::spacer())
                        .child(
                            Button::new("trust-keep-restricted")
                                .label("Open in Restricted Mode")
                                .outline()
                                .track_focus(&restricted)
                                .on_click(restricted_click),
                        )
                        .child(
                            Button::new("trust-folder")
                                .label(if busy { "Trusting…" } else { "Trust Folder" })
                                .primary()
                                .disabled(busy)
                                .on_click(trust_click),
                        ),
                )
        });
        // The dialog takes the focus when it opens; once it is drawn, hand it to the safe
        // choice.
        window.on_next_frame(move |window, cx| first.focus(window, cx));
        cx.notify();
    }

    /// The trust dialog closed (any way): the folder stays restricted unless Trust Folder
    /// was the way; the status-bar item reopens it.
    fn trust_dialog_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trust_ui.dialog_open = false;
        if self.editors.read(cx).is_empty() {
            window.focus(&self.focus.clone(), cx);
        } else {
            let editors = self.editors.clone();
            editors.update(cx, |e, cx| e.focus_active(window, cx));
        }
        cx.notify();
    }
}

/// "What is restricted mode?": the spec §9.2 capability table.
fn capability_table(p: &crate::design::Palette) -> Div {
    use crate::design::space;
    // Column widths of the capability table.
    const RESTRICTED_COL: Pixels = px(80.);
    const TRUSTED_COL: Pixels = px(150.);
    let (fg, muted, warn, border) = (p.text, p.text_muted, p.warning, p.border);
    let cell = |t: &'static str, w: Pixels| div().w(w).flex_none().child(t);
    div()
        .flex()
        .flex_col()
        .text_small()
        .bg(p.editor)
        .border_1()
        .border_color(border)
        .rounded(radius::MD)
        .child(
            div()
                .flex()
                .gap(space::S2)
                .px(space::S3)
                .py(space::S1_5)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .border_b_1()
                .border_color(border)
                .child(div().flex_1().child("Capability"))
                .child(cell("Restricted", RESTRICTED_COL))
                .child(cell("Trusted", TRUSTED_COL)),
        )
        .children(trust::CAPABILITIES.iter().map(|(what, r, t)| {
            div()
                .flex()
                .gap(space::S2)
                .px(space::S3)
                .py(space::S1)
                .child(div().flex_1().min_w_0().text_color(fg).child(*what))
                .child(
                    div()
                        .w(RESTRICTED_COL)
                        .flex_none()
                        .text_color(if *r == "No" { warn } else { fg })
                        .child(*r),
                )
                .child(cell(t, TRUSTED_COL).text_color(muted))
        }))
}

/// `YYYY-MM-DD` (UTC) for a store timestamp.
fn date(t: SystemTime) -> String {
    let days = t
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil-from-days (H. Hinnant's public-domain algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        use std::time::{Duration, UNIX_EPOCH};
        assert_eq!(super::date(UNIX_EPOCH), "1970-01-01");
        assert_eq!(
            super::date(UNIX_EPOCH + Duration::from_secs(1_797_552_000)),
            "2026-12-18"
        );
        assert_eq!(
            super::date(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29"
        );
    }
}
