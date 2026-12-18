//! Cold workspace index: walk a project, parse every `.ex`/`.exs` file, build a
//! [`SymbolTable`]. Parallel across a fixed set of worker threads (ADR 0010): tree-sitter
//! parsing is CPU-bound (~10–30 MB/s per core) while warm-cache reads run at GB/s.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tree_sitter::Parser;

use crate::extract::{Extractor, FileSymbols};
use crate::grammar::Grammar;
use crate::table::{FileId, FileInfo, SymbolTable};

/// Directories never descended into.
pub const SKIP_DIRS: &[&str] = &[
    "_build",
    ".git",
    "node_modules",
    ".elixir_ls",
    ".expert",
    ".lexical",
];

/// Options for [`index_workspace`].
#[derive(Clone, Debug)]
pub struct IndexOptions {
    /// Index `deps/` (dependency source, flagged [`FileInfo::is_dependency`]).
    pub include_deps: bool,
    /// Worker threads; 0 = available parallelism.
    pub threads: usize,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            include_deps: true,
            threads: 0,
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
    /// Read + parse + extract (wall clock, all workers).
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
pub fn list_sources(root: &Path, include_deps: bool) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, bool)> = vec![(root.to_path_buf(), false)];
    while let Some((dir, is_dep)) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if dir == root => return Err(e),
            Err(_) => continue,
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if ft.is_dir() {
                if SKIP_DIRS.contains(&name_s.as_ref()) {
                    continue;
                }
                let child_dep = is_dep || (dir == root && name_s == "deps");
                if child_dep && !include_deps {
                    continue;
                }
                stack.push((entry.path(), child_dep));
            } else if ft.is_file() && (name_s.ends_with(".ex") || name_s.ends_with(".exs")) {
                out.push((entry.path(), is_dep));
            }
        }
    }
    out.sort_unstable();
    Ok(out)
}

struct Shard {
    table: SymbolTable,
    infos: Vec<(u32, u64, u32)>,
}

/// Cold-indexes `root`: walks it, parses every source file on a fixed pool of worker
/// threads (each with its own parser, read buffer and shard table), then merges the shards.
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
    // Largest files first, so no worker is left parsing one big file at the end.
    let mut order: Vec<(u64, u32)> = files
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (fs::metadata(p).map_or(0, |m| m.len()), i as u32))
        .collect();
    order.sort_unstable_by(|a, b| b.cmp(a));
    let next = AtomicUsize::new(0);
    const CHUNK: usize = 4;
    let shards: Vec<Shard> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut ix = FileIndexer::new();
                    let mut buf = Vec::with_capacity(256 * 1024);
                    let mut shard = Shard {
                        table: SymbolTable::new(),
                        infos: Vec::new(),
                    };
                    loop {
                        let start = next.fetch_add(CHUNK, Ordering::Relaxed);
                        if start >= order.len() {
                            break;
                        }
                        for &(_, i) in &order[start..(start + CHUNK).min(order.len())] {
                            let i = i as usize;
                            let (path, is_dep) = &files[i];
                            buf.clear();
                            let ok = fs::File::open(path)
                                .and_then(|mut f| f.read_to_end(&mut buf))
                                .is_ok();
                            if !ok {
                                continue;
                            }
                            let syms = ix.index(&buf);
                            shard.table.add_rows(FileId(i as u32), *is_dep, &buf, syms);
                            shard
                                .infos
                                .push((i as u32, buf.len() as u64, syms.error_nodes));
                        }
                    }
                    shard
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("index worker panicked"))
            .collect()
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
    let mut table = SymbolTable::new();
    for shard in shards {
        for &(i, bytes, errs) in &shard.infos {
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
        table.merge_rows(shard.table);
    }
    table.set_files(infos);
    table.finish();
    stats.rows = table.len();
    stats.merge = t2.elapsed();
    stats.total = t0.elapsed();
    Ok(WorkspaceIndex { table, stats })
}
