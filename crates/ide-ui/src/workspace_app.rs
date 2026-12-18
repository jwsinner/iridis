//! The Application view's inputs (C-03, ADRs 0420–0423): every change (a new workspace
//! index, the application model, a parsed file, an open buffer's parse, Expert's
//! definitions) rebuilds the [`BrowserModel`] on the background executor; the view gets
//! it by one pointer swap. Builds coalesce: one runs at a time, and requests while it runs
//! produce exactly one more.
//!
//! - **First model** (`app.browser_ready`): from the folder's first index; with the test
//!   tree it marks `ttw.s2` (`index.syntactic_ready`, ADR 0420).
//! - **Details** (ADR 0421): a module expanded for the first time asks for its file's
//!   parse (read and parsed off the UI thread). Each rebuild re-stats the parsed files and
//!   re-parses the changed ones; open buffers' parses (typing paused) replace them and are
//!   dropped once the tab closes.
//! - **Expert** (ADR 0423): after Expert answers and after each of its builds, one empty
//!   `workspace/symbol` query lists its definitions; those the index lacks are labelled.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_mix::project::ProjectModel;

use super::Workspace;
use crate::app_browser::macros::{self, MacroFacts};
use crate::app_browser::model::{self, BrowserModel, Detail, DetailSource, Details, Inputs};
use crate::outline::adapter::{FileOutline, OutlineSource as _};
use crate::perf::{self, Phase};
use crate::windex;

/// How long after Expert reports a build the definitions are fetched (its index catches up
/// after the build; several builds in a row ask once).
const MACROS_DELAY: Duration = Duration::from_millis(500);

/// The open folder's browser inputs and build state.
#[derive(Default)]
pub(super) struct AppUi {
    project: Option<Arc<ProjectModel>>,
    details: Arc<Details>,
    macros: Option<Arc<MacroFacts>>,
    /// Files whose parse was asked for and not delivered yet.
    loading: HashSet<PathBuf>,
    build: Option<Task<()>>,
    /// A rebuild was asked for while one ran.
    again: bool,
    macros_task: Option<Task<()>>,
    /// `app.browser_ready` was marked for this folder.
    marked: bool,
}

/// One build's result: the model and the re-parsed details.
struct Built {
    model: BrowserModel,
    refreshed: Vec<(PathBuf, Option<Detail>)>,
}

/// Reads and parses `path` (blocking).
fn parse_file(path: &Path) -> Option<Detail> {
    let meta = std::fs::metadata(path).ok()?;
    let text = ide_fs::read_text(path).ok()?.text;
    let outline = crate::outline::adapter::IndexSource.outline(path, &text);
    Some(Detail {
        outline: Arc::new(outline),
        source: DetailSource::Disk(meta.len(), meta.modified().ok()),
    })
}

/// Details parsed from disk whose file changed since: re-parsed (`None`: gone).
fn restat(details: &Details) -> Vec<(PathBuf, Option<Detail>)> {
    let mut out = Vec::new();
    for (path, d) in details {
        let DetailSource::Disk(len, mtime) = &d.source else {
            continue;
        };
        let now = std::fs::metadata(path).ok();
        let same = now
            .as_ref()
            .is_some_and(|m| m.len() == *len && m.modified().ok() == *mtime);
        if !same {
            out.push((path.clone(), parse_file(path)));
        }
    }
    out
}

impl Workspace {
    /// A new folder: forget the previous folder's browser state.
    pub(super) fn app_reset(&mut self) {
        self.app = AppUi::default();
    }

    /// The workspace index was published: rebuild (P-06's pointer swap happened first).
    pub(super) fn app_index_published(&mut self, cx: &mut Context<Self>) {
        self.app_rebuild(cx);
        self.offer_probe_doc(cx);
    }

    /// A new application model (provisional, probed, file mode).
    pub(super) fn app_project(&mut self, model: &Arc<ProjectModel>, cx: &mut Context<Self>) {
        if self.app.project.as_ref() == Some(model) {
            return;
        }
        self.app.project = Some(model.clone());
        self.app_rebuild(cx);
    }

    /// An open buffer's parse (typing paused, or its parse landed).
    pub(super) fn app_buffer_outline(
        &mut self,
        path: PathBuf,
        outline: FileOutline,
        cx: &mut Context<Self>,
    ) {
        if !crate::languages::is_elixir_source(&path.to_string_lossy()) {
            return;
        }
        if let Some(d) = self.app.details.get(&path)
            && *d.outline == outline
        {
            return;
        }
        Arc::make_mut(&mut self.app.details).insert(
            path,
            Detail {
                outline: Arc::new(outline),
                source: DetailSource::Buffer,
            },
        );
        self.app_rebuild(cx);
    }

    /// The view expanded a module whose clauses are unknown: parse its file.
    pub(super) fn app_need_detail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.app.details.contains_key(&path) || !self.app.loading.insert(path.clone()) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let d = cx
                .background_executor()
                .spawn(async move { parse_file(&p) })
                .await;
            this.update(cx, |this, cx| {
                if !this.app.loading.remove(&path) {
                    return; // another folder now
                }
                if let Some(d) = d
                    && !this.app.details.contains_key(&path)
                {
                    Arc::make_mut(&mut this.app.details).insert(path, d);
                    this.app_rebuild(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Expert answered, or finished a build: fetch its definitions after [`MACROS_DELAY`].
    pub(super) fn app_expert_built(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let client = self.services.read(cx).client();
        self.app.macros_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MACROS_DELAY).await;
            let rx = {
                let mut c = client.borrow_mut();
                let Some(s) = c.session() else { return };
                let p = s.request_raw("workspace/symbol", serde_json::json!({ "query": "" }));
                c.track(p)
            };
            let Ok(Ok(answer)) = rx.recv().await else {
                return;
            };
            let r = root.clone();
            let facts = cx
                .background_executor()
                .spawn(async move { macros::parse(&answer, &r) })
                .await;
            this.update(cx, |this, cx| {
                if this.root.as_ref() != Some(&root) || this.app.macros.as_deref() == Some(&facts) {
                    return;
                }
                log::info!(
                    "Expert definitions: {} modules, {} functions",
                    facts.modules.len(),
                    facts.functions.len()
                );
                this.app.macros = Some(Arc::new(facts));
                this.app_rebuild(cx);
            })
            .ok();
        }));
    }

    /// Rebuilds the model off the UI thread (coalesced), then swaps it into the view.
    fn app_rebuild(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(index)) = (self.root.clone(), windex::current(&self.index.handle))
        else {
            return;
        };
        if self.app.build.is_some() {
            self.app.again = true;
            return;
        }
        // Open buffers' parses outlive their tab only until the next rebuild.
        let open = self.editors.read(cx).session_tabs().0;
        if self
            .app
            .details
            .iter()
            .any(|(p, d)| d.source == DetailSource::Buffer && !open.contains(p))
        {
            Arc::make_mut(&mut self.app.details)
                .retain(|p, d| d.source != DetailSource::Buffer || open.contains(p));
        }
        let inputs = Inputs {
            root: root.clone(),
            index: Some(index),
            project: self.app.project.clone(),
            details: self.app.details.clone(),
            macros: self.app.macros.clone(),
        };
        self.app.build = Some(cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let built = cx
                .background_executor()
                .spawn(async move {
                    let refreshed = restat(&inputs.details);
                    let inputs = if refreshed.is_empty() {
                        inputs
                    } else {
                        let mut d = (*inputs.details).clone();
                        for (p, n) in &refreshed {
                            match n {
                                Some(n) => d.insert(p.clone(), n.clone()),
                                None => d.remove(p),
                            };
                        }
                        Inputs {
                            details: Arc::new(d),
                            ..inputs
                        }
                    };
                    Built {
                        model: model::build(&inputs),
                        refreshed,
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.app.build = None;
                if this.root.as_ref() != Some(&root) {
                    return;
                }
                this.app_apply(built, t0, cx);
                if std::mem::take(&mut this.app.again) {
                    this.app_rebuild(cx);
                }
            })
            .ok();
        }));
    }

    fn app_apply(&mut self, built: Built, t0: Instant, cx: &mut Context<Self>) {
        if !built.refreshed.is_empty() {
            let d = Arc::make_mut(&mut self.app.details);
            for (p, n) in built.refreshed {
                // Not if an open buffer's parse replaced it meanwhile.
                if d.get(&p).is_some_and(|x| x.source != DetailSource::Buffer) {
                    match n {
                        Some(n) => d.insert(p, n),
                        None => d.remove(&p),
                    };
                }
            }
        }
        let m = &built.model;
        log::info!(
            "application view: {} (index #{}, built in {:.1} ms, {:.1} ms to apply)",
            m.summary,
            m.generation,
            m.build_ms,
            t0.elapsed().as_secs_f64() * 1000.0
        );
        let old = self
            .outline
            .update(cx, |o, cx| o.set_model(Arc::new(built.model), cx));
        // Freed off the UI thread (thousands of labels).
        cx.background_executor()
            .spawn(async move { drop(old) })
            .detach();
        if !self.app.marked {
            self.app.marked = true;
            perf::reached(Phase::AppBrowserReady, cx);
            self.ttw.outline_ready = true;
            self.maybe_ttw_s2(cx);
            self.app_demo(cx);
        }
    }

    /// `IRIDIS_APP_DEMO="Mod.A,Mod.B/fun/2;filter text"`: shows the Application view with
    /// those modules (and functions) open and the filter typed, once the first model is in
    /// (screenshots and manual checks; read once).
    fn app_demo(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = std::env::var_os("IRIDIS_APP_DEMO") else {
            return;
        };
        let spec = spec.to_string_lossy().into_owned();
        let (open, filter) = spec.split_once(';').unwrap_or((spec.as_str(), ""));
        self.nav_visible = true;
        self.nav_tab = super::NavTab::Outline;
        for entry in open.split(',').filter(|e| !e.is_empty()) {
            // `Mod.Name` or `Mod.Name/fun/arity`.
            let (module, function) = match entry.split_once('/') {
                Some((m, f)) => (m, Some(f)),
                None => (entry, None),
            };
            self.outline
                .update(cx, |o, cx| o.open_entry(module, function, cx));
        }
        if !filter.is_empty() {
            let filter = filter.to_owned();
            let outline = self.outline.clone();
            let window = self.window;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    outline.update(cx, |o, cx| o.type_filter(&filter, window, cx));
                });
            });
        }
        cx.notify();
    }

    /// The project's own module names, for the `ttw.s3` probe (from the index).
    pub(super) fn app_module_names(&self) -> Option<Vec<String>> {
        let p = windex::current(&self.index.handle)?;
        let t = &p.table;
        Some(
            t.candidates()
                .iter()
                .filter(|c| !c.is_dependency && c.kind.is_module())
                .map(|c| t.name(c.module).to_owned())
                .collect(),
        )
    }

    /// For the About dialog.
    pub(super) fn app_report(&self, cx: &App) -> Option<String> {
        let o = self.outline.read(cx);
        o.is_loaded().then(|| {
            let m = o.model();
            format!(
                "{} modules, {} functions, {} from Expert (index #{}, built in {:.1} ms; {} \
                 files parsed for clauses)",
                m.modules.len(),
                m.functions.len(),
                m.macro_count,
                m.generation,
                m.build_ms,
                self.app.details.len()
            )
        })
    }
}
