//! The workspace's side of New Project (C-16; ADR 0487): File → New Project, the palette's
//! "New Project…" and the welcome screen open the wizard in the editor area (in place of
//! the welcome screen when no folder is open). The workspace owns the view, so closing it
//! or opening another view over it never stops a run. After Create it trusts the new
//! folder (the user's explicit action created it), opens it (asking first while the open
//! folder's work runs, ADR 1250), and runs `mix deps.get`
//! through the job queue once the project's toolchain is resolved.

use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::*;
use ide_mix::jobs::JobKind;

use super::{Aux, Workspace};
use crate::new_project::{NewProjectEvent, NewProjectView, default_location};

/// Workspace state for the wizard.
#[derive(Default)]
pub(crate) struct NewProjectUi {
    view: Option<(Entity<NewProjectView>, Subscription)>,
    /// The doctor was opened from the wizard: closing it goes back there.
    from_wizard: bool,
    /// After Create: `mix deps.get` in this root once its toolchain is resolved.
    fetch_for: Option<PathBuf>,
}

impl Workspace {
    /// Opens the wizard (the running one, if any).
    pub(super) fn open_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let view = match &self.new_project_ui.view {
            Some((v, _)) => v.clone(),
            None => {
                let loc = default_location(self.root.as_deref());
                let v = cx.new(|cx| NewProjectView::new(loc, window, cx));
                let sub = cx.subscribe_in(&v, window, Self::new_project_event);
                self.new_project_ui.view = Some((v.clone(), sub));
                v
            }
        };
        view.update(cx, |v, cx| v.opened(t0, window, cx));
        self.aux = Some(Aux::NewProject { view });
        cx.notify();
    }

    fn new_project_event(
        &mut self,
        _: &Entity<NewProjectView>,
        ev: &NewProjectEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            NewProjectEvent::Close => {
                if matches!(self.aux, Some(Aux::NewProject { .. })) {
                    self.close_aux(window, cx);
                }
            }
            NewProjectEvent::SetUpToolchain(tc) => {
                self.new_project_ui.from_wizard = true;
                self.open_toolchain_with(tc.clone(), window, cx);
            }
            NewProjectEvent::Created {
                root,
                fetch,
                summary,
                open,
            } => {
                // The next New Project starts fresh.
                self.new_project_ui.view = None;
                if matches!(self.aux, Some(Aux::NewProject { .. })) {
                    // close_aux, not `aux = None`: the wizard held keyboard focus, and
                    // dropping it without moving focus left the window with none, so
                    // every shortcut and the palette stopped working (F-03a, ADR 0623).
                    self.close_aux(window, cx);
                }
                self.status
                    .update(cx, |s, cx| s.notice(summary.clone(), cx));
                let root = crate::paths::canonical(root);
                let (store, at, fetch) = (self.trust.clone(), root.clone(), *fetch);
                let open = open.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let r = cx
                        .background_executor()
                        .spawn(async move { crate::trust::lock(&store).trust(&at) })
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        match r {
                            Ok(_) => log::info!("new_project: trusted {}", root.display()),
                            Err(e) => {
                                log::warn!("new_project: trusting {} failed: {e}", root.display())
                            }
                        }
                        // Opening it ends the open folder's work: asked first while some
                        // of it runs (ADR 1250). Cancel leaves the new project on disk.
                        let at = root.clone();
                        let then: super::refresh_flow::Then =
                            std::rc::Rc::new(move |this, window, cx| {
                                if fetch {
                                    this.new_project_ui.fetch_for = Some(at.clone());
                                }
                                // The Learn project's README and first exercise (N-01).
                                for f in &open {
                                    this.open_file(f.clone(), None, window, cx);
                                }
                            });
                        let name = root
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let cancelled = SharedString::from(format!(
                            "{name} was created and not opened: open it with Open Folder"
                        ));
                        this.open_folder_asking(root, Some(then), Some(cancelled), window, cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// The doctor closed: back to the wizard if it opened the doctor.
    pub(super) fn new_project_doctor_closed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if std::mem::take(&mut self.new_project_ui.from_wizard)
            && self.new_project_ui.view.is_some()
        {
            self.open_new_project(window, cx);
            return true;
        }
        false
    }

    /// A toolchain was installed: the wizard reads the machine again.
    pub(super) fn new_project_toolchain_installed(&mut self, cx: &mut Context<Self>) {
        if let Some((v, _)) = &self.new_project_ui.view {
            v.update(cx, |v, cx| v.toolchain_changed(cx));
        }
    }

    /// The project's toolchain was resolved: the new project's `mix deps.get`, if owed.
    pub(super) fn new_project_toolchain_ready(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.new_project_ui.fetch_for.clone() else {
            return;
        };
        if self.root.as_ref() != Some(&root) {
            self.new_project_ui.fetch_for = None;
            return;
        }
        if self.services.read(cx).mix_context().is_ok() {
            self.new_project_ui.fetch_for = None;
            log::info!("new_project: mix deps.get in {}", root.display());
            self.run_mix(
                JobKind::DepsGet,
                Vec::new(),
                "mix deps.get".into(),
                window,
                cx,
            );
        }
    }
}
