//! Cold workspace index: walk a project, extract every `.ex`/`.exs` file, build a
//! [`SymbolTable`]. Parallel across a fixed set of worker threads (ADR 0010, 0072): both
//! extractors are CPU-bound (the scanner ~350 MB/s per core, tree-sitter ~8 MB/s) while
//! warm-cache reads run at GB/s.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tree_sitter::Parser;

use crate::extract::{Extractor, FileSymbols};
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
    /// Worker threads used.
    pub threads: usize,
    /// Directory walk.
    pub walk: Duration,
    /// Read + extract + per-worker sort (wall clock, all workers).
    pub parse: Duration,
    /// Merging shards and sorting the table.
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
    let mut dir = root.to_path_buf();
    let mut scratch = Vec::new();
    walk_dir(&mut dir, true, false, include_deps, &mut scratch, &mut out)?;
    Ok(out)
}

fn walk_dir(
    dir: &mut PathBuf,
    at_root: bool,
    is_dep: bool,
    include_deps: bool,
    scratch: &mut Vec<(std::ffi::OsString, bool)>,
    out: &mut Vec<(PathBuf, bool)>,
) -> io::Result<()> {
    let rd = match fs::read_dir(&*dir) {
        Ok(rd) => rd,
        Err(e) if at_root => return Err(e),
        Err(_) => return Ok(()),
    };
    let base = scratch.len();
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
            scratch.push((name, true));
        } else if ft.is_file() && (b.ends_with(b".ex") || b.ends_with(b".exs")) {
            scratch.push((name, false));
        }
    }
    scratch[base..].sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut i = base;
    while i < scratch.len() {
        let (name, is_dir) = std::mem::take(&mut scratch[i]);
        i += 1;
        if is_dir {
            let child_dep = is_dep || (at_root && name.as_encoded_bytes() == b"deps");
            dir.push(&name);
            walk_dir(dir, false, child_dep, include_deps, scratch, out)?;
            dir.pop();
        } else {
            out.push((dir.join(&name), is_dep));
        }
    }
    scratch.truncate(base);
    Ok(())
}

/// A worker's extractor: one per thread, buffers reused across files.
enum Engine {
    Scanner(Box<Scanner>),
    TreeSitter(Box<FileIndexer>),
}

impl Engine {
    fn new(kind: IndexEngine) -> Self {
        match kind {
            IndexEngine::Scanner => Engine::Scanner(Box::new(Scanner::new())),
            IndexEngine::TreeSitter => Engine::TreeSitter(Box::new(FileIndexer::new())),
        }
    }

    fn index(&mut self, src: &[u8]) -> &FileSymbols {
        match self {
            Engine::Scanner(s) => s.scan(src),
            Engine::TreeSitter(t) => t.index(src),
        }
    }
}

struct Shard {
    table: SymbolTable,
    infos: Vec<(u32, u64, u32)>,
}

/// Cold-indexes `root`: walks it, extracts every source file on a fixed pool of worker
/// threads (each with its own extractor, read buffer and shard table, the calling thread
/// included), then merges the shards.
pub fn index_workspace(root: &Path, opts: &IndexOptions) -> io::Result<WorkspaceIndex> {
    let t0 = Instant::now();
    let files = list_sources(root, opts.include_deps)?;
    let walk = t0.elapsed();

    let threads = if opts.threads == 0 {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    } else {
        opts.threads
    }
    .clamp(1, files.len().div_ceil(8).max(1));

    let t1 = Instant::now();
    // tree-sitter: largest files first, so no worker is left parsing one big file at the
    // end (a stat per file is noise next to ~8 MB/s parsing). The scanner is fast enough
    // that the stats would cost more than the tail they avoid: walk order, small chunks.
    let (order, chunk): (Vec<u32>, usize) = match opts.engine {
        IndexEngine::TreeSitter => {
            let mut by_size: Vec<(u64, u32)> = files
                .iter()
                .enumerate()
                .map(|(i, (p, _))| (fs::metadata(p).map_or(0, |m| m.len()), i as u32))
                .collect();
            by_size.sort_unstable_by(|a, b| b.cmp(a));
            (by_size.into_iter().map(|(_, i)| i).collect(), 4)
        }
        IndexEngine::Scanner => ((0..files.len() as u32).collect(), 2),
    };
    let next = AtomicUsize::new(0);
    let merge = ColdMerge::new(threads);
    let scan = || {
        let mut engine = Engine::new(opts.engine);
        let mut buf = Vec::with_capacity(256 * 1024);
        let mut shard = Shard {
            table: SymbolTable::new(),
            infos: Vec::new(),
        };
        loop {
            let start = next.fetch_add(chunk, Ordering::Relaxed);
            if start >= order.len() {
                break;
            }
            for &i in &order[start..(start + chunk).min(order.len())] {
                let i = i as usize;
                let (path, is_dep) = &files[i];
                buf.clear();
                let ok = fs::File::open(path)
                    .and_then(|mut f| f.read_to_end(&mut buf))
                    .is_ok();
                if !ok {
                    continue;
                }
                let syms = engine.index(&buf);
                shard.table.add_rows(FileId(i as u32), *is_dep, &buf, syms);
                shard
                    .infos
                    .push((i as u32, buf.len() as u64, syms.error_nodes));
            }
        }
        shard
    };
    // Every worker must reach the merge barriers, so a panic while scanning is caught,
    // the worker contributes an empty shard, and the panic is re-raised after the merge.
    let work = |w: usize| {
        let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(scan));
        let (table, infos, panic) = match scanned {
            Ok(sh) => (sh.table, sh.infos, None),
            Err(p) => (SymbolTable::new(), Vec::new(), Some(p)),
        };
        merge.run(w, table);
        (infos, panic)
    };
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (1..threads).map(|w| s.spawn(move || work(w))).collect();
        let mut results = Vec::with_capacity(threads);
        results.push(work(0));
        results.extend(
            handles
                .into_iter()
                .map(|h| h.join().expect("index merge panicked")),
        );
        results
    });
    let parse = t1.elapsed();

    let t2 = Instant::now();
    let mut stats = IndexStats {
        threads,
        walk,
        parse,
        ..IndexStats::default()
    };
    let mut infos: Vec<FileInfo> = files
        .into_iter()
        .map(|(path, is_dependency)| FileInfo {
            path,
            is_dependency,
            bytes: 0,
            error_nodes: 0,
            live: false,
        })
        .collect();
    for (infos_w, panic) in results {
        if let Some(p) = panic {
            std::panic::resume_unwind(p);
        }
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
    stats.merge = t2.elapsed();
    stats.total = t0.elapsed();
    Ok(WorkspaceIndex { table, stats })
}
