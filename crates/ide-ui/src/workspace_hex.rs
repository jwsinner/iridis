//! Hex packages in the workspace (C-11/C-12 GUI; `crates/ide-hex/README.md` checklist,
//! ADRs 0326–0327): the PACKAGES navigator, the package view in the editor area, planning
//! against the open document or the file, and applying the edit.
//!
//! The boundary with C-13 is [`Workspace::dependency_added`]: this lane edits `mix.exs`
//! and stops; fetching (`mix deps.get` through the job queue, with the rollback snapshot)
//! is C-13's.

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
    model: Option<Arc<ProjectModel>>,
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
            },
        );
        HexUi {
            panel,
            model: None,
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
        self.hex_reload_deps(cx);
    }

    /// `mix.exs` or `mix.lock` changed on disk (or was saved).
    pub(super) fn hex_file_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        let name = path.file_name().and_then(|n| n.to_str());
        if matches!(name, Some("mix.exs" | "mix.lock")) {
            self.hex_reload_deps(cx);
        }
    }

    fn hex_reload_deps(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.hex.model.clone() else {
            return;
        };
        let panel = self.hex.panel.downgrade();
        cx.spawn(async move |_, cx| {
            let deps = cx
                .background_executor()
                .spawn(async move { ProjectDeps::load(&model) })
                .await;
            panel
                .update(cx, |p, cx| p.set_deps(Arc::new(deps), cx))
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
        let view = cx.new(|cx| PackageView::new(name, model, current, trusted, window, cx));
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
                PackageEvent::Trust => {
                    this.trust_ui.banner_hidden = false;
                    this.trust_folder(window, cx);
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

    /// Trust changed: the open package view's Confirm button follows.
    pub(super) fn hex_trust_changed(&mut self, cx: &mut Context<Self>) {
        let trusted = self.trust_ui.trusted;
        if let Some(Aux::Package { view, .. }) = &self.aux {
            view.update(cx, |v, cx| v.set_trusted(trusted, cx));
        }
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

    /// Applies the previewed plan (trusted only; spec §9.2): one editor edit when the file
    /// is open, else an atomic write. A plan whose text changed is never applied: the
    /// preview is made again.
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
        // C-13: `DepTransaction::begin(model, &path)` goes here, before anything is written,
        // so a failed fetch can restore mix.exs and mix.lock.
        if self.editors.read(cx).is_open(&path) {
            let r = self
                .editors
                .update(cx, |e, cx| e.apply_dep_plan(&path, &plan, window, cx));
            match r {
                Ok(()) => {
                    self.close_aux(window, cx);
                    self.open_file(path.clone(), added_line(&plan), window, cx);
                    self.dependency_added(&path, &plan, true, cx);
                }
                Err(None) => self.hex_replan(view, cx),
                Err(Some(why)) => {
                    view.update(cx, |v, cx| {
                        v.set_preview(PreviewState::Failed(why.into()), cx)
                    })
                    .ok();
                }
            }
            return;
        }
        let p = path.clone();
        let plan2 = plan.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { plan2.apply_to_disk(&p) })
                .await;
            this.update_in(cx, |this, window, cx| match r {
                Ok(_) => {
                    // Show the result: the file is read as written, at the new element.
                    this.close_aux(window, cx);
                    this.open_file(path.clone(), added_line(&plan), window, cx);
                    this.dependency_added(&path, &plan, false, cx);
                }
                Err(ide_hex::planner::Conflict::Changed) => this.hex_replan(view, cx),
                Err(e) => {
                    view.update(cx, |v, cx| {
                        v.set_preview(PreviewState::Failed(e.to_string().into()), cx)
                    })
                    .ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The target changed since the preview: say so and ask the view to plan again.
    fn hex_replan(&mut self, view: WeakEntity<PackageView>, cx: &mut Context<Self>) {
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

    /// The edit is in `mix.exs`. **C-13 hook**: this is where the dependency transaction
    /// continues: `txn.edited(stamp)` (the editor's buffer, or the file just written),
    /// then `txn.fetch(..)` through the job queue (trusted, the same `Mix: Get
    /// Dependencies` job the palette runs), `FetchOutcome` shown in the RUN dock and
    /// `Rollback` offered on failure. Until C-13 lands the user runs the fetch.
    fn dependency_added(
        &mut self,
        path: &Path,
        plan: &EditPlan,
        in_editor: bool,
        cx: &mut Context<Self>,
    ) {
        let rel = self.rel_display(path);
        log::info!("hex: added {} to {rel}", plan.tuple);
        let msg = if in_editor {
            format!(
                "Added {} to {rel} (unsaved). Save, then run Mix: Get Dependencies",
                plan.tuple
            )
        } else {
            format!(
                "Added {} to {rel}. Run Mix: Get Dependencies to fetch it",
                plan.tuple
            )
        };
        self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        self.hex_reload_deps(cx);
    }
}

/// The 0-based line of the inserted element in the plan's new text.
fn added_line(plan: &EditPlan) -> Option<u32> {
    let at = plan.new_text.find(&plan.tuple)?;
    let line = plan.new_text.as_bytes()[..at]
        .iter()
        .filter(|&&b| b == b'\n')
        .count();
    u32::try_from(line).ok()
}
