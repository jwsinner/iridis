//! The workspace's side of Refactor (C-19; ADRs 0543, 0544, 0547): the editor's Shift+F6 / F2,
//! its context menu and Ctrl/Cmd+. "Refactor This", and the palette's commands open the
//! view in the editor area. The workspace owns the last apply, so Undo Last Refactoring
//! works after the view is closed.
//!
//! - **Open**: what is at the cursor (or selected) is worked out on a worker from the
//!   active buffer's text, with the workspace index for imported calls; the view then
//!   plans on the project with every unsaved buffer as it is in its editor.
//! - **Apply**: each file must still be what was planned on: an unsaved buffer must hold
//!   the same text (Apply saves it with the change), a saved one must not have been edited
//!   since; on disk, the change set checks the bytes. The write happens on a worker; then
//!   moved tabs follow their file and every open tab takes the new text as one edit.
//! - **Undo**: files changed since are kept (the user is asked first); the rest get their
//!   old bytes back and the moved ones move back; a buffer that was unsaved before gets
//!   its unsaved text back.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::*;
use ide_doc::LoadedFile;
use ide_mix::generators::{Applied, ApplyError};
use ide_refactor::{Kind, Plan, Target};

use super::{Aux, Workspace};
use crate::actions;
use crate::picker::{Payload, PickerItem, PickerMode, PickerSource};
use crate::refactor::{PlanInput, RefactorEvent, RefactorView, Spec, action_of};

/// An open tab to take a file back: where it is, where it goes, its unsaved text.
type Back = (PathBuf, PathBuf, Option<Arc<str>>);

/// A file the last apply wrote, for undo.
struct Written {
    /// Where it was.
    before: PathBuf,
    /// Where it is (`before` unless moved).
    after: PathBuf,
    /// Its unsaved editor text the plan was made on (Apply saved it).
    unsaved: Option<Arc<str>>,
}

/// The last apply, for Undo Last Refactoring.
struct Last {
    applied: Arc<Applied>,
    title: String,
    files: Vec<Written>,
    undone: bool,
}

/// Workspace state for Refactor.
#[derive(Default)]
pub(crate) struct RefactorUi {
    view: Option<(Entity<RefactorView>, Subscription)>,
    last: Option<Last>,
}

fn rel_of(root: &Path, p: &Path) -> Option<String> {
    let r = p.strip_prefix(root).ok()?;
    Some(r.to_string_lossy().replace('\\', "/"))
}

/// The folders a move changed, outermost first, for the file tree to re-read now: a
/// rename or its undo writes many files at once, and the watcher then rescans the whole
/// tree, so Go to File listed the old path for about a second.
fn moved_dirs(root: &Path, files: &[Written]) -> Vec<Option<PathBuf>> {
    let mut dirs = BTreeSet::new();
    for w in files.iter().filter(|w| w.before != w.after) {
        for p in [&w.before, &w.after] {
            for d in p.ancestors().skip(1) {
                if !d.starts_with(root) {
                    break;
                }
                dirs.insert(d.to_path_buf());
            }
        }
    }
    let mut dirs: Vec<PathBuf> = dirs.into_iter().collect();
    dirs.sort_by_key(|d| d.components().count());
    dirs.into_iter().map(Some).collect()
}

fn files(n: usize) -> String {
    if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{n} files")
    }
}

/// The spec for `kind` at the cursor (`at`) or `selection` of `src` (on a worker).
fn spec_for(
    kind: Kind,
    rel: &str,
    src: &str,
    at: usize,
    selection: std::ops::Range<usize>,
    index: Option<&crate::windex::Published>,
) -> Result<Spec, String> {
    let why = ide_refactor::available(src, selection.clone())
        .into_iter()
        .find(|(k, _)| *k == kind)
        .and_then(|(_, why)| why);
    if let Some(why) = why {
        return Err(why.to_owned());
    }
    let rel = rel.to_owned();
    Ok(match kind {
        Kind::Rename => match ide_refactor::target_at(src, at, index.map(|i| &i.table))? {
            Target::Module(from) => Spec::Module { from },
            Target::Function {
                module,
                name,
                arity,
            } => Spec::Function {
                module,
                name,
                arity,
            },
            Target::Variable { name, range } => Spec::Variable {
                rel,
                offset: range.start,
                name,
            },
        },
        Kind::PipeToCall => Spec::PipeToCall { rel, offset: at },
        Kind::CallToPipe => Spec::CallToPipe { rel, offset: at },
        Kind::InlineVariable => Spec::InlineVariable { rel, offset: at },
        Kind::IntroduceAlias => Spec::IntroduceAlias { rel, offset: at },
        Kind::ExtractFunction => Spec::ExtractFunction {
            rel,
            range: selection,
        },
        Kind::ExtractAttribute => Spec::ExtractAttribute {
            rel,
            range: selection,
        },
    })
}

/// Registers the refactoring commands on the workspace root.
pub(super) fn on_actions(el: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    el.on_action(cx.listener(|this, _: &actions::RenameSymbol, window, cx| {
        this.open_refactor(Some(Kind::Rename), window, cx)
    }))
    .on_action(cx.listener(|this, _: &actions::RefactorThis, window, cx| {
        this.open_refactor(None, window, cx)
    }))
    .on_action(
        cx.listener(|this, _: &actions::ExtractFunction, window, cx| {
            this.open_refactor(Some(Kind::ExtractFunction), window, cx)
        }),
    )
    .on_action(
        cx.listener(|this, _: &actions::ExtractModuleAttribute, window, cx| {
            this.open_refactor(Some(Kind::ExtractAttribute), window, cx)
        }),
    )
    .on_action(
        cx.listener(|this, _: &actions::InlineVariable, window, cx| {
            this.open_refactor(Some(Kind::InlineVariable), window, cx)
        }),
    )
    .on_action(
        cx.listener(|this, _: &actions::IntroduceAlias, window, cx| {
            this.open_refactor(Some(Kind::IntroduceAlias), window, cx)
        }),
    )
    .on_action(
        cx.listener(|this, _: &actions::ConvertPipeToCalls, window, cx| {
            this.open_refactor(Some(Kind::PipeToCall), window, cx)
        }),
    )
    .on_action(cx.listener(|this, _: &actions::ConvertToPipe, window, cx| {
        this.open_refactor(Some(Kind::CallToPipe), window, cx)
    }))
    .on_action(
        cx.listener(|this, _: &actions::UndoLastRefactoring, window, cx| {
            this.refactor_undo(window, cx)
        }),
    )
}

impl Workspace {
    /// The planning input as the editors are now: every unsaved buffer is an overlay.
    fn refactor_input(&self, root: &Path, cx: &App) -> PlanInput {
        let editors = self.editors.read(cx);
        let overlays = editors
            .dirty_paths()
            .into_iter()
            .filter(|p| p.starts_with(root))
            .filter_map(|p| {
                let rope = editors.rope_of(&p)?;
                Some((p, Arc::<str>::from(rope.to_string())))
            })
            .collect();
        PlanInput::new(
            root.to_path_buf(),
            overlays,
            crate::windex::current(&self.index.handle),
        )
    }

    /// Opens Refactor for `kind` at the active editor's cursor, or (`None`) the list of
    /// what applies there.
    pub(super) fn open_refactor(
        &mut self,
        kind: Option<Kind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t0 = Instant::now();
        let Some(root) = self.root.clone() else {
            self.status_notice("Open a Mix project to refactor", cx);
            return;
        };
        let Some(tab) = self.editors.read(cx).active() else {
            self.status_notice("Open an Elixir file to refactor", cx);
            return;
        };
        let (Some(rel), true) = (rel_of(&root, &tab.path), tab.lang.is_elixir()) else {
            self.status_notice("Refactoring works on the project's Elixir files", cx);
            return;
        };
        let state = tab.state.read(cx);
        let (text, at, selection) = (state.text().clone(), state.cursor(), state.selected_range());
        let index = crate::windex::current(&self.index.handle);
        // Ctrl+. (O-02): the quick fixes for the line's diagnostics (made on the worker
        // below) and Expert's code actions (asked now, awaited briefly).
        let quick = kind.is_none().then(|| {
            let info = self.editors.read(cx).cursor_info(cx)?;
            let rx = self
                .editors
                .update(cx, |e, _| e.lsp_code_actions(&info.path, info.line));
            let src = self.suspect_sources(cx)?;
            Some((info, rx, src, self.trust_ui.trusted))
        });
        let quick = quick.flatten();
        cx.spawn_in(window, async move |this, cx| {
            let rel2 = rel.clone();
            let (info, rx, src, trusted) = match quick {
                Some((i, rx, s, t)) => (Some(i), rx, Some(s), t),
                None => (None, None, None, false),
            };
            let found = cx
                .background_executor()
                .spawn(async move {
                    let text_s = text.to_string();
                    let found = match kind {
                        None => Err(ide_refactor::available(&text_s, selection)),
                        Some(k) => Ok(spec_for(k, &rel2, &text_s, at, selection, index.as_deref())),
                    };
                    let fixes = match (&info, &src) {
                        (Some(i), Some(s)) => super::suspect_flow::cursor_offers(i, s, trusted),
                        _ => Vec::new(),
                    };
                    (found, fixes, info, src)
                })
                .await;
            let (found, mut fixes, info, src) = found;
            if found.is_err() {
                let ours = fixes.len();
                let actions = Workspace::suspect_await_lsp(rx, cx).await;
                log::info!(
                    "quick fixes: {ours} from Iridis, {} Expert actions, list after {:.1} ms",
                    actions.len(),
                    t0.elapsed().as_secs_f64() * 1e3
                );
                if let (Some(info), Some(src)) = (&info, &src) {
                    let text_of = |p: &Path| -> Option<Arc<str>> {
                        if p == info.path {
                            Some(info.text.clone())
                        } else {
                            ide_suspect::Sources::read(src, &src.rel(p))
                        }
                    };
                    for a in &actions {
                        if let Some(o) =
                            crate::suspect::offer_of_code_action(a, &text_of, src.root())
                        {
                            fixes.push((o, None));
                        }
                    }
                }
            }
            this.update_in(cx, |this, window, cx| match found {
                Err(offers) => this.refactor_picker(offers, fixes, window, cx),
                Ok(Err(why)) => this.status_notice(why, cx),
                Ok(Ok(spec)) => this.show_refactor(spec, &root, t0, window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Ctrl/Cmd+.: the quick fixes at the cursor (Iridis's, N-01's, the tools' and
    /// Expert's; O-02, ADR 0861), then the refactorings (those that do not apply here
    /// disabled with why), then Expert's other code actions.
    fn refactor_picker(
        &mut self,
        offers: Vec<(Kind, Option<&'static str>)>,
        fixes: Vec<(crate::suspect::Offer, Option<ide_mix::explain::Explanation>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Quick fixes first, the runnable ones first; Expert's refactorings last.
        let mut fixes = fixes;
        crate::suspect::dedup_by(&mut fixes, |(o, _)| o);
        fixes.sort_by_key(|(o, _)| (!o.quick, o.disabled.is_some()));
        let fix_row = |i: usize, o: &crate::suspect::Offer| {
            let mut detail = match &o.label {
                Some(_) => format!("{} · {}", o.badge(), o.origin),
                None => o.origin.to_owned(),
            };
            if let Some(l) = o.label.as_ref().filter(|_| o.is_likely()) {
                detail.push_str(" — ");
                detail.push_str(&l.why);
            }
            PickerItem {
                label_start: 0,
                // The list draws plain text: no Markdown code marks.
                label: SharedString::from(o.title.replace('`', "")),
                detail: detail.replace('`', "").into(),
                right: SharedString::new_static(""),
                badge: if o.quick { "✓" } else { "" },
                payload: Payload::QuickFix(i),
                disabled: o.disabled.clone().map(SharedString::from),
            }
        };
        let mut aliases = Vec::new();
        let mut items: Vec<PickerItem> = Vec::new();
        for (i, (o, _)) in fixes.iter().enumerate().filter(|(_, (o, _))| o.quick) {
            aliases.push("quick fix");
            items.push(fix_row(i, o));
        }
        let mut offers = offers;
        offers.sort_by_key(|(_, why)| why.is_some());
        let refactors: Vec<PickerItem> = offers
            .into_iter()
            .filter_map(|(k, why)| {
                let name = action_of(k).name();
                let i = actions::COMMANDS
                    .iter()
                    .position(|c| (c.action)().name() == name)?;
                let c = &actions::COMMANDS[i];
                aliases.push(c.aliases);
                Some(PickerItem {
                    label_start: 0,
                    label: SharedString::new_static(k.label()),
                    detail: SharedString::new_static(""),
                    right: crate::keymap::label((c.action)().as_ref(), c.shortcut, cx),
                    badge: "",
                    payload: Payload::Command(i),
                    disabled: why.map(SharedString::new_static),
                })
            })
            .collect();
        items.extend(refactors);
        for (i, (o, _)) in fixes.iter().enumerate().filter(|(_, (o, _))| !o.quick) {
            aliases.push("refactor expert");
            items.push(fix_row(i, o));
        }
        self.suspect_set_picker(fixes);
        self.show_picker(
            PickerMode::Refactor,
            PickerSource::Palette(Arc::from(items), aliases),
            window,
            cx,
        );
    }

    fn show_refactor(
        &mut self,
        spec: Spec,
        root: &Path,
        t0: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.refactor_input(root, cx);
        let view = cx.new(|cx| RefactorView::new(spec, input, window, cx));
        let sub = cx.subscribe_in(&view, window, Self::refactor_event);
        self.refactor_ui.view = Some((view.clone(), sub));
        view.update(cx, |v, cx| v.opened(t0, cx));
        self.aux = Some(Aux::Refactor { view });
        cx.notify();
    }

    fn refactor_event(
        &mut self,
        view: &Entity<RefactorView>,
        ev: &RefactorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            RefactorEvent::Close => {
                if matches!(self.aux, Some(Aux::Refactor { .. })) {
                    self.close_aux(window, cx);
                }
            }
            RefactorEvent::Apply { plan, exclude } => {
                self.refactor_apply(view.downgrade(), plan.clone(), exclude.clone(), window, cx)
            }
            RefactorEvent::Undo => self.refactor_undo(window, cx),
            RefactorEvent::Refresh => {
                if let Some(root) = self.root.clone() {
                    let input = self.refactor_input(&root, cx);
                    view.update(cx, |v, cx| v.set_input(input, cx));
                }
            }
            RefactorEvent::Open { rel, line } => {
                if let Some(root) = self.root.clone() {
                    self.open_file(root.join(rel), Some(*line), window, cx);
                }
            }
        }
    }

    /// Files of `plan` (not excluded) whose editor no longer holds what was planned on.
    fn refactor_stale(
        &self,
        root: &Path,
        plan: &Plan,
        exclude: &BTreeSet<String>,
        cx: &App,
    ) -> Vec<String> {
        let editors = self.editors.read(cx);
        plan.files
            .iter()
            .filter(|f| !exclude.contains(&f.rel))
            .filter(|f| {
                let path = root.join(&f.rel);
                let dirty = editors.is_dirty_path(&path);
                if f.unsaved {
                    // Planned on the buffer: it must still hold that text (saved, reverted
                    // or closed since, the planned text is not what the file holds now).
                    !dirty || editors.rope_of(&path).is_none_or(|r| r != *f.before)
                } else {
                    // Edited since the plan read it from disk.
                    dirty
                }
            })
            .map(|f| f.rel.clone())
            .collect()
    }

    fn refactor_apply(
        &mut self,
        view: WeakEntity<RefactorView>,
        plan: Arc<Plan>,
        exclude: BTreeSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        // Dirty flags re-checked first (an undo back to the saved text clears one).
        self.editors.update(cx, |e, _| e.dirty_count());
        let stale = self.refactor_stale(&root, &plan, &exclude, cx);
        if !stale.is_empty() {
            log::info!(
                "refactor: apply refused: {} edited since",
                files(stale.len())
            );
            view.update(cx, |v, cx| v.set_stale(stale, cx)).ok();
            return;
        }
        let written: Vec<Written> = plan
            .files
            .iter()
            .filter(|f| !exclude.contains(&f.rel))
            .map(|f| Written {
                before: root.join(&f.rel),
                after: root.join(f.final_rel()),
                unsaved: f.unsaved.then(|| f.before.clone()),
            })
            .collect();
        // Open tabs, with the text each was planned on.
        let open: Vec<(PathBuf, PathBuf, Arc<str>)> = {
            let editors = self.editors.read(cx);
            plan.files
                .iter()
                .filter(|f| !exclude.contains(&f.rel))
                .filter(|f| editors.is_open(&root.join(&f.rel)))
                .map(|f| {
                    (
                        root.join(&f.rel),
                        root.join(f.final_rel()),
                        f.before.clone(),
                    )
                })
                .collect()
        };
        let title = plan.title.clone();
        cx.spawn_in(window, async move |this, cx| {
            let t0 = Instant::now();
            let (r, reads) = cx
                .background_executor()
                .spawn(async move {
                    let set = plan.change_set(&root, &exclude);
                    let r = set.apply(&BTreeSet::new()).map_err(|e| match e {
                        // A conflict on a move's new path is its file's.
                        ApplyError::Conflicts(c) => Err(c
                            .into_iter()
                            .map(|c| {
                                plan.files
                                    .iter()
                                    .find(|f| f.final_rel() == c.rel)
                                    .map_or(c.rel, |f| f.rel.clone())
                            })
                            .collect::<Vec<_>>()),
                        e => Ok(e),
                    });
                    let reads: Vec<(PathBuf, PathBuf, Arc<str>, LoadedFile)> = if r.is_ok() {
                        open.into_iter()
                            .filter_map(|(b, a, t)| LoadedFile::read(&a).ok().map(|f| (b, a, t, f)))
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
                    this.editors.update(cx, |e, cx| {
                        for (before, after, planned, file) in reads {
                            if before != after {
                                e.retarget(&before, &after, cx);
                            }
                            let r = e.adopt_refactored(&after, file, &planned, window, cx);
                            log::debug!("refactor: {} in the editor: {r:?}", after.display());
                        }
                    });
                    this.refresh_dirs(&moved_dirs(&applied.root, &written));
                    let moved = written.iter().filter(|w| w.before != w.after).count();
                    log::info!(
                        "refactor: applied {title}: {} ({moved} moved, {opened} open) in \
                         {ms:.1} ms",
                        files(written.len()),
                    );
                    let mut summary = format!("Wrote {}", files(written.len()));
                    if moved > 0 {
                        summary.push_str(&format!(", moved {moved}"));
                    }
                    summary.push_str(&format!(" in {ms:.0} ms. Undo puts it all back."));
                    this.refactor_ui.last = Some(Last {
                        applied: Arc::new(applied),
                        title: title.clone(),
                        files: written,
                        undone: false,
                    });
                    this.status_notice(format!("{title}: {summary}"), cx);
                    view.update(cx, |v, cx| v.applied(summary.into(), cx)).ok();
                }
                Err(Err(stale)) => {
                    log::info!(
                        "refactor: apply refused: {} changed on disk",
                        files(stale.len())
                    );
                    view.update(cx, |v, cx| v.set_stale(stale, cx)).ok();
                }
                Err(Ok(e)) => {
                    log::warn!("refactor: apply failed: {e}");
                    this.status_notice(format!("Could not apply: {e}"), cx);
                    view.update(cx, |v, cx| v.set_working(None, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Undo Last Refactoring (the view's Undo, or the palette after it closed).
    pub(super) fn refactor_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.refactor_ui.last.as_ref().filter(|l| !l.undone) else {
            self.status_notice("No refactoring to undo", cx);
            return;
        };
        let (applied, title) = (last.applied.clone(), last.title.clone());
        let root = applied.root.clone();
        self.editors.update(cx, |e, _| e.dirty_count());
        // Edited in an editor since: kept, as a file changed on disk is.
        let (unsaved, open): (Vec<String>, Vec<Back>) = {
            let editors = self.editors.read(cx);
            let unsaved = last
                .files
                .iter()
                .filter(|w| editors.is_dirty_path(&w.after))
                .filter_map(|w| rel_of(&root, &w.after))
                .collect();
            let open = last
                .files
                .iter()
                .filter(|w| editors.is_open(&w.after) && !editors.is_dirty_path(&w.after))
                .map(|w| (w.after.clone(), w.before.clone(), w.unsaved.clone()))
                .collect();
            (unsaved, open)
        };
        let view = self.refactor_ui.view.as_ref().map(|(v, _)| v.downgrade());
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
                let one = changed.len() == 1;
                let answer = this.update_in(cx, |_, window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        &format!(
                            "{} changed since the refactoring wrote {}.",
                            files(changed.len()),
                            if one { "it" } else { "them" }
                        ),
                        Some(&format!(
                            "Undo leaves {} as {} and puts the rest back.\n\n{detail}",
                            if one { "it" } else { "them" },
                            if one { "it is" } else { "they are" }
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
                    let reads: Vec<(PathBuf, PathBuf, Option<Arc<str>>, LoadedFile)> = open
                        .into_iter()
                        .filter(|(after, _, _)| {
                            rel_of(&a.root, after).is_none_or(|r| !skip.contains(&r))
                        })
                        .filter_map(|(after, before, unsaved)| {
                            let f = LoadedFile::read(&before).ok()?;
                            Some((after, before, unsaved, f))
                        })
                        .collect();
                    (r, reads)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let (msg, done): (SharedString, bool) = match r {
                    Ok(rep) => {
                        this.editors.update(cx, |e, cx| {
                            for (after, before, unsaved, file) in reads {
                                if before != after {
                                    e.retarget(&after, &before, cx);
                                }
                                let r = match unsaved {
                                    Some(t) => {
                                        e.restore_unsaved(&before, file, t.to_string(), window, cx)
                                    }
                                    None => e.adopt_written(&before, file, window, cx),
                                };
                                log::debug!(
                                    "refactor: undo {} in the editor: {r:?}",
                                    before.display()
                                );
                            }
                        });
                        if let Some(l) = &mut this.refactor_ui.last {
                            l.undone = true;
                            let dirs = moved_dirs(&l.applied.root, &l.files);
                            this.refresh_dirs(&dirs);
                        }
                        let moved_back = rep.removed.len();
                        let mut m = format!("Undone: {} restored", files(rep.restored.len()));
                        if moved_back > 0 {
                            m.push_str(&format!(", {moved_back} moved back"));
                        }
                        if !rep.kept.is_empty() {
                            m.push_str(&format!("; {} left as edited", files(rep.kept.len())));
                        }
                        log::info!("refactor: undo {title}: {m}");
                        (m.into(), true)
                    }
                    Err(e) => {
                        log::warn!("refactor: undo failed: {e}");
                        (format!("Could not undo: {e}").into(), false)
                    }
                };
                this.status_notice(msg.clone(), cx);
                if let Some(v) = &view {
                    v.update(cx, |v, cx| v.undone(done, msg, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Written, moved_dirs};
    use std::path::{Path, PathBuf};

    #[test]
    fn a_move_refreshes_both_folders_outermost_first() {
        let root = Path::new("/p");
        let w = |b: &str, a: &str| Written {
            before: root.join(b),
            after: root.join(a),
            unsaved: None,
        };
        let files = [
            w("lib/app/accounts/orgs.ex", "lib/app/teams/teams.ex"),
            w("lib/app/other.ex", "lib/app/other.ex"),
        ];
        let got: Vec<PathBuf> = moved_dirs(root, &files).into_iter().flatten().collect();
        let want: Vec<PathBuf> = ["", "lib", "lib/app", "lib/app/accounts", "lib/app/teams"]
            .iter()
            .map(|d| {
                if d.is_empty() {
                    root.to_path_buf()
                } else {
                    root.join(d)
                }
            })
            .collect();
        assert_eq!(got, want);
        // Nothing moved: nothing to re-read.
        assert!(moved_dirs(root, &files[1..]).is_empty());
    }
}
