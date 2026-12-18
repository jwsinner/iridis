//! The workspace's side of the toolchain doctor (C-14; ADR 0387): opening the doctor in the
//! editor area (palette, status-bar toolchain item, the "Elixir not found" banner), keeping it
//! current with the project's toolchain, and starting the project's services again after an
//! install so every process the IDE spawns uses the new toolchain.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::*;

use super::{Aux, Workspace};
use crate::toolchain_ui::{DoctorEvent, ToolchainView};

/// Workspace state for the doctor.
#[derive(Default)]
pub(crate) struct ToolchainUi {
    /// The "Elixir not found" banner was dismissed for this project.
    pub banner_hidden: bool,
    /// The demo (`IRIDIS_TOOLCHAIN_DEMO`) already opened the doctor.
    demo_opened: bool,
    /// The doctor, owned here so that closing it, or opening another view over it, never
    /// stops an install that is running (the editor area only shows it).
    doctor: Option<(Entity<ToolchainView>, Subscription)>,
}

impl Workspace {
    /// Opens the toolchain doctor in the editor area (the running one, if any).
    pub(super) fn open_toolchain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_toolchain_with(None, window, cx)
    }

    /// [`open_toolchain`](Self::open_toolchain), with `fallback` when no project's
    /// toolchain is resolved (New Project, before any folder is open; C-16).
    pub(super) fn open_toolchain_with(
        &mut self,
        fallback: Option<std::sync::Arc<ide_mix::Toolchain>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = match &self.toolchain_ui.doctor {
            Some((view, _)) => view.clone(),
            None => {
                let (root, tc) = {
                    let s = self.services.read(cx);
                    (
                        s.root().map(ToOwned::to_owned),
                        s.current_toolchain().or(fallback),
                    )
                };
                let view = cx.new(|cx| ToolchainView::new(root, tc, cx));
                let sub = cx.subscribe_in(&view, window, Self::doctor_event);
                self.toolchain_ui.doctor = Some((view.clone(), sub));
                view
            }
        };
        let f = view.read(cx).focus_handle(cx);
        self.aux = Some(Aux::Toolchain { view });
        window.focus(&f, cx);
        cx.notify();
    }

    fn doctor_event(
        &mut self,
        _: &Entity<ToolchainView>,
        ev: &DoctorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            DoctorEvent::Close => {
                if matches!(self.aux, Some(Aux::Toolchain { .. }))
                    && !self.new_project_doctor_closed(window, cx)
                {
                    self.close_aux(window, cx);
                }
            }
            DoctorEvent::Installed => {
                self.toolchain_ui.banner_hidden = true;
                // Resolve again: the fallback layer now finds the install (ADR 0385), and
                // Expert, tests, Mix and the runtime start with it.
                self.services.update(cx, |s, cx| s.reopen(cx));
                self.new_project_toolchain_installed(cx);
                self.status
                    .update(cx, |s, cx| s.notice("Elixir installed".into(), cx));
            }
            DoctorEvent::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                self.status
                    .update(cx, |s, cx| s.notice("Copied".into(), cx));
            }
        }
    }

    /// The project's toolchain was (re)resolved: the doctor follows; the demo opens it.
    pub(super) fn toolchain_services_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tc = self.services.read(cx).current_toolchain();
        if let Some((view, _)) = &self.toolchain_ui.doctor {
            view.update(cx, |v, cx| v.set_toolchain(tc, cx));
        } else if tc.is_some()
            && !self.toolchain_ui.demo_opened
            && crate::toolchain_ui::demo().is_some()
        {
            self.toolchain_ui.demo_opened = true;
            self.open_toolchain(window, cx);
        }
        cx.notify();
    }

    /// A new project: show the banner again if it needs it, and start a fresh doctor next
    /// time (unless an install is running: it is per user, and finishing it reopens the
    /// services of whatever project is open then).
    pub(super) fn toolchain_project_changed(&mut self, cx: &mut Context<Self>) {
        self.toolchain_ui.banner_hidden = false;
        let busy = self
            .toolchain_ui
            .doctor
            .as_ref()
            .is_some_and(|(v, _)| v.read(cx).is_installing());
        if !busy {
            self.toolchain_ui.doctor = None;
            if matches!(self.aux, Some(Aux::Toolchain { .. })) {
                self.aux = None;
            }
        }
    }

    /// "Elixir and Erlang/OTP were not found": a banner above the editors with the way to
    /// set them up, while the project's toolchain is missing and the doctor is not open.
    pub(super) fn render_toolchain_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.root.is_none()
            || self.toolchain_ui.banner_hidden
            || matches!(self.aux, Some(Aux::Toolchain { .. }))
        {
            return None;
        }
        let tc = self.services.read(cx).current_toolchain()?;
        if tc.elixir.is_some() && tc.erl.is_some() {
            return None;
        }
        let what = match (tc.elixir.is_some(), tc.erl.is_some()) {
            (false, false) => "Elixir and Erlang/OTP were not found",
            (false, true) => "Elixir was not found",
            _ => "Erlang/OTP was not found",
        };
        let theme = cx.theme();
        let (fg, muted, warn) = (theme.foreground, theme.muted_foreground, theme.warning);
        Some(
            div()
                .id("toolchain-banner")
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .bg(warn.opacity(0.08))
                .border_b_1()
                .border_color(warn.opacity(0.5))
                .child(Icon::new(IconName::TriangleAlert).small().text_color(warn))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .text_color(fg)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(what),
                        )
                        .child(div().text_color(muted).truncate().child(
                            "Building, testing, running and the language server need them.",
                        )),
                )
                .child(
                    Button::new("toolchain-setup")
                        .label("Set Up Elixir…")
                        .primary()
                        .small()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_toolchain(window, cx)),
                        ),
                )
                .child(
                    Button::new("toolchain-banner-hide")
                        .label("Not Now")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toolchain_ui.banner_hidden = true;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}
