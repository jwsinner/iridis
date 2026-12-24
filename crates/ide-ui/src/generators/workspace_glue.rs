//! The workspace's side of Generate (C-17; ADRs 0516, 0517): the palette's "Generate…"
//! commands, the Files menu's New ▸ LiveView Resource… and the Application view's button
//! open the view in the editor area. The workspace owns it, so a preview keeps running
//! when another view is shown over it, and Undo Last Generator works after it is closed.
//!
//! - **Preview** (trusted folders only, G9): unsaved files are saved or left as they are
//!   first (the generator reads the files on disk, as a run does); then, on a worker,
//!   `ide_mix::generators::preview` brings the scratch copy up to date, runs the command
//!   through the job queue (its own lane, keyed on the scratch build directory) and reads
//!   what changed; the diff is made there too.
//! - **Apply**: a file the change writes that has unsaved edits in an editor is a
//!   conflict (save it, or untick it). The write happens on a worker; then every open
//!   (clean) tab of a written file takes the new text as one editor edit and is clean
//!   against it (`Editors::adopt_written`, P-08's path).
//! - **Undo**: files changed since the apply are kept (the user is asked first); the rest
//!   get their old bytes back, created files are deleted; open tabs follow the same way.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::*;
use ide_doc::LoadedFile;
use ide_mix::generators::{
    self as gens, Applied, ApplyError, ChangeSet, Conflict, ConflictReason, Control, Generator,
    PreviewError, PreviewEvent, PreviewRequest,
};
use ide_mix::jobs::JobKind;
use ide_mix::new_project::MixCommand;

use super::{Aux, Workspace};
use crate::generators::{GenerateEvent, GenerateView, build, context_hint};
use crate::services;

/// The last apply, for Undo Last Generator.
struct Last {
    applied: Arc<Applied>,
    /// `mix phx.gen.live …`
    command: SharedString,
    undone: bool,
}

/// Workspace state for Generate.
#[derive(Default)]
pub(crate) struct GeneratorsUi {
    view: Option<(Entity<GenerateView>, Subscription)>,
    /// Where the generator runs, relative to the root (an umbrella app), if not the root.
    cwd_rel: Option<String>,
    control: Option<Arc<Control>>,
    last: Option<Last>,
}

/// `app` → `App`, `my_app` → `MyApp`.
fn module_of(app: &str) -> String {
    ide_mix::new_project::names::camelize(app)
}

fn rel_of(root: &Path, p: &Path) -> Option<String> {
    let r = p.strip_prefix(root).ok()?;
    Some(r.to_string_lossy().replace('\\', "/"))
}

fn files(n: usize) -> String {
    if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{n} files")
    }
}

impl Workspace {
    /// Opens Generate (the open one, if any), switched to `g` when given. `from`: the
    /// Files entry it was opened on (suggests the context, picks the umbrella app).
    pub(super) fn open_generate(
        &mut self,
        g: Option<Generator>,
        from: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            self.status_notice("Open a Mix project to run generators", cx);
            return;
        };
        let t0 = Instant::now();
        // The app it runs in: the one holding `from` or the active file, else the first
        // that depends on Phoenix, else the root's.
        let model = self.hex.model.clone();
        let active = self.editors.read(cx).active().map(|t| t.path.clone());
        let near = from.clone().or(active);
        let app = model.as_ref().and_then(|m| {
            let by_path = near
                .as_ref()
                .and_then(|p| m.apps.iter().find(|a| p.starts_with(&a.dir)));
            by_path
                .or_else(|| {
                    m.apps
                        .iter()
                        .find(|a| a.deps.iter().any(|d| d.name == "phoenix"))
                })
                .or_else(|| m.apps.first())
                .cloned()
        });
        let cwd_rel = app
            .as_ref()
            .and_then(|a| rel_of(&root, &a.dir))
            .filter(|r| !r.is_empty());
        let app_name = app.as_ref().map(|a| a.name.clone());
        let hint = from.as_ref().and_then(|p| {
            let base = app.as_ref().map_or(root.as_path(), |a| a.dir.as_path());
            context_hint(&rel_of(base, p)?, app_name.as_deref()?)
        });
        self.generators_ui.cwd_rel = cwd_rel;
        let trusted = self.trust_ui.trusted;
        let g = g.unwrap_or(Generator::Live);
        let view = match &self.generators_ui.view {
            Some((v, _)) => {
                let v = v.clone();
                v.update(cx, |v, cx| v.preset(g, hint, window, cx));
                v
            }
            None => {
                let v = cx.new(|cx| GenerateView::new(g, hint, trusted, window, cx));
                let sub = cx.subscribe_in(&v, window, Self::generate_event);
                self.generators_ui.view = Some((v.clone(), sub));
                v
            }
        };
        // What the project has: read again each time (deps may have changed).
        let (weak, at) = (view.downgrade(), root.clone());
        let app_module = app_name.as_deref().map(module_of);
        cx.spawn(async move |_, cx| {
            let a = cx
                .background_executor()
                .spawn(async move { gens::discover(&at) })
                .await;
            weak.update(cx, |v, cx| v.set_available(a, app_module, cx))
                .ok();
        })
        .detach();
        view.update(cx, |v, cx| v.opened(t0, window, cx));
        self.aux = Some(Aux::Generate { view });
        cx.notify();
    }

    fn generate_event(
        &mut self,
        view: &Entity<GenerateView>,
        ev: &GenerateEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = view.downgrade();
        match ev {
            GenerateEvent::Close => {
                if matches!(self.aux, Some(Aux::Generate { .. })) {
                    self.close_aux(window, cx);
                }
            }
            GenerateEvent::Trust => self.open_trust_dialog(window, cx),
            GenerateEvent::Preview(c) => self.generate_preview(weak, c.clone(), window, cx),
            GenerateEvent::Apply { changes, exclude } => {
                self.generate_apply(weak, changes.clone(), exclude.clone(), window, cx)
            }
            GenerateEvent::Undo => self.generate_undo(window, cx),
            GenerateEvent::Redo => self.generate_redo(window, cx),
            GenerateEvent::SaveAll => {
                // Off the UI thread (JB-12); the view hears once every file is on disk.
                let saves = self.editors.update(cx, |e, cx| e.save_all(window, cx));
                let view = view.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let failed = saves.await;
                    this.update_in(cx, |this, _, cx| {
                        let msg = if failed.is_empty() {
                            "Saved: apply checks the files again".to_owned()
                        } else {
                            format!("Could not save {}", failed.join(", "))
                        };
                        this.status_notice(msg, cx);
                        view.update(cx, |v, cx| v.set_conflicts(Vec::new(), cx));
                    })
                    .ok();
                })
                .detach();
            }
            GenerateEvent::Open { rel, line } => {
                if let Some(root) = self.root.clone() {
                    self.open_file(root.join(rel), *line, window, cx);
                }
            }
            GenerateEvent::Run(args) => {
                let Some((task, rest)) = args.split_first() else {
                    return;
                };
                let kind = match task.as_str() {
                    "deps.get" => JobKind::DepsGet,
                    t => JobKind::Task(t.to_owned()),
                };
                let title: SharedString = format!("mix {}", args.join(" ")).into();
                self.run_mix(kind, rest.to_vec(), title, window, cx);
            }
        }
    }

    /// Trust changed: the view's buttons follow; a running preview stops when revoked
    /// (the queue revokes its job too).
    pub(super) fn generators_trust_changed(&mut self, cx: &mut Context<Self>) {
        let trusted = self.trust_ui.trusted;
        if let Some((v, _)) = &self.generators_ui.view {
            v.update(cx, |v, cx| v.set_trusted(trusted, cx));
        }
        if !trusted && let Some(c) = &self.generators_ui.control {
            c.cancel();
        }
    }

    /// Another folder: forget this one's view and its last apply.
    pub(super) fn generators_folder_closed(&mut self) {
        if let Some(c) = &self.generators_ui.control {
            c.cancel();
        }
        self.generators_ui = GeneratorsUi::default();
    }

    fn generate_preview(
        &mut self,
        view: WeakEntity<GenerateView>,
        command: MixCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_trust(cx) {
            return;
        }
        let (token, tc) = match self.services.read(cx).mix_context() {
            Ok(c) => c,
            Err(why) => {
                self.status_notice(why, cx);
                return;
            }
        };
        let Some(root) = self.root.clone() else {
            return;
        };
        let cwd_rel = self.generators_ui.cwd_rel.clone();
        self.with_saved(window, cx, move |this, _, cx| {
            let control = Control::new();
            this.generators_ui.control = Some(control.clone());
            view.update(cx, |v, cx| v.running(&command, control.clone(), cx))
                .ok();
            let cache = crate::paths::cache_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("generators");
            let req = PreviewRequest {
                project: root,
                cwd_rel,
                command: command.clone(),
                env: Vec::new(),
                cache,
                mix_env: "dev".to_owned(),
            };
            let (tx, rx) = async_channel::unbounded::<PreviewEvent>();
            let worker = std::thread::Builder::new()
                .name("generator-preview".into())
                .spawn(move || {
                    let r = gens::preview(
                        &services::supervisor(),
                        &services::job_queue(),
                        &token,
                        &tc,
                        &req,
                        &control,
                        |e| {
                            let _ = tx.send_blocking(e);
                        },
                    );
                    r.map(|p| {
                        let built = build(&p.changes);
                        (p, built)
                    })
                });
            let worker = match worker {
                Ok(w) => w,
                Err(e) => {
                    view.update(cx, |v, cx| {
                        v.failed(
                            Some(("Could not preview".into(), e.to_string().into())),
                            Vec::new(),
                            cx,
                        )
                    })
                    .ok();
                    return;
                }
            };
            let display = command.display();
            cx.spawn(async move |this, cx| {
                while let Ok(e) = rx.recv().await {
                    view.update(cx, |v, cx| v.progress(e, cx)).ok();
                }
                let r = cx
                    .background_executor()
                    .spawn(async move { worker.join() })
                    .await;
                this.update(cx, |this, _| this.generators_ui.control = None)
                    .ok();
                view.update(cx, |v, cx| match r {
                    Ok(Ok((p, built))) => {
                        let (n, e, d) = p.changes.counts();
                        log::info!(
                            "generators: {display}: {n} new, {e} edited, {d} removed; \
                             setup {:.1} ms ({} copied, fresh {}), queued {:.1} ms, run {:.0} ms, \
                             capture {:.1} ms",
                            p.timings.setup.as_secs_f64() * 1e3,
                            p.setup.copied,
                            p.setup.fresh,
                            p.timings.queued.as_secs_f64() * 1e3,
                            p.timings.run.as_secs_f64() * 1e3,
                            p.timings.capture.as_secs_f64() * 1e3,
                        );
                        v.ready(p, built, cx)
                    }
                    Ok(Err(PreviewError::Cancelled)) => {
                        log::info!("generators: {display}: cancelled");
                        v.failed(None, Vec::new(), cx)
                    }
                    Ok(Err(e)) => {
                        log::info!("generators: {display}: {e}");
                        let output = match &e {
                            PreviewError::Failed { output, .. } => output.clone(),
                            _ => Vec::new(),
                        };
                        let title = match &e {
                            PreviewError::Failed { .. } => "The generator failed",
                            _ => "Could not preview",
                        };
                        v.failed(Some((title.into(), e.to_string().into())), output, cx)
                    }
                    Err(_) => v.failed(
                        Some((
                            "Could not preview".into(),
                            "the preview thread crashed".into(),
                        )),
                        Vec::new(),
                        cx,
                    ),
                })
                .ok();
            })
            .detach();
        });
    }

    /// Unsaved edits to files `paths` would write: those are conflicts.
    fn generate_unsaved(
        &mut self,
        root: &Path,
        rels: &[String],
        cx: &mut Context<Self>,
    ) -> Vec<Conflict> {
        self.editors.update(cx, |e, _| e.dirty_count());
        let dirty = self.editors.read(cx).dirty_paths();
        rels.iter()
            .filter(|r| dirty.contains(&root.join(r)))
            .map(|r| Conflict {
                rel: r.clone(),
                reason: ConflictReason::Unsaved,
            })
            .collect()
    }

    /// Open tabs among `rels`.
    fn generate_open(&self, root: &Path, rels: &[String], cx: &App) -> Vec<PathBuf> {
        let editors = self.editors.read(cx);
        rels.iter()
            .map(|r| root.join(r))
            .filter(|p| editors.is_open(p))
            .collect()
    }

    /// Open tabs take the files' new text (one edit each).
    fn generate_adopt(
        &mut self,
        reads: Vec<(PathBuf, LoadedFile)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (path, file) in reads {
            let r = self
                .editors
                .update(cx, |e, cx| e.adopt_written(&path, file, window, cx));
            log::debug!("generators: {} in the editor: {r:?}", path.display());
        }
    }

    fn generate_apply(
        &mut self,
        view: WeakEntity<GenerateView>,
        changes: ChangeSet,
        exclude: BTreeSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stop = |view: &WeakEntity<GenerateView>, cx: &mut Context<Self>| {
            view.update(cx, |v, cx| v.set_working(None, cx)).ok();
        };
        if self.needs_trust(cx) {
            stop(&view, cx);
            return;
        }
        let root = changes.root.clone();
        let rels: Vec<String> = changes
            .files
            .iter()
            .filter(|f| !exclude.contains(&f.rel))
            .map(|f| f.rel.clone())
            .collect();
        let unsaved = self.generate_unsaved(&root, &rels, cx);
        if !unsaved.is_empty() {
            view.update(cx, |v, cx| v.set_conflicts(unsaved, cx)).ok();
            return;
        }
        let open = self.generate_open(&root, &rels, cx);
        let n = rels.len();
        view.update(cx, |v, cx| {
            v.set_working(Some(format!("Writing {}…", files(n)).into()), cx)
        })
        .ok();
        cx.spawn_in(window, async move |this, cx| {
            let t0 = Instant::now();
            let (r, reads) = cx
                .background_executor()
                .spawn(async move {
                    let r = changes.apply(&exclude);
                    let reads: Vec<(PathBuf, LoadedFile)> = if r.is_ok() {
                        open.into_iter()
                            .filter_map(|p| LoadedFile::read(&p).ok().map(|f| (p, f)))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    (r, reads)
                })
                .await;
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            this.update_in(cx, |this, window, cx| match r {
                Ok(applied) => {
                    let opened = reads.len();
                    this.generate_adopt(reads, window, cx);
                    let cmd = view
                        .upgrade()
                        .map(|v| v.read(cx).last_command())
                        .unwrap_or_default();
                    log::info!(
                        "generators: applied {} ({} open in editors) in {ms:.1} ms: {cmd}",
                        files(applied.files.len()),
                        opened
                    );
                    let summary: SharedString = format!(
                        "Wrote {} in {ms:.0} ms. Undo puts them all back.",
                        files(applied.files.len())
                    )
                    .into();
                    this.generators_ui.last = Some(Last {
                        applied: Arc::new(applied),
                        command: cmd.clone(),
                        undone: false,
                    });
                    this.status_notice(format!("{cmd}: {}", summary), cx);
                    view.update(cx, |v, cx| v.applied(summary, cx)).ok();
                }
                Err(ApplyError::Conflicts(c)) => {
                    log::info!("generators: apply refused: {} in conflict", files(c.len()));
                    view.update(cx, |v, cx| v.set_conflicts(c, cx)).ok();
                }
                Err(e) => {
                    log::warn!("generators: apply failed: {e}");
                    this.status_notice(format!("Could not apply: {e}"), cx);
                    view.update(cx, |v, cx| v.set_working(None, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Undo Last Generator (the view's Undo, or the palette after it closed).
    pub(super) fn generate_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.generators_ui.last.as_ref().filter(|l| !l.undone) else {
            self.status_notice("No generator change to undo", cx);
            return;
        };
        let (applied, command) = (last.applied.clone(), last.command.clone());
        let rels: Vec<String> = applied.paths().map(str::to_owned).collect();
        let root = applied.root.clone();
        let unsaved: Vec<String> = self
            .generate_unsaved(&root, &rels, cx)
            .into_iter()
            .map(|c| c.rel)
            .collect();
        let open = self.generate_open(&root, &rels, cx);
        let view = self.generators_ui.view.as_ref().map(|(v, _)| v.downgrade());
        if let Some(v) = &view {
            v.update(cx, |v, cx| v.set_working(Some("Undoing…".into()), cx))
                .ok();
        }
        cx.spawn_in(window, async move |this, cx| {
            let a = applied.clone();
            let mut changed: Vec<String> = cx
                .background_executor()
                .spawn(async move { a.undo_check().into_iter().map(|c| c.rel).collect() })
                .await;
            changed.extend(unsaved);
            changed.sort();
            changed.dedup();
            let keep = !changed.is_empty();
            if keep {
                let shown: Vec<&str> = changed.iter().take(8).map(String::as_str).collect();
                let more = changed.len().saturating_sub(shown.len());
                let mut detail = shown.join("\n");
                if more > 0 {
                    detail.push_str(&format!("\nand {more} more"));
                }
                let answer = this.update_in(cx, |_, window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        &format!(
                            "{} changed since the generator wrote {}.",
                            files(changed.len()),
                            if changed.len() == 1 { "it" } else { "them" }
                        ),
                        Some(&format!(
                            "Undo leaves {} as {} and puts the rest back.\n\n{detail}",
                            if changed.len() == 1 { "it" } else { "them" },
                            if changed.len() == 1 {
                                "it is"
                            } else {
                                "they are"
                            }
                        )),
                        &["Undo the Rest", "Cancel"],
                        cx,
                    )
                });
                let go = match answer {
                    Ok(a) => matches!(a.await, Ok(0)),
                    Err(_) => false,
                };
                if !go {
                    if let Some(v) = &view {
                        v.update(cx, |v, cx| v.set_working(None, cx)).ok();
                    }
                    return;
                }
            }
            let a = applied.clone();
            let skip: BTreeSet<String> = changed.into_iter().collect();
            let (r, reads) = cx
                .background_executor()
                .spawn(async move {
                    let r = a.undo(keep);
                    let reads: Vec<(PathBuf, LoadedFile)> = open
                        .into_iter()
                        .filter(|p| p.exists())
                        .filter(|p| rel_of(&a.root, p).is_none_or(|r| !skip.contains(&r)))
                        .filter_map(|p| LoadedFile::read(&p).ok().map(|f| (p, f)))
                        .collect();
                    (r, reads)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let msg: SharedString = match r {
                    Ok(rep) => {
                        this.generate_adopt(reads, window, cx);
                        if let Some(l) = &mut this.generators_ui.last {
                            l.undone = true;
                        }
                        let mut m = format!(
                            "Undone: {} restored, {} deleted",
                            rep.restored.len(),
                            rep.removed.len()
                        );
                        if !rep.kept.is_empty() {
                            m.push_str(&format!("; {} left as edited", files(rep.kept.len())));
                        }
                        log::info!("generators: undo {command}: {m}");
                        m.into()
                    }
                    Err(e) => {
                        log::warn!("generators: undo failed: {e}");
                        format!("Could not undo: {e}").into()
                    }
                };
                this.status_notice(msg.clone(), cx);
                if let Some(v) = &view {
                    v.update(cx, |v, cx| v.undone(true, msg, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Writes the undone change again (the same bytes).
    fn generate_redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.generators_ui.last.as_ref().filter(|l| l.undone) else {
            return;
        };
        let set = last.applied.redo_set();
        let command = last.command.clone();
        let rels: Vec<String> = set.files.iter().map(|f| f.rel.clone()).collect();
        let unsaved = self.generate_unsaved(&set.root, &rels, cx);
        let view = self.generators_ui.view.as_ref().map(|(v, _)| v.downgrade());
        if !unsaved.is_empty() {
            self.status_notice(format!("Save or close {} first", unsaved[0].rel), cx);
            return;
        }
        let open = self.generate_open(&set.root, &rels, cx);
        if let Some(v) = &view {
            v.update(cx, |v, cx| {
                v.set_working(Some("Applying again…".into()), cx)
            })
            .ok();
        }
        cx.spawn_in(window, async move |this, cx| {
            let (r, reads) = cx
                .background_executor()
                .spawn(async move {
                    let r = set.apply(&BTreeSet::new());
                    let reads: Vec<(PathBuf, LoadedFile)> = open
                        .into_iter()
                        .filter_map(|p| LoadedFile::read(&p).ok().map(|f| (p, f)))
                        .collect();
                    (r, reads)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let (msg, undone): (SharedString, bool) = match r {
                    Ok(applied) => {
                        this.generate_adopt(reads, window, cx);
                        let m = format!("Wrote {} again", files(applied.files.len()));
                        this.generators_ui.last = Some(Last {
                            applied: Arc::new(applied),
                            command,
                            undone: false,
                        });
                        (m.into(), false)
                    }
                    Err(e) => (format!("Could not apply again: {e}").into(), true),
                };
                this.status_notice(msg.clone(), cx);
                if let Some(v) = &view {
                    v.update(cx, |v, cx| v.undone(undone, msg, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }
}
