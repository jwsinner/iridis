//! Cold workspace index: walk a project, extract every `.ex`/`.exs` file, build a
//! [`SymbolTable`]. Parallel across worker threads started as work appears (ADR 0010, 0072):
//! both extractors are CPU-bound (the scanner ~380 MB/s per core, tree-sitter ~8 MB/s) while
//! warm-cache reads run at GB/s.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tree_sitter::Parser;

use crate::depcache::{CachedJob, DepDecision, DepWalk, FileCheck, ProjectJob, ProjectWalk};
use crate::extract::{Extractor, FileSymbols};
use crate::feed::{Batch, Feed};
use crate::grammar::Grammar;
use crate::scan::Scanner;
use crate::table::{ColdMerge, FileId, FileInfo, SymbolTable};

/// Directories never descended into.
pub const SKIP_DIRS: &[&str] = &[
    "_build",
    ".git",
    "node_modules",
    ".elixir_ls",
    ".expert",
    ".lexical",
];

/// [`index_workspace`] starts at most one worker per this many files found, so a small
/// project does not pay for a full thread pool.
pub const FILES_PER_WORKER: usize = 4;

/// Which extractor [`index_workspace`] runs on each file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IndexEngine {
    /// The purpose-built single-pass scanner ([`Scanner`], ticket A-10b): no syntax tree,
    /// ~40× faster than tree-sitter, identical facts on valid code (differential-tested).
    #[default]
    Scanner,
    /// tree-sitter parse + extraction ([`FileIndexer`], ticket A-10): the open-buffer path.
    /// Kept selectable for differential tests and benchmarks.
    TreeSitter,
}

/// Options for [`index_workspace`].
#[derive(Clone, Debug)]
pub struct IndexOptions {
    /// Index `deps/` (dependency source, flagged [`FileInfo::is_dependency`]).
    pub include_deps: bool,
    /// Worker threads; 0 = available parallelism.
    pub threads: usize,
    /// Extractor; [`IndexEngine::Scanner`] by default.
    pub engine: IndexEngine,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            include_deps: true,
            threads: 0,
            engine: IndexEngine::Scanner,
        }
    }
}

/// What a cold index did and how long each phase took.
#[derive(Clone, Debug, Default)]
pub struct IndexStats {
    /// Files parsed.
    pub files: usize,
    /// Bytes parsed.
    pub bytes: u64,
    /// Of which under `deps/`.
    pub dep_files: usize,
    /// Of which bytes under `deps/`.
    pub dep_bytes: u64,
    /// Files whose parse contained errors.
    pub files_with_errors: usize,
    /// Total `ERROR` nodes.
    pub error_nodes: u64,
    /// Symbol rows produced.
    pub rows: usize,
    /// Worker threads started, the calling thread included (at most
    /// [`IndexOptions::threads`]; one per [`FILES_PER_WORKER`] files on small projects).
    pub threads: usize,
    /// Directory walk on the calling thread (with the scanner, overlapped with scanning).
    pub walk: Duration,
    /// Read + extract into per-worker shards, until the last worker finishes (wall clock).
    pub parse: Duration,
    /// From the last worker finishing its files to the finished table: the parallel shard
    /// merge (ADR 0072) plus final assembly.
    pub merge: Duration,
    /// Whole call.
    pub total: Duration,
}

/// Result of [`index_workspace`].
#[derive(Debug)]
pub struct WorkspaceIndex {
    /// The symbol table (finished: ready for lookup).
    pub table: SymbolTable,
    /// Timings and counts.
    pub stats: IndexStats,
}

/// Parses whole files one after another with reused parser and buffers (cold indexing, the
/// conformance corpus). Not for open documents: use [`crate::ParsedFile`].
pub struct FileIndexer {
    parser: Parser,
    extractor: Extractor,
    symbols: FileSymbols,
}

impl std::fmt::Debug for FileIndexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileIndexer").finish_non_exhaustive()
    }
}

impl Default for FileIndexer {
    fn default() -> Self {
        Self::new()
    }
}

impl FileIndexer {
    /// Creates an indexer with its own parser.
    pub fn new() -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&Grammar::get().elixir)
            .expect("bundled tree-sitter-elixir grammar is ABI-compatible");
        Self {
            parser,
            extractor: Extractor::new(),
            symbols: FileSymbols::default(),
        }
    }

    /// Test hook, see [`Extractor::set_exhaustive`].
    #[doc(hidden)]
    pub fn set_exhaustive(&mut self, on: bool) {
        self.extractor.set_exhaustive(on);
    }

    /// Parses `src` and returns its symbols (valid until the next call).
    pub fn index(&mut self, src: &[u8]) -> &FileSymbols {
        match self.parser.parse(src, None) {
            Some(tree) => self.extractor.extract(&tree, src, &mut self.symbols),
            None => self.symbols.clear(),
        }
        &self.symbols
    }
}

/// Lists `.ex`/`.exs` files under `root` (sorted, deterministic), skipping [`SKIP_DIRS`] and
/// not following directory symlinks. The flag marks files under `root/deps/`.
///
/// Depth-first with each directory's entries sorted by name, which yields `Path` order
/// directly (components compare bytewise), so no global sort of paths is needed.
pub fn list_sources(root: &Path, include_deps: bool) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut out = Vec::new();
    walk(root, include_deps, &mut |p, d| out.push((p, d)))?;
    Ok(out)
}

/// Receives the walk in [`list_sources`] order.
pub(crate) trait Sink {
    /// A source file, and whether it is under `root/deps/`.
    fn file(&mut self, path: PathBuf, is_dep: bool);

    /// A directory directly under `root/deps/` (one dependency), before it is walked.
    /// Returning true means the sink handled it and the walk skips it; otherwise the walk
    /// descends and then calls [`Sink::dep_left`].
    fn dep_dir(&mut self, _dir: &Path) -> bool {
        false
    }

    /// The walk finished the dependency directory last passed to [`Sink::dep_dir`].
    fn dep_left(&mut self) {}
}

impl<F: FnMut(PathBuf, bool)> Sink for F {
    fn file(&mut self, path: PathBuf, is_dep: bool) {
        self(path, is_dep);
    }
}

/// [`list_sources`] order, streamed to `out`. Under `deps/`, only the dependencies the
/// project uses ([`deps_in_use`]) when that is known.
fn walk(root: &Path, include_deps: bool, out: &mut impl Sink) -> io::Result<()> {
    let mut dir = root.to_path_buf();
    let mut scratch = Vec::new();
    let used = if include_deps {
        deps_in_use(root)
    } else {
        None
    };
    let mut w = Walk {
        include_deps,
        used: used.as_ref(),
        scratch: &mut scratch,
    };
    w.dir(&mut dir, true, false, false, out)
}

/// The dependencies `root` uses (IEX-04, ADR 1155): the deps its `mix.exs` (and an
/// umbrella's `apps/*/mix.exs`) declare, and theirs in turn, from `mix.lock`'s entries or
/// a Git dependency's own `mix.exs`. Mix keeps a removed dependency in `deps/` and in
/// `mix.lock` until `mix deps.clean --unlock --unused`, so neither alone says what is used.
/// `None` when that can't be known from the files (no `mix.lock`, a `deps/0` built by
/// code, a declared dependency found nowhere): then every folder in `deps/` is indexed, as
/// before. Reads files only, so it is safe in untrusted projects.
pub fn deps_in_use(root: &Path) -> Option<std::collections::BTreeSet<String>> {
    use ide_mixlock::{MixLock, Source};
    let lock = MixLock::read(&root.join("mix.lock")).ok()?;
    let mut indexer = FileIndexer::new();
    // The names a mix.exs declares; `None` if it can't be read or isn't a literal list.
    let mut declared = |mix: &Path| -> Option<Vec<String>> {
        let src = fs::read(mix).ok()?;
        let syms = indexer.index(&src);
        match syms.deps_decl {
            crate::extract::DepsDecl::Absent => Some(Vec::new()),
            crate::extract::DepsDecl::NotLiteral { .. } => None,
            crate::extract::DepsDecl::Literal { .. } => syms
                .deps
                .iter()
                .map(|d| {
                    let n = d.name?;
                    std::str::from_utf8(src.get(n.bytes())?)
                        .ok()
                        .map(str::to_owned)
                })
                .collect(),
        }
    };
    let mut queue = declared(&root.join("mix.exs"))?;
    if let Ok(rd) = fs::read_dir(root.join("apps")) {
        for e in rd.flatten() {
            let mix = e.path().join("mix.exs");
            if mix.is_file() {
                queue.extend(declared(&mix)?);
            }
        }
    }
    let mut used = std::collections::BTreeSet::new();
    while let Some(app) = queue.pop() {
        if !used.insert(app.clone()) {
            continue;
        }
        match lock.get(&app) {
            Some(e) if matches!(e.source, Source::Hex { .. }) => {
                queue.extend(e.deps.iter().map(|d| d.app.clone()));
            }
            // Git and other sources record no deps in the lock: the checkout's own mix.exs.
            // A checkout that is no Mix project (`app: false` assets such as heroicons) has
            // none; a rebar one's deps are unknown.
            Some(_) => {
                let dir = root.join("deps").join(&app);
                if dir.join("mix.exs").is_file() {
                    queue.extend(declared(&dir.join("mix.exs"))?);
                } else if dir.join("rebar.config").is_file() {
                    return None;
                }
            }
            // Not locked: an umbrella sibling (`in_umbrella`) or a path dependency, neither
            // of which lives in `deps/`. Unless it is a sibling, its deps are unknown.
            None => {
                let sibling = root.join("apps").join(&app).join("mix.exs");
                if !sibling.is_file() {
                    return None;
                }
            }
        }
    }
    Some(used)
}

/// One walk's fixed state.
struct Walk<'a> {
    include_deps: bool,
    used: Option<&'a std::collections::BTreeSet<String>>,
    scratch: &'a mut Vec<(std::ffi::OsString, bool)>,
}

/// Lists one dependency directory's sources in [`list_sources`] order (all flagged as
/// dependency files), for the stat-validated dependency cache.
pub(crate) fn walk_dep(dir: &Path, out: &mut impl Sink) {
    let mut d = dir.to_path_buf();
    let mut scratch = Vec::new();
    let mut w = Walk {
        include_deps: true,
        used: None,
        scratch: &mut scratch,
    };
    let _ = w.dir(&mut d, false, true, false, out);
}

impl Walk<'_> {
    fn dir(
        &mut self,
        dir: &mut PathBuf,
        at_root: bool,
        is_dep: bool,
        deps_level: bool,
        out: &mut impl Sink,
    ) -> io::Result<()> {
        let include_deps = self.include_deps;
        let rd = match fs::read_dir(&*dir) {
            Ok(rd) => rd,
            Err(e) if at_root => return Err(e),
            Err(_) => return Ok(()),
        };
        let base = self.scratch.len();
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name();
            let b = name.as_encoded_bytes();
            if ft.is_dir() {
                if SKIP_DIRS.iter().any(|d| d.as_bytes() == b) {
                    continue;
                }
                if !include_deps && (is_dep || (at_root && b == b"deps")) {
                    continue;
                }
                self.scratch.push((name, true));
            } else if ft.is_file() && (b.ends_with(b".ex") || b.ends_with(b".exs")) {
                self.scratch.push((name, false));
            }
        }
        self.scratch[base..].sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut i = base;
        while i < self.scratch.len() {
            let (name, is_dir) = std::mem::take(&mut self.scratch[i]);
            i += 1;
            if is_dir {
                let child_deps_level = at_root && name.as_encoded_bytes() == b"deps";
                let child_dep = is_dep || child_deps_level;
                dir.push(&name);
                if deps_level {
                    // A dependency the project no longer uses (IEX-04) is not indexed.
                    let unused = self
                        .used
                        .is_some_and(|u| name.to_str().is_none_or(|n| !u.contains(n)));
                    if !unused && !out.dep_dir(dir) {
                        self.dir(dir, false, true, false, out)?;
                        out.dep_left();
                    }
                } else {
                    self.dir(dir, false, child_dep, child_deps_level, out)?;
                }
                dir.pop();
            } else {
                out.file(dir.join(&name), is_dep);
            }
        }
        self.scratch.truncate(base);
        Ok(())
    }
}

/// A worker's extractor: one per thread, buffers reused across files.
enum Engine {
    Scanner(Box<Scanner>),
    TreeSitter(Box<FileIndexer>),
}

impl Engine {
    fn new(kind: IndexEngine) -> Self {
        match kind {
            IndexEngine::Scanner => Engine::Scanner(Box::default()),
            IndexEngine::TreeSitter => Engine::TreeSitter(Box::default()),
        }
    }

    fn index(&mut self, src: &[u8]) -> &FileSymbols {
        match self {
            Engine::Scanner(s) => s.scan(src),
            Engine::TreeSitter(t) => t.index(src),
        }
    }
}

/// `(file id, bytes, error count)` of each file a worker indexed.
pub(crate) type Infos = Vec<(u32, u64, u32)>;

/// Paths of the files a worker took from the cache, and whether each is a dependency's
/// (the walk did not list them as batches).
pub(crate) type CachedPaths = Vec<(u32, PathBuf, bool)>;

/// One unit of the cold index's feed.
pub(crate) enum Work {
    /// Files to read and extract.
    Files(Batch),
    /// A dependency whose rows come from the cache (P-01, ADR 0260).
    Cached(Box<CachedJob>),
    /// Project files whose rows come from the cache (P-03, ADR 0303).
    Project(Box<ProjectJob>),
}

/// What a worker hands back: its files, the paths of cached files, when it finished.
type WorkerResult = (Infos, CachedPaths, Instant);

/// Set in [`Pool::spawned`] once the walk is over: no worker starts after it.
const CLOSED: usize = 1 << (usize::BITS - 1);

/// Shared state of one [`index_workspace`] call.
struct Pool {
    engine: IndexEngine,
    max_threads: usize,
    feed: Feed<Work>,
    /// Set when the walk is over (the worker count is known then).
    merge: OnceLock<ColdMerge>,
    /// Files published so far.
    found: AtomicUsize,
    /// Workers started besides the calling thread, `| CLOSED` after the walk.
    spawned: AtomicUsize,
    /// Per worker: its files and when it finished scanning (before merging).
    results: Vec<OnceLock<WorkerResult>>,
    /// Per worker: the project files it checked (P-03).
    checks: Vec<OnceLock<Vec<FileCheck>>>,
}

impl Pool {
    /// Starts up to `n` more workers if there is work for them. Started workers start
    /// others in turn, so the walking thread pays for few spawns.
    fn grow<'scope, 'env: 'scope>(
        &'env self,
        s: &'scope std::thread::Scope<'scope, 'env>,
        n: usize,
    ) {
        for _ in 0..n {
            let found = self.found.load(Ordering::Relaxed);
            let reserved = self
                .spawned
                .try_update(Ordering::AcqRel, Ordering::Relaxed, |k| {
                    let ok = k & CLOSED == 0
                        && k + 1 < self.max_threads
                        && found > FILES_PER_WORKER * (k + 1);
                    ok.then_some(k + 1)
                });
            match reserved {
                Ok(k) => {
                    s.spawn(move || {
                        self.grow(s, 2);
                        self.work(k + 1);
                    });
                }
                Err(_) => return,
            }
        }
    }

    /// Worker `w`: indexes batches until the feed is drained, then takes part in the
    /// merge. A panic while scanning is caught so the worker still reaches the merge
    /// barriers (with an empty shard), then re-raised.
    fn work(&self, w: usize) {
        let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.scan()));
        let (table, infos, paths, checks, panic) = match scanned {
            Ok((table, infos, paths, checks)) => (table, infos, paths, checks, None),
            Err(p) => (
                SymbolTable::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Some(p),
            ),
        };
        let _ = self.results[w].set((infos, paths, Instant::now()));
        let _ = self.checks[w].set(checks);
        self.merge
            .get()
            .expect("the merge is set before the feed closes")
            .run(w, table);
        if let Some(p) = panic {
            std::panic::resume_unwind(p);
        }
    }

    fn scan(&self) -> (SymbolTable, Infos, CachedPaths, Vec<FileCheck>) {
        let mut engine = Engine::new(self.engine);
        let mut buf = Vec::with_capacity(256 * 1024);
        let mut table = SymbolTable::new();
        let mut infos = Vec::new();
        let mut paths = Vec::new();
        let mut checks = Vec::new();
        let mut remap = Vec::new();
        let mut project_remap = Vec::new();
        let mut scan_file =
            |table: &mut SymbolTable, infos: &mut Infos, i: u32, path: &Path, is_dep: bool| {
                buf.clear();
                let ok = fs::File::open(path)
                    .and_then(|mut f| f.read_to_end(&mut buf))
                    .is_ok();
                if ok {
                    let syms = engine.index(&buf);
                    table.add_rows(FileId(i), is_dep, &buf, syms);
                    infos.push((i, buf.len() as u64, syms.error_nodes));
                }
            };
        while let Some(work) = self.feed.claim() {
            match work {
                Work::Files(batch) => {
                    for (i, path, is_dep) in batch {
                        scan_file(&mut table, &mut infos, *i, path, *is_dep);
                    }
                }
                Work::Cached(job) => job.load(&mut table, &mut infos, &mut paths, &mut remap),
                Work::Project(job) => {
                    for (id, path) in job.files() {
                        let (fields, hit) = job.check(path);
                        checks.push((id, fields, hit.is_some()));
                        match hit {
                            Some(i) => job.load(
                                (i, id, path),
                                &mut table,
                                &mut infos,
                                &mut paths,
                                &mut project_remap,
                            ),
                            None => {
                                paths.push((id, path.clone(), false));
                                scan_file(&mut table, &mut infos, id, path, false);
                            }
                        }
                    }
                }
            }
        }
        (table, infos, paths, checks)
    }
}

/// Cold-indexes `root`: walks it, extracts every source file on a fixed pool of worker
/// threads (each with its own extractor, read buffer and shard table, the calling thread
/// included), then merges the shards in parallel.
///
/// With the scanner, extraction starts while the walk is still running: the calling thread
/// walks and publishes batches of files to workers it starts as work appears (at most one
/// per [`FILES_PER_WORKER`] files found), then joins them. tree-sitter is slow enough that
/// a largest-first order matters more than the overlap, so it walks first.
pub fn index_workspace(root: &Path, opts: &IndexOptions) -> io::Result<WorkspaceIndex> {
    index_impl(root, opts, None, None)
}

/// Feeds the scanner-engine walk to the pool: file batches, and (with a dependency cache)
/// cached dependencies in their walk position.
struct ColdSink<'a, P, B> {
    pending: &'a mut Batch,
    nfiles: &'a mut usize,
    chunk: usize,
    /// Publishes `pending` and lets the pool grow.
    flush: P,
    /// Publishes other work and lets the pool grow.
    publish: B,
    deps: Option<&'a mut DepWalk>,
    project: Option<&'a mut ProjectWalk>,
}

impl<P: FnMut(&mut Batch, usize), B: FnMut(Work, usize)> ColdSink<'_, P, B> {
    /// Publishes the run of cached project files in progress, if any.
    fn end_run(&mut self) {
        if let Some(job) = self.project.as_deref_mut().and_then(ProjectWalk::flush) {
            (self.publish)(Work::Project(job), *self.nfiles);
        }
    }
}

impl<P: FnMut(&mut Batch, usize), B: FnMut(Work, usize)> Sink for ColdSink<'_, P, B> {
    fn file(&mut self, path: PathBuf, is_dep: bool) {
        match self.project.as_deref_mut() {
            Some(p) if !is_dep => {
                let id = *self.nfiles as u32;
                if let Some(job) = p.push(path, id) {
                    (self.publish)(Work::Project(job), *self.nfiles);
                }
                *self.nfiles += 1;
                return;
            }
            Some(_) => self.end_run(),
            None => {}
        }
        self.pending.push((*self.nfiles as u32, path, is_dep));
        *self.nfiles += 1;
        if self.pending.len() == self.chunk {
            (self.flush)(self.pending, *self.nfiles);
        }
    }

    fn dep_dir(&mut self, dir: &Path) -> bool {
        self.end_run();
        let Some(deps) = self.deps.as_deref_mut() else {
            return false;
        };
        match deps.enter(dir, *self.nfiles as u32) {
            DepDecision::Walk => false,
            DepDecision::Cached(job) => {
                *self.nfiles += job.files();
                (self.publish)(Work::Cached(job), *self.nfiles);
                true
            }
            DepDecision::Files(files) => {
                for p in files {
                    self.file(p, true);
                }
                true
            }
        }
    }

    fn dep_left(&mut self) {
        if let Some(deps) = self.deps.as_deref_mut() {
            deps.leave(*self.nfiles as u32);
        }
    }
}

/// [`index_workspace`], optionally taking dependencies from (and recording them for) the
/// dependency cache. `deps` applies to the scanner engine only.
pub(crate) fn index_impl(
    root: &Path,
    opts: &IndexOptions,
    deps: Option<&mut DepWalk>,
    mut project: Option<&mut ProjectWalk>,
) -> io::Result<WorkspaceIndex> {
    let t0 = Instant::now();
    let max_threads = if opts.threads == 0 {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    } else {
        opts.threads
    }
    .max(1);
    let chunk = match opts.engine {
        IndexEngine::TreeSitter => 4,
        IndexEngine::Scanner => 2,
    };

    let pool = Pool {
        engine: opts.engine,
        max_threads,
        feed: Feed::new(),
        merge: OnceLock::new(),
        found: AtomicUsize::new(0),
        spawned: AtomicUsize::new(0),
        results: (0..max_threads).map(|_| OnceLock::new()).collect(),
        checks: (0..max_threads).map(|_| OnceLock::new()).collect(),
    };

    let mut walk_time = Duration::ZERO;
    let mut t1 = t0;
    let mut nfiles = 0usize;
    let walked = std::thread::scope(|s| {
        let pool = &pool;
        let mut pending: Batch = Vec::with_capacity(chunk);
        let flush = |pending: &mut Batch, files: usize| {
            pool.feed.publish(Work::Files(std::mem::replace(
                pending,
                Vec::with_capacity(chunk),
            )));
            pool.found.store(files, Ordering::Relaxed);
            pool.grow(s, 1);
        };
        let publish = |work: Work, files: usize| {
            pool.feed.publish(work);
            pool.found.store(files, Ordering::Relaxed);
            pool.grow(s, 1);
        };
        let walked = match opts.engine {
            IndexEngine::Scanner => {
                let mut sink = ColdSink {
                    pending: &mut pending,
                    nfiles: &mut nfiles,
                    chunk,
                    flush,
                    publish,
                    deps,
                    project: project.as_deref_mut(),
                };
                let r = walk(root, opts.include_deps, &mut sink);
                sink.end_run();
                if !pending.is_empty() {
                    flush(&mut pending, nfiles);
                }
                walk_time = t0.elapsed();
                r
            }
            IndexEngine::TreeSitter => {
                // Largest files first, so no worker is left parsing one big file at the
                // end (a stat per file is noise next to ~8 MB/s parsing).
                let r = list_sources(root, opts.include_deps);
                walk_time = t0.elapsed();
                t1 = Instant::now();
                if let Ok(files) = &r {
                    let mut by_size: Vec<(u64, u32)> = files
                        .iter()
                        .enumerate()
                        .map(|(i, (p, _))| (fs::metadata(p).map_or(0, |m| m.len()), i as u32))
                        .collect();
                    by_size.sort_unstable_by(|a, b| b.cmp(a));
                    nfiles = files.len();
                    for (k, &(_, i)) in by_size.iter().enumerate() {
                        let (p, d) = &files[i as usize];
                        pending.push((i, p.clone(), *d));
                        if pending.len() == chunk || k + 1 == by_size.len() {
                            flush(&mut pending, k + 1);
                        }
                    }
                }
                r.map(drop)
            }
        };
        // No worker starts after this: the merge knows how many will arrive.
        let workers = pool.spawned.fetch_or(CLOSED, Ordering::AcqRel) + 1;
        let _ = pool.merge.set(ColdMerge::new(workers));
        pool.feed.close();
        pool.work(0);
        walked
    });
    walked?;
    let Pool {
        feed,
        merge,
        results,
        checks,
        ..
    } = pool;
    if let Some(p) = project {
        p.absorb(checks.into_iter().filter_map(OnceLock::into_inner));
    }
    let mut results: Vec<_> = results
        .into_iter()
        .filter_map(OnceLock::into_inner)
        .collect();
    let threads = results.len();
    let scanned_at = results.iter().map(|r| r.2).max().unwrap_or(t1);
    let parse = scanned_at.saturating_duration_since(t1);

    let mut stats = IndexStats {
        threads,
        walk: walk_time,
        parse,
        ..IndexStats::default()
    };
    let mut slots: Vec<Option<FileInfo>> = (0..nfiles).map(|_| None).collect();
    for work in feed.into_batches() {
        let Work::Files(batch) = work else { continue };
        for (i, path, is_dependency) in batch {
            slots[i as usize] = Some(FileInfo {
                path,
                is_dependency,
                bytes: 0,
                error_nodes: 0,
                live: false,
            });
        }
    }
    for (_, paths, _) in &mut results {
        for (i, path, is_dependency) in paths.drain(..) {
            slots[i as usize] = Some(FileInfo {
                path,
                is_dependency,
                bytes: 0,
                error_nodes: 0,
                live: false,
            });
        }
    }
    let mut infos: Vec<FileInfo> = slots
        .into_iter()
        .map(|f| f.expect("every walked file was published"))
        .collect();
    let merge = merge.into_inner().expect("set before the workers ran");
    for (infos_w, _, _) in results {
        for &(i, bytes, errs) in &infos_w {
            let fi = &mut infos[i as usize];
            fi.bytes = bytes;
            fi.error_nodes = errs;
            fi.live = true;
            stats.files += 1;
            stats.bytes += bytes;
            if fi.is_dependency {
                stats.dep_files += 1;
                stats.dep_bytes += bytes;
            }
            if errs > 0 {
                stats.files_with_errors += 1;
                stats.error_nodes += errs as u64;
            }
        }
    }
    let table = merge.finish(infos);
    stats.rows = table.len();
    stats.merge = scanned_at.elapsed();
    stats.total = t0.elapsed();
    Ok(WorkspaceIndex { table, stats })
}
