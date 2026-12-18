//! Dependency index cache (ticket P-01, ADRs 0260–0262).
//!
//! A dependency's source does not change while its `mix.lock` entry (package, version,
//! checksum) stays the same, so its symbol rows are stored once, in the user cache
//! directory, and reused across opens and projects instead of scanning `deps/` again.
//!
//! - **Hex dependencies** with a lock entry whose checksum the installed marker
//!   (`deps/<app>/.hex`, written by Hex on fetch) also holds are *locked* entries, keyed by
//!   repository, package, version and checksum. They are not walked or read on a hit.
//! - **Everything else under `deps/`** (git deps, deps with no lock entry, a marker that
//!   does not match the lock) is a *stat-validated* entry keyed by its directory: the
//!   dependency is walked and every file `lstat`ed, and the entry is used only if the
//!   fingerprint of (path, size, mtime, ctime, inode) equals the stored one.
//!
//! Every key also holds the index facts version ([`FACTS_REVISION`], the crate version,
//! the grammar version and whether its reserved-`end` patch applied), so a scanner change
//! invalidates every entry. A file that fails any check is deleted and the dependency is
//! scanned (never trusted). Writes are atomic (temporary file, then rename); the
//! directory is kept under [`DepCache::max_bytes`] by removing the least recently used
//! entries.
//!
//! With a warm cache the result is identical to [`crate::index_workspace`] (same file IDs,
//! names and rows; `tests/depcache.rs`).

mod format;
mod project;

pub(crate) use self::project::{FileCheck, ProjectJob, ProjectWalk};

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ide_mixlock::{MixLock, Source};
use xxhash_rust::xxh3::Xxh3;

use self::format::{Kind, Row};
use crate::intern::NameId;
use crate::table::{Candidate, FileId, SymbolTable};
use crate::workspace::{
    CachedPaths, IndexEngine, IndexOptions, Infos, Sink, WorkspaceIndex, index_impl, walk_dep,
};

/// Revision of the facts the cold index produces (scanner, extractor, row building).
/// Bump it with any change to `src/scan/`, `src/extract.rs`, `src/span.rs` or
/// `SymbolTable::add_rows`; `tests/depcache.rs::facts_revision_guard` fails until then.
pub const FACTS_REVISION: u32 = 2;

/// Version of the bundled tree-sitter-elixir (pinned exactly in Cargo.toml, ADR 0200).
const GRAMMAR_VERSION: &str = "tree-sitter-elixir 0.3.5";

/// A file modified this recently is "racy": its stat data may not change on a further
/// write within the file system's timestamp granularity (up to 2 s on FAT), so a
/// stat-validated entry is not written for its dependency.
const RACY: Duration = Duration::from_secs(2);

/// Hits on an entry older than this refresh its mtime (least-recently-used eviction).
const TOUCH_AFTER: Duration = Duration::from_secs(24 * 3600);

/// Temporary files older than this are removed when pruning (left by a crash).
const STALE_TMP: Duration = Duration::from_secs(3600);

/// The on-disk dependency index cache. Cheap to create; `Send + Sync`.
///
/// Invariant: every file in [`DepCache::dir`] named `*.idx` is either a complete entry
/// (format.rs) or is rejected and deleted on first use.
#[derive(Clone, Debug)]
pub struct DepCache {
    dir: Option<PathBuf>,
    max_bytes: u64,
    salt: u64,
    project: bool,
}

impl Default for DepCache {
    fn default() -> Self {
        Self::new(Self::default_dir())
    }
}

/// What the dependency cache did during one [`index_workspace_cached`] call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DepCacheStats {
    /// Dependency directories under `deps/` seen.
    pub deps: usize,
    /// Of which taken from locked entries (not walked).
    pub locked_hits: usize,
    /// Of which taken from stat-validated entries (walked and `lstat`ed, not read).
    pub stat_hits: usize,
    /// Of which scanned (no entry, or a stale one).
    pub misses: usize,
    /// Entries rejected (corrupt, truncated, wrong key) and deleted.
    pub discarded: usize,
    /// Entries encoded for writing (scanned dependencies). They are written on a
    /// background thread; see [`CachedIndex::wait_for_writes`].
    pub pending_writes: usize,
    /// Entries written (set by [`CachedIndex::wait_for_writes`]).
    pub written: usize,
    /// Scanned dependencies not written: racy mtimes, unreadable or non-UTF-8 paths.
    pub not_cacheable: usize,
    /// Files whose rows came from the cache.
    pub cached_files: usize,
    /// Files read and scanned.
    pub scanned_files: usize,
    /// Time on the walking thread spent classifying dependencies and reading entries.
    pub lookup: Duration,
    /// Time on the calling thread spent encoding entries after the index was built (the
    /// writes and pruning run on a background thread).
    pub write: Duration,
    /// With [`DepCache::with_project_cache`]: project files whose rows came from the
    /// project entry (also counted in `cached_files`).
    pub project_hits: usize,
    /// Project files scanned (new, changed, racy, or no entry).
    pub project_misses: usize,
}

/// Result of [`index_workspace_cached`].
#[derive(Debug)]
pub struct CachedIndex {
    /// The index, identical to [`crate::index_workspace`]'s. Its [`crate::IndexStats`]
    /// counts cached files as indexed (files, bytes, rows); [`DepCacheStats`] says which
    /// were scanned.
    pub index: WorkspaceIndex,
    /// What the cache did.
    pub cache: DepCacheStats,
    /// The background thread writing the scanned dependencies' entries.
    writes: Option<std::thread::JoinHandle<usize>>,
}

impl CachedIndex {
    /// Waits until the scanned dependencies' entries are on disk (or failed to be
    /// written), and returns how many were written ([`DepCacheStats::written`]).
    /// Dropping the `CachedIndex` instead lets the writes finish in the background; a
    /// process that exits first leaves at most temporary files, which pruning removes.
    pub fn wait_for_writes(&mut self) -> usize {
        if let Some(h) = self.writes.take() {
            self.cache.written = h.join().unwrap_or(0);
        }
        self.cache.written
    }
}

impl DepCache {
    /// A cache in `dir` (`None`: disabled, every call scans).
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            max_bytes: 256 << 20,
            salt: 0,
            project: false,
        }
    }

    /// `$XDG_CACHE_HOME/iridis/index` or `~/.cache/iridis/index` (Linux),
    /// `~/Library/Caches/Iridis/index` (macOS), `%LOCALAPPDATA%\Iridis\cache\index`
    /// (Windows): the same base as the Hex cache (ADR 0231). `None` without a home
    /// directory.
    pub fn default_dir() -> Option<PathBuf> {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let base = if cfg!(windows) {
            var("LOCALAPPDATA").map(|p| p.join("Iridis").join("cache"))
        } else if cfg!(target_os = "macos") {
            var("HOME").map(|h| h.join("Library/Caches/Iridis"))
        } else {
            var("XDG_CACHE_HOME")
                .map(|p| p.join("iridis"))
                .or_else(|| var("HOME").map(|h| h.join(".cache/iridis")))
        };
        base.map(|b| b.join("index"))
    }

    /// Also cache the project's own files, each validated by its `lstat` fields
    /// (P-03, ADR 0303): a warm open reads only files changed since the last one.
    pub fn with_project_cache(mut self, on: bool) -> Self {
        self.project = on;
        self
    }

    /// The directory, if enabled.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Size cap for the directory (default 256 MiB); pruning keeps it under this.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Sets the size cap.
    pub fn with_max_bytes(mut self, bytes: u64) -> Self {
        self.max_bytes = bytes;
        self
    }

    /// Test hook: mixes `salt` into every key, as a [`FACTS_REVISION`] bump would.
    #[doc(hidden)]
    pub fn with_salt(mut self, salt: u64) -> Self {
        self.salt = salt;
        self
    }

    /// The facts version mixed into every key.
    fn version(&self, engine: IndexEngine) -> Xxh3 {
        let mut h = Xxh3::new();
        h.update(&format::FORMAT.to_le_bytes());
        h.update(&FACTS_REVISION.to_le_bytes());
        h.update(env!("CARGO_PKG_VERSION").as_bytes());
        h.update(GRAMMAR_VERSION.as_bytes());
        h.update(&[
            u8::from(crate::grammar::Grammar::get().patched),
            engine as u8,
        ]);
        h.update(&self.salt.to_le_bytes());
        h
    }
}

/// [`crate::index_workspace`] with dependencies taken from, and recorded in, `cache`.
///
/// Reads `root/mix.lock` (text only; nothing runs, so this is safe in untrusted projects).
/// Applies to the scanner engine with `include_deps`; otherwise, or with a disabled cache,
/// it is [`crate::index_workspace`]. Cache I/O errors never fail the call: the dependency
/// is scanned instead.
pub fn index_workspace_cached(
    root: &Path,
    opts: &IndexOptions,
    cache: &DepCache,
) -> io::Result<CachedIndex> {
    let Some(dir) = cache
        .dir
        .as_deref()
        .filter(|_| opts.include_deps && opts.engine == IndexEngine::Scanner)
    else {
        let index = index_impl(root, opts, None, None)?;
        let scanned_files = index.stats.files;
        return Ok(CachedIndex {
            index,
            cache: DepCacheStats {
                scanned_files,
                ..DepCacheStats::default()
            },
            writes: None,
        });
    };
    let t = Instant::now();
    let threads = if opts.threads == 0 {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    } else {
        opts.threads
    };
    let version = cache.version(opts.engine);
    let mut walk = DepWalk::new(root, dir, &version, threads);
    let mut project = cache.project.then(|| {
        let mut h = version.clone();
        h.update(b"project");
        h.update(root.as_os_str().as_encoded_bytes());
        ProjectWalk::new(root, dir, h.digest128(), walk.started)
    });
    walk.stats.lookup = t.elapsed();
    let index = index_impl(root, opts, Some(&mut walk), project.as_mut())?;
    let t = Instant::now();
    let mut encoded = walk.finish(&index.table);
    if let Some(p) = &project {
        walk.stats.project_hits = p.hits;
        walk.stats.project_misses = p.misses;
        walk.stats.cached_files += p.hits;
        walk.stats.discarded += usize::from(p.discarded);
        encoded.extend(p.finish(&index.table));
    }
    walk.stats.write = t.elapsed();
    walk.stats.pending_writes = encoded.len();
    walk.stats.scanned_files = index.stats.files - walk.stats.cached_files;
    let writes = if encoded.is_empty() {
        None
    } else {
        let (dir, max, started) = (walk.dir.clone(), cache.max_bytes, walk.started);
        // A thread that cannot start only means the entries are not written this time.
        std::thread::Builder::new()
            .name("iridis-depcache-write".into())
            .spawn(move || write_all(&dir, &encoded, max, started, threads))
            .ok()
    };
    Ok(CachedIndex {
        index,
        cache: walk.stats,
        writes,
    })
}

/// A dependency whose rows come from the cache: the checked entry bytes and where its
/// files go.
#[derive(Debug)]
pub(crate) struct CachedJob {
    /// File ID of its first file.
    base: u32,
    files: usize,
    /// The dependency directory.
    dir: PathBuf,
    bytes: Vec<u8>,
}

impl CachedJob {
    /// Files it holds.
    pub(crate) fn files(&self) -> usize {
        self.files
    }

    /// Adds its rows to a worker's shard and records its files.
    pub(crate) fn load(
        &self,
        table: &mut SymbolTable,
        infos: &mut Infos,
        paths: &mut CachedPaths,
        remap: &mut Vec<NameId>,
    ) {
        let Some(e) = format::view(&self.bytes) else {
            return;
        };
        remap.clear();
        for i in 0..e.names() {
            remap.push(table.intern_name(e.name(i)));
        }
        for i in 0..e.files() {
            let (rel, bytes, errs) = e.file(i);
            let id = self.base + i as u32;
            infos.push((id, bytes, errs));
            let mut p = self.dir.clone();
            for seg in rel.split('/') {
                p.push(seg);
            }
            paths.push((id, p, true));
        }
        let map = |id: u32| {
            if id == NameId::NONE.0 {
                NameId::NONE
            } else {
                remap.get(id as usize).copied().unwrap_or(NameId::NONE)
            }
        };
        for i in 0..e.rows() {
            let r = e.row(i);
            table.push_row(Candidate {
                module: map(r.module),
                name: map(r.name),
                file: FileId(self.base + r.file),
                line: r.line,
                col: r.col,
                kind: r.kind,
                arity_min: r.arity_min,
                arity_max: r.arity_max,
                is_dependency: true,
            });
        }
    }
}

/// What the walk does with one dependency directory.
pub(crate) enum DepDecision {
    /// Walk and scan it as usual.
    Walk,
    /// Take it from the cache.
    Cached(Box<CachedJob>),
    /// Scan these files (already listed for the stat fingerprint), in this order.
    Files(Vec<PathBuf>),
}

/// One dependency seen by the walk.
struct Record {
    dir: PathBuf,
    kind: Kind,
    key: u128,
    stat: u128,
    /// File IDs `base..end`.
    base: u32,
    end: u32,
    /// Scanned and worth writing.
    write: bool,
}

/// The dependency cache's side of one cold index: classifies every `deps/<app>` directory
/// before the walk (in parallel), hands the walk each decision as it reaches the
/// directory, and writes the scanned ones afterwards.
pub(crate) struct DepWalk {
    dir: PathBuf,
    records: Vec<Record>,
    /// Index into `records` of the dependency being walked.
    open: Option<usize>,
    stats: DepCacheStats,
    started: SystemTime,
    /// Classified dependencies by directory name (sorted).
    pre: Vec<(std::ffi::OsString, Pre)>,
}

/// A dependency classified before the walk.
enum Pre {
    /// Entry present and valid.
    Hit {
        kind: Kind,
        files: usize,
        bytes: Vec<u8>,
    },
    /// Locked key, no valid entry: walk, scan, write.
    LockedMiss { key: u128 },
    /// Stat-validated, no matching entry: scan these files, write if `cacheable`.
    StatMiss {
        key: u128,
        stat: u128,
        files: Vec<PathBuf>,
        cacheable: bool,
    },
    /// Not cacheable at all (a non-UTF-8 name).
    Skip,
}

/// What classification needs, shared by the prefetch threads.
struct Classifier<'a> {
    dir: &'a Path,
    version: &'a Xxh3,
    lock: &'a MixLock,
    started: SystemTime,
}

/// Per-thread counters and buffer of the prefetch.
#[derive(Default)]
struct Local {
    discarded: usize,
    marker: Vec<u8>,
}

/// Collects a dependency's files.
struct Collect(Vec<PathBuf>);

impl Sink for Collect {
    fn file(&mut self, path: PathBuf, _is_dep: bool) {
        self.0.push(path);
    }
}

fn hex32(key: u128, prefix: u8) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(38);
    s.push(prefix as char);
    s.push('-');
    for i in (0..32).rev() {
        s.push(DIGITS[((key >> (i * 4)) & 0xf) as usize] as char);
    }
    s.push_str(".idx");
    s
}

fn entry_path(dir: &Path, kind: Kind, key: u128) -> PathBuf {
    dir.join(hex32(
        key,
        match kind {
            Kind::Locked => b'h',
            Kind::Stat => b's',
            Kind::Project => b'p',
        },
    ))
}

/// Reads an entry with one `read`; refreshes its mtime if it is old (LRU).
fn read_entry(path: &Path, started: SystemTime) -> Option<Vec<u8>> {
    let mut f = fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.read_to_end(&mut bytes).ok()?;
    if meta
        .modified()
        .ok()
        .and_then(|m| started.duration_since(m).ok())
        .is_some_and(|age| age > TOUCH_AFTER)
    {
        // A failure only makes the entry look older to the pruner.
        let _ = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(started));
    }
    Some(bytes)
}

#[cfg(unix)]
fn stat_fields(m: &fs::Metadata) -> [u64; 6] {
    use std::os::unix::fs::MetadataExt;
    [
        m.len(),
        m.mtime() as u64,
        m.mtime_nsec() as u64,
        m.ctime() as u64,
        m.ctime_nsec() as u64,
        m.ino(),
    ]
}

#[cfg(not(unix))]
fn stat_fields(m: &fs::Metadata) -> [u64; 6] {
    let ns = |t: io::Result<SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64)
    };
    [m.len(), ns(m.modified()), ns(m.created()), 0, 0, 0]
}

impl Classifier<'_> {
    fn key(&self, kind: Kind, parts: &[&[u8]]) -> u128 {
        let mut h = self.version.clone();
        h.update(&[kind as u8]);
        for p in parts {
            h.update(&(p.len() as u64).to_le_bytes());
            h.update(p);
        }
        h.digest128()
    }

    /// Reads and checks the entry `(kind, key)`; a present but invalid one is deleted.
    fn lookup(
        &self,
        local: &mut Local,
        kind: Kind,
        key: u128,
        stat: Option<u128>,
    ) -> Option<(Vec<u8>, usize)> {
        let path = entry_path(self.dir, kind, key);
        let bytes = read_entry(&path, self.started)?;
        let Some(e) = format::decode(&bytes, kind, key) else {
            local.discarded += 1;
            let _ = fs::remove_file(&path);
            return None;
        };
        if stat.is_some_and(|s| s != e.stat) {
            return None;
        }
        let files = e.files();
        Some((bytes, files))
    }

    /// The locked key of `app`, if its lock entry is Hex and the installed marker agrees.
    fn locked_key(&self, local: &mut Local, dir: &Path, app: &str) -> Option<u128> {
        let entry = self.lock.get(app)?;
        let Source::Hex {
            package,
            version,
            repo,
            inner_checksum,
            outer_checksum,
        } = &entry.source
        else {
            return None;
        };
        let sum = outer_checksum.as_deref().or(inner_checksum.as_deref())?;
        if sum.len() < 32 {
            return None;
        }
        local.marker.clear();
        fs::File::open(dir.join(".hex"))
            .and_then(|mut f| f.read_to_end(&mut local.marker))
            .ok()?;
        memchr::memmem::find(&local.marker, sum.as_bytes())?;
        Some(self.key(
            Kind::Locked,
            &[
                repo.as_bytes(),
                package.as_bytes(),
                version.as_bytes(),
                sum.as_bytes(),
            ],
        ))
    }

    fn classify(&self, local: &mut Local, dir: &Path) -> Pre {
        let Some(app) = dir.file_name().and_then(|n| n.to_str()) else {
            return Pre::Skip;
        };
        if let Some(key) = self.locked_key(local, dir, app) {
            return match self.lookup(local, Kind::Locked, key, None) {
                Some((bytes, files)) => Pre::Hit {
                    kind: Kind::Locked,
                    files,
                    bytes,
                },
                None => Pre::LockedMiss { key },
            };
        }

        // Stat-validated: list and lstat every file, in walk order.
        let mut files = Collect(Vec::new());
        walk_dep(dir, &mut files);
        let files = files.0;
        let mut h = Xxh3::new();
        let mut cacheable = true;
        for p in &files {
            let rel = p.strip_prefix(dir).ok().and_then(Path::to_str);
            match (rel, fs::symlink_metadata(p)) {
                (Some(rel), Ok(m)) => {
                    h.update(&(rel.len() as u64).to_le_bytes());
                    h.update(rel.as_bytes());
                    for v in stat_fields(&m) {
                        h.update(&v.to_le_bytes());
                    }
                    let racy = m.modified().ok().is_none_or(|mt| mt + RACY > self.started);
                    cacheable &= !racy;
                }
                _ => cacheable = false,
            }
        }
        // 0 marks "no fingerprint" in locked entries; keep the two apart.
        let stat = h.digest128() | 1;
        let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        let key = self.key(Kind::Stat, &[abs.as_os_str().as_encoded_bytes()]);
        match self.lookup(local, Kind::Stat, key, Some(stat)) {
            Some((bytes, n)) if n == files.len() => Pre::Hit {
                kind: Kind::Stat,
                files: n,
                bytes,
            },
            _ => Pre::StatMiss {
                key,
                stat,
                files,
                cacheable,
            },
        }
    }
}

/// Dependencies per prefetch thread (each costs two small reads, or a walk).
const DEPS_PER_THREAD: usize = 4;

impl DepWalk {
    /// Classifies every directory under `root/deps` (in parallel for many).
    fn new(root: &Path, dir: &Path, version: &Xxh3, threads: usize) -> Self {
        let started = SystemTime::now();
        let lock = MixLock::read(&root.join("mix.lock")).unwrap_or_default();
        let deps = root.join("deps");
        let mut names: Vec<std::ffi::OsString> = fs::read_dir(&deps)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.file_name())
                    .collect()
            })
            .unwrap_or_default();
        names.sort_unstable();
        let c = Classifier {
            dir,
            version,
            lock: &lock,
            started,
        };
        let n = names.len();
        let threads = n.div_ceil(DEPS_PER_THREAD).clamp(1, threads.max(1));
        let per = n.div_ceil(threads).max(1);
        let run = |chunk: &[std::ffi::OsString]| {
            let mut local = Local::default();
            let out: Vec<Pre> = chunk
                .iter()
                .map(|name| c.classify(&mut local, &deps.join(name)))
                .collect();
            (out, local.discarded)
        };
        let parts: Vec<(Vec<Pre>, usize)> = if threads == 1 {
            vec![run(&names)]
        } else {
            std::thread::scope(|s| {
                let hs: Vec<_> = names[per.min(n)..]
                    .chunks(per)
                    .map(|ch| s.spawn(move || run(ch)))
                    .collect();
                let mut parts = vec![run(&names[..per.min(n)])];
                for h in hs {
                    parts.push(h.join().unwrap_or_default());
                }
                parts
            })
        };
        let mut stats = DepCacheStats::default();
        let mut pre = Vec::with_capacity(n);
        let mut it = names.into_iter();
        for (out, discarded) in parts {
            stats.discarded += discarded;
            for p in out {
                if let Some(name) = it.next() {
                    pre.push((name, p));
                }
            }
        }
        Self {
            dir: dir.to_path_buf(),
            records: Vec::new(),
            open: None,
            stats,
            started,
            pre,
        }
    }

    /// The decision for the dependency at `dir`, whose first file gets ID `base`.
    pub(crate) fn enter(&mut self, dir: &Path, base: u32) -> DepDecision {
        let t = Instant::now();
        let d = self.decide(dir, base);
        self.stats.lookup += t.elapsed();
        d
    }

    fn decide(&mut self, dir: &Path, base: u32) -> DepDecision {
        self.stats.deps += 1;
        let found = dir.file_name().and_then(|name| {
            self.pre
                .binary_search_by(|(n, _)| n.as_os_str().cmp(name))
                .ok()
        });
        // Taken, so a second visit (impossible in one walk) would walk it.
        let pre = found.map_or(Pre::Skip, |i| {
            std::mem::replace(&mut self.pre[i].1, Pre::Skip)
        });
        let record = |kind, key, stat, end, write| Record {
            dir: dir.to_path_buf(),
            kind,
            key,
            stat,
            base,
            end,
            write,
        };
        match pre {
            Pre::Hit { kind, files, bytes } => {
                match kind {
                    Kind::Locked => self.stats.locked_hits += 1,
                    Kind::Stat | Kind::Project => self.stats.stat_hits += 1,
                }
                self.stats.cached_files += files;
                DepDecision::Cached(Box::new(CachedJob {
                    base,
                    files,
                    dir: dir.to_path_buf(),
                    bytes,
                }))
            }
            Pre::LockedMiss { key } => {
                self.stats.misses += 1;
                self.open = Some(self.records.len());
                self.records.push(record(Kind::Locked, key, 0, base, true));
                DepDecision::Walk
            }
            Pre::StatMiss {
                key,
                stat,
                files,
                cacheable,
            } => {
                self.stats.misses += 1;
                if !cacheable {
                    self.stats.not_cacheable += 1;
                }
                let end = base + files.len() as u32;
                self.records
                    .push(record(Kind::Stat, key, stat, end, cacheable));
                DepDecision::Files(files)
            }
            Pre::Skip => {
                self.stats.misses += 1;
                self.stats.not_cacheable += 1;
                DepDecision::Walk
            }
        }
    }

    /// The walk finished the dependency it last entered with [`DepDecision::Walk`].
    pub(crate) fn leave(&mut self, end: u32) {
        if let Some(i) = self.open.take() {
            self.records[i].end = end;
        }
    }

    /// Writes an entry for every scanned dependency, then prunes the directory.
    fn finish(&mut self, table: &SymbolTable) -> Vec<(PathBuf, Vec<u8>)> {
        if !self.records.iter().any(|r| r.write) {
            return Vec::new();
        }
        let files = table.files();
        // Which record owns each file.
        let mut owner = vec![u32::MAX; files.len()];
        for (ri, r) in self.records.iter_mut().enumerate() {
            if !r.write {
                continue;
            }
            for f in r.base..r.end {
                owner[f as usize] = ri as u32;
            }
        }
        let mut rows: Vec<Vec<u32>> = self.records.iter().map(|_| Vec::new()).collect();
        for (i, c) in table.candidates().iter().enumerate() {
            let o = owner[c.file.0 as usize];
            if o != u32::MAX {
                rows[o as usize].push(i as u32);
            }
        }
        // Name ID -> (record + 1, local ID), reused across records.
        let mut local = vec![(0u32, 0u32); table.names().len()];
        let mut encoded: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        for (ri, r) in self.records.iter().enumerate() {
            if !r.write {
                continue;
            }
            let mut rel_files = Vec::with_capacity((r.end - r.base) as usize);
            let mut ok = true;
            for f in &files[r.base as usize..r.end as usize] {
                let rel = rel_of(&f.path, &r.dir);
                match rel {
                    Some(rel) if f.live => rel_files.push((rel, f.bytes, f.error_nodes)),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                self.stats.not_cacheable += 1;
                continue;
            }
            let stamp = ri as u32 + 1;
            let mut names: Vec<&str> = Vec::new();
            let mut intern = |id: NameId| -> u32 {
                if !id.is_some() {
                    return NameId::NONE.0;
                }
                let slot = &mut local[id.0 as usize];
                if slot.0 != stamp {
                    *slot = (stamp, names.len() as u32);
                    names.push(table.name(id));
                }
                slot.1
            };
            let out: Vec<Row> = rows[ri]
                .iter()
                .map(|&i| {
                    let c = &table.candidates()[i as usize];
                    Row {
                        module: intern(c.module),
                        name: intern(c.name),
                        file: c.file.0 - r.base,
                        line: c.line,
                        col: c.col,
                        kind: c.kind,
                        arity_min: c.arity_min,
                        arity_max: c.arity_max,
                    }
                })
                .collect();
            let bytes = format::encode(r.kind, r.key, r.stat, &rel_files, &names, &out);
            encoded.push((entry_path(&self.dir, r.kind, r.key), bytes));
        }
        encoded
    }
}

/// Writes the encoded entries (in parallel: file creation is syscall-bound), then prunes
/// the directory. Returns the entries written.
fn write_all(
    dir: &Path,
    encoded: &[(PathBuf, Vec<u8>)],
    max_bytes: u64,
    now: SystemTime,
    threads: usize,
) -> usize {
    let _ = fs::create_dir_all(dir);
    let write = |chunk: &[(PathBuf, Vec<u8>)]| {
        chunk
            .iter()
            .filter(|(p, b)| write_atomic(p, b).is_ok())
            .count()
    };
    let n = encoded.len();
    let threads = n.div_ceil(DEPS_PER_THREAD).clamp(1, threads.max(1));
    let per = n.div_ceil(threads).max(1);
    let written = if threads == 1 {
        write(encoded)
    } else {
        std::thread::scope(|s| {
            let hs: Vec<_> = encoded[per.min(n)..]
                .chunks(per)
                .map(|ch| s.spawn(move || write(ch)))
                .collect();
            let mine = write(&encoded[..per.min(n)]);
            mine + hs.into_iter().map(|h| h.join().unwrap_or(0)).sum::<usize>()
        })
    };
    if written > 0 {
        prune(dir, max_bytes, now);
    }
    written
}

/// `path` relative to `dir` (which the walk joined it onto) as `/`-separated UTF-8.
/// A byte-prefix check instead of `Path::strip_prefix`'s component walk (~10× cheaper).
fn rel_of(path: &Path, dir: &Path) -> Option<String> {
    let p = path.as_os_str().as_encoded_bytes();
    let d = dir.as_os_str().as_encoded_bytes();
    let rest = p.strip_prefix(d)?;
    let rest = match rest.first() {
        Some(&c) if std::path::is_separator(c as char) => &rest[1..],
        _ => return rel_utf8(path.strip_prefix(dir).ok()?),
    };
    let s = std::str::from_utf8(rest).ok()?;
    if cfg!(windows) {
        Some(s.replace('\\', "/"))
    } else {
        Some(s.to_owned())
    }
}

/// A relative path as `/`-separated UTF-8, or `None`.
fn rel_utf8(rel: &Path) -> Option<String> {
    let mut s = String::new();
    for c in rel.components() {
        let std::path::Component::Normal(c) = c else {
            return None;
        };
        if !s.is_empty() {
            s.push('/');
        }
        s.push_str(c.to_str()?);
    }
    Some(s)
}

/// Writes `bytes` to a temporary file in the same directory, then renames it over `path`:
/// readers see the old entry or the new one, never a partial file.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    push_u64(&mut tmp, u64::from(std::process::id()));
    tmp.push(".");
    push_u64(&mut tmp, u64::from(SEQ.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

fn push_u64(s: &mut std::ffi::OsString, mut v: u64) {
    let mut d = [0u8; 20];
    let mut i = d.len();
    loop {
        i -= 1;
        d[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    s.push(std::str::from_utf8(&d[i..]).unwrap_or("0"));
}

/// Keeps the `*.idx` files under `max_bytes` (down to 90% once over it), removing the
/// least recently used (oldest mtime) first, and removes stale temporary files.
fn prune(dir: &Path, max_bytes: u64, now: SystemTime) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let mut total = 0u64;
    for e in rd.flatten() {
        let name = e.file_name();
        let b = name.as_encoded_bytes();
        let Ok(m) = e.metadata() else { continue };
        let mtime = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if b.ends_with(b".idx") {
            total += m.len();
            entries.push((mtime, m.len(), e.path()));
        } else if memchr::memmem::find(b, b".idx.tmp").is_some()
            && now.duration_since(mtime).is_ok_and(|a| a > STALE_TMP)
        {
            let _ = fs::remove_file(e.path());
        }
    }
    if total <= max_bytes {
        return;
    }
    entries.sort_unstable();
    let target = max_bytes / 10 * 9;
    for (_, len, p) in entries {
        if total <= target {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_names() {
        assert_eq!(hex32(0xabc, b'h'), "h-00000000000000000000000000000abc.idx");
        let mut s = std::ffi::OsString::new();
        push_u64(&mut s, 1_234_567);
        push_u64(&mut s, 0);
        assert_eq!(s, "12345670");
        assert_eq!(
            rel_utf8(Path::new("lib/a/b.ex")).as_deref(),
            Some("lib/a/b.ex")
        );
    }
}
