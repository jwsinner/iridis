//! Startup work that needs no window, started in `main()` before the UI framework (ADR 0110,
//! `docs/perf/a-13-ttw.md`): the project walk and its outline, the read of the file to
//! restore, and (trusted projects only: the caller passes the trust token) the toolchain
//! pipeline. For an untrusted folder nothing here spawns a process (G9).
//!
//! UI init and the first frame take most of `ttw.s1` (tens of milliseconds); the walk, the
//! outline and the file read (and parse) take a few. Running them on plain threads during UI init means the
//! workspace usually finds them done when it is built, so the project tree and the restored
//! file are in the first frame and the toolchain is resolved ~UI-init earlier. Each result is a
//! one-shot channel; the workspace takes it without blocking if it is ready and waits for it
//! on the background executor otherwise.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ide_fs::ProjectTree;

use crate::editor::{self, Loaded};
use crate::outline::adapter::{self, FileOutline};
use crate::paths::Startup;
use crate::services::Pipeline;

/// A walk result: the tree (or the error text) and its duration in ms.
pub type Walked = (Result<Arc<ProjectTree>, String>, f64);
/// An outline result: per-file outlines, the source's name and the duration in ms.
pub type Outlined = (Vec<(String, PathBuf, FileOutline)>, &'static str, f64);

/// Work started for the startup folder.
pub struct Prefetch {
    /// The folder it is for.
    pub root: PathBuf,
    /// Tabs to restore and the active one (see [`Startup::restore_plan`]).
    pub tabs: Vec<PathBuf>,
    /// The active tab.
    pub active: Option<PathBuf>,
    /// The walk (the workspace's first tree).
    pub walk: Option<Receiver<Walked>>,
    /// The folder's `FsWorkspace`, handed over after its first tree, with any events that
    /// came before it.
    pub fs: Option<Receiver<(crate::fsws::FsHandle, Vec<ide_fs::service::WorkspaceEvent>)>>,
    /// The outline of the walked tree.
    pub outline: Option<Receiver<Outlined>>,
    /// The active file's read (and, for Elixir, its parse: ADR 0150).
    pub file: Option<Receiver<std::io::Result<Loaded>>>,
    /// The trust token the folder had at startup (`None`: untrusted).
    pub token: Option<ide_mix::TrustedProject>,
    /// The toolchain pipeline (trusted only).
    pub toolchain: Option<Pipeline>,
    /// The test tree (D-01): the files' application model, every test file discovered.
    pub tests: Option<Receiver<crate::exunit_ui::Discovered>>,
}

/// Outlines the Elixir sources of `tree` (blocking).
pub fn outline_tree(tree: &ProjectTree, source: &dyn adapter::OutlineSource) -> Outlined {
    let t0 = Instant::now();
    let mut out = Vec::new();
    for n in 0..tree.file_count() {
        let rel = tree.file_rel_path(n);
        if !crate::languages::is_elixir_source(rel) {
            continue;
        }
        let path = tree.path(tree.file_entry(n));
        let Ok(read) = ide_fs::read_text(&path) else {
            continue;
        };
        let outline = source.outline(&path, &read.text);
        if !outline.modules.is_empty() {
            out.push((rel.to_owned(), path, outline));
        }
    }
    (out, source.name(), t0.elapsed().as_secs_f64() * 1000.0)
}

/// How long the startup walk may take before the folder opens without a tree.
const FIRST_TREE_TIMEOUT: Duration = Duration::from_secs(60);

/// Starts the work for `startup`'s folder, if it has one. The toolchain pipeline starts only
/// with a `token` covering that folder.
pub fn start(
    startup: &Startup,
    token: Option<ide_mix::TrustedProject>,
    consent: ide_lsp::DownloadConsent,
) -> Option<Prefetch> {
    let root = startup.folder.clone()?;
    let (tabs, active) = startup.restore_plan(&root);
    let (walk_tx, walk) = channel();
    let (fs_tx, fs) = channel();
    let (outline_tx, outline) = channel();
    let walk_root = root.clone();
    let spawned = std::thread::Builder::new()
        .name("iridis-prefetch-walk".into())
        .spawn(move || {
            // The workspace walks on its own thread; this one waits for the first tree,
            // passes it on for the first frame, then outlines it.
            let h = crate::fsws::open(&walk_root);
            let ((tree, ms), early) = crate::fsws::first_tree(&h, FIRST_TREE_TIMEOUT);
            let ok = tree.as_ref().ok().cloned();
            let _ = walk_tx.send((tree, ms));
            let _ = fs_tx.send((h, early));
            if let Some(tree) = ok {
                let source = adapter::default_source();
                let _ = outline_tx.send(outline_tree(&tree, source.as_ref()));
            }
        })
        .is_ok();
    let file = active.clone().and_then(|path| {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("iridis-prefetch-file".into())
            .spawn(move || {
                let _ = tx.send(editor::load(&path, None));
            })
            .ok()
            .map(|_| rx)
    });
    let tests = {
        let (tx, rx) = channel();
        let root = root.clone();
        std::thread::Builder::new()
            .name("iridis-prefetch-tests".into())
            .spawn(move || {
                let model = ide_mix::project::files::detect(&root);
                let _ = tx.send(crate::exunit_ui::discover(model));
            })
            .ok()
            .map(|_| rx)
    };
    let token = token.filter(|t| t.covers(&root));
    let toolchain = token.clone().map(|t| Pipeline::start(t, consent));
    Some(Prefetch {
        root,
        tabs,
        active,
        walk: spawned.then_some(walk),
        fs: spawned.then_some(fs),
        outline: spawned.then_some(outline),
        file,
        token,
        toolchain,
        tests,
    })
}
