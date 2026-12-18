//! Remove Dependency in the workspace (C-15; ADRs 0440–0443): the remove view in the
//! editor area, planning off the UI thread, and the hand-over to the dependency
//! transaction (`workspace_fetch.rs`, `DepOp::Remove`).
//!
//! Planning reads, on one background task: every target `mix.exs` (the open document's
//! text when it is open, else the file) and `mix.lock` (`ProjectDeps`), plans the deletion
//! (`plan_remove`), predicts the lock effect (`removal_effect`), and runs the usage check
//! over the published workspace index's project files (a directory walk before the first
//! index). Trusted folders only may apply it (G9); the view says so otherwise.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::*;
use ide_hex::RemoveOutcome;
use ide_hex::lock::ProjectDeps;
use ide_hex::planner::{EditPlan, Target, TargetKind, plan_remove};
use ide_hex::usage::{ModulesFrom, Scope, dep_modules, find_usages, project_files};
use ide_mix::project::ProjectModel;

use super::fetch_flow::{Asker, DepOp};
use super::{Aux, Workspace};
use crate::hex_ui::remove::{
    Place, PlannedData, RemoveData, RemoveEvent, RemoveState, RemoveTarget, RemoveView, UsageData,
};
use crate::windex;

/// References listed in the view (the count covers all).
const SITES: usize = 5;

impl Workspace {
    /// The remove view for `package`, preselecting `target` (`mix.exs`) when given.
    pub(super) fn open_remove(
        &mut self,
        package: String,
        target: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.hex.model.clone() else {
            self.status_notice("The project is still loading: try again in a moment", cx);
            return;
        };
        let trusted = self.trust_ui.trusted;
        let c = ide_hex::planner::unlock_command(&model);
        let command: SharedString = format!("Then {} in {}", c.display(), c.cwd.display()).into();
        let view = cx.new(|cx| RemoveView::new(package, trusted, command, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, view, ev: &RemoveEvent, window, cx| match ev {
                RemoveEvent::Close => this.close_aux(window, cx),
                RemoveEvent::Plan(target) => this.remove_plan(view.downgrade(), target.clone(), cx),
                RemoveEvent::Apply {
                    path,
                    plan,
                    app,
                    clean,
                } => this.remove_apply(
                    view.downgrade(),
                    path.clone(),
                    plan.clone(),
                    app.clone(),
                    *clean,
                    window,
                    cx,
                ),
                RemoveEvent::Goto(path, line) => {
                    let (p, l) = (path.clone(), *line);
                    this.close_aux(window, cx);
                    this.open_file(p, Some(l), window, cx);
                }
                RemoveEvent::Trust => {
                    this.trust_ui.banner_hidden = false;
                    this.trust_folder(window, cx);
                }
            },
        );
        self.remove_plan(view.downgrade(), target, cx);
        let focus = view.focus_handle(cx);
        self.aux = Some(Aux::Remove { view, _sub: sub });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Plans removing the view's package from `target` (or the first declaring target).
    fn remove_plan(
        &mut self,
        view: WeakEntity<RemoveView>,
        target: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let (Some(model), Some(v)) = (self.hex.model.clone(), view.upgrade()) else {
            return;
        };
        let name = v.read(cx).name().to_owned();
        // Open documents' text (the plan must match what the editor will change).
        let texts: Vec<(PathBuf, Option<String>)> = ide_hex::planner::targets(&model)
            .into_iter()
            .map(|t| {
                let open = self.editors.read(cx).text_of(&t.mix_exs);
                (t.mix_exs, open)
            })
            .collect();
        let index = windex::current(&self.index.handle);
        cx.spawn(async move |_, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { analyse(&model, &name, target, &texts, index.as_deref()) })
                .await;
            view.update(cx, |v, cx| match r {
                Ok(d) => v.set_data(d, cx),
                Err(e) => v.set_state(RemoveState::Failed(e.into()), cx),
            })
            .ok();
        })
        .detach();
    }

    /// `mix.exs` changed since the preview: plan again and say so.
    pub(super) fn remove_replan(&mut self, view: WeakEntity<RemoveView>, cx: &mut Context<Self>) {
        let target = view.upgrade().and_then(|v| v.read(cx).target_path());
        view.update(cx, |v, cx| v.set_state(RemoveState::Planning, cx))
            .ok();
        self.status_notice("mix.exs changed since the preview: planned again", cx);
        self.remove_plan(view, target, cx);
    }

    /// Re-plans an open remove view (its `mix.exs` or the lock changed).
    pub(super) fn remove_refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(Aux::Remove { view, .. }) = &self.aux
            && !view.read(cx).is_applying()
        {
            let target = view.read(cx).target_path();
            let view = view.downgrade();
            self.remove_plan(view, target, cx);
        }
    }

    /// Trust changed: the open remove view's button follows.
    pub(super) fn remove_trust_changed(&mut self, cx: &mut Context<Self>) {
        let trusted = self.trust_ui.trusted;
        if let Some(Aux::Remove { view, .. }) = &self.aux {
            view.update(cx, |v, cx| v.set_trusted(trusted, cx));
        }
    }

    /// Remove Dependency (trusted only; spec §9.2): the C-13 transaction with
    /// `mix deps.unlock --unused`.
    #[allow(clippy::too_many_arguments)]
    fn remove_apply(
        &mut self,
        view: WeakEntity<RemoveView>,
        path: PathBuf,
        plan: Arc<EditPlan>,
        app: String,
        clean: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.trust_ui.trusted {
            self.status_notice("Trust this folder to remove dependencies", cx);
            return;
        }
        self.fetch_confirm(
            Asker::Remove(view),
            path,
            plan,
            DepOp::Remove { app, clean },
            window,
            cx,
        );
    }

    /// The deletion is in `mix.exs` and its `mix deps.unlock --unused` is queued.
    pub(super) fn dependency_removed(
        &mut self,
        path: &Path,
        app: &str,
        in_editor: bool,
        cx: &mut Context<Self>,
    ) {
        let rel = self.rel_display(path);
        log::info!(
            "hex: removed {app} from {rel} ({})",
            if in_editor {
                "in the editor, saved"
            } else {
                "on disk"
            }
        );
        let msg = format!("Removed {app} from {rel}: unlocking with mix deps.unlock --unused");
        self.status_notice(msg, cx);
        self.hex_reload_deps(cx);
    }
}

/// `rel` of `p` under `root`, with `/` separators.
fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn target_label(model: &ProjectModel, t: &Target, n: usize) -> SharedString {
    let r = rel(&model.root, &t.mix_exs);
    match (&t.app, t.kind) {
        (_, TargetKind::UmbrellaRoot) => format!("umbrella root ({r})").into(),
        (Some(a), _) if n > 1 => format!("{a} ({r})").into(),
        _ => r.into(),
    }
}

/// Everything the view shows, on a worker (module docs).
fn analyse(
    model: &ProjectModel,
    name: &str,
    want: Option<PathBuf>,
    texts: &[(PathBuf, Option<String>)],
    index: Option<&windex::Published>,
) -> Result<RemoveData, String> {
    let t0 = Instant::now();
    let deps = ProjectDeps::load(model);
    let declaring: Vec<usize> = {
        let mut v: Vec<usize> = deps.declarations(name).iter().map(|d| d.target).collect();
        v.dedup();
        v
    };
    if declaring.is_empty() {
        return Err(format!(
            "No mix.exs in this project declares {name} (it may have been removed already)"
        ));
    }
    let n = deps.targets.len();
    let targets: Vec<RemoveTarget> = declaring
        .iter()
        .map(|&i| RemoveTarget {
            mix_exs: deps.targets[i].0.mix_exs.clone(),
            label: target_label(model, &deps.targets[i].0, n),
        })
        .collect();
    let chosen = want
        .as_ref()
        .and_then(|w| targets.iter().position(|t| &t.mix_exs == w))
        .unwrap_or(0);
    let ti = declaring[chosen];
    let target = &deps.targets[ti].0;
    let path = target.mix_exs.clone();
    let text = match texts
        .iter()
        .find(|(p, _)| *p == path)
        .and_then(|(_, t)| t.clone())
    {
        Some(t) => t,
        None => {
            let raw = std::fs::read(&path).map_err(|e| format!("Could not read mix.exs: {e}"))?;
            let body = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw);
            String::from_utf8(body.to_vec()).map_err(|_| "mix.exs is not UTF-8".to_owned())?
        }
    };
    let outcome = plan_remove(&text, name).map_err(|e| e.to_string())?;
    let plan_ms = t0.elapsed().as_secs_f64() * 1e3;
    let place = |label: String, line: u32| Place {
        label: label.into(),
        path: path.clone(),
        line,
    };
    let (planned, app) = match outcome {
        RemoveOutcome::Edit { plan, entry } => {
            let d = ide_git::FileDiff::compute(
                text.as_bytes(),
                plan.new_text.as_bytes(),
                ide_git::DiffOptions::default(),
            );
            let files = crate::diff_view::Computed::from_diff(&d, "a/mix.exs", "b/mix.exs").files;
            (
                PlannedData::Edit {
                    plan: Arc::new(*plan),
                    files,
                },
                entry.name.unwrap_or_else(|| name.to_owned()),
            )
        }
        RemoveOutcome::ManualOnly {
            reason,
            entries,
            candidates,
        } => {
            let app = entries
                .iter()
                .find_map(|e| e.name.clone())
                .unwrap_or_else(|| name.to_owned());
            (
                PlannedData::Manual {
                    reason: reason.describe().into(),
                    entries: entries
                        .iter()
                        .map(|e| {
                            place(
                                format!("Go to the declaration (line {})", e.span.start.line + 1),
                                e.span.start.line,
                            )
                        })
                        .collect(),
                    candidates: candidates
                        .iter()
                        .map(|c| place(c.label.clone(), c.span.start.line))
                        .collect(),
                },
                app,
            )
        }
        RemoveOutcome::NotDeclared => (PlannedData::NotDeclared, name.to_owned()),
    };
    // The lock.
    let t1 = Instant::now();
    let effect = deps.removal_effect(ti, name);
    let mut lock: Vec<(SharedString, bool)> = Vec::new();
    if !effect.declared_elsewhere.is_empty() {
        let others: Vec<String> = effect
            .declared_elsewhere
            .iter()
            .map(|&i| target_label(model, &deps.targets[i].0, n).to_string())
            .collect();
        lock.push((
            format!(
                "Also declared in {}: {app} stays in mix.lock.",
                others.join(", ")
            )
            .into(),
            false,
        ));
    }
    if !effect.required_by.is_empty() {
        lock.push((
            format!(
                "{} still {} on {app}, so it stays in mix.lock and deps/.",
                names(&effect.required_by, 3),
                if effect.required_by.len() == 1 {
                    "depends"
                } else {
                    "depend"
                }
            )
            .into(),
            true,
        ));
    }
    if !effect.stays_locked() {
        lock.push(if effect.leaves_lock.is_empty() {
            (format!("{app} is not in mix.lock.").into(), false)
        } else {
            (
                format!(
                    "mix deps.unlock --unused should remove: {}.",
                    effect.leaves_lock.join(", ")
                )
                .into(),
                false,
            )
        });
    }
    let lock_ms = t1.elapsed().as_secs_f64() * 1e3;
    // Usage.
    let t2 = Instant::now();
    let deps_root = model
        .probe
        .as_ref()
        .map_or_else(|| model.root.join("deps"), |p| p.deps_path.clone());
    let dep_dir = deps_root.join(&app);
    let table = index.map(|p| &p.table);
    let modules = dep_modules(table, &dep_dir, &app);
    let files = project_files(table, &model.root, &Scope::of(model, target));
    let report = find_usages(&files, &modules, SITES);
    let usage_ms = t2.elapsed().as_secs_f64() * 1e3;
    let mut usage = UsageData {
        warn: report.count > 0,
        headline: if report.count == 0 {
            format!(
                "No project code refers to {app}'s modules ({} files checked).",
                report.scanned
            )
            .into()
        } else {
            let then = if effect.required_by.is_empty() {
                "that code stops compiling without it".to_owned()
            } else {
                // It still arrives through another dependency: the code compiles, but only
                // as long as that dependency keeps needing it.
                format!(
                    "that code would rely on {app} arriving through {}",
                    names(&effect.required_by, 3)
                )
            };
            format!(
                "{} reference{} to {app}'s modules in {} file{}: {then}.",
                report.count,
                if report.count == 1 { "" } else { "s" },
                report.files,
                if report.files == 1 { "" } else { "s" }
            )
            .into()
        },
        sites: report
            .sites
            .iter()
            .map(|s| {
                (
                    format!("{}:{}", rel(&model.root, &s.path), s.line + 1).into(),
                    s.text.clone().into(),
                    Place {
                        label: s.module.clone().into(),
                        path: s.path.clone(),
                        line: s.line,
                    },
                )
            })
            .collect(),
        more: report.count.saturating_sub(report.sites.len()),
        note: None,
    };
    usage.note = match (modules.from, index.is_some()) {
        (ModulesFrom::Guess, _) => Some(
            format!(
                "deps/{app} is not fetched, so only `{}` was looked for.",
                modules.elixir.iter().next().cloned().unwrap_or_default()
            )
            .into(),
        ),
        (_, false) => Some(
            "The workspace index is still building: files and modules were read from disk.".into(),
        ),
        _ => None,
    };
    log::info!(
        "hex.remove: {app}: plan {plan_ms:.2} ms, lock {lock_ms:.2} ms, usage {usage_ms:.2} ms \
         ({} modules, {} files, {} references in {} files)",
        modules.len(),
        report.scanned,
        report.count,
        report.files
    );
    Ok(RemoveData {
        targets,
        target: chosen,
        version: deps
            .lock
            .get(&app)
            .and_then(|e| e.version().map(str::to_owned)),
        app,
        planned,
        usage,
        lock,
        // `deps.clean` is offered only when nothing else still needs the directory.
        deps_dir: (dep_dir.is_dir() && !effect.stays_locked()).then_some(dep_dir),
    })
}

/// `a`, `a and b`, `a, b and c`, `a, b, c and 8 others` (at most `max` names).
fn names(list: &[String], max: usize) -> String {
    match list.len() {
        0 => String::new(),
        1 => list[0].clone(),
        n if n <= max => format!("{} and {}", list[..n - 1].join(", "), list[n - 1]),
        n => format!("{} and {} others", list[..max].join(", "), n - max),
    }
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn name_lists_read_as_text() {
        let l: Vec<String> = ["a", "b", "c", "d", "e"].map(String::from).into();
        assert_eq!(names(&l[..1], 3), "a");
        assert_eq!(names(&l[..2], 3), "a and b");
        assert_eq!(names(&l[..3], 3), "a, b and c");
        assert_eq!(names(&l, 3), "a, b, c and 2 others");
    }
}
