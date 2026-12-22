//! The workspace index in the window (P-06, ADR 0351): started after `ttw.s1`, rebuilt
//! when `mix.lock`, a `mix deps.*` job or Elixir sources change, published by swapping one
//! pointer that Ctrl+T and syntactic go to definition read.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use ide_fs::watch::FsBatch;

use super::Workspace;
use crate::perf::{self, Phase};
use crate::windex::{self, Published, Reasons, Worker};

/// If `ttw.s1` has not happened this long after the first tree (the restored file failed
/// to load, say), the index starts anyway.
const START_FALLBACK: Duration = Duration::from_millis(1500);

/// How long quitting waits for a build in progress and its cache writes.
const QUIT_WAIT: Duration = Duration::from_millis(150);

/// `IRIDIS_PERF_INDEX_LOOP=1`: rebuild the index again as soon as each build is published,
/// for as long as the app runs. A perf hook: with `IRIDIS_PERF_EDIT` it measures
/// `edit.input` while the index builds (ADR 0351).
fn rebuild_forever() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("IRIDIS_PERF_INDEX_LOOP").is_some_and(|v| v == "1"))
}

/// The open folder's index state.
#[derive(Default)]
pub(super) struct IndexUi {
    /// What the editors and the picker read.
    pub handle: windex::Handle,
    worker: Option<Worker>,
    results: Option<Task<()>>,
    fallback: Option<Task<()>>,
    /// `index.workspace_ready` was marked for this folder.
    marked: bool,
}

impl Workspace {
    /// A new folder: forget the previous folder's index.
    pub(super) fn index_reset(&mut self, cx: &mut Context<Self>) {
        self.index.worker = None;
        self.index.results = None;
        self.index.fallback = None;
        self.index.marked = false;
        // The editors keep the handle; the previous folder's index is freed off the UI
        // thread.
        if let Some(old) = self.index.handle.replace(None) {
            cx.background_executor()
                .spawn(async move { drop(old) })
                .detach();
        }
    }

    /// The first tree is in: start the index once `ttw.s1` is drawn, or after
    /// [`START_FALLBACK`] at the latest.
    pub(super) fn index_after_first_tree(&mut self, cx: &mut Context<Self>) {
        if self.index.worker.is_some() {
            return;
        }
        self.index.fallback = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(START_FALLBACK).await;
            this.update(cx, |this, cx| this.index_start(cx)).ok();
        }));
    }

    /// Starts the folder's first build (idempotent).
    pub(super) fn index_start(&mut self, cx: &mut Context<Self>) {
        if self.index.worker.is_some() {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        self.index.fallback = None;
        let Some(worker) = Worker::start(root) else {
            log::warn!("workspace index: could not start its thread");
            return;
        };
        worker.request(Reasons {
            open: true,
            ..Reasons::default()
        });
        let results = worker.results.clone();
        self.index.worker = Some(worker);
        self.index.results = Some(cx.spawn(async move |this, cx| {
            while let Ok(r) = results.recv().await {
                if this
                    .update(cx, |this, cx| this.index_published(r, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn index_published(&mut self, r: Result<Arc<Published>, String>, cx: &mut Context<Self>) {
        let p = match r {
            Ok(p) => p,
            Err(e) => {
                log::warn!("workspace index: {e}");
                return;
            }
        };
        if self.root.as_ref() != Some(&p.root) {
            return;
        }
        log::info!(
            "workspace index #{}: {} (rows {:.1} ms)",
            p.generation,
            p.report.line(),
            p.report.items_ms
        );
        // The swap: readers holding the previous `Arc` keep it until they finish. The
        // previous index (tens of thousands of rows) is freed off the UI thread.
        let old = self.index.handle.replace(Some(p));
        if let Some(old) = old {
            cx.background_executor()
                .spawn(async move { drop(old) })
                .detach();
        }
        if !self.index.marked {
            self.index.marked = true;
            perf::reached(Phase::WorkspaceIndexReady, cx);
            // Once the open has settled (the previous folder's tree, index, Git and test
            // state freed; discovery and status done), give the free pages back: glibc
            // keeps them otherwise (ADR 0625).
            let ex = cx.background_executor().clone();
            cx.background_executor()
                .spawn(async move {
                    ex.timer(crate::memory::AFTER_OPEN).await;
                    crate::memory::release_free();
                })
                .detach();
        }
        // The Application view rebuilds from it (C-03).
        self.app_index_published(cx);
        if rebuild_forever()
            && let Some(w) = &self.index.worker
        {
            w.request(Reasons {
                files: true,
                ..Reasons::default()
            });
        }
    }

    /// Files changed on disk: rebuild for `mix.lock` and Elixir sources.
    pub(super) fn index_disk_changed(&mut self, batch: &FsBatch) {
        let (Some(worker), Some(root)) = (&self.index.worker, &self.root) else {
            return;
        };
        let mut why = Reasons::default();
        for c in &batch.changes {
            for p in c.paths() {
                if let Some(r) = windex::rebuild_for(root, p) {
                    why.deps |= r.deps;
                    why.files |= r.files;
                }
            }
        }
        // An overflowed watcher may have missed anything.
        why.files |= !batch.rescan.is_empty();
        if why != Reasons::default() {
            worker.request(why);
        }
    }

    /// Ctrl+T's rows: the workspace index once built (project and `deps/`), the outline
    /// before that.
    pub(super) fn index_symbol_items(
        &self,
    ) -> Option<(
        Arc<[crate::picker::PickerItem]>,
        Arc<ide_search::Candidates>,
    )> {
        windex::current(&self.index.handle).map(|p| (p.items.clone(), p.cands.clone()))
    }

    /// For the About dialog.
    pub(super) fn index_report(&self) -> Option<String> {
        windex::current(&self.index.handle).map(|p| p.report.line())
    }

    /// Quitting: let a build in progress finish writing the caches the next session
    /// reads (bounded).
    pub(super) fn index_quit(&mut self) {
        if let Some(w) = &self.index.worker
            && !w.wait_idle(QUIT_WAIT)
        {
            log::info!("workspace index: quit before its cache writes finished");
        }
    }
}
