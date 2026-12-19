//! Hex packages in the workspace (C-11/C-12 GUI; `crates/ide-hex/README.md` checklist,
//! ADRs 0326–0327): the PACKAGES navigator, the package view in the editor area, planning
//! against the open document or the file, and applying the edit.
//!
//! Confirm hands over to the C-13 transaction (`workspace_fetch.rs`, ADR 0402): the
//! snapshot is taken before the edit is written, then `mix deps.get` runs through the job
//! queue and the fetch panel shows its outcome and the rollback offer.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use ide_hex::lock::ProjectDeps;
use ide_hex::planner::{AddRequest, EditPlan, PlanOutcome};
use ide_mix::project::ProjectModel;

use super::{Aux, NavTab, Workspace};
use crate::hex_ui::detail::{PackageEvent, PackageView, PreviewState};
use crate::hex_ui::{PackagesEvent, PackagesPanel};

/// The workspace's Hex state.
pub(super) struct HexUi {
    /// The PACKAGES navigator.
    pub panel: Entity<PackagesPanel>,
    /// The project model (targets, environments), provisional until probed.
    pub(super) model: Option<Arc<ProjectModel>>,
    /// The declared and locked dependencies last read (the package view's Remove button).
    pub(super) deps: Option<Arc<ProjectDeps>>,
    _sub: Subscription,
}

impl HexUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> HexUi {
        let panel = cx.new(|cx| PackagesPanel::new(window, cx));
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &PackagesEvent, window, cx| match ev {
                PackagesEvent::Open(name) => this.open_package(name.clone(), window, cx),
                PackagesEvent::OpenSource(app) => {
                    if let Some(root) = this.root.clone() {
                        let dir = root.join("deps").join(app);
                        this.reveal_in_files(dir, window, cx);
                    }
                }
                PackagesEvent::Docs(pkg, version) => {
                    // HexDocs in the browser (installed docs built locally need a trusted
                    // toolchain run; ADR 0234, left to a follow-up in this lane).
                    cx.open_url(&ide_hex::docs::hexdocs_url(pkg, version.as_deref()));
                }
                PackagesEvent::Remove(pkg, mix_exs) => {
                    this.open_remove(pkg.clone(), Some(mix_exs.clone()), window, cx)
                }
            },
        );
        HexUi {
            panel,
            model: None,
            deps: None,
            _sub: sub,
        }
    }
}

impl Workspace {
    /// PACKAGES with the search box focused ("Search Hex Packages", "Add Dependency…").
    pub(super) fn show_packages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_nav(NavTab::Packages, cx);
        self.hex.panel.update(cx, |p, cx| p.focus(window, cx));
    }

    /// A new project model: re-read the declared and locked dependencies off the UI thread.
    pub(super) fn hex_model(&mut self, model: &Arc<ProjectModel>, cx: &mut Context<Self>) {
        self.hex.model = Some(model.clone());
        // An open package view took the model it was opened with: keep it current, or its
        // Preview Change stays unavailable after a model that arrived late or changed.
        if let Some(Aux::Package { view, .. }) = &self.aux {
            let model = model.clone();
            view.update(cx, |v, cx| v.set_model(model, cx));
        }
        self.hex_reload_deps(cx);
    }

    /// `mix.exs` or `mix.lock` changed on disk (or was saved).
    pub(super) fn hex_file_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        let name = path.file_name().and_then(|n| n.to_str());
        if matches!(name, Some("mix.exs" | "mix.lock")) {
            self.hex_reload_deps(cx);
            self.fetch_file_changed(path, cx);
        }
    }

    pub(super) fn hex_reload_deps(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.hex.model.clone() else {
            return;
        };
        let panel = self.hex.panel.downgrade();
        cx.spawn(async move |this, cx| {
            let deps = cx
                .background_executor()
                .spawn(async move { ProjectDeps::load(&model) })
                .await;
            let deps = Arc::new(deps);
            panel.update(cx, |p, cx| p.set_deps(deps.clone(), cx)).ok();
            this.update(cx, |this, cx| {
                this.hex.deps = Some(deps);
                if let Some(Aux::Package { view, .. }) = &this.aux {
                    let declared = this.hex_declared(view.read(cx).name());
                    view.update(cx, |v, cx| v.set_declared(declared, cx));
                }
                this.remove_refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The package view for `name` in the editor area.
    pub(super) fn open_package(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.hex.model.clone();
        let current = self.editors.read(cx).active().map(|t| t.path.clone());
        let trusted = self.trust_ui.trusted;
        let declared = self.hex_declared(&name);
        let view = cx.new(|cx| PackageView::new(name, model, current, trusted, window, cx));
        view.update(cx, |v, cx| v.set_declared(declared, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, view, ev: &PackageEvent, window, cx| match ev {
                PackageEvent::Close => this.close_aux(window, cx),
                PackageEvent::Preview(path, req) => {
                    this.hex_plan(view.downgrade(), path.clone(), req.clone(), cx)
                }
                PackageEvent::Apply(path, plan) => {
                    this.hex_apply(view.downgrade(), path.clone(), plan.clone(), window, cx)
                }
                PackageEvent::Goto(path, line) => {
                    let (p, l) = (path.clone(), *line);
                    this.close_aux(window, cx);
                    this.open_file(p, Some(l), window, cx);
                }
                PackageEvent::Url(url) => cx.open_url(url),
                // The trust dialog says what trusting runs (ADR 0455).
                PackageEvent::Trust => this.open_trust_dialog(window, cx),
                PackageEvent::Remove(name, mix_exs) => {
                    this.open_remove(name.clone(), mix_exs.clone(), window, cx)
                }
                PackageEvent::Copy(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    this.status
                        .update(cx, |s, cx| s.notice("Copied".into(), cx));
                }
            },
        );
        let focus = view.focus_handle(cx);
        self.aux = Some(Aux::Package { view, _sub: sub });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// The first `mix.exs` that declares `package` (from the last read), for Remove.
    fn hex_declared(&self, package: &str) -> Option<PathBuf> {
        let deps = self.hex.deps.as_deref()?;
        let d = deps.declarations(package).into_iter().next()?;
        Some(deps.targets[d.target].0.mix_exs.clone())
    }

    /// Trust changed: the open package view's Confirm button follows.
    pub(super) fn hex_trust_changed(&mut self, cx: &mut Context<Self>) {
        let trusted = self.trust_ui.trusted;
        if let Some(Aux::Package { view, .. }) = &self.aux {
            view.update(cx, |v, cx| v.set_trusted(trusted, cx));
        }
        self.remove_trust_changed(cx);
        self.generators_trust_changed(cx);
    }

    /// Plans `req` against `path`: the open document's text if it is open, else the file
    /// (BOM excluded), on the background executor; the preview diff is the whole file's,
    /// parsed there too.
    fn hex_plan(
        &mut self,
        view: WeakEntity<PackageView>,
        path: PathBuf,
        req: AddRequest,
        cx: &mut Context<Self>,
    ) {
        let open = self.editors.read(cx).text_of(&path);
        let command = self.hex.model.as_deref().map(|m| {
            let c = ide_hex::planner::mix_command(m);
            format!("Then {} in {}", c.display(), c.cwd.display())
        });
        cx.spawn(async move |_, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let text = match open {
                        Some(t) => t,
                        None => {
                            let raw = std::fs::read(&path).map_err(|e| e.to_string())?;
                            let body = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw);
                            String::from_utf8(body.to_vec())
                                .map_err(|_| "mix.exs is not UTF-8".to_owned())?
                        }
                    };
                    let outcome = ide_hex::plan_add(&text, &req).map_err(|e| e.to_string())?;
                    let files = match &outcome {
                        PlanOutcome::Edit(plan) => {
                            let d = ide_git::FileDiff::compute(
                                text.as_bytes(),
                                plan.new_text.as_bytes(),
                                ide_git::DiffOptions::default(),
                            );
                            crate::diff_view::Computed::from_diff(&d, "a/mix.exs", "b/mix.exs")
                                .files
                        }
                        _ => Vec::new(),
                    };
                    Ok::<_, String>((outcome, files))
                })
                .await;
            view.update(cx, |v, cx| {
                let p = match r {
                    Err(e) => PreviewState::Failed(e.into()),
                    Ok((PlanOutcome::Edit(plan), files)) => PackageView::edit_preview(
                        Arc::new(plan),
                        files,
                        command.unwrap_or_default().into(),
                        cx,
                    ),
                    Ok((PlanOutcome::Declared { entries }, _)) => PreviewState::Declared(entries),
                    Ok((
                        PlanOutcome::CopyOnly {
                            tuple,
                            reason,
                            candidates,
                        },
                        _,
                    )) => PreviewState::CopyOnly {
                        tuple: tuple.into(),
                        reason: reason.describe().into(),
                        candidates,
                    },
                };
                v.set_preview(p, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Confirm on the previewed plan (trusted only; spec §9.2): the C-13 transaction
    /// (`workspace_fetch.rs`): snapshot, the edit (one editor edit when the file is open,
    /// else an atomic write), then `mix deps.get` through the job queue. A plan whose text
    /// changed is never applied: the preview is made again.
    fn hex_apply(
        &mut self,
        view: WeakEntity<PackageView>,
        path: PathBuf,
        plan: Arc<EditPlan>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.trust_ui.trusted {
            self.status.update(cx, |s, cx| {
                s.notice("Trust this folder to add dependencies".into(), cx)
            });
            return;
        }
        self.fetch_confirm(
            super::fetch_flow::Asker::Add(view),
            path,
            plan,
            super::fetch_flow::DepOp::Add,
            window,
            cx,
        );
    }

    /// The target changed since the preview: say so and ask the view to plan again.
    pub(super) fn hex_replan(&mut self, view: WeakEntity<PackageView>, cx: &mut Context<Self>) {
        view.update(cx, |v, cx| {
            v.set_preview(
                PreviewState::Failed(
                    "mix.exs changed since the preview: press Preview Change again".into(),
                ),
                cx,
            )
        })
        .ok();
    }

    /// The edit is in `mix.exs` and its `mix deps.get` is queued (C-13; the fetch panel
    /// follows it).
    pub(super) fn dependency_added(
        &mut self,
        path: &Path,
        plan: &EditPlan,
        in_editor: bool,
        cx: &mut Context<Self>,
    ) {
        let rel = self.rel_display(path);
        log::info!(
            "hex: added {} to {rel} ({})",
            plan.tuple,
            if in_editor {
                "in the editor, saved"
            } else {
                "on disk"
            }
        );
        let msg = format!("Added {} to {rel}: fetching with mix deps.get", plan.tuple);
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        self.hex_reload_deps(cx);
    }
}

/// The 0-based line of the inserted element in the plan's new text.
pub(super) fn added_line(plan: &EditPlan) -> Option<u32> {
    let at = plan.new_text.find(&plan.tuple)?;
    let line = plan.new_text.as_bytes()[..at]
        .iter()
        .filter(|&&b| b == b'\n')
        .count();
    u32::try_from(line).ok()
}
